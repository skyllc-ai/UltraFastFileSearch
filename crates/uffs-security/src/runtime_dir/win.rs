// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows [`RuntimeDir`] backend.
//!
//! The trait impl and its private helpers (wide path encoding, liveness
//! probe) live together here without leaking implementation details onto
//! the crate's public API; the type is re-exported as `WindowsRuntimeDir` by
//! the parent module. The whole module is gated behind `#[cfg(windows)]` at
//! the `mod` declaration, so the individual items need no per-item `cfg`.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::FromRawHandle as _;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_MODE,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::PCWSTR;

use super::{RuntimeDir, RuntimeFile, sweep_pid_directories};

/// Default Windows [`RuntimeDir`] implementation.
///
/// `create_owner_only` opens the file via `CreateFileW` with:
///
/// * Access mask: `FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE` (`DELETE`
///   is required for `FILE_FLAG_DELETE_ON_CLOSE`).
/// * Share mode: `0` (no sharing — kernel rejects all other `CreateFileW` calls
///   for this path).
/// * Security attributes: `NULL` — file inherits the parent directory's
///   owner-only DACL set by [`crate::fs::create_secure_dir`].
/// * Disposition: `CREATE_NEW` (atomic create-or-fail).
/// * Flags: `FILE_FLAG_DELETE_ON_CLOSE` — the kernel unlinks the file when the
///   last handle drops, even on `kill -9` / blue-screen / power loss.
///
/// `cleanup_orphans` asks, for each `<pid>/` subdir, whether that
/// process is still running (`OpenProcess(SYNCHRONIZE)` and a zero-timeout
/// wait on the handle).  `ERROR_ACCESS_DENIED` is treated as alive
/// (process exists, ACL prohibits us).
///
/// Belt-and-suspenders: even if the daemon crashes before
/// `cleanup_orphans` runs, `FILE_FLAG_DELETE_ON_CLOSE` already
/// vaporized the per-shard tempfiles — only the empty
/// `<pid>/` directory remains, which the sweep removes.
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsRuntimeDir;

impl RuntimeDir for WindowsRuntimeDir {
    fn create_owner_only(&self, path: &Path) -> io::Result<RuntimeFile> {
        let wide = path_to_wide(path.as_os_str());
        let access = FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE;
        // SAFETY: `wide` is a valid null-terminated UTF-16 buffer
        // owned for the duration of this call; `CreateFileW`
        // returns `Err` (not an invalid handle) on failure;
        // `path` is the caller's responsibility to validate.
        #[expect(unsafe_code, reason = "Win32 CreateFileW FFI")]
        let handle_result = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                access.0,
                FILE_SHARE_MODE(0),
                None,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE,
                None,
            )
        };
        // Unwrap the FACILITY_WIN32 envelope so std can map the
        // raw Win32 code to the documented `ErrorKind`
        // (`AlreadyExists` / `PermissionDenied` per the trait
        // contract at `RuntimeDir::create_owner_only`).
        //
        // `windows::core::Error::code()` returns an HRESULT.  Win32
        // failures arrive wrapped via `HRESULT_FROM_WIN32`, which
        // sets facility = 7 (`FACILITY_WIN32`, severity = 1) and
        // stuffs `GetLastError()` into the low 16 bits:
        //
        //     0x8007_XXXX  ← XXXX = GetLastError()
        //
        // `io::Error::from_raw_os_error` expects the bare Win32
        // code (not the wrapped HRESULT) — its internal
        // `decode_error_kind` table is keyed on `ERROR_FILE_EXISTS`
        // (80), `ERROR_ACCESS_DENIED` (5), etc., NOT on their
        // HRESULT envelopes.  Passing the raw HRESULT instead
        // would degrade every error to `ErrorKind::Other`, which
        // is exactly what produced the nightly cargo-mutants
        // baseline failure on Windows runners (`gh run 26037964594`,
        // `runtime_dir::tests::create_owner_only_rejects_existing_file`).
        //
        // Non-WIN32-facility HRESULTs fall through unchanged —
        // std has no portable kind mapping for them anyway, and
        // `from_raw_os_error` will just preserve them verbatim.
        let handle = handle_result.map_err(|err| {
            let hresult = err.code().0;
            let win32_code = if (hresult.cast_unsigned() & 0xFFFF_0000_u32) == 0x8007_0000_u32 {
                hresult & 0xFFFF_i32
            } else {
                hresult
            };
            io::Error::from_raw_os_error(win32_code)
        })?;
        #[expect(
            unsafe_code,
            reason = "transfer ownership Win32 HANDLE → std::fs::File"
        )]
        // SAFETY: `handle` is a valid kernel handle returned by
        // `CreateFileW`; we transfer ownership into the `File`
        // wrapper, which closes it on drop.  No other code path
        // observes the raw handle.
        let file = unsafe { File::from_raw_handle(handle.0) };
        Ok(RuntimeFile {
            file,
            path: path.to_path_buf(),
        })
    }

    fn cleanup_orphans(&self, parent_dir: &Path) -> io::Result<usize> {
        sweep_pid_directories(parent_dir, |pid| !is_pid_alive(pid))
    }
}

/// Liveness probe: is the process `pid` still running?
///
/// Opens the process for `SYNCHRONIZE` (the one right the check below
/// needs) and asks whether its handle is signalled, which it is from the
/// moment the process has exited.
///
/// Being able to open the process is not the answer on its own: Windows
/// keeps an exited process openable for as long as any handle to it is
/// open (its parent's, a monitoring tool's), and such a process must read
/// as dead or its runtime directory is never swept.
///
/// Whatever cannot be decided reads as alive, because the caller deletes
/// the directory of a pid that reads as dead.  Dead is a signalled handle,
/// or an open refused with `ERROR_INVALID_PARAMETER`, which is how Windows
/// says no process has that pid.  A process we may not open
/// (`ERROR_ACCESS_DENIED` — protected, or another user's), an open that
/// fails for want of memory or handles, and a wait that fails all count
/// as alive.
fn is_pid_alive(pid: u32) -> bool {
    // SAFETY: `OpenProcess` is a well-defined Win32 API.  `pid`
    // is an integer; the kernel validates it.  On failure the
    // function returns `Err`, never a dangling handle.
    #[expect(unsafe_code, reason = "Win32 OpenProcess FFI for liveness probe")]
    let result = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) };
    match result {
        Ok(handle) => {
            // SAFETY: `handle` was just returned by `OpenProcess` with
            // `SYNCHRONIZE` access and is still open.  A zero timeout
            // makes the call a poll: it never blocks.
            #[expect(unsafe_code, reason = "Win32 WaitForSingleObject FFI, zero timeout")]
            let state = unsafe { WaitForSingleObject(handle, 0) };
            // SAFETY: `handle` was returned by `OpenProcess` above
            // and is not aliased.  Closing balances the open.
            #[expect(unsafe_code, reason = "CloseHandle balances OpenProcess above")]
            let close_result = unsafe { CloseHandle(handle) };
            if let Err(err) = close_result {
                tracing::debug!(pid, err = ?err, "is_pid_alive: CloseHandle failed");
            }
            // Signalled = exited.  `WAIT_TIMEOUT` = still running.
            state != WAIT_OBJECT_0
        }
        Err(err) => {
            // `ERROR_INVALID_PARAMETER` is the one failure that says "no
            // such process".  `code()` is an HRESULT (`0x80070057`), so
            // the comparison is against the HRESULT form.  Every other
            // failure leaves the question open, and an open question is
            // not a reason to delete a directory: before, only
            // `ERROR_ACCESS_DENIED` read as alive, and a live daemon whose
            // open failed for any other reason had its directory swept.
            err.code() != windows::Win32::Foundation::ERROR_INVALID_PARAMETER.to_hresult()
        }
    }
}

/// Encode an `OsStr` as a null-terminated UTF-16 buffer.
fn path_to_wide(path: &OsStr) -> Vec<u16> {
    path.encode_wide().chain(Some(0_u16)).collect()
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
