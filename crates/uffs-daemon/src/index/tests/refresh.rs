// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The `refresh` RPC's work in [`super::IndexManager`]: which drives are
//! read again, what is swapped in, and what the report says afterwards.
//!
//! Every test injects its reloader through `with_lifecycle_hooks_for_test`,
//! so nothing here reads a volume or a capture file, and nothing writes the
//! machine's cache directory. What the production reloader does with a
//! request is tested beside it, in `crate::cache::drive_reloader`.

use alloc::sync::Arc;
use std::sync::Mutex;

use uffs_client::protocol::response::{DaemonStatus, RefreshReport};
use uffs_core::compact::{DriveCompactIndex, LoadTiming};
use uffs_mft::platform::DriveLetter;

use super::{IndexManager, build_test_drive, build_test_drive_d};
use crate::cache::ShardState;
use crate::cache::drive_reloader::{DriveReloader, ReloadRequest};
use crate::events::{DaemonEvent, EventReceiver};
use crate::index::constructors::LifecycleHooks;
use crate::index::refresh::RefreshRefusal;

/// What the reloader was asked: the drive, and whether to leave the caches.
type Asked = (DriveLetter, bool);

/// A load that took no time, for reloaders that answer from memory.
const NO_TIMING: LoadTiming = LoadTiming {
    cache: 0,
    mft: 0,
    compact: 0,
    trigram: 0,
};

/// The index a source "now holds" for `letter`: the two-record body of
/// [`build_test_drive_d`] under that letter. Drive C starts with the larger
/// body of [`build_test_drive`], so a swap shows in the record count.
fn changed_source(letter: DriveLetter) -> DriveCompactIndex {
    let mut body = build_test_drive_d();
    body.letter = letter;
    body
}

/// Answers every request with [`changed_source`], except for the letters
/// in `unreadable`, and remembers what it was asked.
#[derive(Default)]
struct ScriptedReloader {
    /// Letters whose source cannot be read.
    unreadable: Vec<DriveLetter>,
    /// Every request, in order.
    asked: Mutex<Vec<Asked>>,
}

impl ScriptedReloader {
    /// Everything asked so far.
    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("asked lock").clone()
    }
}

impl DriveReloader for ScriptedReloader {
    fn reload(&self, request: &ReloadRequest) -> anyhow::Result<(DriveCompactIndex, LoadTiming)> {
        self.asked
            .lock()
            .map_err(|poisoned| anyhow::anyhow!("the list of requests is poisoned: {poisoned}"))?
            .push((request.letter, request.no_cache));
        if self.unreadable.contains(&request.letter) {
            anyhow::bail!("the source of {} cannot be read", request.letter);
        }
        Ok((changed_source(request.letter), NO_TIMING))
    }
}

/// Says when a reload has begun, then waits to be released, so a test can
/// act while the source is "being read".
struct GatedReloader {
    /// Told once per reload, as it begins.
    entered: tokio::sync::mpsc::UnboundedSender<()>,
    /// The reload returns when this yields.
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl DriveReloader for GatedReloader {
    fn reload(&self, request: &ReloadRequest) -> anyhow::Result<(DriveCompactIndex, LoadTiming)> {
        self.entered
            .send(())
            .map_err(|closed| anyhow::anyhow!("the test stopped listening: {closed}"))?;
        self.release
            .lock()
            .map_err(|poisoned| anyhow::anyhow!("the release is poisoned: {poisoned}"))?
            .recv()
            .map_err(|closed| anyhow::anyhow!("the test never released the reload: {closed}"))?;
        Ok((changed_source(request.letter), NO_TIMING))
    }
}

/// A ready manager holding drive C, with `reloader` as its source of fresh
/// indexes, plus the receiving end of its events.
async fn ready_manager(reloader: Arc<dyn DriveReloader>) -> (Arc<IndexManager>, EventReceiver) {
    let (tx, rx) = crate::events::event_channel();
    let hooks = LifecycleHooks {
        drive_reloader: reloader,
        ..LifecycleHooks::production()
    };
    let mgr = IndexManager::with_lifecycle_hooks_for_test(
        None,
        tx,
        hooks,
        Arc::new(crate::config::Config::default()),
    );
    mgr.add_drive(build_test_drive()).await;
    mgr.set_ready().await;
    (Arc::new(mgr), rx)
}

/// Run one refresh of `drives` to its end.
async fn refresh(mgr: &IndexManager, drives: &[DriveLetter]) -> RefreshReport {
    let permit = mgr
        .begin_refresh()
        .await
        .expect("no refresh is running and the index is ready");
    mgr.refresh(drives, permit).await
}

/// Records the daemon holds in memory for `letter`, if it holds any.
async fn records_in_memory(mgr: &IndexManager, letter: DriveLetter) -> Option<usize> {
    mgr.status(0)
        .await
        .drive_memory
        .iter()
        .find(|drive| drive.drive == letter)
        .map(|drive| drive.records)
}

/// What a report says happened, by drive: reloaded, skipped, failed.
fn by_drive(report: &RefreshReport) -> [Vec<DriveLetter>; 3] {
    [
        report.reloaded.clone(),
        report.skipped.clone(),
        report.failed.iter().map(|failure| failure.drive).collect(),
    ]
}

/// The count `RefreshComplete` carried, from the events sent so far.
fn drives_refreshed_event(events: &mut EventReceiver) -> Option<usize> {
    let mut seen = None;
    while let Ok(event) = events.try_recv() {
        if let DaemonEvent::RefreshComplete { drives_refreshed } = event {
            seen = Some(drives_refreshed);
        }
    }
    seen
}

/// The point of a refresh: afterwards the daemon holds what the source
/// holds now, and says which drives it read.
#[tokio::test]
async fn a_refresh_swaps_in_what_the_source_now_holds() {
    let reloader = Arc::new(ScriptedReloader::default());
    let (mgr, mut events) = ready_manager(Arc::clone(&reloader) as Arc<dyn DriveReloader>).await;
    let before = records_in_memory(&mgr, DriveLetter::C).await;
    let expected = changed_source(DriveLetter::C).records.len();
    assert_ne!(before, Some(expected), "the two bodies must differ in size");

    let report = refresh(&mgr, &[]).await;

    assert_eq!(by_drive(&report), [vec![DriveLetter::C], vec![], vec![]]);
    assert_eq!(
        records_in_memory(&mgr, DriveLetter::C).await,
        Some(expected)
    );
    assert_eq!(reloader.asked(), vec![(DriveLetter::C, false)]);
    assert_eq!(drives_refreshed_event(&mut events), Some(1));

    let status = mgr.status(0).await;
    assert_eq!(status.status, DaemonStatus::Ready);
    assert_eq!(status.last_refresh, Some(report));
}

/// A drive whose source cannot be read keeps its index, the refresh still
/// ends, and the report names the drive and the reason. The completion
/// event counts the drives reloaded, not the drives asked for.
#[tokio::test]
async fn a_failed_reload_keeps_the_index_and_is_reported() {
    let reloader = Arc::new(ScriptedReloader {
        unreadable: vec![DriveLetter::C],
        ..ScriptedReloader::default()
    });
    let (mgr, mut events) = ready_manager(reloader).await;
    let before = records_in_memory(&mgr, DriveLetter::C).await;

    let report = refresh(&mgr, &[]).await;

    assert_eq!(by_drive(&report), [vec![], vec![], vec![DriveLetter::C]]);
    let [failure] = report.failed.as_slice() else {
        panic!("exactly one failure expected: {:?}", report.failed);
    };
    assert_eq!(failure.drive, DriveLetter::C);
    assert!(
        failure.reason.contains("cannot be read"),
        "the reason is the reloader's: {}",
        failure.reason
    );
    assert_eq!(records_in_memory(&mgr, DriveLetter::C).await, before);
    assert_eq!(drives_refreshed_event(&mut events), Some(0));
    assert_eq!(mgr.status(0).await.status, DaemonStatus::Ready);
}

/// A parked drive is not read: it has no body to replace, and warming it
/// would undo the tiering that parked it. The report says it was skipped.
#[tokio::test]
async fn a_parked_drive_is_skipped_and_stays_parked() {
    let reloader = Arc::new(ScriptedReloader::default());
    let (mgr, _events) = ready_manager(Arc::clone(&reloader) as Arc<dyn DriveReloader>).await;
    mgr.add_drive(build_test_drive_d()).await;
    assert!(
        mgr.demote_letter_for_test(DriveLetter::D, ShardState::Parked)
            .await
    );

    let report = refresh(&mgr, &[]).await;

    assert_eq!(report.reloaded, vec![DriveLetter::C]);
    assert_eq!(report.skipped, vec![DriveLetter::D]);
    assert_eq!(reloader.asked(), vec![(DriveLetter::C, false)]);
    assert!(
        mgr.shard_states_for_test()
            .await
            .contains(&(DriveLetter::D, ShardState::Parked))
    );

    // Naming it does not change that.
    let named = refresh(&mgr, &[DriveLetter::D]).await;
    assert_eq!(by_drive(&named), [vec![], vec![DriveLetter::D], vec![]]);
}

/// A letter the daemon holds no drive for is an answer, not a log line.
#[tokio::test]
async fn a_drive_the_daemon_does_not_hold_is_reported() {
    let reloader = Arc::new(ScriptedReloader::default());
    let (mgr, _events) = ready_manager(Arc::clone(&reloader) as Arc<dyn DriveReloader>).await;

    let report = refresh(&mgr, &[DriveLetter::Z, DriveLetter::C, DriveLetter::C]).await;

    assert_eq!(
        report.reloaded,
        vec![DriveLetter::C],
        "asked twice, read once"
    );
    let [failure] = report.failed.as_slice() else {
        panic!("exactly one failure expected: {:?}", report.failed);
    };
    assert_eq!(failure.drive, DriveLetter::Z);
    assert!(failure.reason.contains("holds no drive"));
}

/// The drive's counters belong to the drive, not to the body that was
/// replaced: a refresh keeps them.
#[tokio::test]
async fn a_refresh_keeps_the_counters_of_the_drive() {
    let (mgr, _events) = ready_manager(Arc::new(ScriptedReloader::default())).await;
    mgr.record_search_dispatch().await;
    mgr.record_search_dispatch().await;
    let before = mgr.shard_query_totals_for_test().await;
    assert_eq!(before, vec![(DriveLetter::C, 2)]);

    let report = refresh(&mgr, &[]).await;

    assert_eq!(report.reloaded, vec![DriveLetter::C]);
    assert_eq!(mgr.shard_query_totals_for_test().await, before);
}

/// A `--no-cache` daemon leaves the caches alone on a refresh as well.
#[tokio::test]
async fn the_reload_is_told_to_leave_the_caches_of_a_no_cache_daemon() {
    let reloader = Arc::new(ScriptedReloader::default());
    let (mgr, _events) = ready_manager(Arc::clone(&reloader) as Arc<dyn DriveReloader>).await;
    mgr.set_reload_no_cache(true);

    let report = refresh(&mgr, &[]).await;

    assert_eq!(report.reloaded, vec![DriveLetter::C]);
    assert_eq!(reloader.asked(), vec![(DriveLetter::C, true)]);
}

/// While a source is being read the status names the drives, a second
/// refresh is refused, and a drive that is parked meanwhile is not brought
/// back by the swap.
#[tokio::test]
async fn a_drive_parked_during_its_reload_is_not_brought_back() {
    let (entered_tx, mut entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (mgr, _events) = ready_manager(Arc::new(GatedReloader {
        entered: entered_tx,
        release: Mutex::new(release_rx),
    }))
    .await;

    let permit = mgr.begin_refresh().await.expect("the first refresh starts");
    let refreshing = Arc::clone(&mgr);
    let running = tokio::spawn(async move { refreshing.refresh(&[], permit).await });
    entered_rx.recv().await.expect("the reload began");

    assert_eq!(
        mgr.status(0).await.status,
        DaemonStatus::Refreshing {
            drives: vec![DriveLetter::C]
        },
        "the status says what is being refreshed"
    );
    assert_eq!(
        mgr.begin_refresh().await.err(),
        Some(RefreshRefusal::AlreadyRunning)
    );
    assert!(
        mgr.demote_letter_for_test(DriveLetter::C, ShardState::Parked)
            .await
    );

    release_tx.send(()).expect("the reload is waiting");
    let report = running.await.expect("the refresh task ends");

    assert_eq!(by_drive(&report), [vec![], vec![DriveLetter::C], vec![]]);
    assert_eq!(mgr.shard_states_for_test().await, vec![(
        DriveLetter::C,
        ShardState::Parked
    )]);
    assert!(
        mgr.begin_refresh().await.is_ok(),
        "a finished refresh gives its permit back"
    );
}

/// The body the daemon holds for `letter`, if it holds one in memory.
async fn body_in_memory(mgr: &IndexManager, letter: DriveLetter) -> Option<Arc<DriveCompactIndex>> {
    let registry = Arc::clone(&*mgr.index.read().await);
    registry
        .iter()
        .find(|shard| shard.drive == letter)
        .and_then(|shard| shard.body())
}

/// A new file under the root, as the journal loop reports one.
fn a_created_file() -> Vec<uffs_mft::usn::FileChange> {
    vec![uffs_mft::usn::FileChange {
        frs: 777_u64.into(),
        parent_frs: 5_u64.into(),
        filename: "made-during-the-reload.txt".to_owned(),
        created: true,
        ..uffs_mft::usn::FileChange::default()
    }]
}

/// The journal loop goes on delivering changes while a drive's source is
/// read again. One that is applied to the old body is thrown away with it,
/// and the read may already have passed the record it was for; so it waits
/// for the reload and lands on the reloaded body.
#[tokio::test]
async fn a_journal_change_during_a_reload_lands_on_the_reloaded_body() {
    // What each body looks like with the change applied: the two differ,
    // so the assertion below can tell which body the change landed on.
    let mut reloaded_then_changed = changed_source(DriveLetter::C);
    let reloaded_stats =
        uffs_core::compact_loader::apply_usn_patch(&mut reloaded_then_changed, &a_created_file());
    assert_eq!(reloaded_stats.created, 1, "the fixture change must apply");
    let mut old_then_changed = build_test_drive();
    let old_stats =
        uffs_core::compact_loader::apply_usn_patch(&mut old_then_changed, &a_created_file());
    assert_eq!(old_stats.created, 1, "the fixture change must apply");
    assert_ne!(
        reloaded_then_changed.records.len(),
        old_then_changed.records.len(),
        "the two bodies must differ in size"
    );

    let (entered_tx, mut entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (mgr, _events) = ready_manager(Arc::new(GatedReloader {
        entered: entered_tx,
        release: Mutex::new(release_rx),
    }))
    .await;

    let permit = mgr.begin_refresh().await.expect("the refresh starts");
    let refreshing = Arc::clone(&mgr);
    let running = tokio::spawn(async move { refreshing.refresh(&[], permit).await });
    entered_rx.recv().await.expect("the reload began");

    // The source is being read. The journal loop delivers a new file.
    let applying = Arc::clone(&mgr);
    let mut applied = tokio::spawn(async move {
        applying
            .handle_journal_apply(DriveLetter::C, "test", a_created_file())
            .await
    });
    assert!(
        tokio::time::timeout(core::time::Duration::from_millis(100), &mut applied)
            .await
            .is_err(),
        "the change must wait for the reload, not patch the body that is about to be replaced"
    );

    release_tx.send(()).expect("the reload is waiting");
    let report = running.await.expect("the refresh task ends");
    assert_eq!(by_drive(&report), [vec![DriveLetter::C], vec![], vec![]]);
    assert!(
        applied.await.expect("the apply task ends"),
        "the change is applied once the reload is in"
    );

    let body = body_in_memory(&mgr, DriveLetter::C)
        .await
        .expect("drive C is in memory");
    assert_eq!(
        body.records.len(),
        reloaded_then_changed.records.len(),
        "the drive holds the reloaded body with the change on it"
    );
    assert!(
        body.delta.is_some(),
        "the change is on the body the drive holds"
    );
}

/// A refresh that is not started is refused with an error code clients
/// already show to their user: a busy code while one runs, the not-ready
/// code during the first load.
#[test]
fn a_refusal_carries_an_error_code() {
    assert_eq!(
        RefreshRefusal::AlreadyRunning.code(),
        uffs_client::protocol::ERR_REFRESH_BUSY
    );
    assert_eq!(
        RefreshRefusal::StillLoading.code(),
        uffs_client::protocol::ERR_NOT_READY
    );
    assert_ne!(
        uffs_client::protocol::ERR_REFRESH_BUSY,
        uffs_client::protocol::ERR_NOT_READY
    );
}

/// Until the first load is over there is nothing to refresh, and saying
/// "ready" after reloading the drives that happen to be in would be false.
#[tokio::test]
async fn a_refresh_is_refused_while_the_index_is_loading() {
    let (tx, _rx) = crate::events::event_channel();
    let mgr = IndexManager::new(None, tx, Arc::new(crate::config::Config::default()));
    mgr.add_drive(build_test_drive()).await;

    assert_eq!(
        mgr.begin_refresh().await.err(),
        Some(RefreshRefusal::StillLoading)
    );
    assert!(mgr.last_refresh().is_none());
}

/// The report reaches a client as part of the status, and a status from a
/// daemon that predates the report still reads.
#[tokio::test]
async fn the_report_travels_with_the_status() {
    let (mgr, _events) = ready_manager(Arc::new(ScriptedReloader::default())).await;
    let report = refresh(&mgr, &[DriveLetter::C, DriveLetter::Z]).await;

    let wire = serde_json::to_value(mgr.status(0).await).expect("status serialises");
    let back: uffs_client::protocol::response::StatusResponse =
        serde_json::from_value(wire.clone()).expect("status reads back");
    assert_eq!(back.last_refresh, Some(report));

    let mut older = wire;
    older
        .as_object_mut()
        .expect("a status is an object")
        .remove("last_refresh");
    let from_older: uffs_client::protocol::response::StatusResponse =
        serde_json::from_value(older).expect("a status without the report reads");
    assert!(from_older.last_refresh.is_none());
}
