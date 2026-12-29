// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the orphan sweep of `UnixRuntimeDir` against real processes.
//!
//! The sweep against a fake liveness oracle is covered in
//! `runtime_dir/tests.rs`; the probe itself in `process/unix_tests.rs`.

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
