// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Integration tests for the daemon IPC layer.
//!
//! Each test starts the daemon cargo built for this run on the capture
//! fixture `tests/fixtures/drive_g/G_mft.bin` (off Windows a daemon with
//! no data source does not start), talks to it over its socket and shuts
//! it down.  The socket is the one a user has, so the tests run one at a
//! time (`.config/nextest.toml` serialises this binary; under plain
//! `cargo test` pass `--test-threads=1`) and are `#[ignore]`d: a
//! developer's own daemon uses the same socket.
//!
//! Unix-only: uses `UnixStream` + `libc` to talk to the daemon over a
//! Unix-domain socket.  The Windows daemon transport (named pipes) is
//! covered by a separate integration test.
#![cfg(test)]

// ─────────────────────────────────────────────────────────────────────
// Crate-dependency acknowledgements — unconditional.
//
// `uffs-daemon`'s dev + lib deps are linked into this integration-test
// binary on every platform, but every test body below is gated by
// `#[cfg(unix)]` (the transport is a Unix domain socket).  Putting the
// `use X as _;` suppressions at crate root keeps `unused-crate-
// dependencies` quiet on Windows, where the inner `unix_tests` module
// is compiled out entirely.
// ─────────────────────────────────────────────────────────────────────
// Linked via the crate's `[dependencies]` (its binaries call
// `uffs_version::handle_version!`); this target does not reference it.
use anyhow as _;
use clap as _;
use dirs_next as _;
use futures as _;
#[cfg(unix)]
use libc as _;
use libmimalloc_sys as _;
use mimalloc as _;
use proptest as _;
use rand as _;
use serde as _;
use serde_json as _;
use tempfile as _;
use thiserror as _;
use tokio as _;
use toml as _;
use tracing as _;
use tracing_appender as _;
use tracing_subscriber as _;
// F5 / issue #205 — `uffs_broker_protocol` is in
// `[target.'cfg(windows)'.dependencies]` of `uffs-daemon`, consumed by
// `broker_client.rs` on Windows.  This Unix-focused integration test
// never touches it, so on Windows the extern crate is in scope but
// unused.  Marker gated to `cfg(windows)` because on non-Windows the
// dep doesn't exist as an extern crate.
#[cfg(windows)]
use uffs_broker_protocol as _;
use uffs_client as _;
use uffs_core as _;
use uffs_daemon as _;
use uffs_format as _;
use uffs_mft as _;
use uffs_security as _;
use uffs_version as _;
#[cfg(windows)]
use windows as _;

/// All actual test code is Unix-only because the transport is a Unix
/// domain socket.  Tests are discovered by `cargo test` through this
/// inner module just as they would be at crate root.
#[cfg(unix)]
mod unix_tests {
    use core::time::Duration;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};

    use serde_json::Value;

    /// The `status` request.
    const STATUS: &str = r#"{"jsonrpc":"2.0","id":1,"method":"status"}"#;
    /// The `keepalive` request.
    const KEEPALIVE: &str = r#"{"jsonrpc":"2.0","id":2,"method":"keepalive"}"#;

    /// A file in the directory the daemon keeps its socket and pid file in.
    fn runtime_file(name: &str) -> PathBuf {
        dirs_next::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("uffs")
            .join(name)
    }

    /// The capture of drive G every test's daemon serves.
    fn fixture() -> PathBuf {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/drive_g/G_mft.bin");
        assert!(path.exists(), "fixture missing: {}", path.display());
        path
    }

    /// A daemon this test started.  It is stopped when the test ends, also
    /// when the test ends in a failed assertion.
    struct Daemon(Child);

    impl Daemon {
        /// Start the daemon cargo built for this run (`CARGO_BIN_EXE_uffsd`:
        /// cargo builds a package's binaries before its integration tests)
        /// on the fixture, and wait for its socket.
        ///
        /// A daemon that does not come up fails the test.  A test that
        /// returned here instead would pass without having tested anything.
        fn start() -> Self {
            let sock = runtime_file("daemon.sock");
            if sock.exists() {
                assert!(
                    UnixStream::connect(&sock).is_err(),
                    "a daemon is already serving {}: stop it first",
                    sock.display()
                );
                // Nobody answers: a daemon that was killed left it behind.
                std::fs::remove_file(&sock).expect("remove the stale socket");
            }

            let child = Command::new(env!("CARGO_BIN_EXE_uffsd"))
                .args(["--idle-timeout", "30", "--log-level", "warn", "--no-cache"])
                .arg("--mft-file")
                .arg(fixture())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn daemon");
            let daemon = Self(child);

            for _tick in 0_u8..40 {
                std::thread::sleep(Duration::from_millis(100));
                if sock.exists() {
                    return daemon;
                }
            }
            panic!("the daemon did not bring up {}", sock.display());
        }

        /// Shut the daemon down the way a client does, with the nonce from
        /// its pid file, and wait for the process to end.
        fn shut_down(mut self, client: &mut Client) {
            let pid_file = std::fs::read_to_string(runtime_file("daemon.pid")).expect("pid file");
            let nonce = pid_file
                .lines()
                .nth(3)
                .expect("the fourth line of the pid file is the nonce")
                .trim();
            let answer = client.rpc(&format!(
                r#"{{"jsonrpc":"2.0","id":9999,"method":"shutdown","params":{{"nonce":"{nonce}"}}}}"#
            ));
            assert_eq!(
                answer.pointer("/result/ok"),
                Some(&Value::Bool(true)),
                "shutdown with the nonce is accepted: {answer}"
            );
            let status = self.0.wait().expect("the daemon ends");
            assert!(status.success(), "the daemon ends cleanly: {status}");
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(None)) {
                return;
            }
            if let Err(err) = self.0.kill().and_then(|()| self.0.wait()) {
                // A failing test is already reporting; do not abort over it.
                assert!(
                    std::thread::panicking(),
                    "could not stop the daemon this test started: {err}"
                );
            }
        }
    }

    /// One connection to the daemon.
    struct Client {
        /// The half requests are written to.
        writer: UnixStream,
        /// The half answers are read from.
        reader: BufReader<UnixStream>,
    }

    impl Client {
        /// Connect to the daemon's socket.
        fn connect() -> Self {
            let stream = UnixStream::connect(runtime_file("daemon.sock")).expect("connect");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("timeout");
            let writer = stream.try_clone().expect("clone");
            Self {
                writer,
                reader: BufReader::new(stream),
            }
        }

        /// Write one request line.
        fn send(&mut self, request: &str) {
            self.writer.write_all(request.as_bytes()).expect("write");
            self.writer.write_all(b"\n").expect("newline");
            self.writer.flush().expect("flush");
        }

        /// The next answer.
        ///
        /// The daemon also sends its events down every connection.  An event
        /// carries no `id`, an answer always does (`null` for a request that
        /// could not be parsed), so events are skipped here.
        fn answer(&mut self) -> Value {
            (&mut self.reader)
                .lines()
                .map(|line| {
                    serde_json::from_str::<Value>(&line.expect("read"))
                        .expect("the daemon writes one JSON value per line")
                })
                .find(|message| message.get("id").is_some())
                .expect("the daemon closed the connection before answering")
        }

        /// Send one request and read its answer.
        fn rpc(&mut self, request: &str) -> Value {
            self.send(request);
            self.answer()
        }

        /// Ask for the status until `done` accepts it, for up to 30 seconds.
        fn status_when(&mut self, awaited: &str, done: impl Fn(&Value) -> bool) -> Value {
            for _poll in 0_u8..120 {
                let status = self.rpc(STATUS);
                if done(&status) {
                    return status;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            panic!("the status never showed {awaited}");
        }
    }

    /// `true` once the status says the daemon is ready.
    fn is_ready(status: &Value) -> bool {
        status
            .pointer("/result/status/state")
            .and_then(Value::as_str)
            == Some("ready")
    }

    /// A daemon that has loaded the fixture, and one connection to it.
    fn loaded_daemon() -> (Daemon, Client) {
        let daemon = Daemon::start();
        let mut client = Client::connect();
        let status = client.status_when("a loaded drive G", |status| {
            is_ready(status) && status.pointer("/result/drive_memory/0/drive").is_some()
        });
        assert_eq!(
            status
                .pointer("/result/drive_memory/0/drive")
                .and_then(Value::as_str),
            Some("G"),
            "the fixture is drive G: {status}"
        );
        (daemon, client)
    }

    /// The rows of a search answer.
    fn rows(answer: &Value) -> &[Value] {
        answer
            .pointer("/result/payload/data")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("a search answer carries its rows: {answer}"))
    }

    /// The names in a search answer.
    fn names(answer: &Value) -> Vec<&str> {
        rows(answer)
            .iter()
            .map(|row| {
                row.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("every row has a name: {row}"))
            })
            .collect()
    }

    /// Every method answers, and what is not a method is refused.
    #[test]
    #[ignore = "starts a daemon on this user's own socket — run with --ignored"]
    fn daemon_ipc_all_methods() {
        let (daemon, mut client) = loaded_daemon();

        let status = client.rpc(STATUS);
        assert!(
            status.pointer("/result/pid").is_some_and(Value::is_u64),
            "status has the pid: {status}"
        );
        assert!(
            status
                .pointer("/result/uptime_secs")
                .is_some_and(Value::is_u64),
            "status has the uptime: {status}"
        );

        let drives = client.rpc(r#"{"jsonrpc":"2.0","id":2,"method":"drives"}"#);
        assert_eq!(
            drives
                .pointer("/result/drives/0/letter")
                .and_then(Value::as_str),
            Some("G"),
            "the fixture's drive is listed: {drives}"
        );
        assert!(
            drives
                .pointer("/result/drives/0/records")
                .and_then(Value::as_u64)
                .is_some_and(|records| records > 0),
            "and it has records: {drives}"
        );

        let nothing = client.rpc(
            r#"{"jsonrpc":"2.0","id":3,"method":"search","params":{"pattern":"no-such-file-*.zzz"}}"#,
        );
        assert_eq!(
            nothing
                .pointer("/result/total_count")
                .and_then(Value::as_u64),
            Some(0),
            "nothing matches: {nothing}"
        );
        assert_eq!(
            nothing
                .pointer("/result/payload/kind")
                .and_then(Value::as_str),
            Some("empty"),
            "and the answer says so instead of sending no rows: {nothing}"
        );
        assert!(
            nothing
                .pointer("/result/records_scanned")
                .and_then(Value::as_u64)
                .is_some_and(|scanned| scanned > 0),
            "the drive was searched all the same: {nothing}"
        );

        let unknown = client.rpc(r#"{"jsonrpc":"2.0","id":4,"method":"nonexistent"}"#);
        assert_eq!(
            unknown.pointer("/error/code").and_then(Value::as_i64),
            Some(-32601),
            "an unknown method is method-not-found: {unknown}"
        );

        let keepalive = client.rpc(KEEPALIVE);
        assert_eq!(
            keepalive.pointer("/result/ok"),
            Some(&Value::Bool(true)),
            "keepalive answers ok: {keepalive}"
        );

        let not_json = client.rpc("this is not json");
        assert_eq!(
            not_json.pointer("/error/code").and_then(Value::as_i64),
            Some(-32700),
            "a line that is not JSON is a parse error: {not_json}"
        );

        let no_nonce = client.rpc(r#"{"jsonrpc":"2.0","id":7,"method":"shutdown","params":{}}"#);
        assert!(
            no_nonce
                .pointer("/error/message")
                .and_then(Value::as_str)
                .is_some_and(|message| message.contains("nonce")),
            "shutdown without the nonce is refused: {no_nonce}"
        );

        daemon.shut_down(&mut client);
    }

    /// A search finds what the capture holds and honours its limit.
    #[test]
    #[ignore = "starts a daemon on this user's own socket — run with --ignored"]
    fn real_data_search() {
        let (daemon, mut client) = loaded_daemon();

        let ten = client.rpc(
            r#"{"jsonrpc":"2.0","id":2,"method":"search","params":{"pattern":"*","limit":10}}"#,
        );
        assert_eq!(rows(&ten).len(), 10, "ten rows were asked for: {ten}");

        let text_files = client.rpc(
            r#"{"jsonrpc":"2.0","id":3,"method":"search","params":{"pattern":"*.txt","limit":50}}"#,
        );
        let found = names(&text_files);
        assert!(
            found.contains(&"doc1.txt"),
            "doc1.txt is on the drive: {found:?}"
        );
        assert!(
            found
                .iter()
                .all(|name| name.to_ascii_lowercase().ends_with(".txt")),
            "only .txt files match *.txt: {found:?}"
        );

        daemon.shut_down(&mut client);
    }

    /// A refresh reads the capture again and the status says how it ended;
    /// a drive the daemon does not hold is named as failed.
    #[test]
    #[ignore = "starts a daemon on this user's own socket — run with --ignored"]
    fn refresh_reloads_the_drive_and_reports_it() {
        let (daemon, mut client) = loaded_daemon();
        let before = client.rpc(STATUS);
        assert!(
            before.pointer("/result/last_refresh").is_none(),
            "no refresh has run yet: {before}"
        );
        let records = before.pointer("/result/drive_memory/0/records").cloned();

        let ack = client.rpc(r#"{"jsonrpc":"2.0","id":5,"method":"refresh"}"#);
        assert_eq!(
            ack.pointer("/result/ok"),
            Some(&Value::Bool(true)),
            "the refresh starts: {ack}"
        );
        // The first refresh is still reading the capture: a second one is
        // refused, with an error and not with `ok: false` in a result.
        let refused = client.rpc(r#"{"jsonrpc":"2.0","id":55,"method":"refresh"}"#);
        assert_eq!(
            refused.pointer("/error/code").and_then(Value::as_i64),
            Some(-7),
            "a refresh while one runs is refused as busy: {refused}"
        );
        assert_eq!(
            refused.pointer("/error/message").and_then(Value::as_str),
            Some("a refresh is already running"),
            "{refused}"
        );

        let after = client.status_when("the refresh's report", |status| {
            is_ready(status) && status.pointer("/result/last_refresh").is_some()
        });
        assert_eq!(
            after.pointer("/result/last_refresh/reloaded"),
            Some(&serde_json::json!(["G"])),
            "G was reloaded: {after}"
        );
        assert_eq!(
            after.pointer("/result/last_refresh/failed"),
            Some(&serde_json::json!([])),
            "nothing failed: {after}"
        );
        assert_eq!(
            after.pointer("/result/drive_memory/0/records").cloned(),
            records,
            "the capture did not change, so neither did the record count: {after}"
        );

        let named = client
            .rpc(r#"{"jsonrpc":"2.0","id":6,"method":"refresh","params":{"drives":["Z","G"]}}"#);
        assert_eq!(
            named.pointer("/result/ok"),
            Some(&Value::Bool(true)),
            "the second refresh starts: {named}"
        );
        let reported = client.status_when("the failed drive Z", |status| {
            is_ready(status) && status.pointer("/result/last_refresh/failed/0").is_some()
        });
        assert_eq!(
            reported
                .pointer("/result/last_refresh/failed/0/drive")
                .and_then(Value::as_str),
            Some("Z"),
            "Z is not a drive of this daemon: {reported}"
        );
        assert_eq!(
            reported.pointer("/result/last_refresh/reloaded"),
            Some(&serde_json::json!(["G"])),
            "G was reloaded all the same: {reported}"
        );

        let search = client.rpc(
            r#"{"jsonrpc":"2.0","id":7,"method":"search","params":{"pattern":"*.txt","limit":5}}"#,
        );
        assert_eq!(
            rows(&search).len(),
            5,
            "searches go on after a refresh: {search}"
        );

        daemon.shut_down(&mut client);
    }

    /// D3.5.4: Benchmark — measure client round-trip latency (target <15ms).
    ///
    /// The daemon answers at most 100 requests a second on a connection and
    /// refuses the rest, so the measurement stays well under that: every
    /// round trip counted here is one the daemon really served.
    #[test]
    #[ignore = "starts a daemon on this user's own socket — run with --ignored"]
    fn benchmark_round_trip_latency() {
        let (daemon, _setup) = loaded_daemon();
        let mut client = Client::connect();

        for _warmup in 0_u8..5 {
            let warm = client.rpc(KEEPALIVE);
            assert_eq!(
                warm.pointer("/result/ok"),
                Some(&Value::Bool(true)),
                "{warm}"
            );
        }

        let iterations = 50_u32;
        let started = std::time::Instant::now();
        for _round in 0..iterations {
            let answer = client.rpc(KEEPALIVE);
            assert_eq!(
                answer.pointer("/result/ok"),
                Some(&Value::Bool(true)),
                "{answer}"
            );
        }
        let average = started.elapsed() / iterations;

        assert!(
            average < Duration::from_millis(15),
            "average round trip {average:?} exceeds the 15 ms target"
        );

        daemon.shut_down(&mut client);
    }

    /// D2.7.4: Concurrent clients — 3 connections, interleaved queries.
    #[test]
    #[ignore = "starts a daemon on this user's own socket — run with --ignored"]
    fn concurrent_clients() {
        let (daemon, mut first) = loaded_daemon();
        let mut second = Client::connect();
        let mut third = Client::connect();

        // All three ask before any of them reads.
        first.send(r#"{"jsonrpc":"2.0","id":100,"method":"status"}"#);
        second.send(r#"{"jsonrpc":"2.0","id":200,"method":"drives"}"#);
        third.send(r#"{"jsonrpc":"2.0","id":300,"method":"keepalive"}"#);

        let status = first.answer();
        assert_eq!(
            status.get("id").and_then(Value::as_u64),
            Some(100),
            "{status}"
        );
        assert!(status.pointer("/result/pid").is_some(), "{status}");

        let drives = second.answer();
        assert_eq!(
            drives.get("id").and_then(Value::as_u64),
            Some(200),
            "{drives}"
        );
        assert!(drives.pointer("/result/drives").is_some(), "{drives}");

        let keepalive = third.answer();
        assert_eq!(
            keepalive.get("id").and_then(Value::as_u64),
            Some(300),
            "{keepalive}"
        );
        assert_eq!(
            keepalive.pointer("/result/ok"),
            Some(&Value::Bool(true)),
            "{keepalive}"
        );

        daemon.shut_down(&mut first);
    }
}
