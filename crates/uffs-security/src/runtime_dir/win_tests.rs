// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the Windows runtime-file backend and its liveness probe.
//!
//! The cross-platform contract (`create_owner_only` round trip,
//! `AlreadyExists` on a second create, the orphan sweep against a fake
//! liveness oracle) is covered in `runtime_dir/tests.rs`; this file covers
//! what only Windows does.

use std::io::Write as _;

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
fn own_process_is_alive() {
    assert!(is_pid_alive(std::process::id()));
}

#[test]
fn exited_process_is_not_alive_while_somebody_still_holds_a_handle_to_it() {
    // An exited process can still be opened for as long as any handle to it
    // is open (its parent's, a monitoring tool's). Being able to open it
    // must not read as "alive", or its runtime directory is never swept.
    let mut child = short_lived_process().spawn().expect("spawn");
    let status = child.wait().expect("wait for the child");
    assert!(status.success(), "listing tests exits cleanly");

    assert!(
        !is_pid_alive(child.id()),
        "the process has exited; an open handle to it does not make it alive"
    );
}

#[test]
fn system_process_counts_as_alive() {
    // pid 4 is the System process on every Windows. An ordinary user is
    // denied access to it (which must read as "alive"); an administrator
    // can open it.
    assert!(is_pid_alive(4));
}

#[test]
fn pid_that_cannot_exist_is_not_alive() {
    // Pids are multiples of four; `u32::MAX` is not one and is far beyond
    // any pid Windows hands out.
    assert!(!is_pid_alive(u32::MAX));
}

#[test]
fn sweep_keeps_live_pid_dirs_and_removes_exited_ones() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut exited = short_lived_process().spawn().expect("spawn");
    let status = exited.wait().expect("wait for the child");
    assert!(status.success(), "listing tests exits cleanly");
    let alive = tmp.path().join(std::process::id().to_string());
    let dead = tmp.path().join(exited.id().to_string());
    let never_existed = tmp.path().join(u32::MAX.to_string());
    std::fs::create_dir(&alive).expect("alive dir");
    std::fs::create_dir(&dead).expect("dead dir");
    std::fs::create_dir(&never_existed).expect("never-existed dir");

    let removed = WindowsRuntimeDir
        .cleanup_orphans(tmp.path())
        .expect("cleanup_orphans");

    assert_eq!(
        removed, 2,
        "the exited process's directory and the stray one"
    );
    assert!(alive.exists(), "a live process keeps its directory");
    assert!(!dead.exists(), "an exited process loses its directory");
    assert!(
        !never_existed.exists(),
        "a pid nobody has loses its directory"
    );
    drop(exited);
}

#[test]
fn runtime_file_is_deleted_when_its_handle_closes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("shard.live");

    let mut file = WindowsRuntimeDir
        .create_owner_only(&path)
        .expect("create_owner_only");
    file.as_file_mut().write_all(b"payload").expect("write");
    assert!(path.exists(), "the file is there while the handle is open");

    drop(file);

    assert!(
        !path.exists(),
        "FILE_FLAG_DELETE_ON_CLOSE: the kernel removes the file with its last handle"
    );
}

#[test]
fn runtime_file_cannot_be_opened_by_anyone_else_while_it_is_open() {
    /// `ERROR_SHARING_VIOLATION`.
    const SHARING_VIOLATION: i32 = 32;

    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("shard.live");
    let file = WindowsRuntimeDir
        .create_owner_only(&path)
        .expect("create_owner_only");

    let read_err = File::open(&path).expect_err("share mode 0 forbids a reader");
    assert_eq!(
        read_err.raw_os_error(),
        Some(SHARING_VIOLATION),
        "{read_err}"
    );
    let write_err = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect_err("share mode 0 forbids a writer");
    assert_eq!(
        write_err.raw_os_error(),
        Some(SHARING_VIOLATION),
        "{write_err}"
    );

    drop(file);
}

#[test]
fn create_in_a_missing_directory_reports_not_found() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("no-such-dir").join("shard.live");

    let err = WindowsRuntimeDir
        .create_owner_only(&path)
        .map(|created| created.path().to_path_buf())
        .expect_err("the parent directory does not exist");

    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{err}");
    assert_eq!(
        err.raw_os_error(),
        Some(3_i32),
        "ERROR_PATH_NOT_FOUND, bare"
    );
}

#[test]
fn create_over_a_closed_existing_file_reports_already_exists() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("shard.live");
    std::fs::write(&path, b"somebody else's file").expect("seed");

    let err = WindowsRuntimeDir
        .create_owner_only(&path)
        .map(|created| created.path().to_path_buf())
        .expect_err("CREATE_NEW refuses an existing file");

    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{err}");
    assert_eq!(err.raw_os_error(), Some(80_i32), "ERROR_FILE_EXISTS, bare");
    assert_eq!(
        std::fs::read(&path).expect("still there"),
        b"somebody else's file",
        "the existing file is left alone"
    );
}

#[test]
fn path_to_wide_is_the_utf16_path_with_one_terminator() {
    let wide = path_to_wide(OsStr::new(r"C:\dir\ünï.live"));
    let mut expected: Vec<u16> = r"C:\dir\ünï.live".encode_utf16().collect();
    expected.push(0);
    assert_eq!(wide, expected);
}
