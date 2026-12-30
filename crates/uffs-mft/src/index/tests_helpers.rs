// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Shared helpers for split `index` tests.

use super::*;

/// Append a filename to the main index names buffer and return its packed
/// reference.
pub(super) fn push_index_name(index: &mut MftIndex, name: &str) -> IndexNameRef {
    let offset = index.add_name(name);
    IndexNameRef::new(
        offset,
        u16::try_from(name.len()).unwrap(),
        name.is_ascii(),
        IndexNameRef::NO_EXTENSION,
    )
}
