// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Drive-refresh path for [`IndexManager`].
//!
//! On a `refresh` RPC the daemon reads the source of each requested drive
//! again (the live MFT on Windows, the capture file elsewhere) and swaps
//! the new index in. It serves no cache while doing so: the index a cache
//! would give is the one the daemon already holds, journal changes
//! included, so a refresh that answered from it would cost a rebuild and
//! change nothing.
//!
//! Only drives held in memory (`Warm` / `Hot`) are read again. A parked or
//! cold drive has no body to replace, and warming it for a refresh would
//! undo the memory tiering that parked it; it is brought up to date from
//! the journal when a search next needs it. The swap keeps the drive's
//! counters and refuses a drive that was parked or forgotten while its
//! source was being read, exactly as the journal path's swap does.
//!
//! While a drive's source is read, nothing else may replace that drive's
//! body: see [`IndexManager::begin_body_write`]. Changes the
//! journal loop collects in that time are applied to the new body once it
//! is in place.
//!
//! The drives are read one after another. A refresh is something a person
//! asks for, each read is bounded by one MFT pass and one index build, and
//! a serial loop keeps the `RefreshStarted` / `RefreshComplete` pair tight
//! around a single action.
//!
//! The RPC answers as soon as the work is queued, so the outcome is kept
//! as a [`RefreshReport`] and served with the daemon's status.
//!
//! One refresh runs at a time, and none while the index is still loading:
//! see [`IndexManager::begin_refresh`].

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

use uffs_client::protocol::response::{DaemonStatus, RefreshFailure, RefreshReport};
use uffs_core::compact::{DriveCompactIndex, IndexSource, LoadTiming};
use uffs_mft::platform::DriveLetter;

use super::{IndexManager, release_allocator_pages};
use crate::cache::drive_reloader::ReloadRequest;
use crate::events::DaemonEvent;

/// The right to run the one refresh that may be in flight.
///
/// Held for the length of [`IndexManager::refresh`]; dropping it, on any
/// path out, lets the next refresh start.
#[derive(Debug)]
pub(crate) struct RefreshPermit {
    /// The manager's "a refresh is running" flag.
    running: Arc<AtomicBool>,
}

impl Drop for RefreshPermit {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

/// Why a refresh was not started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshRefusal {
    /// Another refresh has not finished.
    AlreadyRunning,
    /// The daemon has not finished its first load.
    StillLoading,
}

impl RefreshRefusal {
    /// The JSON-RPC error code a client is refused with.
    pub(crate) const fn code(self) -> i32 {
        match self {
            Self::AlreadyRunning => uffs_client::protocol::ERR_REFRESH_BUSY,
            Self::StillLoading => uffs_client::protocol::ERR_NOT_READY,
        }
    }
}

impl core::fmt::Display for RefreshRefusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::AlreadyRunning => "a refresh is already running",
            Self::StillLoading => "the index is still loading; there is nothing to refresh yet",
        })
    }
}

/// What a refresh will do with each drive it was asked about.
struct RefreshPlan {
    /// Drives held in memory, with the source each was built from.
    reload: Vec<(DriveLetter, IndexSource)>,
    /// Drives the daemon holds parked or cold.
    skipped: Vec<DriveLetter>,
    /// Letters the daemon holds no drive for.
    unknown: Vec<DriveLetter>,
}

/// How one drive's reload ended.
enum ReloadOutcome {
    /// Read again and swapped in.
    Reloaded,
    /// Read again, but the drive left memory meanwhile: nothing swapped.
    LeftMemory,
    /// Not reloaded; the drive keeps the index it had.
    Failed(String),
}

impl IndexManager {
    /// Tell refreshes whether the daemon runs `--no-cache`, in which case
    /// they read each source again but leave the on-disk caches alone.
    /// Called once at startup, before the first client can connect.
    pub(crate) fn set_reload_no_cache(&self, no_cache: bool) {
        self.reload_no_cache.store(no_cache, Ordering::Relaxed);
    }

    /// Claim the one refresh that may run at a time.
    ///
    /// # Errors
    ///
    /// [`RefreshRefusal::StillLoading`] while the first load runs: a
    /// refresh then would reload the drives that happen to be in already
    /// and declare the daemon ready with the rest still to come.
    /// [`RefreshRefusal::AlreadyRunning`] while another refresh holds the
    /// permit: two at once would each set the status back to ready when
    /// it finished, the first one while the second still ran.
    pub(crate) async fn begin_refresh(&self) -> Result<RefreshPermit, RefreshRefusal> {
        if matches!(*self.status.read().await, DaemonStatus::Loading { .. }) {
            return Err(RefreshRefusal::StillLoading);
        }
        self.refresh_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_already_running| RefreshRefusal::AlreadyRunning)?;
        Ok(RefreshPermit {
            running: Arc::clone(&self.refresh_running),
        })
    }

    /// Read the given drives again (every drive, if `drives` is empty) and
    /// swap in what their sources hold now.
    ///
    /// Returns the report it also keeps for [`IndexManager::status`].
    pub(crate) async fn refresh(
        &self,
        drives: &[DriveLetter],
        permit: RefreshPermit,
    ) -> RefreshReport {
        let plan = self.plan_refresh(drives).await;
        let reloading: Vec<DriveLetter> = plan
            .reload
            .iter()
            .map(|(letter, _source)| *letter)
            .collect();

        self.events.emit(DaemonEvent::RefreshStarted {
            drives: reloading.clone(),
        });
        *self.status.write().await = DaemonStatus::Refreshing { drives: reloading };

        let mut report = RefreshReport {
            skipped: plan.skipped,
            failed: plan
                .unknown
                .into_iter()
                .map(|drive| RefreshFailure {
                    drive,
                    reason: "the daemon holds no drive with this letter".to_owned(),
                })
                .collect(),
            ..RefreshReport::default()
        };

        for (letter, source) in plan.reload {
            match self.reload_one_drive(letter, source).await {
                ReloadOutcome::Reloaded => report.reloaded.push(letter),
                ReloadOutcome::LeftMemory => report.skipped.push(letter),
                ReloadOutcome::Failed(reason) => report.failed.push(RefreshFailure {
                    drive: letter,
                    reason,
                }),
            }
            // Reclaim what the replaced index and the MftIndex it was
            // built from freed, drive by drive, so a long list does not
            // pile up freed-but-committed pages.
            release_allocator_pages();
        }

        report.skipped.sort_unstable();
        report.failed.sort_unstable_by_key(|failure| failure.drive);
        report.finished_unix_ms = crate::cache::unix_now_ms();
        self.store_last_refresh(report.clone());

        self.set_ready().await;
        self.events.emit(DaemonEvent::RefreshComplete {
            drives_refreshed: report.reloaded.len(),
        });
        drop(permit);
        report
    }

    /// The outcome of the last refresh that finished, if any has.
    pub(crate) fn last_refresh(&self) -> Option<RefreshReport> {
        self.last_refresh
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Keep `report` for [`Self::last_refresh`].
    fn store_last_refresh(&self, report: RefreshReport) {
        *self
            .last_refresh
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(report);
    }

    /// Sort the requested letters into what will be read again, what is
    /// not in memory, and what the daemon does not hold at all.
    async fn plan_refresh(&self, drives: &[DriveLetter]) -> RefreshPlan {
        let registry = Arc::clone(&*self.index.read().await);
        let mut wanted: Vec<DriveLetter> = if drives.is_empty() {
            registry.loaded_letters()
        } else {
            drives.to_vec()
        };
        wanted.sort_unstable();
        wanted.dedup();

        let mut plan = RefreshPlan {
            reload: Vec::with_capacity(wanted.len()),
            skipped: Vec::new(),
            unknown: Vec::new(),
        };
        for letter in wanted {
            match registry.iter().find(|shard| shard.drive == letter) {
                None => plan.unknown.push(letter),
                Some(shard) => match shard.body() {
                    Some(body) => plan.reload.push((letter, body.source.clone())),
                    None => plan.skipped.push(letter),
                },
            }
        }
        plan
    }

    /// Read one drive's source again on the blocking pool and swap the
    /// result in. Holds no registry lock across the read.
    ///
    /// Holds the body-writer permit from before the read until after the
    /// swap. The journal loop keeps collecting changes meanwhile, and they
    /// wait in the applier's queue: applied to the old body during the
    /// read, a change the read had already passed would be thrown away
    /// with that body; applied after the swap, it lands on the new one.
    async fn reload_one_drive(&self, letter: DriveLetter, source: IndexSource) -> ReloadOutcome {
        let _writing = self.begin_body_write().await;
        let request = ReloadRequest {
            letter,
            source,
            device_path: self.device_paths.read().await.get(&letter).cloned(),
            no_cache: self.reload_no_cache.load(Ordering::Relaxed),
        };
        let reloader = Arc::clone(&self.drive_reloader);
        let joined = tokio::task::spawn_blocking(move || reloader.reload(&request)).await;

        match joined {
            Ok(Ok((new_drive, timing))) => {
                if self.swap_reloaded_body(letter, new_drive, &timing).await {
                    ReloadOutcome::Reloaded
                } else {
                    ReloadOutcome::LeftMemory
                }
            }
            Ok(Err(reload_err)) => {
                tracing::error!(drive = %letter, error = %reload_err, "Failed to refresh drive");
                ReloadOutcome::Failed(format!("{reload_err:#}"))
            }
            Err(join_err) => {
                tracing::error!(drive = %letter, error = %join_err, "Task panicked during refresh");
                ReloadOutcome::Failed(format!("the reload stopped before it finished: {join_err}"))
            }
        }
    }

    /// Put a reloaded body in the place of the one the drive holds.
    ///
    /// Returns `false`, changing nothing, when the drive is no longer in
    /// memory: parked, made cold or forgotten while its source was read.
    /// Bringing it back here would overrule whatever removed it.
    ///
    /// The drive keeps its counters. Its idle clock starts again, so the
    /// demote controller does not park a drive the moment someone has
    /// asked for it to be read afresh.
    async fn swap_reloaded_body(
        &self,
        letter: DriveLetter,
        new_drive: DriveCompactIndex,
        timing: &LoadTiming,
    ) -> bool {
        let records = new_drive.records.len();
        let mut guard = self.index.write().await;
        let Some(new_registry) = guard.replace_warm_body(letter, Arc::new(new_drive)) else {
            drop(guard);
            tracing::info!(
                drive = %letter,
                "Drive left memory while it was being refreshed; nothing swapped"
            );
            return false;
        };
        if let Some(shard) = new_registry.iter().find(|shard| shard.drive == letter) {
            shard.stats.mark_loaded_at(crate::cache::unix_now_ms());
        }
        *guard = Arc::new(new_registry);
        drop(guard);
        self.bump_index_version();

        tracing::info!(
            drive = %letter,
            records,
            mft_ms = timing.mft,
            compact_ms = timing.compact,
            trigram_ms = timing.trigram,
            "Drive refreshed"
        );
        self.events.emit(DaemonEvent::DriveRefreshed {
            drive: letter,
            records,
            mft_ms: timing.mft,
            compact_ms: timing.compact,
            trigram_ms: timing.trigram,
        });
        true
    }
}
