// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Authenticode check.
//!
//! The verdict tests run the real `WinVerifyTrust` against this test binary
//! (unsigned), a Windows system binary that carries an embedded signature,
//! a copy of that binary with one byte changed, a text file and a path
//! with no file behind it.
//! The signed binary is *found*, not assumed: most files in `System32` are
//! signed through a catalog only, so each candidate is checked for a
//! non-empty PE certificate table before it is used.

use core::time::Duration;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::Security::WinTrust::{
    WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_VERIFY,
    WTD_UI_NONE,
};

use super::*;

/// How much of a file's head is read to look for the certificate table.
const PE_HEAD_LEN: u64 = 4096;

/// Little-endian `u16` at `offset` of `bytes`.
fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let raw = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(raw.try_into().ok()?))
}

/// Little-endian `u32` at `offset` of `bytes`.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(raw.try_into().ok()?))
}

/// Size of the PE certificate table (data directory 4, where an embedded
/// Authenticode signature lives) declared by the image whose first bytes
/// are `head`; `None` when `head` is not a PE image.
fn certificate_table_size(head: &[u8]) -> Option<u32> {
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let pe_offset = usize::try_from(u32_at(head, 0x3C)?).ok()?;
    if head.get(pe_offset..pe_offset.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    // The optional header follows the 4-byte signature and the 20-byte
    // COFF header; its data directories start at 96 (PE32) or 112 (PE32+).
    let optional = pe_offset.checked_add(24)?;
    let directories = match u16_at(head, optional)? {
        0x10B => optional.checked_add(96)?,
        0x20B => optional.checked_add(112)?,
        _ => return None,
    };
    // Each directory is (address: u32, size: u32); the table is entry 4.
    let entry = directories.checked_add(4 * 8)?;
    u32_at(head, entry.checked_add(4)?)
}

/// Whether the file at `path` is a PE image with an embedded signature.
fn has_embedded_signature(path: &Path) -> bool {
    use std::io::Read as _;

    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::new();
    if file.take(PE_HEAD_LEN).read_to_end(&mut head).is_err() {
        return false;
    }
    certificate_table_size(&head).is_some_and(|size| size > 0)
}

/// A Windows system binary that carries an embedded Authenticode signature.
///
/// Boot-critical binaries are tried first (they are embedded-signed on
/// every supported Windows); if none qualifies, the whole of `System32` is
/// searched.
fn embedded_signed_system_binary() -> PathBuf {
    let system_root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
    let system32 = PathBuf::from(system_root).join("System32");
    let likely = [
        "ntdll.dll",
        "ci.dll",
        "hal.dll",
        "winload.exe",
        "ntoskrnl.exe",
    ]
    .into_iter()
    .map(|name| system32.join(name));
    let everything = std::fs::read_dir(&system32)
        .expect("list System32")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("dll")
            })
        });
    likely
        .chain(everything)
        .find(|path| has_embedded_signature(path))
        .expect("System32 holds at least one binary with an embedded signature")
}

/// A private, pristine copy of an embedded-signed system binary.
fn signed_copy(dir: &Path, name: &str) -> PathBuf {
    let copy = dir.join(name);
    std::fs::copy(embedded_signed_system_binary(), &copy).expect("copy signed binary");
    copy
}

/// Change one byte of the image at `path` that the Authenticode digest
/// covers (inside the DOS stub), leaving the signature itself untouched.
fn tamper(path: &Path) {
    let mut bytes = std::fs::read(path).expect("read image");
    let byte = bytes
        .get_mut(0x50)
        .expect("image is longer than its DOS stub");
    *byte ^= 0xFF;
    std::fs::write(path, bytes).expect("write tampered image");
}

/// Refuse to go on unless the request a verification would send forbids
/// every dialog.
///
/// Each test that can reach the real `WinVerifyTrust` calls this first: a
/// test must never put a prompt on somebody's screen, or wait for a click
/// that never comes.
fn require_silent_request() {
    let wide: Vec<u16> = "C:\\some\\image.exe\0".encode_utf16().collect();
    let mut info = trust_file_info(&wide);
    let request = trust_request(&mut info);
    assert_eq!(
        request.dwUIChoice, WTD_UI_NONE,
        "the trust request would allow UI; not running a real verification"
    );
}

/// A fresh verdict for `path`, past the cache.
fn fresh_verdict(path: &Path) -> SignatureVerdict {
    SignatureVerdict::from_status(trust_status(path.as_os_str()))
}

#[test]
fn verdict_names_the_three_known_statuses_and_keeps_every_other() {
    use windows::Win32::Foundation::{
        CERT_E_UNTRUSTEDROOT, S_OK, TRUST_E_BAD_DIGEST, TRUST_E_NOSIGNATURE,
    };

    assert_eq!(
        SignatureVerdict::from_status(S_OK.0),
        SignatureVerdict::Valid
    );
    assert_eq!(
        SignatureVerdict::from_status(TRUST_E_NOSIGNATURE.0),
        SignatureVerdict::Unsigned
    );
    assert_eq!(
        SignatureVerdict::from_status(TRUST_E_BAD_DIGEST.0),
        SignatureVerdict::Tampered
    );
    assert_eq!(
        SignatureVerdict::from_status(CERT_E_UNTRUSTEDROOT.0),
        SignatureVerdict::NotTrusted(CERT_E_UNTRUSTEDROOT.0)
    );
}

#[test]
fn each_policy_accepts_exactly_its_verdicts() {
    let other = SignatureVerdict::NotTrusted(-1);
    let lenient = SignaturePolicy::RejectTampered;
    assert!(SignatureVerdict::Valid.satisfies(lenient));
    assert!(SignatureVerdict::Unsigned.satisfies(lenient));
    assert!(other.satisfies(lenient));
    assert!(!SignatureVerdict::Tampered.satisfies(lenient));

    let strict = SignaturePolicy::RequireValid;
    assert!(SignatureVerdict::Valid.satisfies(strict));
    assert!(!SignatureVerdict::Unsigned.satisfies(strict));
    assert!(!other.satisfies(strict));
    assert!(!SignatureVerdict::Tampered.satisfies(strict));
}

#[test]
fn verdict_reads_as_a_word_and_shows_an_unknown_status_in_hex() {
    assert_eq!(SignatureVerdict::Valid.to_string(), "valid");
    assert_eq!(SignatureVerdict::Unsigned.to_string(), "unsigned");
    assert_eq!(SignatureVerdict::Tampered.to_string(), "tampered");
    // CERT_E_UNTRUSTEDROOT
    assert_eq!(
        SignatureVerdict::NotTrusted(0x800B_0109_u32.cast_signed()).to_string(),
        "not trusted (0x800B0109)"
    );
}

#[test]
fn certificate_table_parser_reads_both_pe_flavours() {
    /// Overwrite `image` at `offset` with `data`.
    fn put(image: &mut [u8], offset: usize, data: &[u8]) {
        image
            .get_mut(offset..offset + data.len())
            .expect("inside the image head")
            .copy_from_slice(data);
    }

    /// A minimal image head: DOS header, PE signature at 0x80, optional
    /// header of the given flavour with a certificate table of `size`.
    fn head(magic: u16, directories_at: usize, size: u32) -> Vec<u8> {
        let optional = 0x80 + 24;
        let mut image = vec![0_u8; 0x200];
        put(&mut image, 0, b"MZ");
        put(&mut image, 0x3C, &0x80_u32.to_le_bytes());
        put(&mut image, 0x80, b"PE\0\0");
        put(&mut image, optional, &magic.to_le_bytes());
        put(
            &mut image,
            optional + directories_at + 4 * 8 + 4,
            &size.to_le_bytes(),
        );
        image
    }

    assert_eq!(
        certificate_table_size(&head(0x10B, 96, 0x1234)),
        Some(0x1234)
    );
    assert_eq!(
        certificate_table_size(&head(0x20B, 112, 0x5678)),
        Some(0x5678)
    );
    assert_eq!(certificate_table_size(&head(0x20B, 112, 0)), Some(0));
    assert_eq!(certificate_table_size(b"not an image"), None);
    assert_eq!(certificate_table_size(b""), None);
}

#[test]
fn file_info_describes_the_path_and_nothing_else() {
    let wide: Vec<u16> = "C:\\some\\image.exe\0".encode_utf16().collect();

    let info = trust_file_info(&wide);

    assert_eq!(info.cbStruct as usize, size_of::<WINTRUST_FILE_INFO>());
    assert_eq!(info.pcwszFilePath.0, wide.as_ptr());
    assert!(info.hFile.0.is_null(), "the provider opens the file itself");
    assert!(info.pgKnownSubject.is_null(), "no subject hint");
}

#[test]
fn trust_request_is_silent_offline_and_about_the_file() {
    let wide: Vec<u16> = "C:\\some\\image.exe\0".encode_utf16().collect();
    let mut info = trust_file_info(&wide);
    let info_ptr = core::ptr::from_mut(&mut info);

    let request = trust_request(&mut info);

    assert_eq!(request.cbStruct as usize, size_of::<WINTRUST_DATA>());
    assert_eq!(request.dwUIChoice, WTD_UI_NONE, "never show a dialog");
    assert_eq!(
        request.fdwRevocationChecks, WTD_REVOKE_NONE,
        "no revocation check, so no network I/O"
    );
    assert_eq!(request.dwUnionChoice, WTD_CHOICE_FILE, "verify a file");
    // SAFETY: `dwUnionChoice` is `WTD_CHOICE_FILE` (asserted just above),
    // so `pFile` is the union member that was written.
    #[expect(unsafe_code, reason = "read the union member the request selects")]
    let file = unsafe { request.Anonymous.pFile };
    assert_eq!(file, info_ptr, "the file to verify is the one described");
    assert_eq!(
        request.dwStateAction, WTD_STATEACTION_VERIFY,
        "state is kept until the CLOSE call"
    );
    assert!(request.hWVTStateData.0.is_null(), "no state yet");
}

#[test]
fn unsigned_image_is_unsigned() {
    // This test binary is an unsigned PE image: what every released binary
    // is today.
    let exe = std::env::current_exe().expect("test binary path");
    assert!(!has_embedded_signature(&exe), "the test binary is unsigned");
    require_silent_request();

    assert_eq!(fresh_verdict(&exe), SignatureVerdict::Unsigned);
    assert_eq!(
        signature_verdict(exe.as_os_str()),
        SignatureVerdict::Unsigned
    );
}

#[test]
fn file_that_is_not_an_image_and_a_missing_file_are_not_trusted() {
    use windows::Win32::Foundation::{CRYPT_E_FILE_ERROR, TRUST_E_SUBJECT_FORM_UNKNOWN};

    require_silent_request();
    let dir = tempfile::tempdir().expect("tempdir");
    let text = dir.path().join("notes.txt");
    std::fs::write(&text, b"plain text, no signature").expect("write");
    let absent = dir.path().join("absent.exe");

    // Neither reads as "unsigned": that word is kept for an image that
    // was looked at and carries no signature.
    assert_eq!(
        fresh_verdict(&text),
        SignatureVerdict::NotTrusted(TRUST_E_SUBJECT_FORM_UNKNOWN.0),
        "a file that is no image"
    );
    assert_eq!(
        fresh_verdict(&absent),
        SignatureVerdict::NotTrusted(CRYPT_E_FILE_ERROR.0),
        "a file that cannot be read"
    );
}

#[test]
fn signed_image_is_valid_and_a_tampered_copy_is_tampered() {
    require_silent_request();
    let dir = tempfile::tempdir().expect("tempdir");
    let pristine = signed_copy(dir.path(), "pristine.bin");
    let tampered = signed_copy(dir.path(), "tampered.bin");
    tamper(&tampered);

    assert_eq!(fresh_verdict(&pristine), SignatureVerdict::Valid);
    assert_eq!(
        fresh_verdict(&tampered),
        SignatureVerdict::Tampered,
        "the digest no longer matches the signature"
    );
    // Through the cache, twice: the same answers.
    for _ in 0_u8..2_u8 {
        assert_eq!(
            signature_verdict(pristine.as_os_str()),
            SignatureVerdict::Valid
        );
        assert_eq!(
            signature_verdict(tampered.as_os_str()),
            SignatureVerdict::Tampered
        );
    }
}

#[test]
fn replaced_image_is_verified_again() {
    require_silent_request();
    let dir = tempfile::tempdir().expect("tempdir");
    let image = signed_copy(dir.path(), "image.bin");
    let first_mtime = std::fs::metadata(&image)
        .and_then(|meta| meta.modified())
        .expect("mtime");
    assert_eq!(
        signature_verdict(image.as_os_str()),
        SignatureVerdict::Valid,
        "valid at first"
    );

    // Replace the image at the same path. Its mtime is moved forward by
    // hand so the test does not depend on the clock's resolution.
    tamper(&image);
    let replaced = std::fs::OpenOptions::new()
        .write(true)
        .open(&image)
        .expect("open replaced image");
    replaced
        .set_modified(first_mtime + Duration::from_secs(10))
        .expect("set mtime");
    drop(replaced);

    assert_eq!(
        signature_verdict(image.as_os_str()),
        SignatureVerdict::Tampered,
        "the old verdict does not carry over to the replaced image"
    );
}

#[test]
fn cache_answers_only_for_the_stored_path_and_mtime() {
    // Keys no real image has, so this test owns its entries.
    let key = OsStr::new("authenticode::tests::cache-entry");
    let stored_at = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000));
    let later = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_001));

    assert_eq!(
        cached_verdict(OsStr::new("authenticode::tests::never-stored"), stored_at),
        None
    );

    store_verdict(key, stored_at, SignatureVerdict::Valid);
    assert_eq!(
        cached_verdict(key, stored_at),
        Some(SignatureVerdict::Valid)
    );
    assert_eq!(cached_verdict(key, later), None, "different mtime");
    assert_eq!(cached_verdict(key, None), None, "unknown mtime");

    store_verdict(key, later, SignatureVerdict::Tampered);
    assert_eq!(cached_verdict(key, later), Some(SignatureVerdict::Tampered));
    assert_eq!(cached_verdict(key, stored_at), None, "entry was replaced");
}

#[test]
fn verdict_is_served_from_the_cache_for_an_unchanged_image() {
    // A verdict stored for the image's current mtime is what comes back:
    // the stored value here is one a fresh verification of this text file
    // cannot give.
    require_silent_request();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("cached.txt");
    std::fs::write(&path, b"plain text, no signature").expect("write");
    let mtime = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok();
    assert!(mtime.is_some(), "the file has an mtime");

    store_verdict(path.as_os_str(), mtime, SignatureVerdict::Tampered);

    assert_eq!(
        signature_verdict(path.as_os_str()),
        SignatureVerdict::Tampered,
        "served from the cache"
    );
}

#[test]
fn path_that_is_not_unicode_is_verified_as_it_is() {
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};

    // A lone surrogate: a legal NTFS file name that no `String` can hold.
    require_silent_request();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut wide: Vec<u16> = dir.path().as_os_str().encode_wide().collect();
    wide.extend("\\image-".encode_utf16());
    wide.push(0xD800);
    wide.extend(".bin".encode_utf16());
    let path = PathBuf::from(OsString::from_wide(&wide));
    assert!(path.to_str().is_none(), "the path is not valid Unicode");
    std::fs::copy(embedded_signed_system_binary(), &path).expect("copy signed binary");

    assert_eq!(
        signature_verdict(path.as_os_str()),
        SignatureVerdict::Valid,
        "the signed file at exactly this path was verified"
    );
}
