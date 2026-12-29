// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Linux (and other non-macOS Unix) native log directory.
//!
//! Gated behind `#[cfg(not(any(target_os = "macos", target_os =
//! "windows")))]` at the `mod` declaration in `log_dir.rs`.

use std::path::PathBuf;

/// Linux / other Unix: `$XDG_STATE_HOME/uffs/logs`, falling back to
/// `~/.local/state/uffs/logs`.
///
/// `dirs_next` has no `state_dir()` helper, so the XDG state home is
/// resolved by hand per the XDG Base Directory spec: honor
/// `XDG_STATE_HOME` only when it is an **absolute** path (the spec
/// requires relative values to be ignored), else `~/.local/state`.
/// Final fallback is `./logs` if the home directory is also unknown.
pub(super) fn linux_log_dir() -> PathBuf {
    let state_home = xdg_state_home(std::env::var_os("XDG_STATE_HOME"), dirs_next::home_dir());
    state_home.join("uffs").join("logs")
}

/// Resolve the XDG state home from a raw `XDG_STATE_HOME` value and the
/// detected home dir, applying the XDG spec's absolute-path rule.
///
/// Honors `xdg_state_home_raw` only when it is an **absolute** path (the
/// spec requires relative values to be ignored), else `~/.local/state`.
/// Returns `.` (current dir) only when neither input yields a path — the
/// caller then lands on `./uffs/logs`, close enough to the documented
/// `./logs` last-resort fallback for the genuinely-headless case.
///
/// Split out as a pure function (no direct `std::env` read) so it is
/// unit-testable without mutating the process-global environment, which
/// is `unsafe` under the Rust 2024 edition.
pub(super) fn xdg_state_home(
    xdg_state_home_raw: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> PathBuf {
    if let Some(value) = xdg_state_home_raw {
        let candidate = PathBuf::from(&value);
        if candidate.is_absolute() {
            return candidate;
        }
    }
    home.map_or_else(
        || PathBuf::from("."),
        |home_dir| home_dir.join(".local").join("state"),
    )
}
