// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! How the last refresh ended, for the daemon status display.
//!
//! A `refresh` answers as soon as the work is queued, and the daemon goes
//! back to "running" however it ends. The status is therefore where a
//! person reads what it did: which drives were read again, which were
//! left alone, and which failed and why.

use uffs_client::protocol::response::{RefreshReport, StatusResponse};
use uffs_mft::platform::DriveLetter;
use uffs_statusfmt::{Palette, field};

use crate::commands::daemon_tiering::format_ms_ago;

/// The status lines for one finished refresh.
#[derive(Debug, PartialEq, Eq)]
struct RefreshLines {
    /// When it finished and what happened to which drives.
    summary: String,
    /// One entry per drive that could not be reloaded, with the reason.
    failures: Vec<String>,
}

/// Print the `Refresh` field, and under it one line for each drive that
/// failed. Prints nothing when the daemon has not finished a refresh.
#[expect(clippy::print_stdout, reason = "CLI user-facing output")]
pub(crate) fn print_last_refresh(palette: Palette, status: &StatusResponse, width: usize) {
    let Some(report) = status.last_refresh.as_ref() else {
        return;
    };
    let lines = describe(report, &finished(report.finished_unix_ms));
    println!("{}", field(palette, "Refresh", &lines.summary, width));
    let indent = " ".repeat(width.saturating_add(4));
    for failure in &lines.failures {
        println!("{indent}{}", palette.red(failure));
    }
}

/// When the refresh ended, in words (`"3m ago"`).
///
/// A report without a time (zero) comes from a daemon that did not set
/// one; it reads as "finished" so the line does not claim an age.
fn finished(finished_unix_ms: u64) -> String {
    match i64::try_from(finished_unix_ms) {
        Ok(unix_ms) if unix_ms > 0 => format_ms_ago(unix_ms),
        Ok(_) | Err(_) => "finished".to_owned(),
    }
}

/// Put `report` into words; `when` says when it ended.
fn describe(report: &RefreshReport, when: &str) -> RefreshLines {
    let mut parts = vec![when.to_owned()];
    if !report.reloaded.is_empty() {
        parts.push(format!(
            "reloaded {}",
            drive_list(report.reloaded.iter().copied())
        ));
    }
    if !report.skipped.is_empty() {
        parts.push(format!(
            "skipped {} (not in memory)",
            drive_list(report.skipped.iter().copied())
        ));
    }
    if !report.failed.is_empty() {
        parts.push(format!(
            "failed {}",
            drive_list(report.failed.iter().map(|failure| failure.drive))
        ));
    }
    if parts.len() == 1 {
        parts.push("no drive to reload".to_owned());
    }
    RefreshLines {
        summary: parts.join(" \u{b7} "),
        failures: report
            .failed
            .iter()
            .map(|failure| format!("{}: {}", failure.drive, failure.reason))
            .collect(),
    }
}

/// `C:, D:` for the given letters.
fn drive_list<Letters: Iterator<Item = DriveLetter>>(letters: Letters) -> String {
    letters
        .map(|letter| format!("{letter}:"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use uffs_client::protocol::response::{RefreshFailure, RefreshReport};
    use uffs_mft::platform::DriveLetter;

    use super::{RefreshLines, describe, finished};

    /// Every drive of the report is named under what happened to it, and a
    /// failed drive gets its reason on a line of its own.
    #[test]
    fn each_drive_is_named_under_what_happened_to_it() {
        let report = RefreshReport {
            reloaded: vec![DriveLetter::C, DriveLetter::D],
            skipped: vec![DriveLetter::E],
            failed: vec![RefreshFailure {
                drive: DriveLetter::F,
                reason: "the volume is locked".to_owned(),
            }],
            finished_unix_ms: 1,
        };
        assert_eq!(describe(&report, "3m ago"), RefreshLines {
            summary: "3m ago \u{b7} reloaded C:, D: \u{b7} skipped E: (not in memory) \u{b7} \
                          failed F:"
                .to_owned(),
            failures: vec!["F: the volume is locked".to_owned()],
        });
    }

    /// A clean refresh is one line and names no outcome that did not occur.
    #[test]
    fn a_clean_refresh_is_one_line() {
        let report = RefreshReport {
            reloaded: vec![DriveLetter::C],
            ..RefreshReport::default()
        };
        assert_eq!(describe(&report, "just now"), RefreshLines {
            summary: "just now \u{b7} reloaded C:".to_owned(),
            failures: Vec::new(),
        });
    }

    /// A refresh that found nothing in memory says so instead of ending
    /// on the time alone.
    #[test]
    fn a_refresh_with_no_drive_says_so() {
        assert_eq!(
            describe(&RefreshReport::default(), "just now").summary,
            "just now \u{b7} no drive to reload"
        );
    }

    /// A report without a time does not claim an age.
    #[test]
    fn a_report_without_a_time_claims_no_age() {
        assert_eq!(finished(0), "finished");
        assert_eq!(finished(u64::MAX), "finished");
    }
}
