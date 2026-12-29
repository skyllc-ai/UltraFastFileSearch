// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Platform-native secure key storage.
//!
//! Provides [`get_cache_key`] which returns a 256-bit AES key, generating and
//! storing it on first use via the OS-native secure vault:
//!
//! | Platform | Backend | Key Location |
//! |----------|---------|-------------|
//! | **macOS** | Keychain Services | `com.uffs.cache` / `encryption-key-v1` |
//! | **Windows** | DPAPI (`CryptProtectData`) | `%LOCALAPPDATA%/uffs/key.dpapi` |
//! | **Linux** | File-based (secure dir + 0600 perms) | `~/.local/share/uffs/key.bin` |
//!
//! The user never sees, configures, or manages keys. If the key is lost
//! (keychain corruption, password reset), a new key is generated and old
//! cache files trigger a rebuild from MFT.
//!
//! ## Development mode (`UFFS_DEV=1`)
//!
//! On **non-Windows** platforms, setting `UFFS_DEV=1` bypasses Keychain and
//! uses file-based key storage (`~/.local/share/uffs/key.bin` with `0600`
//! permissions). This avoids the macOS login-password prompt that occurs
//! after every `cargo build` (each rebuild produces a binary with a different
//! ad-hoc code signature, which Keychain treats as a new application).
//!
//! On **Windows**, `UFFS_DEV` is ignored — DPAPI never prompts.

use std::io;

/// Size of the AES-256 key in bytes.
const KEY_SIZE: usize = 32;

// ────────────────────────────────────────────────────────────────────────────
// Per-platform backends
// ────────────────────────────────────────────────────────────────────────────
//
// One platform per file, so that every platform's mutation-test run can
// leave out the files it does not compile. `get_cache_key`, the public
// entry point, is defined once per platform and re-exported here.

/// macOS backend: Keychain Services, with the `UFFS_DEV` file bypass.
#[cfg(target_os = "macos")]
#[path = "keystore/macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::get_cache_key;

/// Windows backend: DPAPI.
#[cfg(target_os = "windows")]
#[path = "keystore/win.rs"]
mod win;
#[cfg(target_os = "windows")]
pub use win::get_cache_key;

/// Linux backend: the file-based key.
#[cfg(target_os = "linux")]
#[path = "keystore/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::get_cache_key;

/// File-based key shared by Linux (always) and macOS (dev mode).
#[cfg(not(target_os = "windows"))]
#[path = "keystore/unix.rs"]
mod unix;

/// Replace whatever occupies `path` with a new owner-only secret file
/// holding `data`.
///
/// The old entry is unlinked first, so the exclusive create in
/// [`crate::fs::write_secret_file`] can never follow a planted symlink:
/// `remove_file` removes the link itself, dangling or not, never its target.
///
/// # Errors
///
/// Returns an error if the old entry cannot be removed (other than because
/// there is none), or if creating or writing the new file fails.
fn replace_secret_file(path: &std::path::Path, data: &[u8]) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    crate::fs::write_secret_file(path, data)
}

#[cfg(test)]
#[path = "keystore/tests.rs"]
mod tests;
