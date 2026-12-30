// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The host's current offset from UTC, asked of the operating system.
//!
//! UFFS shows file times the way Windows does: `FileTimeToLocalFileTime()`
//! applies the offset that is in force NOW to every timestamp, whatever the
//! daylight-saving rule was on the day the file was written.  One number is
//! therefore enough, and it has to be the operating system's own answer:
//! Windows follows the "adjust for daylight saving time automatically"
//! switch and custom zones, which a time zone database looked up by zone
//! name does not.
//!
//! Every place that needs the offset reads it here: the CLI for its own
//! output, the daemon for `--out=file` and the CSV blob, and the tool
//! commands for the time stamps in their reports.  It lives in this crate
//! because the `unsafe` FFI it takes is already at home here, and because
//! both `uffs-core` and `uffs-client` depend on it.

/// Returns the local UTC offset in seconds (e.g. `-25200` for PDT / UTC−7).
///
/// The offset is the one in force at the moment of the call.  A caller that
/// formats many timestamps reads it once and reuses it.
///
/// Falls back to `0` (UTC) on any platform error.
#[must_use]
pub fn local_utc_offset_secs() -> i32 {
    platform_tz::utc_offset_secs()
}

/// Platform-specific UTC offset detection.
#[cfg(unix)]
mod platform_tz {
    /// Get local UTC offset via `libc::localtime_r` → `tm_gmtoff`.
    #[expect(unsafe_code, reason = "FFI call to libc localtime_r")]
    pub(super) fn utc_offset_secs() -> i32 {
        use std::time::{SystemTime, UNIX_EPOCH};

        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |dur| dur.as_secs());

        // The type of `epoch` is the one `localtime_r` takes, inferred from
        // the call below and never named here.  `time_t` is `c_long` on
        // macOS and `i64` on Linux, and the `libc` crate marks the name
        // deprecated on musl, where its width is going to change: code that
        // names it warns in the static Linux release build, and a cast
        // written for one width is wrong for another.  A count of seconds
        // that does not fit is answered like every other failure here.
        let Ok(epoch) = secs.try_into() else {
            return 0; // fallback to UTC
        };

        // Safety: `core::mem::zeroed()` produces a valid `libc::tm` —
        // it is a plain-old-data struct with no invariants.
        let mut tm_buf: libc::tm = unsafe { core::mem::zeroed() };
        // Safety: `localtime_r` is the thread-safe variant; we provide
        // a valid `time_t` pointer and a valid output buffer pointer.
        let result = unsafe { libc::localtime_r(&raw const epoch, &raw mut tm_buf) };
        if result.is_null() {
            return 0; // fallback to UTC
        }

        // `tm_gmtoff` is at most ±50400 (±14h) by POSIX timezone spec,
        // so the saturating `try_from` fallbacks are unreachable.  This
        // replaces the previous truncating `as i32` cast.
        i32::try_from(tm_buf.tm_gmtoff).unwrap_or(0)
    }
}

/// Platform-specific UTC offset detection.
#[cfg(windows)]
mod platform_tz {
    /// `GetTimeZoneInformation` returns `2` when daylight saving is active.
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

    /// Get local UTC offset via `GetTimeZoneInformation`.
    #[expect(unsafe_code, reason = "FFI call to Win32 GetTimeZoneInformation")]
    pub(super) fn utc_offset_secs() -> i32 {
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

        let mut tz_info = TIME_ZONE_INFORMATION::default();
        // SAFETY: passing a valid mutable pointer to a stack-allocated
        // struct that outlives the call.
        let result = unsafe { GetTimeZoneInformation(core::ptr::from_mut(&mut tz_info)) };

        // `Bias` is in minutes, UTC = LocalTime + Bias.
        // `DaylightBias` is typically −60 (summer), 0 otherwise.
        let total_bias_minutes = if result == TIME_ZONE_ID_DAYLIGHT {
            tz_info.Bias + tz_info.DaylightBias
        } else {
            tz_info.Bias
        };

        // Convert from "bias" (UTC = Local + Bias) to "offset" (Local = UTC +
        // offset). offset = −Bias.  `Bias` is documented as
        // signed-minutes in range ±14 hours, so `× 60` stays well
        // within `i32`.
        -(total_bias_minutes * 60)
    }
}

/// Fallback for non-Unix, non-Windows platforms.
#[cfg(not(any(unix, windows)))]
mod platform_tz {
    /// Returns 0 (UTC) — no platform API available.
    pub(super) const fn utc_offset_secs() -> i32 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::local_utc_offset_secs;

    /// The widest offsets in use are UTC−12 and UTC+14.
    const WIDEST_OFFSET_SECS: u32 = 14 * 3_600;

    #[test]
    fn the_offset_is_one_a_zone_can_have() {
        let offset = local_utc_offset_secs();

        assert!(
            offset.unsigned_abs() <= WIDEST_OFFSET_SECS,
            "{offset} s is no zone's offset"
        );
        assert_eq!(
            offset % 60_i32,
            0_i32,
            "{offset} s is not a whole number of minutes"
        );
    }

    /// On Unix the operating system and a time zone database read the same
    /// zone files, so a second, independent reading has to agree.  (Windows
    /// is left out on purpose: there the two differ when "adjust for
    /// daylight saving time automatically" is off, which is the reason this
    /// function asks the operating system.)
    #[cfg(unix)]
    #[test]
    fn the_offset_agrees_with_an_independent_reading() {
        let independent = || {
            jiff::tz::TimeZone::system()
                .to_offset(jiff::Timestamp::now())
                .seconds()
        };

        // Read the independent value on both sides, so that a clock change
        // between two reads cannot fail the test.
        let before = independent();
        let ours = local_utc_offset_secs();
        let after = independent();

        assert!(
            ours == before || ours == after,
            "the operating system says {ours} s, the zone database {before} s then {after} s"
        );
    }
}
