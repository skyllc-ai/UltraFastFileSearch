// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Unix (macOS + Linux) [`RuntimeDir`] backend.
//!
//! The trait impl and its private liveness probe live together here without
//! leaking implementation details onto the crate's public API; the type is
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
/// `cleanup_orphans` probes `kill(pid, 0)` for each `<pid>/`
/// subdir.  Treats `EPERM` (process exists but is owned by
/// another user) as alive — the conservative choice that avoids
/// stomping on someone else's daemon.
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
        sweep_pid_directories(parent_dir, |pid| !is_pid_alive(pid))
    }
}

/// `kill(pid, 0)` liveness probe.
///
/// Returns `true` for alive (kill succeeded, or `EPERM` —
/// "exists but we lack permission to signal").  Returns `false`
/// for dead (`ESRCH` — "no such process") or invalid pid.
///
/// The `EPERM` arm is the difference between this probe and the
/// daemon's `lifecycle::is_process_alive`: that helper treats
/// `EPERM` as dead because the daemon is checking whether *its
/// previous incarnation* is still running (same uid).  Here we
/// might be looking at another user's daemon, and falsely
/// declaring it dead would lead to deleting their tempfiles.
fn is_pid_alive(pid: u32) -> bool {
    let Ok(target_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: `kill(pid, 0)` is a standard POSIX liveness probe.
    // It sends no signal — only the kernel's permission /
    // existence check runs.
    #[expect(unsafe_code, reason = "libc::kill FFI for liveness probe")]
    let ret = unsafe { libc::kill(target_pid, 0_i32) };
    if ret == 0_i32 {
        return true;
    }
    let last_err = io::Error::last_os_error();
    // EPERM = process exists but is owned by another uid.  Treat
    // as alive (don't sweep someone else's runtime tempfiles).
    last_err.raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod tests;
