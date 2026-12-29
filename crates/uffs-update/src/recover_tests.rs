// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Phase H against real files: an install dir, a journal and a snapshot as an
//! updater that died at a given point leaves them.

use std::path::{Path, PathBuf};

use super::{Pending, Recovery, abort, pending, pending_under_lock, recover};
use crate::journal::{BinaryStatus, Journal, UpdateState};
use crate::lock::with_update_lock;
use crate::orchestrate::{apply_all, exe_name, journal_from_snapshot};
use crate::plan::Snapshot;

/// Image stem of this test binary (`uffs_update-<hash>`).
const TEST_STEM: &str = "uffs_update";

/// An install with `uffsd` present and `uffs-mft` missing (a completeness
/// add), both staged in a new version.
struct Install {
    /// Owns every path below; removed on drop.
    dir: tempfile::TempDir,
}

impl Install {
    /// Lay the install out.
    fn new() -> Self {
        let install = Self {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        for sub in ["install", "stage"] {
            std::fs::create_dir_all(install.dir.path().join(sub)).expect("mkdir");
        }
        std::fs::write(install.binary("uffsd"), "OLD").expect("old");
        for stem in ["uffsd", "uffs-mft"] {
            std::fs::write(install.stage().join(exe_name(stem)), "NEW").expect("new");
        }
        install
    }

    /// Staging dir.
    fn stage(&self) -> PathBuf {
        self.dir.path().join("stage")
    }

    /// Installed path of `stem`.
    fn binary(&self, stem: &str) -> PathBuf {
        self.dir.path().join("install").join(exe_name(stem))
    }

    /// Backup path of `stem`.
    fn backup(&self, stem: &str) -> PathBuf {
        crate::apply::backup_path(&self.binary(stem))
    }

    /// Live journal path.
    fn journal_path(&self) -> PathBuf {
        self.dir.path().join("journal.json")
    }

    /// The archived journal a finished recovery leaves.
    fn archived(&self) -> Journal {
        assert!(
            !self.journal_path().exists(),
            "a finished run frees the live path"
        );
        Journal::load(&self.journal_path().with_extension("json.last"))
            .expect("readable")
            .expect("archived")
    }

    /// Write the snapshot with `running` and build the run's journal from it.
    fn begin(&self, running: &serde_json::Value) -> (Snapshot, Journal) {
        let json = serde_json::json!({
            "to_version": "0.6.2",
            "targets": [{
                "root": self.dir.path().join("install"),
                "channel": "unmanaged",
                "binaries": [
                    { "name": "uffsd", "on_disk_version": "0.6.1" },
                    { "name": "uffs-mft" }
                ]
            }],
            "running": running,
        });
        let path = self.dir.path().join("snapshot.json");
        std::fs::write(&path, json.to_string()).expect("snapshot");
        let snapshot = Snapshot::load(&path).expect("load snapshot");
        let mut journal = journal_from_snapshot(
            self.journal_path(),
            &snapshot,
            self.dir.path().join("backup"),
        );
        journal.snapshot_ref = Some(path.display().to_string());
        (snapshot, journal)
    }

    /// Swap every binary and leave the journal where an updater that died
    /// right after `state` leaves it.
    fn interrupt_at(&self, state: UpdateState, running: &serde_json::Value) -> Journal {
        let (_snapshot, mut journal) = self.begin(running);
        apply_all(&mut journal, &self.stage(), |_| true).expect("apply");
        assert_eq!(read(&self.binary("uffsd")), "NEW");
        assert_eq!(read(&self.binary("uffs-mft")), "NEW");
        journal.commit_point_passed = state == UpdateState::SmokeOk;
        journal.transition(state, "test.interrupted").expect("save");
        journal
    }
}

/// File content.
fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

/// No service was running.
fn nothing_running() -> serde_json::Value {
    serde_json::json!([])
}

/// A watchdog whose image is gone, so it cannot be restarted.
fn unstartable_watchdog() -> serde_json::Value {
    serde_json::json!([{
        "component": "watchdog",
        "pid": u32::MAX,
        "image_path": "/nowhere/uffs-watchdog",
        "command_line": "/nowhere/uffs-watchdog"
    }])
}

#[test]
fn missing_journal_is_nothing_to_do() {
    let install = Install::new();
    let outcome = recover(&install.journal_path()).expect("recover");
    assert_eq!(outcome, Recovery::NothingToDo);
    assert_eq!(
        pending(&install.journal_path()).expect("pending"),
        Pending::Nothing
    );
}

#[test]
fn a_finished_journal_left_behind_is_archived() {
    let install = Install::new();
    install.interrupt_at(UpdateState::Done, &nothing_running());
    let outcome = recover(&install.journal_path()).expect("recover");
    assert_eq!(outcome, Recovery::NothingToDo);
    assert_eq!(install.archived().state, UpdateState::Done);
    assert_eq!(read(&install.binary("uffsd")), "NEW", "install untouched");
}

#[test]
fn an_owner_holding_the_lock_is_left_alone() {
    let install = Install::new();
    install.interrupt_at(UpdateState::Swapping, &nothing_running());
    let path = install.journal_path();
    let (seen, outcome) = with_update_lock(&path, || Ok((pending(&path)?, recover(&path)?)))
        .expect("lock")
        .expect("free");
    assert_eq!(seen, Pending::InProgress);
    assert_eq!(outcome, Recovery::InProgress);
    assert_eq!(read(&install.binary("uffsd")), "NEW", "install untouched");
    assert!(path.exists(), "the owner keeps its journal");
}

#[test]
fn a_dead_owner_before_the_commit_point_is_rolled_back() {
    for state in [
        UpdateState::Swapping,
        UpdateState::Swapped,
        UpdateState::RollingBack,
    ] {
        let install = Install::new();
        install.interrupt_at(state, &nothing_running());
        assert_eq!(
            pending(&install.journal_path()).expect("pending"),
            Pending::Interrupted
        );
        let outcome = recover(&install.journal_path()).expect("recover");
        assert_eq!(outcome, Recovery::RolledBack {
            still_down: Vec::new()
        });
        assert_eq!(read(&install.binary("uffsd")), "OLD", "{state:?}");
        assert!(!install.backup("uffsd").exists(), "backup consumed");
        assert!(
            !install.binary("uffs-mft").exists(),
            "an added binary is removed again ({state:?})"
        );
        let archived = install.archived();
        assert_eq!(archived.state, UpdateState::Aborted);
        let rolled_back = archived
            .targets
            .iter()
            .flat_map(|target| &target.binaries)
            .all(|binary| binary.status == BinaryStatus::RolledBack);
        assert!(rolled_back, "every binary is recorded as rolled back");
    }
}

#[test]
fn a_dead_owner_past_the_commit_point_is_rolled_forward() {
    let install = Install::new();
    install.interrupt_at(UpdateState::SmokeOk, &nothing_running());
    assert!(install.backup("uffsd").exists());
    let outcome = recover(&install.journal_path()).expect("recover");
    assert_eq!(outcome, Recovery::RolledForward {
        still_down: Vec::new()
    });
    assert_eq!(read(&install.binary("uffsd")), "NEW");
    assert_eq!(read(&install.binary("uffs-mft")), "NEW");
    assert!(!install.backup("uffsd").exists(), "backup pruned");
    assert_eq!(install.archived().state, UpdateState::Done);
}

#[test]
fn a_crash_between_backup_and_swap_is_rolled_back() {
    let install = Install::new();
    let (_snapshot, mut journal) = install.begin(&nothing_running());
    journal
        .transition(UpdateState::Swapping, "apply.begin")
        .expect("save");
    crate::apply::backup(&install.binary("uffsd")).expect("backup");
    assert!(!install.binary("uffsd").exists());
    recover(&install.journal_path()).expect("recover");
    assert_eq!(read(&install.binary("uffsd")), "OLD");
}

#[test]
fn a_service_that_does_not_come_back_is_named() {
    for (state, terminal) in [
        (UpdateState::Swapped, UpdateState::Aborted),
        (UpdateState::SmokeOk, UpdateState::Done),
    ] {
        let install = Install::new();
        install.interrupt_at(state, &unstartable_watchdog());
        let outcome = recover(&install.journal_path()).expect("recover");
        assert_eq!(outcome.still_down(), ["watchdog"], "{state:?}");
        let archived = install.archived();
        assert_eq!(archived.state, terminal);
        assert!(
            archived
                .events
                .iter()
                .any(|event| event.step.contains("restart_failed=[watchdog]")),
            "the journal records it"
        );
    }
}

#[test]
fn an_unreadable_journal_is_an_error_and_stays() {
    let install = Install::new();
    let path = install.journal_path();
    std::fs::write(&path, "{ torn").expect("write");
    recover(&path).expect_err("recover must not call this nothing to do");
    pending(&path).expect_err("nor must the doctor");
    crate::refuse_over_unfinished(&path).expect_err("nor may an update overwrite it");
    assert_eq!(read(&path), "{ torn", "kept for the operator");
}

#[test]
fn an_update_does_not_start_over_an_interrupted_one() {
    let install = Install::new();
    let path = install.journal_path();
    crate::refuse_over_unfinished(&path).expect("no journal");
    install.interrupt_at(UpdateState::Swapped, &nothing_running());
    let err = crate::refuse_over_unfinished(&path).expect_err("interrupted");
    assert!(err.to_string().contains("--update recover"), "{err}");
    recover(&path).expect("recover");
    crate::refuse_over_unfinished(&path).expect("recovered");
}

#[test]
fn a_recycled_pid_in_a_journal_from_before_the_lock_does_not_block_recovery() {
    let install = Install::new();
    let mut journal = install.interrupt_at(UpdateState::Swapped, &nothing_running());
    // The PID is alive (it is ours), but not a `uffs-update`.
    journal.owner_holds_lock = false;
    journal.owner_pid = std::process::id();
    journal.save().expect("save");
    let outcome = recover(&install.journal_path()).expect("recover");
    assert_eq!(outcome, Recovery::RolledBack {
        still_down: Vec::new()
    });
    // The same journal with its PID still an updater is in progress.
    assert_eq!(pending_under_lock(&journal, TEST_STEM), Pending::InProgress);
}

#[test]
fn a_failed_run_is_closed_only_once_the_originals_are_back() {
    let install = Install::new();
    let (snapshot, mut journal) = install.begin(&nothing_running());
    let cause = apply_all(&mut journal, &install.stage(), |_| false).expect_err("smoke fails");
    let err = abort(&mut journal, &snapshot, cause);
    assert!(err.to_string().contains("smoke test failed"), "{err}");
    assert_eq!(install.archived().state, UpdateState::Aborted);

    // Binaries swapped, rollback not finished: the journal is still needed.
    let stuck = Install::new();
    let mut half_done = stuck.interrupt_at(UpdateState::RollingBack, &nothing_running());
    let unfinished = abort(&mut half_done, &snapshot, anyhow::anyhow!("rename failed"));
    assert!(
        unfinished.to_string().contains("--update recover"),
        "{unfinished}"
    );
    assert_eq!(
        pending(&stuck.journal_path()).expect("pending"),
        Pending::Interrupted
    );
    recover(&stuck.journal_path()).expect("recover");
    assert_eq!(read(&stuck.binary("uffsd")), "OLD");
}
