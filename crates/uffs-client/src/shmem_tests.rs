// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Unit + integration tests for [`super`] — round-trip coverage of
//! the binary shmem transport (rows mode + paths-blob mode) and the
//! header / record layout invariants.
//!
//! Lifted out of `shmem.rs` to keep that file under the 800-line
//! policy ceiling.  Re-attached to `shmem::tests` via
//! `#[path = "shmem_tests.rs"] mod tests;` in `shmem.rs`, so every
//! `super::*` glob below continues to resolve against the `shmem`
//! module's scope (including the private `*_in` writers the tests
//! exercise).
//!
//! Every test writes into a directory of its own.  None of them touches
//! the shmem directory of the user who runs the tests, where a daemon may
//! be handing a result to a client at that moment.

extern crate alloc;

use super::*;
use crate::protocol::response::{SearchPayload, SearchRow};

/// Test helper: unwrap the `InlineRows` payload from a round-tripped
/// shmem response.  [`read_search_results`] always materialises
/// rows into [`SearchPayload::InlineRows`] regardless of how the
/// daemon originally encoded them, so every shmem round-trip test
/// expects this variant.  Panics with a detailed message if the
/// payload carries anything else — a hard regression signal for
/// the serde layer.
fn expect_inline_rows(resp: SearchResponse) -> Vec<SearchRow> {
    match resp.payload {
        SearchPayload::InlineRows(rows) => rows,
        other @ (SearchPayload::Empty
        | SearchPayload::ShmemRows { .. }
        | SearchPayload::InlineBlob(_)
        | SearchPayload::ShmemBlob(_)) => panic!(
            "read_search_results must return InlineRows payload; \
                 got {other:?} — shmem deserialiser regressed"
        ),
    }
}

/// A directory of this test's own to write shmem files into.
fn scratch_dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("tempdir")
}

/// Helper: build a minimal `SearchRow` for testing.
fn sample_row(name: &str) -> SearchRow {
    SearchRow {
        drive: uffs_mft::platform::DriveLetter::C,
        path: format!("C:\\test\\{name}"),
        name: name.to_owned(),
        size: 1024,
        is_directory: false,
        modified: 1_700_000_000_000_000,
        created: 1_700_000_000_000_000,
        accessed: 1_700_000_000_000_000,
        flags: 32,
        allocated: 4096,
        descendants: 0,
        treesize: 1024,
        tree_allocated: 0,
        malformed: false,
        malformed_path: false,
        name_hex: None,
        // Nonzero on purpose: 0 is never a valid NTFS file reference (it's
        // the reserved `$MFT` record), so a round-trip test that used 0
        // here would not have caught the v3-era bug where the shmem
        // reader hardcoded `file_reference: 0` regardless of what was
        // written (see `VERSION`'s v4 doc note in `shmem.rs`).
        file_reference: 0x0002_0000_0000_2AF8,
    }
}

#[test]
fn shmem_round_trip_deletes_file() {
    // Write a shmem file and verify it exists.
    let dir = scratch_dir();
    let input_rows = vec![sample_row("a.txt"), sample_row("b.txt")];
    let path = write_search_results_in(dir.path(), &input_rows, 42, 100, false)
        .expect("write should succeed");

    let resp = read_search_results(&path).expect("read should succeed");
    assert_eq!(resp.duration_ms, 42);
    assert_eq!(resp.records_scanned, 100);
    let round_tripped = expect_inline_rows(resp);
    assert_eq!(round_tripped.len(), 2);
    let first = round_tripped.first().expect("expected at least 1 row");
    let second = round_tripped.get(1).expect("expected at least 2 rows");
    assert_eq!(first.name, "a.txt");
    assert_eq!(second.name, "b.txt");
    assert_eq!(
        first.file_reference, 0x0002_0000_0000_2AF8,
        "file_reference must round-trip through shmem, not come back as 0"
    );

    // The file must be gone now.
    assert!(
        !path.exists(),
        "shmem file must be deleted after read: {}",
        path.display()
    );
}

#[test]
fn shmem_empty_round_trip_deletes_file() {
    // Edge case: zero rows.
    let dir = scratch_dir();
    let path = write_search_results_in(dir.path(), &[], 0, 0, false).expect("write should succeed");
    let resp = read_search_results(&path).expect("read should succeed");
    assert!(expect_inline_rows(resp).is_empty());
    assert!(
        !path.exists(),
        "empty shmem file must be deleted after read"
    );
}

#[test]
fn shmem_used_for_large_result_sets() {
    // D5.1.6: Verify that a result set exceeding SHMEM_THRESHOLD
    // can be written to shmem and read back correctly.
    let rows: Vec<SearchRow> = (0..=SHMEM_THRESHOLD)
        .map(|idx| sample_row(&format!("file_{idx}.txt")))
        .collect();
    assert!(
        rows.len() > SHMEM_THRESHOLD,
        "test set must exceed threshold"
    );

    let dir = scratch_dir();
    let path = write_search_results_in(dir.path(), &rows, 99, rows.len() as u64, false)
        .expect("write should work");

    let resp = read_search_results(&path).expect("read should work");
    assert_eq!(resp.duration_ms, 99);
    assert_eq!(resp.records_scanned, SHMEM_THRESHOLD + 1);
    let round_tripped = expect_inline_rows(resp);
    assert_eq!(round_tripped.len(), SHMEM_THRESHOLD + 1);
    let first = round_tripped.first().expect("expected at least 1 row");
    assert_eq!(first.name, "file_0.txt");
    let last = round_tripped
        .get(SHMEM_THRESHOLD)
        .expect("expected last row");
    assert_eq!(last.name, format!("file_{SHMEM_THRESHOLD}.txt"));
    assert!(!path.exists(), "shmem file must be deleted after read");
}

/// The process id the sweep tests treat as a daemon that still runs.
const LIVE_WRITER: u32 = 4242;

/// The sweep's question in the tests: only [`LIVE_WRITER`] still runs.
fn only_the_live_writer_runs(pid: u32) -> bool {
    pid == LIVE_WRITER
}

#[test]
fn sweep_removes_the_files_of_writers_that_are_gone() {
    let dir = scratch_dir();
    let gone = dir.path().join("search_17_0.bin");
    let gone_later = dir.path().join("search_17_23.bin");
    std::fs::write(&gone, b"left behind").expect("write");
    std::fs::write(&gone_later, b"left behind").expect("write");

    sweep_stale_shmem_files(dir.path(), only_the_live_writer_runs);

    assert!(!gone.exists(), "its writer is gone");
    assert!(!gone_later.exists(), "its writer is gone");
}

#[test]
fn sweep_leaves_the_files_of_a_writer_that_still_runs() {
    // What a daemon wrote a moment ago is on its way to a client.
    let dir = scratch_dir();
    let in_flight = dir.path().join(format!("search_{LIVE_WRITER}_0.bin"));
    std::fs::write(&in_flight, b"on its way").expect("write");

    sweep_stale_shmem_files(dir.path(), only_the_live_writer_runs);

    assert!(in_flight.exists(), "its writer still runs");
}

#[test]
fn sweep_removes_a_bin_file_that_names_no_writer_and_nothing_else() {
    let dir = scratch_dir();
    let unnamed = dir.path().join("gc_stale_1.bin");
    let not_a_pid = dir.path().join("search_abc_0.bin");
    let keep = dir.path().join("gc_keep_me.txt");
    let keep_dir = dir.path().join(format!("search_{LIVE_WRITER}_dir"));
    std::fs::write(&unnamed, b"stale").expect("write");
    std::fs::write(&not_a_pid, b"stale").expect("write");
    std::fs::write(&keep, b"preserve").expect("write");
    std::fs::create_dir(&keep_dir).expect("mkdir");

    sweep_stale_shmem_files(dir.path(), only_the_live_writer_runs);

    assert!(!unnamed.exists(), "a .bin nobody can claim is stale");
    assert!(!not_a_pid.exists(), "a .bin nobody can claim is stale");
    assert!(keep.exists(), "only .bin files are swept");
    assert!(keep_dir.exists(), "only .bin files are swept");
}

#[test]
fn sweep_of_a_directory_that_is_not_there_does_nothing() {
    let dir = scratch_dir();
    sweep_stale_shmem_files(&dir.path().join("absent"), only_the_live_writer_runs);
}

#[test]
fn writer_pid_is_read_from_names_this_module_writes() {
    let dir = scratch_dir();
    let written = unique_shmem_path(dir.path());
    assert_eq!(writer_pid(&written), Some(std::process::id()));
    assert_eq!(writer_pid(Path::new("search_17_0.bin")), Some(17));
    for other in [
        "search_17.bin",
        "search__0.bin",
        "search_-1_0.bin",
        "search_99999999999_0.bin",
        "result_17_0.bin",
        "17_0.bin",
    ] {
        assert_eq!(writer_pid(Path::new(other)), None, "{other}");
    }
}

#[test]
fn file_left_under_a_name_this_process_would_use_is_replaced() {
    // An earlier process with this process's id left the file the counter
    // comes to next.
    let dir = scratch_dir();
    let next = SHMEM_COUNTER.load(Ordering::Relaxed);
    let pid = std::process::id();
    for seq in next..next + 64 {
        std::fs::write(dir.path().join(format!("search_{pid}_{seq}.bin")), b"old").expect("write");
    }

    let path = write_paths_blob_in(dir.path(), "new").expect("write over the leftover");

    assert_eq!(std::fs::read(&path).expect("read"), b"new");
}

#[cfg(unix)]
#[test]
fn shmem_files_are_readable_by_their_owner_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = scratch_dir();
    let rows = write_search_results_in(dir.path(), &[sample_row("a.txt")], 1, 1, false)
        .expect("write rows");
    let blob = write_paths_blob_in(dir.path(), "C:\\a.txt\n").expect("write blob");
    for path in [rows, blob] {
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{}: {mode:o}", path.display());
    }
}

#[test]
fn concurrent_writes_get_unique_paths() {
    // Simulate concurrent shmem usage: 8 threads each write a shmem
    // file and immediately read it back (mimicking 8 parallel CLI
    // processes).  Verifies path uniqueness, data isolation, and
    // cleanup.
    use alloc::sync::Arc;
    use std::sync::Barrier;
    use std::thread;

    const THREADS: usize = 8;

    let dir = Arc::new(scratch_dir());
    let barrier = Arc::new(Barrier::new(THREADS));
    // Spawn all threads first, then join in a separate loop. The barrier
    // requires all THREADS to reach `wait()` before any can proceed, so
    // joining inside the spawn iterator would deadlock (lazy evaluation:
    // spawn → join → spawn …, only 1 thread ever alive).
    let mut handles = Vec::with_capacity(THREADS);
    for idx in 0..THREADS {
        let bar = Arc::clone(&barrier);
        let target = Arc::clone(&dir);
        handles.push(thread::spawn(move || {
            let row = sample_row(&format!("concurrent_{idx}.txt"));
            // Synchronise so all threads call write at roughly the same time.
            bar.wait();
            let path = write_search_results_in(target.path(), &[row], idx as u64, 1, false)
                .expect("concurrent write should succeed");
            // Read+delete immediately (same as real CLI does).
            let resp = read_search_results(&path).expect("read should succeed");
            let round_tripped = expect_inline_rows(resp);
            assert_eq!(round_tripped.len(), 1);
            let first = round_tripped.first().expect("expected 1 row");
            assert_eq!(first.name, format!("concurrent_{idx}.txt"));
            assert!(!path.exists(), "shmem file must be deleted after read");
            path
        }));
    }
    let mut paths = Vec::with_capacity(THREADS);
    for handle in handles {
        paths.push(handle.join().unwrap());
    }

    // All paths must be unique (atomic counter guarantees this).
    let mut sorted = paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        THREADS,
        "expected {THREADS} unique shmem paths, got {}",
        sorted.len()
    );
}

/// Raw-bytes `paths_blob` round-trip via shmem: daemon writes,
/// client streams into an in-memory buffer, file is deleted.
///
/// Pins that:
/// 1. `write_paths_blob` produces a file whose contents are the blob bytes
///    verbatim (no header, no framing).
/// 2. `stream_paths_blob_into` copies every byte to the writer without
///    transformation or truncation.
/// 3. The file is removed after streaming — no orphan left for the startup GC.
#[test]
fn paths_blob_shmem_round_trip_deletes_file() {
    let blob = "C:\\Windows\\System32\\a.dll\n\
                    C:\\Windows\\System32\\b.dll\n\
                    D:\\Data\\ünïcödé path\\c.dll\n";
    let dir = scratch_dir();
    let path = write_paths_blob_in(dir.path(), blob).expect("write should succeed");
    assert!(path.exists(), "shmem file must exist after write");

    let mut sink: Vec<u8> = Vec::new();
    stream_paths_blob_into(&path, &mut sink).expect("stream should succeed");

    assert_eq!(
        sink.as_slice(),
        blob.as_bytes(),
        "streamed bytes must match the original blob verbatim \
             (no escaping, no UTF-8 re-normalisation)"
    );
    assert!(
        !path.exists(),
        "shmem file must be removed after stream: {}",
        path.display()
    );
}

/// 4.5 MB simulated `C: ext:dll` payload — the scale at which the
/// JSON channel becomes the dominant cost.  Pins that the shmem
/// transport handles multi-megabyte blobs without truncation or
/// copy-on-write surprises on Windows (where `MapViewOfFile` has
/// different semantics than `mmap` on Unix).
#[test]
fn paths_blob_shmem_round_trip_large_payload() {
    use core::fmt::Write as _;
    let row_count: usize = 150_000;
    let mut blob = String::with_capacity(row_count * 32);
    for idx in 0..row_count {
        // `writeln!` into the String avoids the intermediate
        // `format!` allocation flagged by clippy::format_push_string.
        writeln!(blob, "C:\\dir\\file_{idx}.dll").expect("write to String cannot fail");
    }
    assert!(
        blob.len() > PATHS_BLOB_SHMEM_THRESHOLD,
        "test payload ({} B) must exceed PATHS_BLOB_SHMEM_THRESHOLD \
             ({PATHS_BLOB_SHMEM_THRESHOLD} B) to exercise the dispatch",
        blob.len()
    );

    let dir = scratch_dir();
    let path = write_paths_blob_in(dir.path(), &blob).expect("write should succeed");
    let mut sink: Vec<u8> = Vec::with_capacity(blob.len());
    stream_paths_blob_into(&path, &mut sink).expect("stream should succeed");

    assert_eq!(sink.len(), blob.len(), "byte count must match exactly");
    assert_eq!(
        sink.as_slice(),
        blob.as_bytes(),
        "every byte must round-trip"
    );
    assert!(!path.exists(), "large shmem file must be cleaned up");
}

/// Zero-byte blob: `MapViewOfFile` and `mmap` both reject
/// zero-length mappings on most platforms, so the writer skips
/// the mmap step and the streamer short-circuits before the
/// mmap call.  This test pins that the file is still created,
/// still deleted, and the writer receives nothing.
#[test]
fn paths_blob_shmem_round_trip_empty_payload() {
    let dir = scratch_dir();
    let path = write_paths_blob_in(dir.path(), "").expect("write should succeed for empty blob");
    assert!(path.exists(), "file must be created even for empty blob");
    assert_eq!(
        std::fs::metadata(&path).expect("metadata").len(),
        0,
        "empty blob file must be zero-length"
    );

    let mut sink: Vec<u8> = Vec::new();
    stream_paths_blob_into(&path, &mut sink).expect("stream of empty file should succeed");
    assert!(sink.is_empty(), "nothing should be written");
    assert!(!path.exists(), "empty shmem file must be deleted");
}

/// The threshold constant is the public contract for the
/// daemon's dispatch decision.  Locked at 512 KB because 256 KB
/// is the measured JSON-encode break-even point and 1 MB would
/// leave ~40 ms on the table for mid-sized responses (~30 K
/// rows).  Bumping this requires re-running the `C: ext:dll`
/// benchmark.
#[test]
fn paths_blob_shmem_threshold_is_512_kb() {
    assert_eq!(PATHS_BLOB_SHMEM_THRESHOLD, 512 * 1024);
}
