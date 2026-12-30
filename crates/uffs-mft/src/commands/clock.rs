// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Wall-clock stamps for the reports and file names the tool commands write.
//!
//! Local stamps use the operating system's current offset
//! ([`uffs_mft::local_utc_offset_secs`]), the same number the host report
//! prints as `utc_offset_minutes`, so a report never disagrees with itself.

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;

/// Prints whole seconds: a capture stamp needs no fraction.
const TO_THE_SECOND: DateTimePrinter = DateTimePrinter::new().precision(Some(0));

/// The current time in UTC, RFC 3339 to the second (`2026-07-05T18:22:04Z`).
pub(crate) fn utc_stamp() -> String {
    TO_THE_SECOND.timestamp_to_string(&Timestamp::now())
}

/// The host's current offset from UTC in jiff's type; UTC when the operating
/// system reports a value that is no offset.
#[cfg(any(windows, test))]
fn local_offset() -> jiff::tz::Offset {
    jiff::tz::Offset::from_seconds(uffs_mft::local_utc_offset_secs())
        .unwrap_or(jiff::tz::Offset::UTC)
}

/// The current local time with its offset, RFC 3339
/// (`2026-07-05T11:22:04.123456789-07:00`).
#[cfg(any(windows, test))]
pub(crate) fn local_stamp() -> String {
    DateTimePrinter::new().timestamp_with_offset_to_string(&Timestamp::now(), local_offset())
}

/// The current local time in the compact form used in file names
/// (`20260705_112204`).
#[cfg(any(windows, test))]
pub(crate) fn local_file_stamp() -> String {
    let now = Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::fixed(local_offset()));
    format!(
        "{:04}{:02}{:02}_{:02}{:02}{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamp_is_rfc3339_to_the_second_and_reads_back_as_now() {
        let before = Timestamp::now();
        let stamp = utc_stamp();
        let after = Timestamp::now();

        assert_eq!(stamp.len(), "2026-07-05T18:22:04Z".len(), "{stamp}");
        assert!(stamp.ends_with('Z'), "{stamp}");
        let read: Timestamp = stamp.parse().expect("the stamp is RFC 3339");
        assert!(
            read.as_second() >= before.as_second() && read.as_second() <= after.as_second(),
            "{stamp} lies outside {before}..{after}"
        );
    }

    #[test]
    fn local_stamp_is_the_same_instant_written_with_the_hosts_offset() {
        let before = Timestamp::now();
        let stamp = local_stamp();
        let after = Timestamp::now();

        let read: Timestamp = stamp.parse().expect("the stamp is RFC 3339");
        assert!(
            read >= before && read <= after,
            "{stamp} lies outside {before}..{after}"
        );

        let offset_secs = uffs_mft::local_utc_offset_secs();
        let sign = if offset_secs < 0_i32 { '-' } else { '+' };
        let minutes = offset_secs.unsigned_abs() / 60;
        let written = format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60);
        assert!(
            stamp.ends_with(&written),
            "{stamp} does not end in {written}"
        );
    }

    #[test]
    fn local_file_stamp_is_fifteen_characters_of_date_underscore_time() {
        let stamp = local_file_stamp();
        let (date, time) = stamp
            .split_once('_')
            .expect("date and time joined by an underscore");

        assert_eq!(date.len(), 8, "{stamp}");
        assert_eq!(time.len(), 6, "{stamp}");
        assert!(
            date.bytes()
                .chain(time.bytes())
                .all(|byte| byte.is_ascii_digit()),
            "{stamp}"
        );
        assert!(date.starts_with("20"), "{stamp}");
    }
}
