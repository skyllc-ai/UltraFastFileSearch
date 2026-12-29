// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows key storage: DPAPI (`CryptProtectData` / `CryptUnprotectData`).
//!
//! The whole module is gated behind `#[cfg(target_os = "windows")]` at the
//! `mod` declaration in `keystore.rs`, so the individual items need no
//! per-item `cfg`.

use std::io;

use super::KEY_SIZE;

/// Windows DPAPI key retrieval or generation.
///
/// The raw 32-byte key is encrypted with `CryptProtectData` using the
/// entropy string `"uffs-cache-v1"`. The encrypted blob is stored at
/// `%LOCALAPPDATA%/uffs/key.dpapi`. Only the same Windows user account
/// can decrypt it via `CryptUnprotectData`.
///
/// # Errors
///
/// Returns an error if DPAPI access or file I/O fails.
pub fn get_cache_key() -> io::Result<[u8; KEY_SIZE]> {
    dpapi_key_at(&dpapi_key_path()?)
}

/// Decrypt the key stored in the DPAPI blob at `key_path`, or generate one
/// and store its blob there when the file is absent or does not decrypt to
/// a key.
///
/// [`get_cache_key`] passes the one production path; the path is a
/// parameter so the logic can run against a directory that belongs to
/// nobody else.
///
/// # Errors
///
/// Returns an error if DPAPI access or file I/O fails.
fn dpapi_key_at(key_path: &std::path::Path) -> io::Result<[u8; KEY_SIZE]> {
    use rand::Rng as _;

    // Try to read and decrypt existing DPAPI blob
    if key_path.exists() {
        match dpapi_read_key(key_path) {
            Ok(key) => return Ok(key),
            Err(dpapi_err) => {
                tracing::warn!(
                    path = %key_path.display(),
                    error = %dpapi_err,
                    "DPAPI decrypt failed, regenerating key"
                );
            }
        }
    }

    // Generate new key using OS CSPRNG
    let mut key = [0_u8; KEY_SIZE];
    rand::rng().fill_bytes(&mut key);

    // Ensure parent dir exists with secure permissions
    if let Some(parent) = key_path.parent() {
        crate::fs::create_secure_dir(parent)?;
    }

    // Encrypt with DPAPI and write (replacing a blob that did not decrypt)
    dpapi_write_key(key_path, &key)?;

    tracing::info!(path = %key_path.display(), "Generated and stored new encryption key (DPAPI)");
    Ok(key)
}

/// DPAPI key file path: `%LOCALAPPDATA%/uffs/key.dpapi`
fn dpapi_key_path() -> io::Result<std::path::PathBuf> {
    let base = dirs_next::data_local_dir().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "cannot determine %LOCALAPPDATA%")
    })?;
    Ok(base.join("uffs").join("key.dpapi"))
}

/// Entropy string for DPAPI — binds the encrypted blob to this application.
const DPAPI_ENTROPY: &[u8] = b"uffs-cache-v1";

/// Encrypt a key with DPAPI and write the blob to disk.
fn dpapi_write_key(path: &std::path::Path, key: &[u8; KEY_SIZE]) -> io::Result<()> {
    let encrypted = dpapi_protect(key)?;
    // Replace any stale blob first so create_new can't follow a planted
    // symlink.
    super::replace_secret_file(path, &encrypted)
}

/// Read a DPAPI blob from disk and decrypt it to get the key.
fn dpapi_read_key(path: &std::path::Path) -> io::Result<[u8; KEY_SIZE]> {
    let blob = std::fs::read(path)?;
    let plaintext = dpapi_unprotect(&blob)?;
    if plaintext.len() != KEY_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("DPAPI decrypted key has wrong size: {}", plaintext.len()),
        ));
    }
    let mut key = [0_u8; KEY_SIZE];
    key.copy_from_slice(&plaintext);
    Ok(key)
}

/// Call `CryptProtectData` to encrypt data with DPAPI.
fn dpapi_protect(data: &[u8]) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    // DPAPI reads `pbData` and does not mutate it, but the Win32 struct
    // type is `*mut u8`.  `cast_mut()` documents that we are handing the
    // C API a const-origin pointer wearing a `*mut` hat — sound because
    // the call is documented read-only for input blobs.
    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).unwrap_or(u32::MAX),
        pbData: data.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(u32::MAX),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: core::ptr::null_mut(),
    };

    // SAFETY: CryptProtectData is a well-defined Win32 API; all three
    // blob references outlive this call and the output blob is
    // exclusively borrowed.
    #[expect(unsafe_code, reason = "DPAPI requires unsafe FFI")]
    let ok = unsafe {
        CryptProtectData(
            core::ptr::from_ref(&input_blob),
            None, // description (optional)
            Some(core::ptr::from_ref(&entropy_blob)),
            None,                      // reserved
            None,                      // prompt struct
            CRYPTPROTECT_UI_FORBIDDEN, // no UI
            core::ptr::from_mut(&mut output_blob),
        )
    };

    if let Err(win_err) = ok {
        return Err(io::Error::other(format!(
            "CryptProtectData failed: {win_err}"
        )));
    }

    // Copy output blob to Vec and free the Windows-allocated memory.
    Ok(read_and_free_crypt_blob(&output_blob))
}

/// Call `CryptUnprotectData` to decrypt a DPAPI blob.
fn dpapi_unprotect(blob: &[u8]) -> io::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    // See `dpapi_protect` for the rationale on `cast_mut()` over input
    // blobs: the DPAPI contract treats them as read-only.
    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(blob.len()).unwrap_or(u32::MAX),
        pbData: blob.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(u32::MAX),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: core::ptr::null_mut(),
    };

    // SAFETY: CryptUnprotectData is a well-defined Win32 API; all three
    // blob references outlive this call and the output blob is
    // exclusively borrowed.
    #[expect(unsafe_code, reason = "DPAPI requires unsafe FFI")]
    let ok = unsafe {
        CryptUnprotectData(
            core::ptr::from_ref(&input_blob),
            None, // description out
            Some(core::ptr::from_ref(&entropy_blob)),
            None,                      // reserved
            None,                      // prompt struct
            CRYPTPROTECT_UI_FORBIDDEN, // no UI
            core::ptr::from_mut(&mut output_blob),
        )
    };

    if let Err(win_err) = ok {
        return Err(io::Error::other(format!(
            "CryptUnprotectData failed: {win_err}"
        )));
    }

    Ok(read_and_free_crypt_blob(&output_blob))
}

/// Copy a `CRYPT_INTEGER_BLOB` returned by DPAPI into an owned `Vec<u8>`
/// and free the Win32-allocated memory behind it.
///
/// Shared between `dpapi_protect` and `dpapi_unprotect`; both have to
/// read `pbData .. pbData + cbData` and then `LocalFree` the allocation.
fn read_and_free_crypt_blob(
    blob: &windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB,
) -> Vec<u8> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};

    // SAFETY: DPAPI populated `pbData` with a buffer of `cbData` bytes
    // allocated via `LocalAlloc`; we read it as an immutable slice which
    // cannot outlive this function.
    #[expect(unsafe_code, reason = "reading Win32-allocated output buffer")]
    let slice = unsafe { core::slice::from_raw_parts(blob.pbData, blob.cbData as usize) };
    let vec = slice.to_vec();

    // SAFETY: `blob.pbData` is the same `LocalAlloc`-backed pointer
    // DPAPI handed us; `LocalFree` is the documented deallocator.  After
    // this call `blob.pbData` must not be used again — the caller drops
    // the blob immediately.
    #[expect(unsafe_code, reason = "LocalFree for DPAPI-allocated output")]
    let leftover = unsafe { LocalFree(Some(HLOCAL(blob.pbData.cast::<core::ffi::c_void>()))) };
    if let Err(err) = crate::pipe::local_free_outcome(leftover) {
        tracing::warn!(error = %err, "LocalFree refused a DPAPI output buffer; it stays allocated");
    }

    vec
}

#[cfg(test)]
#[path = "win_tests.rs"]
mod tests;
