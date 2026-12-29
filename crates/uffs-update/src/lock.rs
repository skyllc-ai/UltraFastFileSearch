// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The updater lock (design §19.11): one process at a time applies or
//! recovers an update.
//!
//! It is an OS file lock on `update.lock` beside the journal, so the OS
//! releases it the moment its holder exits, crashes or is killed. Holding it
//! is the proof that no other updater is alive; no PID is involved, so a
//! recycled PID cannot pose as a live owner.

use std::fs::{File, TryLockError};
use std::path::Path;

use anyhow::{Context as _, Result};

/// Lock file name, beside the journal.
const LOCK_FILE: &str = "update.lock";

/// Run `work` while holding the updater lock of the directory `journal_path`
/// lives in. `None` when another updater holds it; `work` then did not run.
///
/// # Errors
///
/// The lock file cannot be created, locked or unlocked, or `work` fails.
pub(crate) fn with_update_lock<T>(
    journal_path: &Path,
    work: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    let path = journal_path.with_file_name(LOCK_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(err)) => {
            return Err(err).with_context(|| format!("locking {}", path.display()));
        }
    }
    let outcome = work()?;
    file.unlock()
        .with_context(|| format!("unlocking {}", path.display()))?;
    Ok(Some(outcome))
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::with_update_lock;

    #[test]
    fn the_lock_excludes_a_second_holder_and_is_free_afterwards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = dir.path().join("journal.json");
        let inner = with_update_lock(&journal, || with_update_lock(&journal, || Ok(())))
            .expect("outer lock");
        assert_eq!(inner, Some(None), "a second holder must be refused");
        let again = with_update_lock(&journal, || Ok(())).expect("relock");
        assert_eq!(again, Some(()), "the lock is free once its holder is done");
    }

    #[test]
    fn failed_work_releases_the_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let journal = dir.path().join("journal.json");
        with_update_lock(&journal, || -> anyhow::Result<()> { bail!("work failed") })
            .expect_err("the failure of the work is the caller's");
        let again = with_update_lock(&journal, || Ok(())).expect("relock");
        assert_eq!(again, Some(()));
    }
}
