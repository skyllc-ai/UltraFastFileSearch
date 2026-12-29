// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows-only security FFI helpers backing [`super`]'s cross-platform
//! filesystem primitives.
//!
//! Extracted from `fs.rs` so the platform-agnostic public surface
//! (`secure_remove`, `atomic_write`, `create_secure_dir`, `FileLock`, …)
//! stays readable and the `unsafe` Win32 calls live together in one auditable
//! place. The whole module is gated behind `#[cfg(windows)]` at the `mod`
//! declaration, so the individual items need no per-item `cfg`.
//!
//! The four `pub(super)` functions named like a public function of `fs.rs`
//! ([`create_new_secure_file`], [`create_secure_dir`],
//! [`set_file_permissions_owner_only`], [`paths_identical`]) are the bodies
//! that public function runs on Windows; their Unix counterparts live in
//! `fs/unix.rs`. [`win_clear_readonly`] is also called from the parent
//! (`secure_remove`). The rest are private plumbing.

use std::io;
use std::path::Path;

/// Windows: create a brand-new file (`create_new` refuses to follow or
/// replace an existing path) and apply the owner-only ACL immediately
/// (best-effort, falling back to the hidden attribute).
pub(super) fn create_new_secure_file(path: &Path) -> io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    // Apply owner-only ACL immediately (best-effort, same as elsewhere).
    if !win_set_owner_only_acl(path) {
        win_set_hidden(path);
    }
    Ok(file)
}

/// Windows: create `path` and its missing parents, then apply the owner-only
/// ACL (falling back to the hidden attribute).
pub(super) fn create_secure_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    // Native ACL first — works without elevation, sets a proper DACL.
    if !win_set_owner_only_acl(path) {
        // Fallback: at least mark hidden (best-effort, infallible).
        win_set_hidden(path);
    }
    Ok(())
}

/// Windows: make `path` writable by its owner and apply the owner-only ACL
/// (falling back to the hidden attribute).
pub(super) fn set_file_permissions_owner_only(path: &Path) -> io::Result<()> {
    // Ensure writable — remove FILE_ATTRIBUTE_READONLY if set.
    // We cannot use `std::fs::Permissions::set_readonly(false)` because
    // its cross-platform semantics are not what we want (and clippy
    // rightly flags it).  Go through Win32 directly.
    win_clear_readonly(path)?;
    // Try proper DACL, fall back to hidden
    if !win_set_owner_only_acl(path) {
        win_set_hidden(path);
    }
    Ok(())
}

/// Windows: same file when the volume serial number and the 64-bit file
/// index of both paths match, following symlinks.
///
/// Both paths are held open while they are compared: NTFS only guarantees
/// that a file index stays with its file for as long as a handle is open.
pub(super) fn paths_identical(first: &Path, second: &Path) -> io::Result<bool> {
    let first_file = open_for_identity(first)?;
    let second_file = open_for_identity(second)?;
    Ok(file_identity(&first_file)? == file_identity(&second_file)?)
}

/// The identity of an open file on its volume, as reported by
/// `GetFileInformationByHandle`.
#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    /// `dwVolumeSerialNumber`: which volume the file lives on.
    volume_serial: u32,
    /// `nFileIndexHigh`: upper half of the file's index on that volume.
    index_high: u32,
    /// `nFileIndexLow`: lower half of the file's index on that volume.
    index_low: u32,
}

/// Open `path` for an identity query only: no data access is requested, and
/// `FILE_FLAG_BACKUP_SEMANTICS` lets the open succeed for a directory too.
fn open_for_identity(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
}

/// Read the volume serial number and file index of an open file.
fn file_identity(file: &std::fs::File) -> io::Result<FileIdentity> {
    use std::os::windows::io::AsRawHandle as _;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // `as_raw_handle()` returns `*mut c_void`; wrap into the windows-rs
    // `HANDLE` newtype with an explicit `.cast()`.
    let handle = HANDLE(file.as_raw_handle().cast::<core::ffi::c_void>());
    // SAFETY: `handle` is a valid open file handle for the lifetime of
    // `file`; `&raw mut info` is a valid out-pointer for the whole call.
    #[expect(unsafe_code, reason = "Win32 FFI — file identity query")]
    let queried = unsafe { GetFileInformationByHandle(handle, &raw mut info) };
    queried.map_err(|win_err| {
        io::Error::other(format!("GetFileInformationByHandle failed: {win_err}"))
    })?;
    Ok(FileIdentity {
        volume_serial: info.dwVolumeSerialNumber,
        index_high: info.nFileIndexHigh,
        index_low: info.nFileIndexLow,
    })
}

/// Windows: set the `FILE_ATTRIBUTE_HIDDEN` flag on a path.
///
/// Best-effort: silently does nothing if the Win32 calls fail.  Callers
/// treat this as a defense-in-depth layer on top of ACLs, not a hard
/// guarantee.
fn win_set_hidden(path: &Path) {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    let wide = path_to_wide(path);
    let Some(current) = win_get_file_attributes(&wide) else {
        return;
    };
    win_set_file_attributes(&wide, current | FILE_ATTRIBUTE_HIDDEN.0);
}

/// Windows: clear the `FILE_ATTRIBUTE_READONLY` flag on a path.
///
/// Returns `Ok(())` when the path already has no read-only flag. A path that
/// does **not exist** is also `Ok(())`: `secure_remove` (the caller) treats an
/// absent path as a no-op success, and the open-for-write it performs next
/// would itself map `NotFound` to `Ok`. Without this, the read-only pre-clear
/// would surface `GetFileAttributesW`'s "file not found" as a hard error and
/// break that contract on Windows. Any other attribute-query failure is a real
/// error and propagates.
pub(super) fn win_clear_readonly(path: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;

    let wide = path_to_wide(path);
    let Some(current) = win_get_file_attributes(&wide) else {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(err);
    };
    let writable = current & !FILE_ATTRIBUTE_READONLY.0;
    if writable == current {
        return Ok(()); // already writable: nothing to write
    }
    if win_set_file_attributes(&wide, writable) {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Encode `path` as a null-terminated UTF-16 buffer for Win32 APIs.
///
/// Infallible: `encode_wide` yields valid UTF-16 code units for any
/// `OsStr`, and we only append a single null terminator.
fn path_to_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_os_str().encode_wide().chain(Some(0_u16)).collect()
}

/// `GetFileAttributesW` wrapper — returns `None` on `INVALID_FILE_ATTRIBUTES`.
fn win_get_file_attributes(wide: &[u16]) -> Option<u32> {
    use windows::Win32::Storage::FileSystem::GetFileAttributesW;
    use windows::core::PCWSTR;

    // SAFETY: `wide` is a null-terminated UTF-16 buffer owned by the
    // caller; `PCWSTR` borrows it for the duration of the Win32 call.
    #[expect(unsafe_code, reason = "Win32 FFI — attribute query")]
    let current = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if current == u32::MAX {
        None
    } else {
        Some(current)
    }
}

/// `SetFileAttributesW` wrapper — returns `true` on success.
fn win_set_file_attributes(wide: &[u16], attrs: u32) -> bool {
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
    use windows::core::PCWSTR;

    // SAFETY: `wide` is a null-terminated UTF-16 buffer owned by the
    // caller; `PCWSTR` borrows it for the duration of the Win32 call.
    #[expect(unsafe_code, reason = "Win32 FFI — attribute set")]
    let result =
        unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) };
    result.is_ok()
}

/// Windows: grant the current user full control of `path` via the native
/// Win32 security APIs (no subprocess).
///
/// S1.2.6: adds an explicit full-control ACE for the **process token's user
/// SID** (`TokenUser`) while keeping inherited ACEs intact (the DACL is set
/// *unprotected*, so the parent's inheritable ACEs are re-applied). This is
/// still secure for the cache use case (a user-private `%LOCALAPPDATA%`
/// directory).
///
/// Why native instead of `icacls`:
/// - **Correctness.** The old path resolved the principal from `%USERNAME%`,
///   which diverges from the effective SID under elevation — it could grant to
///   the wrong principal. The token's user SID is always the right one.
/// - **Cost.** Shelling out to `icacls.exe` is a full process spawn (tens of
///   ms). `create_new_secure_file` runs this on every write, so the spawn was a
///   per-call tax; the native calls are microseconds.
///
/// Returns `true` on success; callers fall back to the hidden attribute.
fn win_set_owner_only_acl(path: &Path) -> bool {
    let Ok(token) = crate::pipe::open_current_process_token() else {
        return false;
    };
    // The SID lives inside `user`, which outlives the call that uses it.
    let Ok(user) = crate::pipe::TokenUserInfo::of(&token) else {
        return false;
    };
    win_apply_owner_ace(path, user.sid())
}

/// Apply a full-control ACE for `sid` to `path`'s DACL.
///
/// `sid` must stay valid for the duration of the call (the caller keeps
/// the token-user buffer it points into alive).
fn win_apply_owner_ace(path: &Path, sid: windows::Win32::Security::PSID) -> bool {
    use core::ffi::c_void;

    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW,
        SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    };
    use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
    use windows::core::PWSTR;

    // Grant the user SID full control; (OI)(CI) so a directory's children
    // inherit it (ignored for plain files). The grantee is named by SID:
    // with `TRUSTEE_IS_SID` the "name" slot carries the SID pointer. Every
    // field is spelled out, so nothing depends on what a default would be.
    let explicit = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_ALL_ACCESS.0,
        grfAccessMode: SET_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: core::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: PWSTR(sid.0.cast()),
        },
    };

    let mut new_dacl: *mut ACL = core::ptr::null_mut();
    let entries = [explicit];
    // SAFETY: `entries` outlives the call; `&raw mut new_dacl` receives a
    // `LocalAlloc`-owned ACL we free below.
    #[expect(unsafe_code, reason = "Win32 FFI — build the new DACL")]
    let build = unsafe { SetEntriesInAclW(Some(&entries), None, &raw mut new_dacl) };
    if build != ERROR_SUCCESS {
        return false;
    }

    let mut wide = path_to_wide(path);
    // SAFETY: `wide` is a mutable null-terminated UTF-16 buffer; `new_dacl` is
    // a valid ACL from `SetEntriesInAclW`. Owner/group are unchanged (`None`);
    // only the DACL is set, unprotected (inherited ACEs preserved).
    #[expect(unsafe_code, reason = "Win32 FFI — apply the DACL to the path")]
    let set = unsafe {
        SetNamedSecurityInfoW(
            PWSTR(wide.as_mut_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(new_dacl),
            None,
        )
    };

    // SAFETY: `new_dacl` was allocated by the successful `SetEntriesInAclW`
    // above via `LocalAlloc`, so `LocalFree` is the matching deallocator; it
    // is not used after this call.
    #[expect(unsafe_code, reason = "Win32 FFI — free the ACL allocation")]
    let leftover = unsafe { LocalFree(Some(HLOCAL(new_dacl.cast::<c_void>()))) };
    if let Err(err) = crate::pipe::local_free_outcome(leftover) {
        tracing::warn!(error = %err, "LocalFree refused an access-control list; it stays allocated");
    }

    set == ERROR_SUCCESS
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
