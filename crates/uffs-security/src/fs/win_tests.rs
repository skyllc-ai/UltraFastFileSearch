// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Windows halves of the secure filesystem primitives: the
//! owner ACL, the read-only attribute, and file identity.
//!
//! The four primitives with a public entry point in `fs.rs`
//! (`create_secure_dir`, `create_new_secure_file`,
//! `set_file_permissions_owner_only`, `paths_identical`) are called through
//! that entry point, so the public function and the Windows body behind it
//! are tested together.
//!
//! Every assertion reads the result back from the system (the DACL through
//! `GetNamedSecurityInfoW`, the attributes through the file metadata). The
//! tests behave the same for an ordinary user and for an elevated
//! administrator: the ACE is granted to the token *user*, which elevation
//! does not change.

use windows::Win32::Storage::FileSystem::{
    FILE_ALL_ACCESS, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY,
};

use super::*;
use crate::test_win_acl::{
    ACCESS_ALLOWED, Ace, CONTAINER_INHERIT, INHERITED, OBJECT_INHERIT, explicit_file_aces,
    file_attributes as attributes, file_dacl, set_readonly,
};

/// The SID the owner ACE must name: the user of this process's token.
fn current_user() -> String {
    crate::pipe::current_user_sid_string().expect("token user SID")
}

/// Whether `path` carries the hidden attribute.
fn is_hidden(path: &Path) -> bool {
    attributes(path) & FILE_ATTRIBUTE_HIDDEN.0 != 0
}

/// Add the hidden attribute to `path`: a second attribute next to
/// read-only, to see which of the two a call touches.
fn set_hidden(path: &Path) {
    let wide = path_to_wide(path);
    let current = win_get_file_attributes(&wide).expect("attributes");
    assert!(
        win_set_file_attributes(&wide, current | FILE_ATTRIBUTE_HIDDEN.0),
        "set the hidden attribute"
    );
}

/// Whether `path` carries the read-only attribute.
fn is_readonly(path: &Path) -> bool {
    attributes(path) & FILE_ATTRIBUTE_READONLY.0 != 0
}

/// Require `path`'s whole DACL to be exactly one entry, set on the path
/// itself: full control, allowed, for the current user. Returns that entry.
fn sole_owner_ace(path: &Path) -> Ace {
    let dacl = file_dacl(path);
    assert_eq!(
        dacl.len(),
        1,
        "exactly one ACE on {}, nothing inherited: {dacl:?}",
        path.display()
    );
    let ace = dacl.into_iter().next().expect("one ACE");
    assert!(ace.is_explicit(), "set on the path itself: {ace:?}");
    assert_eq!(ace.kind, ACCESS_ALLOWED, "an allow entry: {ace:?}");
    assert_eq!(ace.sid, current_user(), "granted to the token user");
    assert_eq!(ace.mask, FILE_ALL_ACCESS.0, "full control: {ace:?}");
    ace
}

#[test]
fn create_secure_dir_grants_the_owner_full_control_and_nothing_else() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("private");

    crate::fs::create_secure_dir(&target).expect("create_secure_dir");

    let ace = sole_owner_ace(&target);
    assert_eq!(
        ace.flags & (OBJECT_INHERIT | CONTAINER_INHERIT),
        OBJECT_INHERIT | CONTAINER_INHERIT,
        "files and subdirectories inherit the owner entry: {ace:?}"
    );
}

#[test]
fn create_secure_dir_makes_an_existing_directory_and_its_content_private() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("was-ordinary");
    std::fs::create_dir(&target).expect("create ordinary dir");
    let child = target.join("child.bin");
    std::fs::write(&child, b"data").expect("write child");
    assert!(
        explicit_file_aces(&target).is_empty() && !file_dacl(&target).is_empty(),
        "starts with the access its parent passes down, and only that"
    );

    crate::fs::create_secure_dir(&target).expect("create_secure_dir");

    sole_owner_ace(&target);
    let user = current_user();
    let child_dacl = file_dacl(&child);
    assert_eq!(
        child_dacl.len(),
        1,
        "the file it already held has the owner entry and nothing else: {child_dacl:?}"
    );
    let entry = child_dacl.first().expect("one ACE");
    assert!(
        entry.flags & INHERITED != 0
            && entry.kind == ACCESS_ALLOWED
            && entry.sid == user
            && entry.mask == FILE_ALL_ACCESS.0,
        "inherited full control for the owner: {entry:?}"
    );
}

#[test]
fn files_created_in_a_secure_dir_inherit_the_owner_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("private");
    crate::fs::create_secure_dir(&target).expect("create_secure_dir");
    let child = target.join("child.bin");
    std::fs::write(&child, b"data").expect("write child");

    let user = current_user();
    let child_dacl = file_dacl(&child);
    assert_eq!(
        child_dacl.len(),
        1,
        "the owner entry and nothing else: {child_dacl:?}"
    );
    let entry = child_dacl.first().expect("one ACE");
    assert!(
        entry.flags & INHERITED != 0
            && entry.kind == ACCESS_ALLOWED
            && entry.sid == user
            && entry.mask == FILE_ALL_ACCESS.0,
        "the child carries the owner's inherited full-control entry: {entry:?}"
    );
}

#[test]
fn create_new_secure_file_grants_the_owner_full_control() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("secret.bin");

    let file = crate::fs::create_new_secure_file(&path).expect("create_new_secure_file");
    drop(file);

    sole_owner_ace(&path);
}

#[test]
fn create_new_secure_file_refuses_an_existing_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("secret.bin");
    std::fs::write(&path, b"already here").expect("write");

    let err = crate::fs::create_new_secure_file(&path).expect_err("the path exists");

    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(
        std::fs::read(&path).expect("read"),
        b"already here",
        "the existing file is left as it was"
    );
}

#[test]
fn set_file_permissions_owner_only_makes_writable_and_grants_the_owner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cache.bin");
    std::fs::write(&path, b"data").expect("write");
    set_readonly(&path, true);
    assert!(
        explicit_file_aces(&path).is_empty(),
        "starts inherited-only"
    );

    crate::fs::set_file_permissions_owner_only(&path).expect("set_file_permissions_owner_only");

    assert!(!is_readonly(&path), "the read-only attribute is cleared");
    sole_owner_ace(&path);
}

#[test]
fn set_file_permissions_owner_only_reports_a_missing_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let absent = dir.path().join("absent.bin");

    let err = crate::fs::set_file_permissions_owner_only(&absent).expect_err("no such file");

    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    assert!(!absent.exists(), "nothing was created");
}

#[test]
fn owner_acl_reports_whether_it_was_applied() {
    let dir = tempfile::tempdir().expect("tempdir");
    let present = dir.path().join("present.bin");
    std::fs::write(&present, b"data").expect("write");

    win_set_owner_only_acl(&present).expect("applied to a file");
    sole_owner_ace(&present);
    let err =
        win_set_owner_only_acl(&dir.path().join("absent.bin")).expect_err("nothing to apply it to");
    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
}

#[test]
fn win32_error_keeps_the_code_std_names() {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, WIN32_ERROR};

    assert_eq!(
        win32_error(ERROR_FILE_NOT_FOUND).kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        win32_error(ERROR_ACCESS_DENIED).kind(),
        io::ErrorKind::PermissionDenied
    );
    let unnamed = win32_error(WIN32_ERROR(u32::MAX));
    assert_eq!(unnamed.raw_os_error(), None, "no code std could name");
    assert!(unnamed.to_string().contains("0xFFFFFFFF"), "{unnamed}");
}

#[test]
fn owner_acl_is_idempotent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("twice.bin");
    std::fs::write(&path, b"data").expect("write");

    win_set_owner_only_acl(&path).expect("first time");
    win_set_owner_only_acl(&path).expect("second time");

    sole_owner_ace(&path);
}

#[test]
fn clear_readonly_removes_only_the_readonly_attribute() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("file.bin");
    std::fs::write(&path, b"data").expect("write");
    set_hidden(&path);
    set_readonly(&path, true);

    win_clear_readonly(&path).expect("win_clear_readonly");

    assert!(!is_readonly(&path), "read-only is cleared");
    assert!(is_hidden(&path), "hidden is preserved");
}

#[test]
fn clear_readonly_leaves_a_writable_file_as_it_is() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("file.bin");
    std::fs::write(&path, b"data").expect("write");
    set_hidden(&path);
    let before = attributes(&path);
    assert_eq!(before & FILE_ATTRIBUTE_READONLY.0, 0, "starts writable");
    assert_ne!(before, 0, "and has other attributes set");

    win_clear_readonly(&path).expect("win_clear_readonly");

    assert_eq!(attributes(&path), before, "no attribute changed");
}

#[test]
fn clear_readonly_works_on_a_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("sub");
    std::fs::create_dir(&target).expect("mkdir");
    set_readonly(&target, true);

    win_clear_readonly(&target).expect("win_clear_readonly");

    assert!(!is_readonly(&target));
    assert!(target.is_dir(), "still a directory");
}

#[test]
fn clear_readonly_treats_an_absent_path_as_done() {
    let dir = tempfile::tempdir().expect("tempdir");
    win_clear_readonly(&dir.path().join("absent.bin")).expect("absent is a no-op");
}

#[test]
fn clear_readonly_reports_a_path_it_cannot_query() {
    // `?` is not a legal file-name character: the attribute query fails with
    // "invalid name", which is not "absent" and must surface.
    let dir = tempfile::tempdir().expect("tempdir");
    let err = win_clear_readonly(&dir.path().join("what?.bin")).expect_err("invalid name");
    assert_ne!(err.kind(), io::ErrorKind::NotFound, "{err}");
}

#[test]
fn path_to_wide_is_the_utf16_path_with_one_terminator() {
    let wide = path_to_wide(Path::new(r"C:\dir\ünï.bin"));
    let mut expected: Vec<u16> = r"C:\dir\ünï.bin".encode_utf16().collect();
    expected.push(0);
    assert_eq!(wide, expected);
}

#[test]
fn paths_identical_ignores_case_and_follows_the_volume_identity() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lower = dir.path().join("data.bin");
    std::fs::write(&lower, b"data").expect("write");
    let upper = dir.path().join("DATA.BIN");

    assert!(
        crate::fs::paths_identical(&lower, &upper).expect("both spellings open"),
        "NTFS names are case-insensitive: one file, two spellings"
    );
}
