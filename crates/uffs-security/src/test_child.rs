// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Test support: run one test of this test binary again, in a child
//! process that has an environment of its own.
//!
//! Some functions of this crate read the process environment (`UFFS_DEV`,
//! `UFFS_LOG_DIR`, the home directory behind `dirs_next`). Changing the
//! environment of the test process itself is `unsafe` under the 2024 edition
//! and races with every other test thread, and running those functions
//! against the developer's real home directory would read or replace real
//! keys. A child process gets its environment at spawn, before any thread
//! exists, so both problems disappear.
//!
//! The pattern is a pair of tests:
//!
//! ```text
//! /// Child side. Does nothing unless a parent test started this process.
//! #[test]
//! fn child_reports_the_thing() {
//!     let Some(report) = child_report("module::tests::child_reports_the_thing") else {
//!         return;
//!     };
//!     report.send(&the_thing());
//! }
//!
//! /// Parent side. Holds the assertions.
//! #[test]
//! fn the_thing_follows_the_environment() {
//!     let reported = ChildTest::new("module::tests::child_reports_the_thing")
//!         .env("SOME_VAR", "value")
//!         .run();
//!     assert_eq!(reported, b"expected");
//! }
//! ```
//!
//! The child fails the parent when it panics, when the named test does not
//! exist (nothing is reported), or when it reports nothing.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Command;

/// Names the child-side test a child process was started for.
const ROLE_ENV: &str = "UFFS_SECURITY_TEST_CHILD";

/// Names the file the child writes its report to.
const REPORT_ENV: &str = "UFFS_SECURITY_TEST_CHILD_REPORT";

/// Parent side: one child run of a single test, under preparation.
pub(crate) struct ChildTest {
    /// The test binary, set up to run exactly one test.
    command: Command,
    /// Full path of the child-side test (`module::tests::name`).
    test_name: &'static str,
    /// Directory holding the report file; removed when the run is over.
    report_dir: tempfile::TempDir,
}

impl ChildTest {
    /// Prepare a run of the child-side test `test_name`, given by its full
    /// path inside the crate (`keystore::unix::tests::child_reports_key`).
    pub(crate) fn new(test_name: &'static str) -> Self {
        let report_dir = tempfile::tempdir().expect("report dir");
        let mut command = Command::new(std::env::current_exe().expect("test binary path"));
        command
            .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
            .env(ROLE_ENV, test_name)
            .env(REPORT_ENV, report_dir.path().join("report.bin"));
        Self {
            command,
            test_name,
            report_dir,
        }
    }

    /// Set an environment variable of the child.
    pub(crate) fn env<Value: AsRef<OsStr>>(mut self, key: &str, value: Value) -> Self {
        self.command.env(key, value);
        self
    }

    /// Remove an environment variable the child would otherwise inherit.
    pub(crate) fn env_remove(mut self, key: &str) -> Self {
        self.command.env_remove(key);
        self
    }

    /// Run the child, require its test to pass, and return what it reported.
    ///
    /// # Panics
    ///
    /// Panics, quoting the child's output, if the child fails or reports
    /// nothing.
    pub(crate) fn run(mut self) -> Vec<u8> {
        let output = self.command.output().expect("spawn child test");
        let transcript = format!(
            "child test `{}` ({})\n--- stdout ---\n{}\n--- stderr ---\n{}",
            self.test_name,
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(output.status.success(), "child failed: {transcript}");
        match std::fs::read(self.report_dir.path().join("report.bin")) {
            Ok(report) => report,
            Err(err) => panic!("child reported nothing ({err}): {transcript}"),
        }
    }
}

/// Child side: where a child-side test sends its result.
pub(crate) struct ChildReport {
    /// The report file the parent reads.
    path: PathBuf,
}

impl ChildReport {
    /// Hand `bytes` to the parent test.
    pub(crate) fn send(self, bytes: &[u8]) {
        std::fs::write(&self.path, bytes).expect("write child report");
    }
}

/// Child side: `Some` when this process was started by
/// [`ChildTest::new`] for `test_name`, `None` in an ordinary test run (where
/// the child-side test has nothing to do: its parent test drives it).
pub(crate) fn child_report(test_name: &str) -> Option<ChildReport> {
    let role = std::env::var_os(ROLE_ENV)?;
    if role != test_name {
        return None;
    }
    let path = std::env::var_os(REPORT_ENV)?;
    Some(ChildReport {
        path: PathBuf::from(path),
    })
}
