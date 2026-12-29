// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Unix (macOS + Linux) [`RuntimeDir`] backend.
//!
//! The trait impl lives here without leaking implementation details onto
//! the crate's public API; the type is
//! re-exported as `UnixRuntimeDir` by the parent module. The whole module is
//! gated behind `#[cfg(unix)]` at the `mod` declaration, so the individual
//! items need no per-item `cfg`.

use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use super::{RuntimeDir, RuntimeFile, sweep_pid_directories};

/// Default Unix [`RuntimeDir`] implementation.
///
/// `create_owner_only` opens the file with `O_CREAT | O_EXCL` and
/// `0o600` mode bits.  The parent directory is the caller's
/// responsibility (use [`crate::fs::create_secure_dir`] which
/// applies `0o700`).
///
/// `cleanup_orphans` asks [`crate::process::process_state`] about each
/// `<pid>/` subdir.  A process this one may not signal (`EPERM`: it exists
/// and is owned by another user) counts as running — the conservative
/// choice that avoids stomping on someone else's daemon.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnixRuntimeDir;

impl RuntimeDir for UnixRuntimeDir {
    fn create_owner_only(&self, path: &Path) -> io::Result<RuntimeFile> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Ok(RuntimeFile {
            file,
            path: path.to_path_buf(),
        })
    }

    fn cleanup_orphans(&self, parent_dir: &Path) -> io::Result<usize> {
        // Whatever cannot be decided counts as running: the sweep deletes
        // the directory of a pid that reads as gone.
        sweep_pid_directories(parent_dir, |pid| {
            !crate::process::process_state(pid).may_be_running()
        })
    }
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod tests;
