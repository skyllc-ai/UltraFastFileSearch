// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows test support: read access-control lists and file attributes
//! back from the system, and set the read-only attribute a test starts
//! from.
//!
//! The production code *writes* DACLs (`fs/win.rs` on files and
//! directories, `pipe/win.rs` into a security descriptor). The tests need the
//! other direction — which ACEs did the object actually end up with — and
//! get it here, straight from the binary ACL, with every SID rendered by
//! `ConvertSidToStringSidW` (which never abbreviates a SID to an SDDL alias
//! such as `BA` or `LA`).

use core::ffi::c_void;
use core::ptr::NonNull;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorDacl,
    PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_READONLY, FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW, SetFileAttributesW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

/// `ACCESS_ALLOWED_ACE_TYPE`.
pub(crate) const ACCESS_ALLOWED: u8 = 0;
/// `ACCESS_DENIED_ACE_TYPE`.
pub(crate) const ACCESS_DENIED: u8 = 1;
/// `OBJECT_INHERIT_ACE`: files below a directory inherit the ACE.
pub(crate) const OBJECT_INHERIT: u8 = 0x01;
/// `CONTAINER_INHERIT_ACE`: subdirectories inherit the ACE.
pub(crate) const CONTAINER_INHERIT: u8 = 0x02;
/// `INHERITED_ACE`: the ACE came from a parent, it was not set on the
/// object itself.
pub(crate) const INHERITED: u8 = 0x10;

/// One access-allowed or access-denied entry of a DACL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ace {
    /// [`ACCESS_ALLOWED`] or [`ACCESS_DENIED`].
    pub(crate) kind: u8,
    /// Inheritance flags ([`OBJECT_INHERIT`], [`CONTAINER_INHERIT`],
    /// [`INHERITED`], …).
    pub(crate) flags: u8,
    /// The access mask the entry grants or denies.
    pub(crate) mask: u32,
    /// The trustee, as an `S-1-…` string.
    pub(crate) sid: String,
}

impl Ace {
    /// Whether the entry was set on the object itself (not inherited).
    pub(crate) const fn is_explicit(&self) -> bool {
        self.flags & INHERITED == 0
    }
}

/// Encode `text` as a null-terminated UTF-16 buffer for Win32 APIs.
pub(crate) fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0_u16)).collect()
}

/// Require that a `LocalFree` call took the block: it returns null on
/// success and hands the block back on failure.
fn assert_freed(leftover: HLOCAL) {
    assert!(leftover.0.is_null(), "LocalFree refused the block");
}

/// Render a SID as its `S-1-…` string.
///
/// # Safety
///
/// `sid` must point to a valid SID for the duration of the call.
#[expect(unsafe_code, reason = "Win32 FFI — SID to string, test support")]
unsafe fn sid_string(sid: PSID) -> String {
    let mut text = PWSTR::null();
    // SAFETY: the caller guarantees `sid` is valid; `&raw mut text` receives
    // a `LocalAlloc`-owned string freed below.
    let converted = unsafe { ConvertSidToStringSidW(sid, &raw mut text) };
    converted.expect("ConvertSidToStringSidW");
    // SAFETY: on success `text` is a null-terminated UTF-16 string.
    let decoded = unsafe { text.to_string() };
    // SAFETY: `text` was allocated by `ConvertSidToStringSidW` via
    // `LocalAlloc`; it is not used after this call.
    let leftover = unsafe { LocalFree(Some(HLOCAL(text.0.cast::<c_void>()))) };
    assert_freed(leftover);
    decoded.expect("a SID string is ASCII")
}

/// Read entry `index` of `dacl`.
///
/// # Safety
///
/// `dacl` must point to a valid ACL that holds only access-allowed and
/// access-denied ACEs, for the duration of the call, and `index` must be
/// below its ACE count.
#[expect(unsafe_code, reason = "Win32 FFI — read one ACE, test support")]
unsafe fn ace_at(dacl: NonNull<ACL>, index: u32) -> Ace {
    let mut raw: *mut c_void = core::ptr::null_mut();
    // SAFETY: the caller guarantees `dacl` is valid and `index` in range;
    // `&raw mut raw` receives a pointer into the ACL.
    let found = unsafe { GetAce(dacl.as_ptr(), index, &raw mut raw) };
    found.expect("GetAce");
    // A call that reports success and leaves the pointer null fails the
    // test here; nothing below reads through a pointer that may be null.
    let entry = NonNull::new(raw.cast::<ACCESS_ALLOWED_ACE>()).expect("GetAce set the entry");
    // SAFETY: `GetAce` returned a pointer to a whole ACE inside the ACL the
    // caller keeps alive; ACEs are DWORD-aligned, and every ACE starts with
    // an `ACE_HEADER`, which is all that is read before the type check.
    let ace = unsafe { entry.as_ref() };
    let header = ace.Header;
    assert!(
        header.AceType == ACCESS_ALLOWED || header.AceType == ACCESS_DENIED,
        "unexpected ACE type {}",
        header.AceType
    );
    // Allowed and denied ACEs share the `ACCESS_ALLOWED_ACE` layout (checked
    // just above), so the mask and the trustee SID are where it says.
    let mask = ace.Mask;
    // SAFETY: the trustee SID starts at the `SidStart` field and lies
    // inside the ACE.  The address is taken from the pointer `GetAce`
    // returned, not from `ace`: the SID is longer than the `SidStart` field
    // the reference covers.
    let sid_start = unsafe {
        entry
            .as_ptr()
            .cast::<u8>()
            .add(core::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart))
    };
    // SAFETY: `sid_start` points at the ACE's SID, valid while the ACL is.
    let sid = unsafe { sid_string(PSID(sid_start.cast::<c_void>())) };
    Ace {
        kind: header.AceType,
        flags: header.AceFlags,
        mask,
        sid,
    }
}

/// Read every entry of `dacl`.
///
/// # Safety
///
/// `dacl` must point to a valid ACL that holds only access-allowed and
/// access-denied ACEs, for the duration of the call.
#[expect(unsafe_code, reason = "Win32 FFI — walk an ACL, test support")]
unsafe fn aces_of(dacl: NonNull<ACL>) -> Vec<Ace> {
    // SAFETY: the caller guarantees `dacl` points to a valid ACL header.
    let count = unsafe { dacl.as_ref() }.AceCount;
    (0..u32::from(count))
        .map(|index| {
            // SAFETY: `dacl` is valid per the caller and `index` is below
            // its ACE count.
            unsafe { ace_at(dacl, index) }
        })
        .collect()
}

/// The DACL of the file or directory at `path`, in ACL order.
#[expect(unsafe_code, reason = "Win32 FFI — read a file DACL, test support")]
pub(crate) fn file_dacl(path: &Path) -> Vec<Ace> {
    let wide_path = wide(path.as_os_str());
    let mut raw_dacl: *mut ACL = core::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `wide_path` is null-terminated and outlives the call; both
    // out-pointers are valid. `descriptor` owns the memory `raw_dacl` points
    // into and is freed below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(wide_path.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&raw mut raw_dacl),
            None,
            &raw mut descriptor,
        )
    };
    assert_eq!(status, ERROR_SUCCESS, "read DACL of {}", path.display());
    // An object without a DACL (the NULL DACL, everyone allowed) comes back
    // as success with a null pointer.
    let dacl = NonNull::new(raw_dacl).expect("the file has a DACL, not the NULL DACL");
    // SAFETY: `dacl` is the valid DACL of a file object (allowed / denied
    // ACEs only), alive until `descriptor` is freed.
    let aces = unsafe { aces_of(dacl) };
    // SAFETY: `descriptor` was allocated by `GetNamedSecurityInfoW` via
    // `LocalAlloc`; neither it nor `dacl` is used after this call.
    let leftover = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    assert_freed(leftover);
    aces
}

/// The explicit (not inherited) entries of the DACL at `path`.
pub(crate) fn explicit_file_aces(path: &Path) -> Vec<Ace> {
    file_dacl(path)
        .into_iter()
        .filter(Ace::is_explicit)
        .collect()
}

/// The DACL held by the security descriptor at `descriptor`.
///
/// # Safety
///
/// `descriptor` must point to a valid security descriptor whose DACL holds
/// only access-allowed and access-denied ACEs, for the duration of the call.
#[expect(unsafe_code, reason = "Win32 FFI — read an SD's DACL, test support")]
pub(crate) unsafe fn descriptor_dacl(descriptor: *mut c_void) -> Vec<Ace> {
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    let mut raw_dacl: *mut ACL = core::ptr::null_mut();
    // SAFETY: the caller guarantees `descriptor` is valid; the three
    // out-pointers are valid for the call.
    let queried = unsafe {
        GetSecurityDescriptorDacl(
            PSECURITY_DESCRIPTOR(descriptor),
            &raw mut present,
            &raw mut raw_dacl,
            &raw mut defaulted,
        )
    };
    queried.expect("GetSecurityDescriptorDacl");
    assert!(present.as_bool(), "the descriptor carries a DACL");
    let dacl = NonNull::new(raw_dacl).expect("the DACL is not the NULL DACL");
    // SAFETY: `dacl` points into the caller's valid descriptor.
    unsafe { aces_of(dacl) }
}

/// The Win32 attribute bits of `path`.
#[expect(unsafe_code, reason = "Win32 FFI — read attributes, test support")]
pub(crate) fn file_attributes(path: &Path) -> u32 {
    let wide_path = wide(path.as_os_str());
    // SAFETY: `wide_path` is null-terminated and outlives the call.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide_path.as_ptr())) };
    assert_ne!(attributes, u32::MAX, "attributes of {}", path.display());
    attributes
}

/// Set or clear the read-only attribute of `path`, leaving the others.
#[expect(unsafe_code, reason = "Win32 FFI — write attributes, test support")]
pub(crate) fn set_readonly(path: &Path, readonly: bool) {
    let current = file_attributes(path);
    let wanted = if readonly {
        current | FILE_ATTRIBUTE_READONLY.0
    } else {
        current & !FILE_ATTRIBUTE_READONLY.0
    };
    let wide_path = wide(path.as_os_str());
    // SAFETY: `wide_path` is null-terminated and outlives the call.
    let written = unsafe {
        SetFileAttributesW(
            PCWSTR(wide_path.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(wanted),
        )
    };
    written.expect("SetFileAttributesW");
}
