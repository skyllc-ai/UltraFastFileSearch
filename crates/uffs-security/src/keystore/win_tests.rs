// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the DPAPI-backed key.
//!
//! The DPAPI calls themselves are real: blobs are protected and unprotected
//! for the user running the tests, with no UI (`CRYPTPROTECT_UI_FORBIDDEN`).
//! Everything that touches a key *file* runs against a temporary directory;
//! `get_cache_key`, which resolves `%LOCALAPPDATA%`, runs in a child process
//! whose profile directory is a temporary directory, so the real
//! `key.dpapi` of the user running the tests is never read or replaced.

use std::path::{Path, PathBuf};

use super::*;
use crate::test_child::{ChildTest, child_report};

/// A key no generator would produce by accident.
const SAMPLE_KEY: [u8; KEY_SIZE] = [0x5A; KEY_SIZE];

/// Protect `data` with DPAPI for this user but **without** the application
/// entropy, the way any other program of the same user would.
#[expect(unsafe_code, reason = "DPAPI FFI — build a foreign blob in a test")]
fn protect_without_entropy(data: &[u8]) -> Vec<u8> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).expect("small input"),
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: core::ptr::null_mut(),
    };
    // SAFETY: both blobs outlive the call; the input is only read.
    let protected = unsafe {
        CryptProtectData(
            &raw const input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut output,
        )
    };
    protected.expect("CryptProtectData");
    read_and_free_crypt_blob(&output)
}

#[test]
fn protect_then_unprotect_returns_the_data() {
    let data = b"thirty-two bytes of key material";

    let blob = dpapi_protect(data).expect("protect");

    assert!(blob.len() > data.len(), "a DPAPI blob carries a header");
    assert!(
        !blob.windows(data.len()).any(|window| window == data),
        "the plaintext does not appear in the blob"
    );
    assert_eq!(dpapi_unprotect(&blob).expect("unprotect"), data);
}

#[test]
fn protecting_twice_gives_different_blobs_of_the_same_data() {
    let first = dpapi_protect(&SAMPLE_KEY).expect("protect");
    let second = dpapi_protect(&SAMPLE_KEY).expect("protect");

    assert_ne!(first, second, "each blob has its own salt");
    assert_eq!(dpapi_unprotect(&first).expect("unprotect"), SAMPLE_KEY);
    assert_eq!(dpapi_unprotect(&second).expect("unprotect"), SAMPLE_KEY);
}

#[test]
fn tampered_blob_is_refused() {
    let mut blob = dpapi_protect(&SAMPLE_KEY).expect("protect");
    let last = blob.last_mut().expect("non-empty blob");
    *last ^= 0x01;

    dpapi_unprotect(&blob).expect_err("the blob's integrity check must fail");
}

#[test]
fn bytes_that_are_not_a_blob_are_refused() {
    dpapi_unprotect(b"definitely not a DPAPI blob").expect_err("not a blob");
    dpapi_unprotect(&[]).expect_err("empty input");
}

#[test]
fn blob_protected_without_the_application_entropy_is_refused() {
    let foreign = protect_without_entropy(&SAMPLE_KEY);

    dpapi_unprotect(&foreign).expect_err("a blob of another application must not decrypt");
}

#[test]
fn write_key_stores_a_blob_that_reads_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");

    dpapi_write_key(&path, &SAMPLE_KEY).expect("write");

    let stored = std::fs::read(&path).expect("blob on disk");
    assert_ne!(stored, SAMPLE_KEY, "the key is not stored in the clear");
    assert_eq!(dpapi_unprotect(&stored).expect("unprotect"), SAMPLE_KEY);
    assert_eq!(dpapi_read_key(&path).expect("read"), SAMPLE_KEY);
}

#[test]
fn write_key_replaces_a_stale_blob() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    std::fs::write(
        &path,
        b"stale bytes, longer than any real blob would need to be",
    )
    .expect("seed");

    dpapi_write_key(&path, &SAMPLE_KEY).expect("write");

    assert_eq!(dpapi_read_key(&path).expect("read"), SAMPLE_KEY);
}

#[test]
fn stale_blob_that_cannot_be_removed_is_reported_and_left_alone() {
    use std::os::windows::fs::OpenOptionsExt as _;

    /// `FILE_SHARE_READ | FILE_SHARE_WRITE`: others may read and write the
    /// file while it is open here, but not delete it.
    const SHARE_READ_WRITE: u32 = 0x3;
    /// `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    std::fs::write(&path, b"stale").expect("seed");
    let holder = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&path)
        .expect("hold the stale file open");

    let err = crate::keystore::replace_secret_file(&path, b"fresh")
        .expect_err("the stale file cannot be removed while it is held");

    assert_eq!(
        err.raw_os_error(),
        Some(SHARING_VIOLATION),
        "the removal failure itself is reported: {err}"
    );
    drop(holder);
    assert_eq!(std::fs::read(&path).expect("read"), b"stale");
}

#[test]
fn read_key_refuses_a_blob_of_the_wrong_size() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    let short = dpapi_protect(&[0x5A; KEY_SIZE - 1]).expect("protect");
    std::fs::write(&path, short).expect("seed");

    let err = dpapi_read_key(&path).expect_err("31 bytes are not a key");

    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    assert!(err.to_string().contains("31"), "{err}");
}

#[test]
fn read_key_reports_a_missing_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = dpapi_read_key(&dir.path().join("absent.dpapi")).expect_err("no file");
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn key_at_generates_a_key_and_stores_its_blob() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("uffs").join("key.dpapi");

    let key = dpapi_key_at(&path).expect("first use");

    assert_ne!(key, [0_u8; KEY_SIZE], "a fresh key is not all zeroes");
    assert_ne!(key, [1_u8; KEY_SIZE], "nor a constant");
    assert!(
        path.parent().expect("parent").is_dir(),
        "parent was created"
    );
    assert_eq!(
        dpapi_read_key(&path).expect("stored blob"),
        key,
        "the stored blob decrypts to the returned key"
    );
}

#[test]
fn key_at_is_stable_and_keys_are_independent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("uffs").join("key.dpapi");
    let other_path = dir.path().join("other").join("key.dpapi");

    let first = dpapi_key_at(&path).expect("first use");
    let blob = std::fs::read(&path).expect("blob");
    let second = dpapi_key_at(&path).expect("second use");
    let other = dpapi_key_at(&other_path).expect("another store");

    assert_eq!(first, second, "the stored key is returned, not a new one");
    assert_eq!(
        std::fs::read(&path).expect("blob"),
        blob,
        "reading does not rewrite the blob"
    );
    assert_ne!(first, other, "each store generates its own key");
}

#[test]
fn key_at_returns_a_key_somebody_else_stored() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    dpapi_write_key(&path, &SAMPLE_KEY).expect("seed");

    assert_eq!(dpapi_key_at(&path).expect("read"), SAMPLE_KEY);
}

#[test]
fn key_at_replaces_a_blob_that_does_not_decrypt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    std::fs::write(&path, b"corrupt").expect("seed");

    let key = dpapi_key_at(&path).expect("regenerate");

    assert_eq!(dpapi_read_key(&path).expect("fresh blob"), key);
    assert_eq!(dpapi_key_at(&path).expect("stable afterwards"), key);
}

#[test]
fn key_at_replaces_a_blob_of_the_wrong_size() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("key.dpapi");
    let short = dpapi_protect(&[0x5A; KEY_SIZE - 1]).expect("protect");
    std::fs::write(&path, short).expect("seed");

    let key = dpapi_key_at(&path).expect("regenerate");

    assert_eq!(dpapi_read_key(&path).expect("fresh blob"), key);
}

#[test]
fn key_path_is_in_the_local_app_data_dir() {
    let base = dirs_next::data_local_dir().expect("%LOCALAPPDATA%");
    assert_eq!(
        dpapi_key_path().expect("key path"),
        base.join("uffs").join("key.dpapi")
    );
}

/// The `AppData\Local` directory of a profile rooted at `profile`.
fn local_app_data_under(profile: &Path) -> PathBuf {
    profile.join("AppData").join("Local")
}

/// Child side of [`cache_key_is_stored_as_a_dpapi_blob_in_local_app_data`].
#[test]
fn child_reports_cache_key() {
    let Some(report) = child_report("keystore::win::tests::child_reports_cache_key") else {
        return;
    };
    // Refuse to go on unless the data directory of this (child) process
    // lies under the profile the parent set up.
    let profile = std::env::var_os("USERPROFILE").expect("child has USERPROFILE");
    let data = dirs_next::data_local_dir().expect("data dir resolvable");
    assert!(
        data.starts_with(&profile),
        "data dir {} is outside the test profile {}",
        data.display(),
        Path::new(&profile).display()
    );
    report.send(&get_cache_key().expect("get_cache_key"));
}

#[test]
fn cache_key_is_stored_as_a_dpapi_blob_in_local_app_data() {
    let profile = tempfile::tempdir().expect("tempdir");
    let local_app_data = local_app_data_under(profile.path());
    // The known-folder lookup only reports a directory that exists.
    std::fs::create_dir_all(&local_app_data).expect("profile skeleton");
    let child = || {
        ChildTest::new("keystore::win::tests::child_reports_cache_key")
            .env("USERPROFILE", profile.path())
            .env("LOCALAPPDATA", &local_app_data)
            .run()
    };

    let first = child();
    let key_path = local_app_data.join("uffs").join("key.dpapi");
    assert_eq!(first.len(), KEY_SIZE);
    assert_eq!(
        dpapi_read_key(&key_path)
            .expect("blob in the data dir")
            .as_slice(),
        first,
        "the key is stored, DPAPI-protected, at %LOCALAPPDATA%\\uffs\\key.dpapi"
    );

    let second = child();
    assert_eq!(first, second, "a second process decrypts the same key");
}
