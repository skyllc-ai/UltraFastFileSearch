// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! macOS key storage: Keychain Services, with the `UFFS_DEV` file bypass.
//!
//! The whole module is gated behind `#[cfg(target_os = "macos")]` at the
//! `mod` declaration in `keystore.rs`, so the individual items need no
//! per-item `cfg`.

use std::io;

use super::KEY_SIZE;

/// Keychain service name of the cache key item.
const SERVICE: &str = "com.uffs.cache";

/// Keychain account name of the cache key item.
const ACCOUNT: &str = "encryption-key-v1";

/// Returns the 256-bit AES cache encryption key, generating one on first use.
///
/// The key is persisted in the platform's secure storage so it survives
/// across process restarts.
///
/// # Errors
///
/// Returns an error if key generation or storage fails.
/// Retrieves or creates a platform-specific encryption key (macOS Keychain).
///
/// Tries to read an existing key from Keychain; if not found or wrong size,
/// generates a new 256-bit key, stores it, and returns it.
///
/// # Errors
///
/// Returns an error if Keychain access or key storage fails.
pub fn get_cache_key() -> io::Result<[u8; KEY_SIZE]> {
    // Dev mode: bypass Keychain to avoid login-password prompts after
    // every rebuild (each cargo build changes the ad-hoc code signature).
    if is_dev_mode() {
        tracing::debug!("UFFS_DEV set — using file-based key (Keychain bypassed)");
        return super::unix::file_based_key();
    }
    keychain_key(SERVICE, ACCOUNT)
}

/// Retrieve or create the encryption key stored as the generic password
/// `service` / `account` in macOS Keychain Services.
///
/// [`get_cache_key`] passes the one production item ([`SERVICE`] /
/// [`ACCOUNT`]); the item is a parameter so the logic can run against an
/// item that belongs to nobody else.
///
/// # Errors
///
/// Returns [`std::io::Error`] if Keychain access fails (e.g. user denies
/// permission, Keychain is locked, or the stored key has an invalid size
/// after multiple regeneration attempts).
fn keychain_key(service: &str, account: &str) -> io::Result<[u8; KEY_SIZE]> {
    use rand::Rng as _;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    // Try to retrieve existing key
    match get_generic_password(service, account) {
        Ok(key_data) => {
            if key_data.len() == KEY_SIZE {
                let mut key = [0_u8; KEY_SIZE];
                key.copy_from_slice(&key_data);
                return Ok(key);
            }
            // Wrong size — delete and regenerate
            tracing::warn!(
                len = key_data.len(),
                "Keychain entry has wrong size, regenerating"
            );
            // `set_generic_password` below replaces an entry that is still
            // there, so a failed delete costs nothing but is worth a trace.
            if let Err(delete_err) = delete_generic_password(service, account) {
                tracing::debug!(
                    error_code = delete_err.code(),
                    "Keychain entry of wrong size not deleted (will be overwritten)"
                );
            }
        }
        Err(keychain_err) => {
            // `errSecItemNotFound` (-25300) is the expected "not yet created"
            // case; every other lookup failure takes the same path.
            tracing::debug!(
                error_code = keychain_err.code(),
                "Keychain lookup returned no key (will generate new key)"
            );
        }
    }

    // Generate new key using OS CSPRNG
    let mut key = [0_u8; KEY_SIZE];
    rand::rng().fill_bytes(&mut key);

    // Store in Keychain
    set_generic_password(service, account, &key).map_err(|store_err| {
        io::Error::other(format!("failed to store key in Keychain: {store_err}"))
    })?;

    tracing::info!("Generated and stored new encryption key in macOS Keychain");
    Ok(key)
}

/// Returns `true` when `UFFS_DEV` is set to a truthy value.
///
/// Only used on macOS to bypass Keychain after ad-hoc code signature
/// changes during development.  On Windows, DPAPI never prompts, and
/// on Linux the file-based key path is already the default.
fn is_dev_mode() -> bool {
    std::env::var("UFFS_DEV").is_ok_and(|val| matches!(val.as_str(), "1" | "true" | "yes"))
}

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
