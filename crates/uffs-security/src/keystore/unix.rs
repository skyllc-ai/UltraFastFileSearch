// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! File-based key storage, shared by Linux (always) and macOS (dev mode).
//!
//! The whole module is gated behind `#[cfg(not(target_os = "windows"))]` at
//! the `mod` declaration in `keystore.rs`, so the individual items need no
//! per-item `cfg`.

use std::io;
use std::path::Path;

use super::KEY_SIZE;

/// File-based key retrieval or generation.
///
/// Stores a raw 32-byte key at `<data_local_dir>/uffs/key.bin` with
/// owner-only permissions (`0600` on Unix, read-only on Windows).
///
/// Used directly by Linux, and as the dev-mode bypass on macOS
/// (`UFFS_DEV=1`) to avoid Keychain password prompts after rebuilds.
///
/// # Errors
///
/// Returns an error if filesystem access or key generation fails.
pub(super) fn file_based_key() -> io::Result<[u8; KEY_SIZE]> {
    let base = dirs_next::data_local_dir().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "cannot determine local data dir")
    })?;
    file_key_at(&base.join("uffs").join("key.bin"))
}

/// Read the 32-byte key stored at `key_path`, or generate and store one
/// there when the file is absent or has the wrong size.
///
/// [`file_based_key`] passes the one production path; the path is a
/// parameter so the logic can run against a directory that belongs to
/// nobody else.
///
/// # Errors
///
/// Returns an error if filesystem access or key generation fails.
fn file_key_at(key_path: &Path) -> io::Result<[u8; KEY_SIZE]> {
    use rand::Rng as _;

    if key_path.exists() {
        let data = std::fs::read(key_path)?;
        if data.len() == KEY_SIZE {
            let mut key = [0_u8; KEY_SIZE];
            key.copy_from_slice(&data);
            return Ok(key);
        }
        tracing::warn!(
            len = data.len(),
            path = %key_path.display(),
            "Key file has wrong size, regenerating"
        );
    }

    // Generate new key using OS CSPRNG
    let mut key = [0_u8; KEY_SIZE];
    rand::rng().fill_bytes(&mut key);

    if let Some(parent) = key_path.parent() {
        crate::fs::create_secure_dir(parent)?;
    }

    // Replace any stale key first so create_new can't follow a planted symlink.
    super::replace_secret_file(key_path, &key)?;

    tracing::info!(path = %key_path.display(), "Generated and stored new encryption key (file-based)");
    Ok(key)
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod tests;
