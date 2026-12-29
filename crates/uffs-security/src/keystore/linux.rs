// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Linux key storage: the file-based key, always.
//!
//! The whole module is gated behind `#[cfg(target_os = "linux")]` at the
//! `mod` declaration in `keystore.rs`, so the individual items need no
//! per-item `cfg`.

use std::io;

use super::KEY_SIZE;

/// Linux file-based key retrieval or generation.
///
/// Delegates to `file_based_key` — the key is a raw 32-byte file stored at
/// `~/.local/share/uffs/key.bin` with owner-only permissions (`0600`).
///
/// # Errors
///
/// Returns an error if filesystem access or key generation fails.
pub fn get_cache_key() -> io::Result<[u8; KEY_SIZE]> {
    super::unix::file_based_key()
}
