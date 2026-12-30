// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Unix process probe.

use core::time::Duration;
use std::time::Instant;

use super::*;

/// A process that exits by itself within moments: this test binary,
/// listing its tests.
fn short_lived_process() -> std::process::Child {
    std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn a short-lived process")
}

/// Whether `kill(pid, 0)` finds a process under `pid`.
fn kill_finds(pid: u32) -> bool {
    let target = libc::pid_t::try_from(pid).expect("a real pid");
    // SAFETY: signal 0 sends nothing; it only checks for the process.
    #[expect(unsafe_code, reason = "libc::kill existence check in a test")]
    let ret = unsafe { libc::kill(target, 0_i32) };
    ret == 0_i32
}

#[test]
fn own_process_is_running() {
    assert_eq!(process_state(std::process::id()), ProcessState::Running);
}

#[test]
fn exited_and_collected_process_is_gone() {
    let mut child = short_lived_process();
    let pid = child.id();
    let status = child.wait().expect("collect the child");
    assert!(status.success(), "listing tests exits cleanly");

    assert_eq!(process_state(pid), ProcessState::Gone);
}

#[test]
fn exited_process_nobody_has_collected_yet_is_gone() {
    // The child exits; this test does not collect it, so it stays in the
    // process table and `kill(pid, 0)` keeps finding it.
    let mut child = short_lived_process();
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(30);
    while process_state(pid) != ProcessState::Gone {
        assert!(
            Instant::now() < deadline,
            "the child still reads as {:?} 30 s after it was started",
            process_state(pid)
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        kill_finds(pid),
        "the exited child is still in the process table, and reads as gone all the same"
    );
    let status = child.wait().expect("collect the child");
    assert!(status.success(), "listing tests exits cleanly");
}

#[test]
fn process_we_may_not_signal_is_not_gone() {
    // pid 1 (launchd / init) always exists. For an ordinary user the probe
    // gets `EPERM`; for root the signal check simply succeeds.
    let state = process_state(1);
    assert!(state.may_be_running(), "pid 1 reads as {state:?}");
}

#[test]
fn pid_outside_the_platform_pid_range_is_gone() {
    // `u32::MAX` does not fit `pid_t`; it must not wrap to `-1`, which
    // `kill` reads as "every process".
    assert_eq!(process_state(u32::MAX), ProcessState::Gone);
}

#[test]
fn stat_line_state_is_read_after_the_last_parenthesis() {
    assert!(!stat_says_exited("4242 (uffsd) S 1 4242 4242 0 -1"));
    assert!(!stat_says_exited("4242 (uffsd) R 1 4242 4242 0 -1"));
    assert!(stat_says_exited("4242 (uffsd) Z 1 4242 4242 0 -1"));
    assert!(stat_says_exited("4242 (uffsd) X 1 4242 4242 0 -1"));
    // A command name is free text: spaces, parentheses, a state letter.
    assert!(!stat_says_exited("4242 (a) Z (b) S 1 4242"));
    assert!(stat_says_exited("4242 (S) R (x) Z 1 4242"));
    // Not a stat line at all: no answer, which is "has not exited".
    assert!(!stat_says_exited(""));
    assert!(!stat_says_exited("4242 uffsd Z"));
    assert!(!stat_says_exited("4242 (uffsd)"));
}
