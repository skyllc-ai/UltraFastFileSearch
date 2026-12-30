// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Multi-sector fixup application for raw MFT record buffers.

use crate::ntfs::{apply_usa_fixup, parse_multi_sector_header};

/// Applies the multi-sector fixup (Update Sequence Array) to a `FILE`
/// record.
///
/// NTFS uses a fixup mechanism to detect torn writes. The last two bytes
/// of each sector are replaced with a check value, and the original bytes
/// are stored in the Update Sequence Array.
///
/// # Arguments
///
/// * `data` - The record data (must be mutable)
///
/// # Returns
///
/// `true` if the fixup was successful, `false` if the record is corrupted.
/// After `false` the buffer is either untouched (no `FILE` magic, or an
/// unusable array) or has every sector end restored (a torn write) — see
/// [`apply_usa_fixup`], which does the work.  A caller that goes on with the
/// record after `false` reads damaged data and has to say so.
#[must_use]
pub fn apply_fixup(data: &mut [u8]) -> bool {
    let Some(header) = parse_multi_sector_header(data) else {
        return false;
    };
    if !header.is_file_record() {
        return false;
    }
    apply_usa_fixup(data, header.usa_offset, header.usa_count)
}
