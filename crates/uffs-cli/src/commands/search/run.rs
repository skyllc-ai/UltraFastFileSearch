// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! `uffs [--search] <pattern> [flags...]` — the search entry point.
//!
//! Forwards the raw argument vector to the daemon over the `search_cli`
//! RPC, then writes the typed response back to stdout through whichever
//! transport the daemon picked (shmem blob, inline blob, shmem rows,
//! inline rows).  The `--stats` and `--agg` entry points synthesise an
//! argument vector and re-enter through [`run_search`], so this module is
//! the single place where a search leaves the CLI.

use anyhow::{Context as _, Result};
use uffs_client::error::ClientError;
use uffs_client::protocol::response::SearchPayload;

use super::args::{
    extract_spawn_args, inject_no_output_for_null_stdout, options, resolve_out_path,
    with_default_format,
};
use super::dispatch::{write_aggregations, write_rows, write_rows_into};
use super::unfinished;
use crate::client_profile::{ClientProfile, OutputCost, PayloadSummary, print_client_profile};
use crate::{args, dispatch, search_retry};

/// Readiness wait used when `UFFS_CLIENT_TIMEOUT_SECS=0` switches the client
/// limit off: one year, which is no limit in practice while keeping
/// `await_ready`'s `Instant` arithmetic (it adds up to five times this) far
/// from overflow.
const NO_LIMIT: core::time::Duration = core::time::Duration::from_hours(365 * 24);

/// Forward raw search args to the daemon via `search_cli` RPC.
///
/// # Errors
///
/// Propagates a daemon connect / readiness / RPC failure, a response the
/// CLI cannot deserialise, or a stdout write failure.  A `--flag` that is
/// a near-miss of a management command is rejected up front with a
/// "did you mean" hint instead of a round trip to the daemon.
pub(crate) fn run_search(args: &[String]) -> Result<()> {
    // No pattern, or an explicit help request as the first token
    // (`uffs --search --help`) → the search-first top-level help.
    if matches!(
        args.first().map(String::as_str),
        None | Some("--help" | "-h")
    ) {
        args::print_help();
        return Ok(());
    }

    // The command line is checked here, before a daemon is contacted or
    // started.  The daemon parses the same vector with the same parser and
    // would refuse it too, but only once it is up: a quoting mistake cost a
    // cold start (minutes on a machine with many volumes) to learn about,
    // and an older daemon still running after an update did not refuse it.
    let args_owned = daemon_args(args);
    check_command_line(args, &args_owned)?;

    // Extract daemon-spawn args (--data-dir, --mft-file, --no-cache)
    // from the raw args so we can auto-start the daemon if needed.
    let spawn_args = extract_spawn_args(args);

    let t_connect = std::time::Instant::now();
    let mut client = uffs_client::connect_sync::UffsClientSync::connect_with_args(&spawn_args)
        .with_context(|| "Failed to connect to UFFS daemon")?;
    let connect_ms = t_connect.elapsed().as_millis();

    let t_ready = std::time::Instant::now();
    wait_until_ready(&mut client)?;
    let ready_ms = t_ready.elapsed().as_millis();

    let t_search = std::time::Instant::now();
    let raw_response = match search_retry::search_cli_with_warm_retry(&mut client, &args_owned) {
        Ok(response) => response,
        Err(ClientError::Timeout) => anyhow::bail!(unfinished::timeout_message(
            unfinished::Stage::Search,
            uffs_client::rpc_deadline(),
            &unfinished::probe_daemon(),
        )),
        Err(err) => return Err(err).with_context(|| "Daemon search_cli failed"),
    };
    let ipc_ms = t_search.elapsed().as_millis();

    // v0.5.62: deserialise the daemon response into the typed
    // `SearchResponse` struct.  The `SearchPayload` enum is
    // self-describing (serde tag = "kind", content = "data") so the
    // CLI no longer needs to probe individual fields like
    // `paths_blob`, `paths_blob_shmem`, `shmem_path`, etc. — the
    // enum's variant is the single source of truth for which
    // transport the daemon picked.
    //
    // Unknown fields on the wire are silently ignored (serde default),
    // so newer daemons that add optional response fields are still
    // forward-compatible with this CLI.
    let response: uffs_client::protocol::response::SearchResponse =
        serde_json::from_value(raw_response)
            .with_context(|| "Failed to deserialize search response from daemon")?;

    let profiling = options(args)
        .iter()
        .any(|arg| arg == "--profile" || arg == "--benchmark");

    // OPT-4: When --out is specified, the daemon writes the file directly
    // and returns `SearchPayload::Empty`.  Don't overwrite the file.
    // Handles both `--out foo.csv` (separate arg) and `--out=foo.csv` (= form).
    let has_out = options(args)
        .iter()
        .any(|arg| arg == "--out" || arg.starts_with("--out="));
    let daemon_wrote_file = has_out && response.payload.is_empty();

    // The profile block is printed after the output pass so it can report
    // what producing the output cost; it goes to stderr, so with `-v` the
    // rows and the timings never interleave on one stream.
    let payload_summary = PayloadSummary::of(&response.payload, response.total_count);
    let payload_bytes = payload_byte_hint(&response.payload);
    let output_mode = OutputMode::from_args(&args_owned);
    let output_cost = match output_mode {
        OutputMode::Skip => None,
        OutputMode::Stdout => {
            let t_out = std::time::Instant::now();
            if !daemon_wrote_file {
                write_search_payload(response.payload, &args_owned, &mut OutputTarget::Stdout)?;
            }
            write_aggregation_values(&response.aggregations, &args_owned)?;
            Some(OutputCost {
                ms: t_out.elapsed().as_millis(),
                bytes: payload_bytes,
                target: "stdout",
            })
        }
        OutputMode::Sink => {
            let t_out = std::time::Instant::now();
            let mut sink = CountingSink::default();
            if !daemon_wrote_file {
                write_search_payload(
                    response.payload,
                    &args_owned,
                    &mut OutputTarget::Sink(&mut sink),
                )?;
            }
            if !response.aggregations.is_empty() {
                // Aggregations render as pretty JSON into the sink — the
                // table / CSV printers are stdout-bound; `-v` shows them.
                let json = serde_json::to_string_pretty(&response.aggregations)?;
                std::io::Write::write_all(&mut sink, json.as_bytes())?;
            }
            Some(OutputCost {
                ms: t_out.elapsed().as_millis(),
                bytes: sink.bytes,
                target: "sink",
            })
        }
    };

    if profiling {
        print_client_profile(&ClientProfile {
            connect_ms,
            ready_ms,
            ipc_ms,
            duration_ms: response.duration_ms,
            promotion_ms: response.promotion_ms.unwrap_or(0),
            payload: payload_summary,
            daemon_profile: response.profile.as_ref(),
            output: output_cost,
        });
    }

    Ok(())
}

/// Refuse a command line the shared parser refuses, without a daemon.
///
/// `typed` is what the user wrote and `sent` what the daemon would receive
/// (see [`daemon_args`]).  A first token that is a near-miss of a management
/// command gets a "did you mean" hint: the CLI suggests over its own command
/// set, and flag validation stays in `uffs_client::from_cli_args`, so the
/// daemon never learns CLI commands (design: cli-grammar.md §6).
fn check_command_line(typed: &[String], sent: &[String]) -> Result<()> {
    use uffs_client::protocol::cli_args::Error;

    let Err(err) = uffs_client::protocol::SearchParams::from_cli_args(sent) else {
        return Ok(());
    };
    if let Error::UnknownFlag { flag } = &err
        && let Some(first) = typed.first()
        && first.starts_with("--")
        && dispatch::Command::from_token(first).is_none()
        && let Some(command) = dispatch::suggest_command(flag)
    {
        anyhow::bail!(
            "`{flag}` is not a known search flag.\n\
             Did you mean the command `uffs {command}`?  (run `uffs {command} --help`)"
        );
    }
    Err(anyhow::Error::new(err))
}

/// The argument vector the daemon receives: `--out` made absolute (the
/// daemon runs in another directory), the default `--format` named (so the
/// daemon renders the format the CLI prints: a table on a terminal, CSV
/// otherwise), and `--no-output` added when stdout is the null device.
///
/// The last is the NUL fast path (`uffs *.dll > NUL`): the daemon skips row
/// materialisation, `paths_blob` construction and the row transfer.  That
/// saves ~20-30 ms on a medium result set, which would otherwise push 3.5 MB
/// through the pipe for the client to discard.
fn daemon_args(args: &[String]) -> Vec<String> {
    inject_no_output_for_null_stdout(with_default_format(
        resolve_out_path(args),
        super::dispatch::stdout_is_terminal(),
    ))
}

/// Where a search's rows go on the client.
///
/// * `Stdout` — the normal path, and `--benchmark -v`.
/// * `Sink` — `--benchmark` without `-v`: the full formatting pipeline runs
///   into a byte-counting writer, so the profile measures everything UFFS does
///   to produce the output and excludes only the terminal.  Before this the
///   benchmark skipped the write entirely (#626 fix) and so never measured
///   output production at all, which is the thing a benchmark of a file-search
///   tool is for.
/// * `Skip` — `--no-output` (explicit, or auto-injected when stdout is a null
///   device): the daemon does not even build rows, so there is nothing to
///   format.
///
/// Pure so the decision is unit-testable without a daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    /// Format and write to the real stdout.
    Stdout,
    /// Format into the counting sink.
    Sink,
    /// No output pass at all.
    Skip,
}

impl OutputMode {
    /// Decide the output mode from the raw search args.
    fn from_args(args: &[String]) -> Self {
        let has = |flag: &str| options(args).iter().any(|arg| arg == flag);
        if has("--no-output") {
            Self::Skip
        } else if has("--benchmark") && !has("-v") && !has("--verbose") {
            Self::Sink
        } else {
            Self::Stdout
        }
    }
}

/// Byte-counting writer backing [`OutputMode::Sink`].
#[derive(Debug, Default)]
struct CountingSink {
    /// Bytes written so far.
    bytes: u64,
}

impl std::io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Destination for [`write_search_payload`].
enum OutputTarget<'a> {
    /// The process's stdout.
    Stdout,
    /// The benchmark sink.
    Sink(&'a mut CountingSink),
}

/// Bytes the payload carries as delivered, for the profile's stdout line
/// (the sink counts exactly; stdout reports what it was handed).
const fn payload_byte_hint(payload: &SearchPayload) -> u64 {
    match payload {
        SearchPayload::InlineBlob(blob) => blob.len() as u64,
        SearchPayload::ShmemBlob(_)
        | SearchPayload::ShmemRows { .. }
        | SearchPayload::InlineRows(_)
        | SearchPayload::Empty => 0,
    }
}

/// Wait for the daemon to finish loading its indexes.
///
/// Uses the same client limit as the search itself (10 minutes unless
/// `UFFS_CLIENT_TIMEOUT_SECS` says otherwise): a daemon still loading is a
/// wait, not an error.  `await_ready` treats it as an idle budget, renewed
/// while the load makes progress.
fn wait_until_ready(client: &mut uffs_client::connect_sync::UffsClientSync) -> Result<()> {
    let limit = uffs_client::rpc_deadline();
    match client.await_ready(limit.unwrap_or(NO_LIMIT)) {
        Ok(()) => Ok(()),
        Err(ClientError::Timeout) => anyhow::bail!(unfinished::timeout_message(
            unfinished::Stage::Ready,
            limit,
            &unfinished::probe_daemon(),
        )),
        Err(err) => Err(err).with_context(|| "Daemon did not become ready"),
    }
}

/// Write the aggregation results (if any) to stdout.
fn write_aggregation_values(
    aggregations: &[uffs_client::protocol::AggregateResultWire],
    args: &[String],
) -> Result<()> {
    if aggregations.is_empty() {
        return Ok(());
    }
    // `write_aggregations` still consumes `&[serde_json::Value]`
    // for format flexibility — re-serialise the typed
    // `AggregateResultWire` list via `to_value` once up front
    // and pass the slice to the helper.  Allocation is one per
    // aggregation bucket, which is trivial compared to the
    // aggregation itself.
    let agg_values = aggregations
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| "Failed to encode an aggregation result")?;
    write_aggregations(&agg_values, args)
}

/// Re-encode typed rows as JSON values for the per-row writer.
///
/// A row that cannot be encoded fails the search.  Leaving it out would
/// print fewer rows than matched, with nothing to say so.
fn encode_rows(
    rows: &[uffs_client::protocol::response::SearchRow],
) -> Result<Vec<serde_json::Value>> {
    rows.iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| "Failed to encode a result row")
}

/// Write the daemon's search payload to stdout, picking the fastest
/// transport the daemon selected for this response.
///
/// Priority order matches the [`SearchPayload`] variant dispatch:
///
/// 1. [`SearchPayload::ShmemBlob`] → mmap the raw-bytes file and stream
///    directly to stdout via [`uffs_client::shmem::stream_paths_blob_into`].
///    Zero-copy, zero JSON decode, zero UTF-8 re-validation.  Used for blobs
///    above [`uffs_client::shmem::PATHS_BLOB_SHMEM_THRESHOLD`].
/// 2. [`SearchPayload::InlineBlob`] → single `write_all` of the inline UTF-8
///    buffer.  Skips per-row formatting but still paid ~40 ms of JSON decode on
///    the way in.
/// 3. [`SearchPayload::ShmemRows`] → read the shmem file into a
///    `Vec<SearchRow>` (client's `connect_sync` shim doesn't do transparent
///    resolution for `search_cli`), then fall through to per-row format
///    dispatch.
/// 4. [`SearchPayload::InlineRows`] → traditional per-row format + write
///    dispatch in [`write_rows`].
/// 5. [`SearchPayload::Empty`] → nothing to write.
///
/// Extracted from [`run_search`] to keep that function under the
/// `clippy::too_many_lines` cap.  `target` picks the real stdout or the
/// `--benchmark` sink; every variant does the same work either way.
fn write_search_payload(
    payload: SearchPayload,
    args: &[String],
    target: &mut OutputTarget<'_>,
) -> Result<()> {
    match payload {
        SearchPayload::Empty => {
            // Nothing to write — no-match query, `--no-output`
            // injection, or `--out=file` (daemon already wrote to
            // disk).  The earlier `daemon_wrote_file` guard also
            // handles the latter case at the call site.
        }
        SearchPayload::ShmemBlob(shmem_path_str) => {
            // Binary shmem transport: mmap the file and write bytes
            // directly to stdout with one syscall, then delete the
            // file.  No JSON decode, no intermediate allocation, no
            // UTF-8 re-validation — stdout takes bytes.
            let shmem_path = std::path::Path::new(&shmem_path_str);
            match target {
                OutputTarget::Stdout => {
                    let stdout = std::io::stdout();
                    let mut handle = stdout.lock();
                    uffs_client::shmem::stream_paths_blob_into(shmem_path, &mut handle)
                }
                OutputTarget::Sink(sink) => {
                    uffs_client::shmem::stream_paths_blob_into(shmem_path, sink)
                }
            }
            .with_context(|| format!("Failed to stream shmem_blob from {shmem_path_str}"))?;
        }
        SearchPayload::InlineBlob(blob) => {
            // Single write_all to stdout — the buffer is one
            // contiguous slice; the whole point of the blob
            // inline transport.
            match target {
                OutputTarget::Stdout => {
                    let stdout = std::io::stdout();
                    let mut handle = stdout.lock();
                    std::io::Write::write_all(&mut handle, blob.as_bytes())
                }
                OutputTarget::Sink(sink) => std::io::Write::write_all(sink, blob.as_bytes()),
            }
            .with_context(|| "Failed to write inline_blob")?;
        }
        SearchPayload::ShmemRows { path, .. } => {
            // Shmem rows variant: read the file (returns a
            // `SearchResponse` with `InlineRows`) and dispatch to
            // the per-row writer.  Re-encode rows to `Value` so the
            // existing `write_rows` path (which handles `--format`,
            // `--sep`, `--header`, column resolution, etc.) stays
            // untouched — one Vec allocation scales O(N) but beats
            // duplicating the column-resolution logic.
            let shmem_resp = uffs_client::shmem::read_search_results(std::path::Path::new(&path))
                .with_context(|| format!("Failed to read shmem_rows from {path}"))?;
            let rows = shmem_resp
                .payload
                .into_inline_rows()
                .with_context(|| format!("{path} does not hold result rows"))?;
            write_row_values(&encode_rows(&rows)?, args, target)?;
        }
        SearchPayload::InlineRows(rows) => {
            // Traditional per-row format dispatch.  `write_rows`
            // accepts `&[serde_json::Value]` for format flexibility
            // (extract_field, parity-compat, drilldown), so re-
            // serialise the typed rows once up front.
            write_row_values(&encode_rows(&rows)?, args, target)?;
        }
    }
    Ok(())
}

/// Per-row format dispatch to the chosen target.
fn write_row_values(
    rows: &[serde_json::Value],
    args: &[String],
    target: &mut OutputTarget<'_>,
) -> Result<()> {
    match target {
        OutputTarget::Stdout => write_rows(rows, args),
        OutputTarget::Sink(sink) => write_rows_into(sink, rows, args),
    }
}

#[cfg(test)]
mod tests {
    use uffs_client::protocol::SearchParams;

    use super::{OutputMode, check_command_line, daemon_args, encode_rows};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    /// A result row as the daemon sends it, named `name`.
    fn row(name: &str) -> uffs_client::protocol::response::SearchRow {
        uffs_client::protocol::response::SearchRow {
            drive: uffs_mft::platform::DriveLetter::C,
            path: format!("C:\\{name}"),
            name: name.to_owned(),
            size: 1,
            is_directory: false,
            modified: 0,
            created: 0,
            accessed: 0,
            flags: 0,
            allocated: 0,
            descendants: 0,
            treesize: 0,
            tree_allocated: 0,
            malformed: false,
            malformed_path: false,
            name_hex: None,
            file_reference: 0,
        }
    }

    /// The per-row writer gets one value for every row, in the order the
    /// daemon sent them.
    #[test]
    fn every_row_is_encoded_in_order() {
        let rows = [row("a.txt"), row("b.txt"), row("c.txt")];
        let values = encode_rows(&rows).expect("rows encode");
        let names: Vec<_> = values
            .iter()
            .map(|value| value.get("name").and_then(serde_json::Value::as_str))
            .collect();
        assert_eq!(names, [Some("a.txt"), Some("b.txt"), Some("c.txt")]);
    }

    /// What the CLI says about `typed` before it contacts a daemon.
    fn refusal(line: &[&str]) -> Option<String> {
        let typed = args(line);
        check_command_line(&typed, &daemon_args(&typed))
            .err()
            .map(|err| format!("{err:#}"))
    }

    /// A command line the daemon would search passes the local check, with
    /// what the CLI adds to it (`--format`, an absolute `--out`) included.
    #[test]
    fn a_valid_command_line_passes_the_local_check() {
        assert_eq!(refusal(&["*.txt"]), None);
        assert_eq!(refusal(&["*.txt", "--sep", ";", "--out", "x.csv"]), None);
        assert_eq!(refusal(&["*", "--exclude", "*$RECYCLE.BIN*"]), None);
        assert_eq!(refusal(&["*.txt", "--quotes", "'"]), None);
        assert_eq!(refusal(&["--drive", "C", "--", "--odd-name"]), None);
        assert_eq!(refusal(&["--", "--updat"]), None);
    }

    /// `--name-only` takes a name, a glob and a regex; what it refuses is a
    /// path.  A backslash that is a regex escape is not a path separator.
    #[test]
    fn name_only_takes_every_pattern_that_is_not_a_path() {
        assert_eq!(refusal(&["hallo", "--name-only"]), None);
        assert_eq!(refusal(&["*.txt", "--name-only"]), None);
        assert_eq!(refusal(&[r">.*\.(jpg|png)", "--name-only"]), None);
        assert_eq!(
            refusal(&["hallo", "--name-only", "--mft-file", "nonexistent.bin"]),
            None
        );

        assert_eq!(
            refusal(&[r"C:\Windows\*.dll", "--name-only"]).as_deref(),
            Some("--name-only cannot be used with path patterns containing '\\' or '/'")
        );
    }

    /// The values `cmd.exe` hands over with their single quotes are refused
    /// here, so the user learns it without a daemon starting first.
    #[test]
    fn single_quoted_values_are_refused_without_a_daemon() {
        let sep = refusal(&["*.txt", "--sep", "';'"]).expect("`';'` is refused");
        assert!(
            sep.starts_with("--sep: ';' arrived with its quote characters"),
            "{sep}"
        );
        assert!(sep.contains("cmd.exe"), "{sep}");

        let pattern = refusal(&["'*.csv'"]).expect("`'*.csv'` is refused");
        assert!(
            pattern.starts_with("pattern: '*.csv' arrived with its quote characters"),
            "{pattern}"
        );
    }

    /// An unknown flag is named; a first token that is nearly a command gets
    /// the hint instead, and a flag further along does not.
    #[test]
    fn unknown_flags_are_named_and_command_typos_get_a_hint() {
        let unknown = refusal(&["*.txt", "--bogus"]).expect("`--bogus` is refused");
        assert_eq!(unknown, "Unknown flag: '--bogus'");

        let typo = refusal(&["--updat"]).expect("`--updat` is refused");
        assert!(
            typo.contains("Did you mean the command `uffs --update`?"),
            "{typo}"
        );

        let later = refusal(&["*.txt", "--updat"]).expect("`--updat` is refused");
        assert_eq!(later, "Unknown flag: '--updat'");
    }

    /// `--benchmark` must run the output pipeline into the sink (it is
    /// what the benchmark measures), `-v` / `--verbose` redirects it to
    /// the real stdout, and only `--no-output` skips the pass.  A value
    /// that merely contains the flag text is not the flag.
    #[test]
    fn output_mode_resolves_benchmark_verbose_and_no_output() {
        assert_eq!(OutputMode::from_args(&args(&["*.rs"])), OutputMode::Stdout);
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--profile"])),
            OutputMode::Stdout
        );
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--benchmark"])),
            OutputMode::Sink
        );
        assert_eq!(
            OutputMode::from_args(&args(&["--benchmark", "--drive", "C", "*"])),
            OutputMode::Sink
        );
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--benchmark", "-v"])),
            OutputMode::Stdout
        );
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--verbose", "--benchmark"])),
            OutputMode::Stdout
        );
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--no-output"])),
            OutputMode::Skip
        );
        assert_eq!(
            OutputMode::from_args(&args(&["*.rs", "--benchmark", "--no-output"])),
            OutputMode::Skip
        );
        assert_eq!(
            OutputMode::from_args(&args(&["--benchmark-results.txt"])),
            OutputMode::Stdout
        );
    }

    /// The sink counts every byte it is handed and never fails.
    #[test]
    fn counting_sink_counts_bytes() {
        use std::io::Write as _;
        let mut sink = super::CountingSink::default();
        sink.write_all(b"hello\n").expect("sink never fails");
        sink.write_all(b"world").expect("sink never fails");
        sink.flush().expect("sink never fails");
        assert_eq!(sink.bytes, 11);
    }

    #[test]
    fn from_cli_args_basic_search() {
        let args: Vec<String> = [
            "*.rs",
            "--drive",
            "C",
            "--format",
            "json",
            "--tz-offset",
            "-8",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        let params = SearchParams::from_cli_args(&args).expect("should parse");
        // `*.rs` is promoted to pattern="*" + ext=Some("rs") so the
        // daemon can route through the ExtensionIndex fast path in
        // `numeric_top_n::ext_fast_path` instead of the trigram + glob
        // path.  See `uffs_mft::platform::ext_pattern` for which shapes
        // qualify and `test_from_cli_args_ext_glob_promoted` in uffs-client
        // for the full rewrite semantics.
        assert_eq!(params.pattern, "*");
        assert_eq!(params.ext.as_deref(), Some("rs"));
        assert!(
            params.ext_from_name_pattern,
            "the daemon must know the extension stands for a pattern"
        );
        assert_eq!(params.drives, vec![uffs_mft::platform::DriveLetter::C]);
        assert_eq!(params.output_tz_offset_hours, Some(-8_i32));
    }

    #[test]
    fn from_cli_args_sugar_begins_with() {
        let args: Vec<String> = ["--begins-with", "report"]
            .iter()
            .map(ToString::to_string)
            .collect();
        let params = SearchParams::from_cli_args(&args).expect("should parse");
        assert_eq!(params.pattern, "report*");
    }

    #[test]
    fn from_cli_args_sugar_between() {
        let args: Vec<String> = ["*", "--between", "2026-01-01,2026-03-31"]
            .iter()
            .map(ToString::to_string)
            .collect();
        let params = SearchParams::from_cli_args(&args).expect("should parse");
        assert_eq!(params.newer.as_deref(), Some("2026-01-01"));
        assert_eq!(params.older.as_deref(), Some("2026-03-31"));
    }
}
