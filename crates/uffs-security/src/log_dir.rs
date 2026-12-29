// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Shared per-platform log-directory resolution for all UFFS binaries.
//!
//! UFFS is a shipped end-user product, so logs go where each OS expects
//! them rather than into a single `~/.uffs` dotfile, the cache dir, or
//! `~/bin` (a binaries dir — writing `logs/` under the installed `uffs`
//! file there fails with `Not a directory`).
//!
//! # Resolution order
//!
//! 1. `UFFS_LOG_DIR` env var, if set to a **non-empty** value — used verbatim.
//! 2. The per-platform native location ([`native_log_dir`]):
//!    - macOS:   `~/Library/Logs/uffs`            (read by Console.app)
//!    - Windows: `%LOCALAPPDATA%\uffs\logs`        (== `dirs data_local_dir`)
//!    - Linux:   `$XDG_STATE_HOME/uffs/logs`, else `~/.local/state/uffs/logs`
//! 3. `./logs` — final fallback, only when the home dir cannot be determined.
//!
//! All UFFS binaries share **one** base directory; each keeps its own
//! distinct filename within it (`uffsd.log`, `uffs_mcp.log`,
//! `mcp-gateway.log`, `uffs_mft_log_*`), so Console.app / journald show
//! every UFFS log in one place.
//!
//! # Environment
//!
//! | Env var | Type | Default | Notes |
//! |---|---|---|---|
//! | `UFFS_LOG_DIR` | path | (native per-OS dir) | Overrides the log directory for every UFFS binary.  STANDARD semver class. |

use std::path::PathBuf;

/// Env var that overrides the log directory for every UFFS binary.
pub const LOG_DIR_ENV: &str = "UFFS_LOG_DIR";

/// Resolve the UFFS log directory, honoring the `UFFS_LOG_DIR` override.
///
/// See the [module docs](self) for the full resolution order.  The
/// returned path is **not** created — callers are responsible for
/// `create_dir_all` (they already do, and need to handle the error in
/// their own logging-init style).
#[must_use]
pub fn log_dir() -> PathBuf {
    match std::env::var_os(LOG_DIR_ENV) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => native_log_dir(),
    }
}

/// The per-platform native log directory, ignoring any env override.
///
/// Exposed for callers that want the OS-native location regardless of
/// `UFFS_LOG_DIR` (e.g. diagnostics that report "where logs *would*
/// land natively").  Most code should call [`log_dir`] instead.
#[must_use]
pub fn native_log_dir() -> PathBuf {
    // Bind the per-platform value rather than early-returning from each
    // cfg arm, so clippy's `needless_return` does not fire on the
    // single-expression branches.
    #[cfg(target_os = "macos")]
    let dir = macos_log_dir();

    #[cfg(target_os = "windows")]
    let dir = windows_log_dir();

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let dir = linux_log_dir();

    dir
}

/// macOS native location (`log_dir/macos.rs`).
#[cfg(target_os = "macos")]
#[path = "log_dir/macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
use macos::macos_log_dir;

/// Windows native location (`log_dir/win.rs`).
#[cfg(target_os = "windows")]
#[path = "log_dir/win.rs"]
mod win;
#[cfg(target_os = "windows")]
use win::windows_log_dir;

/// Linux / other Unix native location (`log_dir/linux.rs`).
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[path = "log_dir/linux.rs"]
mod linux;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use linux::linux_log_dir;
// The XDG rule is unit-tested straight from this module's tests.
#[cfg(all(test, not(any(target_os = "macos", target_os = "windows"))))]
use linux::xdg_state_home;

#[cfg(test)]
mod tests;
