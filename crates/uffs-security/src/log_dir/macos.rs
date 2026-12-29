// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! macOS native log directory.
//!
//! Gated behind `#[cfg(target_os = "macos")]` at the `mod` declaration in
//! `log_dir.rs`.

use std::path::PathBuf;

/// macOS: `~/Library/Logs/uffs` (the location Console.app reads).
///
/// Falls back to `./logs` if the home directory cannot be determined.
pub(super) fn macos_log_dir() -> PathBuf {
    dirs_next::home_dir().map_or_else(
        || PathBuf::from("logs"),
        |home| home.join("Library").join("Logs").join("uffs"),
    )
}
