// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Windows native log directory.
//!
//! Gated behind `#[cfg(target_os = "windows")]` at the `mod` declaration in
//! `log_dir.rs`.

use std::path::PathBuf;

/// Windows: `%LOCALAPPDATA%\uffs\logs` (== `dirs_next::data_local_dir`).
///
/// Falls back to `./logs` if the local-app-data directory cannot be
/// determined.
pub(super) fn windows_log_dir() -> PathBuf {
    dirs_next::data_local_dir().map_or_else(
        || PathBuf::from("logs"),
        |dir| dir.join("uffs").join("logs"),
    )
}
