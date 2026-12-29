// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the file-based key (Linux always, macOS in dev mode).
//!
//! `file_key_at` runs against a temporary directory. `file_based_key`, which
//! resolves the user's data directory, runs in a child process whose `HOME`
//! is a temporary directory, so the real `key.bin` of the user running the
//! tests is never read or replaced.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::*;
use crate::test_child::{ChildTest, child_report};

/// Permission bits of `path`.
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).expect("stat").permissions().mode() & 0o777
}

/// Where `dirs_next::data_local_dir()` lands for a process whose home
/// directory is `home` (and, on Linux, that has no `XDG_DATA_HOME`).
fn data_local_dir_under(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".local").join("share")
    }
}

#[test]
fn file_key_at_generates_a_key_into_a_private_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("uffs").join("key.bin");

    let key = file_key_at(&key_path).expect("first call generates");

    assert_eq!(
        std::fs::read(&key_path).expect("read key file"),
        key,
        "the returned key is the stored key"
    );
    assert_eq!(mode_of(&key_path), 0o600, "key file is owner-only");
    assert_eq!(
        mode_of(key_path.parent().expect("parent")),
        0o700,
        "the directory created for the key is owner-only"
    );
}

#[test]
fn file_key_at_returns_the_stored_key_on_every_later_call() {
    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("key.bin");

    let first = file_key_at(&key_path).expect("first");
    let second = file_key_at(&key_path).expect("second");
    let third = file_key_at(&key_path).expect("third");

    assert_eq!(
        first, second,
        "file-based key should be stable across calls"
    );
    assert_eq!(second, third);
    assert_eq!(std::fs::read(&key_path).expect("read"), first);
}

#[test]
fn file_key_at_reads_a_key_somebody_else_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("key.bin");
    let stored: [u8; KEY_SIZE] = core::array::from_fn(|index| u8::try_from(index).expect("< 32"));
    std::fs::write(&key_path, stored).expect("seed");

    assert_eq!(file_key_at(&key_path).expect("read"), stored);
    assert_eq!(
        std::fs::read(&key_path).expect("read"),
        stored,
        "a valid key file is never rewritten"
    );
}

#[test]
fn file_key_at_generates_independent_keys() {
    let dir = tempfile::tempdir().expect("tempdir");
    let one = file_key_at(&dir.path().join("one.bin")).expect("one");
    let two = file_key_at(&dir.path().join("two.bin")).expect("two");

    assert_ne!(one, two, "keys come from the CSPRNG, not from a constant");
    assert_ne!(one, [0_u8; KEY_SIZE], "key should not be all zeros");
}

#[test]
fn file_key_at_replaces_a_key_file_of_the_wrong_size() {
    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("key.bin");
    std::fs::write(&key_path, b"truncated").expect("seed");

    let key = file_key_at(&key_path).expect("regenerates");

    assert_eq!(std::fs::read(&key_path).expect("read"), key);
    assert_eq!(mode_of(&key_path), 0o600);
    assert_eq!(file_key_at(&key_path).expect("again"), key, "now stable");
}

#[test]
fn file_key_at_does_not_write_through_a_planted_symlink() {
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("victim.bin");
    std::fs::write(&target, b"sentinel").expect("seed target");
    let key_path = dir.path().join("key.bin");
    std::os::unix::fs::symlink(&target, &key_path).expect("plant symlink");

    let key = file_key_at(&key_path).expect("regenerates");

    assert_eq!(std::fs::read(&target).expect("read target"), b"sentinel");
    let meta = std::fs::symlink_metadata(&key_path).expect("lstat");
    assert!(
        !meta.file_type().is_symlink(),
        "the link is replaced by a file"
    );
    assert_eq!(std::fs::read(&key_path).expect("read"), key);
}

/// Refuse to go on unless the data directory of this (child) process lies
/// under its `HOME`, i.e. unless the redirection the parent set up works.
fn require_redirected_data_dir() {
    let home = std::env::var_os("HOME").expect("child has HOME");
    let data = dirs_next::data_local_dir().expect("data dir resolvable");
    assert!(
        data.starts_with(&home),
        "data dir {} is outside the test HOME {}",
        data.display(),
        Path::new(&home).display()
    );
}

/// Child side of [`file_based_key_lives_in_the_users_data_dir`].
#[test]
fn child_reports_file_based_key() {
    let Some(report) = child_report("keystore::unix::tests::child_reports_file_based_key") else {
        return;
    };
    require_redirected_data_dir();
    report.send(&file_based_key().expect("file_based_key"));
}

/// Dev-mode file-based key round-trip (no Keychain prompt).
#[test]
fn file_based_key_lives_in_the_users_data_dir() {
    let home = tempfile::tempdir().expect("tempdir");
    let child = || {
        ChildTest::new("keystore::unix::tests::child_reports_file_based_key")
            .env("HOME", home.path())
            .env_remove("XDG_DATA_HOME")
            .run()
    };

    let first = child();
    let key_path = data_local_dir_under(home.path())
        .join("uffs")
        .join("key.bin");
    assert_eq!(
        std::fs::read(&key_path).expect("key file in the data dir"),
        first,
        "the key is stored at <data_local_dir>/uffs/key.bin"
    );
    assert_eq!(first.len(), KEY_SIZE);

    let second = child();
    assert_eq!(first, second, "a second process reads the same key");
}

/// Child side of [`linux_cache_key_is_the_file_based_key`].
#[cfg(target_os = "linux")]
#[test]
fn child_reports_cache_key() {
    let Some(report) = child_report("keystore::unix::tests::child_reports_cache_key") else {
        return;
    };
    require_redirected_data_dir();
    report.send(&crate::keystore::get_cache_key().expect("get_cache_key"));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_cache_key_is_the_file_based_key() {
    let home = tempfile::tempdir().expect("tempdir");
    let key = ChildTest::new("keystore::unix::tests::child_reports_cache_key")
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .run();

    let key_path = data_local_dir_under(home.path())
        .join("uffs")
        .join("key.bin");
    assert_eq!(std::fs::read(&key_path).expect("key file"), key);
    assert_eq!(key.len(), KEY_SIZE);
}
