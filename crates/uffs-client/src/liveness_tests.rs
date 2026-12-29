// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The stale-PID-file checks against real processes: is the pid a running
//! daemon, a daemon that has gone, or another program that got the number.
//!
//! The stand-in daemon is this test binary, copied to a file named like the
//! daemon and started with [`stand_in_daemon_body`] as its only test.  It
//! runs until its standard input closes, so a test ends it by dropping the
//! pipe: nothing sleeps and nothing is killed.

use core::time::Duration;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use crate::connect_sync_autostart::is_process_alive;
use crate::daemon_ctl::is_pid_alive;
use crate::verify::runs_daemon_binary;

/// Set in the environment of a stand-in, and nowhere else.
const STAND_IN_ENV: &str = "UFFS_TEST_STAND_IN_DAEMON";

/// The body of the stand-in daemon.  In a normal test run the variable is
/// not set and this returns at once.
#[test]
fn stand_in_daemon_body() {
    if std::env::var_os(STAND_IN_ENV).is_none() {
        return;
    }
    let mut sink = Vec::new();
    std::io::stdin()
        .read_to_end(&mut sink)
        .expect("read standard input until it closes");
}

/// The daemon's file name on this platform.
fn daemon_file_name() -> &'static str {
    if cfg!(windows) { "uffsd.exe" } else { "uffsd" }
}

/// Copy this test binary to `dir` under the daemon's name and start it.
fn start_stand_in(dir: &Path) -> (Child, PathBuf) {
    let image = dir.join(daemon_file_name());
    std::fs::copy(std::env::current_exe().expect("test binary"), &image).expect("copy");
    let child = Command::new(&image)
        .args([
            "--exact",
            "liveness_tests::stand_in_daemon_body",
            "--nocapture",
        ])
        .env(STAND_IN_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the stand-in");
    (child, image)
}

/// Close the stand-in's standard input and wait until the system no longer
/// shows it as running, without collecting it.
fn end_without_collecting(child: &mut Child) {
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(30);
    while uffs_security::process::process_state(child.id()).is_running() {
        assert!(Instant::now() < deadline, "the stand-in did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn running_daemon_is_alive_and_a_daemon_that_has_exited_is_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut child, _image) = start_stand_in(dir.path());
    let pid = child.id();

    assert_eq!(runs_daemon_binary(pid), Some(true));
    assert!(is_pid_alive(pid), "kill must see a running daemon");
    assert!(is_process_alive(pid), "autostart must see a running daemon");

    // Exited and not yet collected by this process, its parent: the pid is
    // still listed, and the daemon is gone all the same.
    end_without_collecting(&mut child);
    assert!(!is_pid_alive(pid), "an exited daemon is gone for kill");
    assert!(
        !is_process_alive(pid),
        "an exited daemon is gone for autostart"
    );

    child.wait().expect("collect the stand-in");
    assert!(!is_pid_alive(pid));
    assert!(!is_process_alive(pid));
}

#[test]
fn daemon_whose_file_was_moved_aside_is_still_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut child, image) = start_stand_in(dir.path());
    let pid = child.id();

    // What the updater does to a program it replaces.
    let mut aside = image.clone().into_os_string();
    aside.push(".bak");
    std::fs::rename(&image, &aside).expect("move the running image aside");

    assert_ne!(
        runs_daemon_binary(pid),
        Some(false),
        "a moved image must not read as another program"
    );
    assert!(is_pid_alive(pid), "kill must still see the daemon");

    end_without_collecting(&mut child);
    child.wait().expect("collect the stand-in");
}

#[test]
fn pid_of_another_program_is_not_a_daemon() {
    // This test binary runs under its own name.
    let own = std::process::id();
    assert_eq!(runs_daemon_binary(own), Some(false));
    assert!(!is_pid_alive(own), "kill must not take it for the daemon");
    assert!(!is_process_alive(own), "autostart must not wait for it");
}

#[test]
fn pid_nobody_has_is_not_alive() {
    // Above every pid a system hands out.
    let nobody = u32::MAX - 1;
    assert_eq!(runs_daemon_binary(nobody), None);
    assert!(!is_pid_alive(nobody));
    assert!(!is_process_alive(nobody));
}
