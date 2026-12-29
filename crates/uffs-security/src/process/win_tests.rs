// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Windows process probe.

use super::*;

/// A process that exits by itself within moments: this test binary,
/// listing its tests.
///
/// The tests below spawn it, wait for it, and keep the
/// [`std::process::Child`]: that value still holds a handle to the process,
/// and while it does, Windows keeps the process object and cannot give the
/// pid to anybody else. The pid names exactly this exited process for as
/// long as the test keeps the value.
fn short_lived_process() -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

#[test]
fn own_process_is_running() {
    assert_eq!(process_state(std::process::id()), ProcessState::Running);
}

#[test]
fn exited_process_is_gone_while_somebody_still_holds_a_handle_to_it() {
    // An exited process can still be opened for as long as any handle to it
    // is open (its parent's, a monitoring tool's). Being able to open it
    // must not read as "running", or its runtime directory is never swept.
    let mut child = short_lived_process().spawn().expect("spawn");
    let status = child.wait().expect("wait for the child");
    assert!(status.success(), "listing tests exits cleanly");

    assert_eq!(
        process_state(child.id()),
        ProcessState::Gone,
        "the process has exited; an open handle to it does not make it run"
    );
}

#[test]
fn system_process_is_not_gone() {
    // pid 4 is the System process on every Windows. An ordinary user is
    // denied access to it; an administrator can open it.
    let state = process_state(4);
    assert!(state.may_be_running(), "pid 4 reads as {state:?}");
}

#[test]
fn pid_that_cannot_exist_is_gone() {
    // Pids are multiples of four; `u32::MAX` is not one and is far beyond
    // any pid Windows hands out.
    assert_eq!(process_state(u32::MAX), ProcessState::Gone);
}
