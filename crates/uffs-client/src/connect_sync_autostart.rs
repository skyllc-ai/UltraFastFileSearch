// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Auto-start daemon helpers for [`crate::connect_sync::UffsClientSync`].
//!
//! Extracted from `connect_sync.rs` to keep that file under the workspace
//! 800-LOC policy ceiling.  The three helpers below are tightly coupled to
//! one another (PID-file freshness → process liveness → daemon-identity
//! verification) and only invoked by the sync client's reconnect loop.

use crate::daemon_ctl::{find_daemon_exe, pid_file_path, socket_path};
use crate::daemon_spawn::{ElevationPolicy, spawn_daemon};
use crate::error::ClientError;

/// Spawn the daemon binary if not already running.
///
/// Returns:
/// * `Ok(Some(handle))` when this call spawned a fresh daemon — the handle lets
///   the caller's retry loop poll for unexpected early exit.
/// * `Ok(None)` when an existing daemon was already alive and no spawn
///   happened, so there is nothing to poll.
///
/// # Errors
///
/// Propagates spawn failures from [`spawn_daemon`].
pub(crate) fn auto_start_daemon(
    spawn_args: &[std::ffi::OsString],
    policy: ElevationPolicy,
) -> Result<Option<crate::daemon_child::DaemonChildHandle>, ClientError> {
    let pid_path = pid_file_path();

    // Check if daemon is already alive via PID file.
    if pid_path.exists()
        && crate::daemon_ctl::parse_pid_file(&pid_path)
            .is_some_and(|(pid, _ts, _hash, _nonce)| is_process_alive(pid))
    {
        return Ok(None);
    }
    if pid_path.exists() {
        // Stale PID file — clean up.
        drop(std::fs::remove_file(&pid_path));
        let sock = socket_path();
        drop(std::fs::remove_file(&sock));
    }

    let daemon_exe = find_daemon_exe();
    let handle = spawn_daemon(&daemon_exe, spawn_args, policy)?;
    Ok(Some(handle))
}

/// Check if a process is alive **and** is actually a `uffsd` daemon.
///
/// A bare "does the pid exist" check is insufficient because the OS
/// can recycle PIDs.  A stale PID file whose PID was reused by an unrelated
/// process would make us think the daemon is running, so we'd skip the spawn
/// and then fail to connect (the socket never appears).
///
/// Both questions are asked of the system directly, on every platform: is a
/// process of ours running under the pid (one that has exited and was not
/// collected by its parent is not), and is the program it runs a daemon
/// binary.
pub(crate) fn is_process_alive(pid: u32) -> bool {
    uffs_security::process::process_state(pid).is_running()
        && crate::verify::runs_daemon_binary(pid) == Some(true)
}
