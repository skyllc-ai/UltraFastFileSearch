// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The stale-PID-file checks against real processes: is the pid a running
//! daemon, a daemon that has gone, or another program that got the number.
//!
//! The stand-in daemon is this test binary, copied to a file named like the
//! daemon and started with [`stand_in_daemon_body`] as its only test.  It
//! says when it is up and runs until its standard input closes, so a test
//! ends it by dropping the pipe: nothing sleeps and nothing is killed.

use core::time::Duration;
use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Instant;

use crate::connect_sync_autostart::is_process_alive;
use crate::daemon_ctl::is_pid_alive;
use crate::verify::{get_process_exe_path, runs_daemon_binary};

/// Set in the environment of a stand-in, and nowhere else.
const STAND_IN_ENV: &str = "UFFS_TEST_STAND_IN_DAEMON";

/// The line a stand-in prints when it runs its body.
const UP: &str = "the stand-in daemon is up";

/// The body of the stand-in daemon.  In a normal test run the variable is
/// not set and this returns at once.
#[test]
fn stand_in_daemon_body() {
    if std::env::var_os(STAND_IN_ENV).is_none() {
        return;
    }
    println!("{UP}");
    let mut sink = Vec::new();
    std::io::stdin()
        .read_to_end(&mut sink)
        .expect("read standard input until it closes");
}

/// What the system says about `pid` at this moment, for a failure message.
fn seen(pid: u32) -> String {
    format!(
        "state {:?}, image {:?}",
        uffs_security::process::process_state(pid),
        get_process_exe_path(pid)
    )
}

/// The daemon's file name on this platform.
fn daemon_file_name() -> &'static str {
    if cfg!(windows) { "uffsd.exe" } else { "uffsd" }
}

/// A stand-in daemon that has started and runs its body.
struct StandIn {
    /// The process.
    child: Child,
    /// Its standard output, read as far as the line that says it is up.
    output: BufReader<ChildStdout>,
    /// The file it was started from.
    image: PathBuf,
}

impl StandIn {
    /// Copy this test binary to `dir` under the daemon's name, start it and
    /// wait until it runs its body.
    ///
    /// The wait is part of what the tests claim: they look at a daemon that
    /// runs.  It also keeps a test from renaming the image of a process the
    /// system is still starting, which macOS answers by killing the process
    /// (`SIGKILL`, in about one of sixty runs before this wait was here).
    fn start(dir: &Path) -> Self {
        let image = dir.join(daemon_file_name());
        std::fs::copy(std::env::current_exe().expect("test binary"), &image).expect("copy");
        let mut command = Command::new(&image);
        command
            .args([
                "--exact",
                "liveness_tests::stand_in_daemon_body",
                "--nocapture",
            ])
            .env(STAND_IN_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_once_the_image_is_free(&mut command);
        let mut output = BufReader::new(child.stdout.take().expect("piped standard output"));
        // The test harness prints lines of its own before the body runs.
        let mut line = String::new();
        while line.trim_end() != UP {
            line.clear();
            let read = output
                .read_line(&mut line)
                .expect("read the stand-in's output");
            assert_ne!(read, 0, "the stand-in ended before its body ran");
        }
        Self {
            child,
            output,
            image,
        }
    }

    /// The stand-in's process id.
    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Close the stand-in's standard input and wait until the system no
    /// longer shows it as running, without collecting it.
    fn end_without_collecting(&mut self) {
        drop(self.child.stdin.take());
        // Its output ends when it exits.
        let mut rest = Vec::new();
        self.output
            .read_to_end(&mut rest)
            .expect("read the stand-in's output to its end");
        let deadline = Instant::now() + Duration::from_secs(30);
        while uffs_security::process::process_state(self.pid()).is_running() {
            assert!(Instant::now() < deadline, "the stand-in did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Collect the stand-in's exit status.
    fn collect(mut self) {
        self.child.wait().expect("collect the stand-in");
    }
}

/// Start `command`, trying again for as long as the system answers "text
/// file busy".
///
/// The image was written a moment ago through a descriptor of this process.
/// A test on another thread that starts a process of its own at that moment
/// forks, and the fork holds a copy of that descriptor until it runs its
/// program.  For that long the kernel refuses to run a file that is open
/// for writing (`ETXTBSY`); no lock in this module can keep other tests
/// from forking.
fn spawn_once_the_image_is_free(command: &mut Command) -> Child {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match command.spawn() {
            Err(err)
                if err.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            started => return started.expect("start the stand-in"),
        }
    }
}

#[test]
fn running_daemon_is_alive_and_a_daemon_that_has_exited_is_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut stand_in = StandIn::start(dir.path());
    let pid = stand_in.pid();

    assert_eq!(runs_daemon_binary(pid), Some(true), "{}", seen(pid));
    assert!(
        is_pid_alive(pid),
        "kill must see a running daemon: {}",
        seen(pid)
    );
    assert!(
        is_process_alive(pid),
        "autostart must see a running daemon: {}",
        seen(pid)
    );

    // Exited and not yet collected by this process, its parent: the pid is
    // still listed, and the daemon is gone all the same.
    stand_in.end_without_collecting();
    assert!(
        !is_pid_alive(pid),
        "an exited daemon is gone for kill: {}",
        seen(pid)
    );
    assert!(
        !is_process_alive(pid),
        "an exited daemon is gone for autostart: {}",
        seen(pid)
    );

    stand_in.collect();
    assert!(!is_pid_alive(pid), "{}", seen(pid));
    assert!(!is_process_alive(pid), "{}", seen(pid));
}

#[test]
fn daemon_whose_file_was_moved_aside_is_still_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut stand_in = StandIn::start(dir.path());
    let pid = stand_in.pid();

    // What the updater does to a program it replaces.
    let mut aside = stand_in.image.clone().into_os_string();
    aside.push(".bak");
    std::fs::rename(&stand_in.image, &aside).expect("move the running image aside");

    assert_ne!(
        runs_daemon_binary(pid),
        Some(false),
        "a moved image must not read as another program: {}",
        seen(pid)
    );
    assert!(
        is_pid_alive(pid),
        "kill must still see the daemon: {}",
        seen(pid)
    );

    stand_in.end_without_collecting();
    stand_in.collect();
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
