// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Phase H — recover / resume (design §19.4).
//!
//! Reads the journal and, when its owning updater is **gone** (crashed,
//! killed, powered-off) and the run is **not terminal**, deterministically
//! finishes it: roll **forward** if past the commit point (the new
//! binaries are good — just restart services), else roll **back** (restore
//! `.bak`, restart services). Either branch ends by restarting every service
//! the run stopped (INV-1), and names the ones that did not come back.
//!
//! Decided **solely** by `state` vs `commit_point_passed` — no guessing. A
//! journal that exists but cannot be read decides nothing, so it is an error:
//! it may be all that is left of an interrupted update.

use core::fmt;
use std::path::Path;

use anyhow::{Context as _, Result};

use crate::journal::{Journal, UpdateState};
use crate::{lock, orchestrate, plan, proc, restore};

/// Image stem of the updater, the program a journal's `owner_pid` names.
pub(crate) const UPDATER_STEM: &str = "uffs-update";

/// Where the update a journal describes stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pending {
    /// No journal, or the run finished.
    Nothing,
    /// Its updater is alive.
    InProgress,
    /// Its updater is gone and the run is unfinished.
    Interrupted,
}

/// What a recovery run did (for the caller's report).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Recovery {
    /// No journal, or the run already finished — nothing to do.
    NothingToDo,
    /// The owning updater is still alive — another run owns this; defer.
    InProgress,
    /// Past the commit point: finished the update (restart + verify).
    RolledForward {
        /// Components that did not come back up.
        still_down: Vec<String>,
    },
    /// Before the commit point: restored the old binaries.
    RolledBack {
        /// Components that did not come back up.
        still_down: Vec<String>,
    },
}

impl Recovery {
    /// The components this recovery could not restart (empty = all good).
    pub(crate) fn still_down(&self) -> &[String] {
        match self {
            Self::NothingToDo | Self::InProgress => &[],
            Self::RolledForward { still_down } | Self::RolledBack { still_down } => still_down,
        }
    }
}

impl fmt::Display for Recovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NothingToDo => "nothing to do",
            Self::InProgress => "another update is in progress",
            Self::RolledForward { .. } => "interrupted update resumed → completed",
            Self::RolledBack { .. } => "interrupted update rolled back to the previous version",
        })
    }
}

/// Run Phase H against the journal at `journal_path`.
///
/// # Errors
///
/// The journal or its snapshot cannot be read, or the rollback fails. The
/// journal then stays in place, so a later run can try again.
pub(crate) fn recover(journal_path: &Path) -> Result<Recovery> {
    if !exists(journal_path)? {
        return Ok(Recovery::NothingToDo);
    }
    let outcome = lock::with_update_lock(journal_path, || {
        let Some(mut journal) = Journal::load(journal_path)? else {
            return Ok(Recovery::NothingToDo);
        };
        match pending_under_lock(&journal, UPDATER_STEM) {
            Pending::InProgress => Ok(Recovery::InProgress),
            Pending::Nothing => {
                // Finished, but never archived: free the live path, or every
                // `uffs` launch keeps spawning a recovery for it.
                journal.archive()?;
                Ok(Recovery::NothingToDo)
            }
            Pending::Interrupted => finish_or_undo(&mut journal),
        }
    })?;
    Ok(outcome.unwrap_or(Recovery::InProgress))
}

/// Report where the update at `journal_path` stands, changing nothing.
///
/// # Errors
///
/// A journal is there but cannot be read.
pub(crate) fn pending(journal_path: &Path) -> Result<Pending> {
    if !exists(journal_path)? {
        return Ok(Pending::Nothing);
    }
    let outcome = lock::with_update_lock(journal_path, || {
        Ok(
            Journal::load(journal_path)?.map_or(Pending::Nothing, |journal| {
                pending_under_lock(&journal, UPDATER_STEM)
            }),
        )
    })?;
    Ok(outcome.unwrap_or(Pending::InProgress))
}

/// Where `journal` stands, asked by the holder of the updater lock.
///
/// An owner that holds the lock while it runs is gone once we hold it. Only a
/// journal written by a release before the lock existed (0.6.47 and older)
/// needs its PID looked at: such an updater can be alive while the `uffs` it
/// already replaced asks this question.
pub(crate) fn pending_under_lock(journal: &Journal, updater_stem: &str) -> Pending {
    if journal.state.is_terminal() {
        Pending::Nothing
    } else if !journal.owner_holds_lock && proc::is_running(journal.owner_pid, updater_stem) {
        Pending::InProgress
    } else {
        Pending::Interrupted
    }
}

/// Whether a journal is there. A path that cannot be examined is an error,
/// not an absent journal.
fn exists(journal_path: &Path) -> Result<bool> {
    journal_path
        .try_exists()
        .with_context(|| format!("looking for journal {}", journal_path.display()))
}

/// Take the interrupted run over and finish or undo it.
fn finish_or_undo(journal: &mut Journal) -> Result<Recovery> {
    let snapshot = load_snapshot(journal)?;
    journal.claim()?;
    if journal.commit_point_passed {
        let still_down = roll_forward(journal, &snapshot)?;
        Ok(Recovery::RolledForward { still_down })
    } else {
        let still_down = roll_back(journal, &snapshot)?;
        Ok(Recovery::RolledBack { still_down })
    }
}

/// Load the snapshot the journal was built against.
fn load_snapshot(journal: &Journal) -> Result<plan::Snapshot> {
    let snapshot_ref = journal
        .snapshot_ref
        .as_deref()
        .context("journal has no snapshot_ref; cannot recover service state")?;
    plan::Snapshot::load(Path::new(snapshot_ref))
}

/// Past the commit point: the new binaries are good. Restart services into
/// them, prune backups, finish. Returns the components still down.
fn roll_forward(journal: &mut Journal, snapshot: &plan::Snapshot) -> Result<Vec<String>> {
    let still_down = restore::restore(snapshot); // INV-1: bring services back up
    journal.transition(
        UpdateState::Restored,
        &restore::event("recover.roll_forward", &still_down),
    )?;
    orchestrate::prune_all(journal);
    journal.transition(UpdateState::Done, "recover.done")?;
    journal.archive()?;
    Ok(still_down)
}

/// Before the commit point: restore the old binaries, then restart
/// services so nothing is left down (INV-1). Returns the components still
/// down.
fn roll_back(journal: &mut Journal, snapshot: &plan::Snapshot) -> Result<Vec<String>> {
    orchestrate::rollback_all(journal)?;
    let still_down = restore::restore(snapshot); // INV-1
    journal.transition(
        UpdateState::Aborted,
        &restore::event("recover.roll_back", &still_down),
    )?;
    journal.archive()?;
    Ok(still_down)
}

/// End a run whose apply failed with `cause`: restart the services it stopped
/// (INV-1) and, when the original binaries are in place, close the journal.
///
/// A run that could not roll back keeps its journal: it is what the next
/// recovery works from. Returns `cause` with whatever else went wrong.
pub(crate) fn abort(
    journal: &mut Journal,
    snapshot: &plan::Snapshot,
    cause: anyhow::Error,
) -> anyhow::Error {
    let still_down = restore::restore(snapshot);
    let mut error = cause;
    if !still_down.is_empty() {
        error = error.context(format!(
            "components failed to restart: {}",
            still_down.join(", ")
        ));
    }
    if !journal.state.install_is_original() {
        return error.context(
            "the update failed and is not rolled back yet; run `uffs --update recover` to finish",
        );
    }
    let closed = journal
        .transition(
            UpdateState::Aborted,
            &restore::event("apply.aborted", &still_down),
        )
        .and_then(|()| journal.archive());
    match closed {
        Ok(()) => error,
        Err(err) => error.context(format!("closing the journal: {err:#}")),
    }
}

#[cfg(test)]
#[path = "recover_tests.rs"]
mod tests;
