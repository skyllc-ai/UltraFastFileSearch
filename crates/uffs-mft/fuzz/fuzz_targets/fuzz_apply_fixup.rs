// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Fuzz target for MFT fixup (Update Sequence Array) application.
//!
//! Feeds arbitrary bytes to `apply_fixup`.  It may not panic (the offsets
//! and counts it reads come from the record itself, so a wrong bound is an
//! out-of-range write), and whatever it answers:
//!
//! - it accepts only a record that starts with the `FILE` magic;
//! - it changes nothing but the last two bytes of a sector, the two the
//!   fixup exists to restore.
//!
//! Run in `crates/uffs-mft` with: `cargo fuzz run fuzz_apply_fixup`

#![no_main]

use libfuzzer_sys::fuzz_target;
use uffs_mft::parse::apply_fixup;

/// Bytes in a sector, as NTFS counts them for the fixup.
const SECTOR_SIZE: usize = 512;

fuzz_target!(|data: &[u8]| {
    // `apply_fixup` works in place: keep the input to compare against.
    let mut buffer = data.to_vec();
    let accepted = apply_fixup(&mut buffer);

    if accepted {
        assert!(
            data.starts_with(b"FILE"),
            "a record without the FILE magic was accepted"
        );
    }
    for (offset, (before, after)) in data.iter().zip(&buffer).enumerate() {
        assert!(
            before == after || offset % SECTOR_SIZE >= SECTOR_SIZE - 2,
            "byte {offset} changed, and it is not one of the last two of a sector"
        );
    }
});
