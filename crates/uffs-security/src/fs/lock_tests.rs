// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for [`FileLock`] and [`with_file_lock`].
//!
//! Two handles on one lock file contend even inside a single process (both
//! `flock` and `LockFileEx` lock per open handle), so mutual exclusion is
//! exercised here without a second process.
//!
//! Timing rule for every test in this file: an acquire that is expected to
//! fail uses a short, non-zero timeout; an acquire that is expected to
//! succeed is never contended for longer than [`HOLD`]. No test waits on a
//! lock that nothing will release, and no assertion depends on how fast
//! the machine is: durations are only ever checked from below, and "who was
//! first" is decided by comparing instants.

use core::time::Duration;
use std::path::PathBuf;
use std::time::Instant;

use super::*;

/// How long a holder keeps the lock before releasing it to a waiter.
const HOLD: Duration = Duration::from_millis(300);

/// Timeout of an acquire that is expected to time out.
const REFUSED_AFTER: Duration = Duration::from_millis(200);

/// Timeout of an acquire that is expected to succeed.
const PATIENT: Duration = Duration::from_secs(20);

/// The lock-file path the tests use inside `dir`.
fn lock_path_in(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("cache.lock")
}

/// Try to take the lock and require the attempt to time out; returns the
/// error and how long the attempt took.
fn refused(lock_path: &Path, kind: LockKind) -> (io::Error, Duration) {
    let started = Instant::now();
    let outcome = FileLock::acquire(lock_path, kind, REFUSED_AFTER);
    let waited = started.elapsed();
    let err = outcome
        .err()
        .expect("the lock is held elsewhere: this acquire must fail");
    (err, waited)
}

#[test]
fn exclusive_lock_excludes_a_second_acquirer_until_released() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    let held = FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap();

    let (err, waited) = refused(&lock_path, LockKind::Exclusive);
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(
        waited >= REFUSED_AFTER,
        "the acquirer must keep retrying for the whole timeout, gave up after {waited:?}"
    );
    let message = err.to_string();
    assert!(message.contains("Exclusive"), "{message}");
    assert!(
        message.contains(&lock_path.display().to_string()),
        "{message}"
    );

    drop(held);
    let again = FileLock::acquire(&lock_path, LockKind::Exclusive, REFUSED_AFTER)
        .expect("a released lock is free at once: dropping the guard releases it");
    drop(again);
}

#[test]
fn waiter_gets_the_lock_once_the_holder_releases() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder_path = lock_path.clone();
    let holder = std::thread::spawn(move || {
        let guard = FileLock::acquire(&holder_path, LockKind::Exclusive, PATIENT).unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(HOLD);
        // Read while the lock is still held: nobody else can have it before
        // this instant.
        let still_held_at = Instant::now();
        drop(guard);
        still_held_at
    });
    locked_rx.recv().unwrap();

    let outcome = FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT);
    let acquired_at = Instant::now();
    let still_held_at = holder.join().unwrap();

    let guard = outcome.expect("the waiter must outlast the holder, not give up early");
    assert!(
        acquired_at >= still_held_at,
        "the waiter got in while the holder still had the lock"
    );
    drop(guard);
}

#[test]
fn shared_locks_coexist_and_exclude_a_writer() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    let reader_a = FileLock::acquire(&lock_path, LockKind::Shared, PATIENT).unwrap();
    let reader_b = FileLock::acquire(&lock_path, LockKind::Shared, PATIENT).unwrap();

    let (err, _) = refused(&lock_path, LockKind::Exclusive);
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(err.to_string().contains("Exclusive"), "{err}");

    drop(reader_a);
    let (still_err, _) = refused(&lock_path, LockKind::Exclusive);
    assert_eq!(
        still_err.kind(),
        io::ErrorKind::TimedOut,
        "one remaining reader still excludes the writer"
    );

    drop(reader_b);
    drop(FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap());
}

#[test]
fn exclusive_lock_excludes_a_reader() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    let writer = FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap();

    let (err, waited) = refused(&lock_path, LockKind::Shared);
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(waited >= REFUSED_AFTER, "gave up after {waited:?}");
    assert!(err.to_string().contains("Shared"), "{err}");

    drop(writer);
    drop(FileLock::acquire(&lock_path, LockKind::Shared, PATIENT).unwrap());
}

#[test]
fn acquire_creates_the_lock_file_and_keeps_existing_content() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    assert!(!lock_path.exists());
    drop(FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap());
    assert!(lock_path.is_file(), "the lock file is created on demand");

    std::fs::write(&lock_path, b"owner note").unwrap();
    drop(FileLock::acquire(&lock_path, LockKind::Shared, PATIENT).unwrap());
    assert_eq!(
        std::fs::read(&lock_path).unwrap(),
        b"owner note",
        "taking the lock must not truncate the file"
    );
}

#[test]
fn acquire_reports_an_unopenable_lock_path_as_itself() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = dir.path().join("no-such-dir").join("cache.lock");
    let err = FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT)
        .err()
        .expect("the parent directory does not exist");
    assert_eq!(
        err.kind(),
        io::ErrorKind::NotFound,
        "an open failure is not a timeout"
    );
}

#[test]
fn with_file_lock_holds_the_lock_while_the_closure_runs() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);

    let value = with_file_lock(&lock_path, LockKind::Exclusive, PATIENT, || {
        let (err, _) = refused(&lock_path, LockKind::Exclusive);
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        Ok(42_u32)
    })
    .unwrap();

    assert_eq!(value, 42, "the closure's value is returned");
    drop(FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap());
}

#[test]
fn with_file_lock_returns_the_closure_error_and_releases_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);

    let err = with_file_lock(&lock_path, LockKind::Exclusive, PATIENT, || {
        Err::<(), _>(io::Error::from(io::ErrorKind::InvalidData))
    })
    .expect_err("the closure failed");

    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    drop(FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap());
}

#[test]
fn with_file_lock_does_not_run_the_closure_without_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let lock_path = lock_path_in(&dir);
    let held = FileLock::acquire(&lock_path, LockKind::Exclusive, PATIENT).unwrap();

    let mut ran = false;
    let err = with_file_lock(&lock_path, LockKind::Exclusive, REFUSED_AFTER, || {
        ran = true;
        Ok(())
    })
    .expect_err("the lock is held");

    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    assert!(!ran, "the closure must not run without the lock");
    drop(held);
}
