// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Fuzz target for MFT record parsing.
//!
//! Feeds arbitrary bytes to the three record parsers.  None of them may
//! panic, and what they return has to hold together:
//!
//! - `parse_record` returns the base record of `parse_record_full`, or
//!   nothing when that is an extension record or a skip;
//! - a base record carries the record number it was parsed for;
//! - `parse_record_zero_alloc` skips a record whose fixup fails, and for any
//!   other returns the kind of result `parse_record_full` returns for the
//!   fixed-up bytes.
//!
//! MFT records are typically 1024 bytes, but every size is tried.
//!
//! Run in `crates/uffs-mft` with: `cargo fuzz run fuzz_parse_record`

#![no_main]

use core::mem::discriminant;

use libfuzzer_sys::fuzz_target;
use uffs_mft::parse::{
    ParseResult, apply_fixup, parse_record, parse_record_full, parse_record_zero_alloc,
};

/// The record numbers each input is parsed for: the first record, the root
/// directory, and the largest value the argument can hold.
const RECORD_NUMBERS: [u64; 3] = [0, 5, u64::MAX];

fuzz_target!(|data: &[u8]| {
    for frs in RECORD_NUMBERS {
        let full = parse_record_full(data, frs);
        let base = parse_record(data, frs);
        assert_eq!(
            base.is_some(),
            matches!(full, ParseResult::Base(_)),
            "parse_record returns the base record of parse_record_full, or nothing"
        );
        if let Some(record) = base {
            assert_eq!(
                record.frs.raw(),
                frs,
                "a base record carries the record number it was parsed for"
            );
        }
    }

    let mut fixed = data.to_vec();
    let expected = if apply_fixup(&mut fixed) {
        parse_record_full(&fixed, 0)
    } else {
        ParseResult::Skip
    };
    assert_eq!(
        discriminant(&parse_record_zero_alloc(data, 0)),
        discriminant(&expected),
        "parse_record_zero_alloc is fixup, then parse_record_full"
    );
});
