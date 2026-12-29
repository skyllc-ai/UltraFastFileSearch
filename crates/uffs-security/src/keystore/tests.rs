// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the keystore code every platform shares.
//!
//! Everything here runs against a temporary directory. The platform
//! backends have their own test files next to them (`macos_tests.rs`,
//! `unix_tests.rs`, `win_tests.rs`); none of them reads or writes the real
//! key of the user running the tests.

use super::*;

#[test]
fn replace_secret_file_creates_the_file_when_there_is_none() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.bin");

    replace_secret_file(&path, b"first").expect("create");

    assert_eq!(std::fs::read(&path).expect("read"), b"first");
}

#[test]
fn replace_secret_file_replaces_an_existing_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.bin");
    std::fs::write(&path, b"stale, and longer than the new one").expect("seed");

    replace_secret_file(&path, b"fresh").expect("replace");

    assert_eq!(std::fs::read(&path).expect("read"), b"fresh");
}

#[test]
fn replace_secret_file_reports_an_entry_it_cannot_remove() {
    // A directory is not removable with `remove_file`. That failure is the
    // one to report: swallowing it would surface as a misleading
    // `AlreadyExists` from the create that follows.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.bin");
    std::fs::create_dir(&path).expect("occupy the path with a directory");

    let err = replace_secret_file(&path, b"fresh").expect_err("a directory is in the way");

    assert_ne!(err.kind(), io::ErrorKind::AlreadyExists, "{err}");
    assert!(path.is_dir(), "the directory is left alone");
}

/// WI-2.3: the key-write pattern produces a 0600 file with no perms-after
/// window, on the first write and on every replacement.
#[cfg(unix)]
#[test]
fn replace_secret_file_is_0600_on_every_write() {
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("uffs").join("key.bin");
    crate::fs::create_secure_dir(key_path.parent().expect("parent")).expect("secure dir");

    let key = [0xAB_u8; KEY_SIZE];
    replace_secret_file(&key_path, &key).expect("write");
    let mode = std::fs::metadata(&key_path)
        .expect("stat")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "key.bin must be born 0600, got {mode:o}");

    // Regeneration path: the replacement is 0600 again, even when the
    // stale file it replaces was created world-readable (0644, as far as
    // the umask of the test run allows).
    std::fs::remove_file(&key_path).expect("remove");
    let wide_open = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&key_path)
        .expect("create a world-readable stale file");
    drop(wide_open);
    replace_secret_file(&key_path, &key).expect("rewrite");
    let mode2 = std::fs::metadata(&key_path)
        .expect("stat2")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode2, 0o600,
        "rewritten key.bin must stay 0600, got {mode2:o}"
    );
}

#[cfg(unix)]
#[test]
fn replace_secret_file_replaces_a_planted_symlink_not_its_target() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("elsewhere.bin");
    std::fs::write(&target, b"sentinel").expect("seed target");
    let path = dir.path().join("key.bin");
    std::os::unix::fs::symlink(&target, &path).expect("plant symlink");

    replace_secret_file(&path, b"fresh").expect("replace");

    assert_eq!(
        std::fs::read(&target).expect("read target"),
        b"sentinel",
        "the symlink's target must not be written through"
    );
    let meta = std::fs::symlink_metadata(&path).expect("lstat");
    assert!(
        !meta.file_type().is_symlink(),
        "the link is replaced by a file"
    );
    assert_eq!(std::fs::read(&path).expect("read"), b"fresh");
}

#[cfg(unix)]
#[test]
fn replace_secret_file_replaces_a_dangling_symlink() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("never-created.bin");
    let path = dir.path().join("key.bin");
    std::os::unix::fs::symlink(&target, &path).expect("plant dangling symlink");

    replace_secret_file(&path, b"fresh").expect("replace");

    assert!(!target.exists(), "nothing is created through the link");
    let meta = std::fs::symlink_metadata(&path).expect("lstat");
    assert!(
        !meta.file_type().is_symlink(),
        "the link is replaced by a file"
    );
    assert_eq!(std::fs::read(&path).expect("read"), b"fresh");
}
