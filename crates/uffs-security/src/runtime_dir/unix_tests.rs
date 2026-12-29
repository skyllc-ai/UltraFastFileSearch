// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Unix liveness probe behind `UnixRuntimeDir`.
//!
//! The orphan sweep built on it is covered in `runtime_dir/tests.rs`
//! (`default_runtime_dir_sweeps_with_real_liveness_probe`).

use super::*;

/// Start a short-lived process, wait for it to exit, and return its pid:
/// a pid that did exist and no longer does.
fn exited_pid() -> u32 {
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn a short-lived process");
    let pid = child.id();
    let status = child.wait().expect("reap the child");
    assert!(status.success(), "listing tests exits cleanly");
    pid
}

#[test]
fn own_process_is_alive() {
    assert!(is_pid_alive(std::process::id()));
}

#[test]
fn exited_and_reaped_process_is_not_alive() {
    assert!(!is_pid_alive(exited_pid()));
}

#[test]
fn process_we_may_not_signal_still_counts_as_alive() {
    // pid 1 (launchd / init) always exists. For an ordinary user the probe
    // gets `EPERM`, which must read as "alive"; for root the signal check
    // simply succeeds.
    assert!(is_pid_alive(1));
}

#[test]
fn pid_outside_the_platform_pid_range_is_not_alive() {
    // `u32::MAX` does not fit `pid_t`; it must not wrap to `-1`, which
    // `kill` reads as "every process".
    assert!(!is_pid_alive(u32::MAX));
}

#[test]
fn sweep_keeps_live_pid_dirs_and_removes_exited_ones() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let alive = tmp.path().join(std::process::id().to_string());
    let dead = tmp.path().join(exited_pid().to_string());
    std::fs::create_dir(&alive).expect("alive dir");
    std::fs::create_dir(&dead).expect("dead dir");

    let removed = UnixRuntimeDir
        .cleanup_orphans(tmp.path())
        .expect("cleanup_orphans");

    assert_eq!(removed, 1, "exactly the exited process's directory");
    assert!(alive.exists(), "a live process keeps its directory");
    assert!(!dead.exists(), "an exited process loses its directory");
}
