// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The extension filter: what passes it, on a record and on a drive.
//!
//! [`SearchFilters`]' extension methods live here, beside the pure helpers
//! they are built from, so the extension-handling contract is in one place:
//!
//! - [`SearchFilters::resolve_ext_ids_for_drive`],
//!   [`SearchFilters::for_each_ext_candidate`] — the filter on one drive.
//! - [`SearchFilters::has_allowed_extension`], [`SearchFilters::is_dot_name`] —
//!   the filter on one record.
//! - [`ExtTerms`] — what a bloom is asked before a drive is searched.
//! - [`lowercase_into`] — zero-alloc lowercase into a reusable buffer.
//! - [`extension_matches_filter`] — mixed-case-safe equality for `--ext` tokens
//!   against a normalized extension.
//! - [`extract_extension_after_dot`] — dot-gated extractor matching
//!   `uffs_mft::index::base::MftIndex::intern_extension` semantics (dotless /
//!   dotfile / trailing-dot all return `""`).

use alloc::borrow::Cow;
use core::ops::ControlFlow;

use uffs_text::case_fold::CaseFold;

use super::SearchFilters;
use crate::compact::{CompactRecord, DriveCompactIndex};
use crate::search::backend::FilterMode;

/// The names an extension filter can match, as a bloom is asked for them.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExtTerms<'filters> {
    /// [`SearchFilters::extensions`].
    pub extensions: &'filters [String],
    /// [`SearchFilters::dot_names`].
    pub dot_names: &'filters [String],
}

impl<'filters> ExtTerms<'filters> {
    /// The terms of an `--ext` filter: extensions, no dot-names.
    #[must_use]
    pub const fn extensions(extensions: &'filters [String]) -> Self {
        Self {
            extensions,
            dot_names: &[],
        }
    }

    /// Whether there is no extension filter.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.extensions.is_empty()
    }
}

impl SearchFilters {
    /// The names this extension filter can match.
    #[must_use]
    pub fn ext_terms(&self) -> ExtTerms<'_> {
        ExtTerms {
            extensions: &self.extensions,
            dot_names: &self.dot_names,
        }
    }

    /// Pre-resolve extension filter strings to `u16` IDs for a specific
    /// drive.  Call this **once per drive** before the hot record loop.
    pub(crate) fn resolve_ext_ids_for_drive(&mut self, drive: &DriveCompactIndex) {
        if self.extensions.is_empty() {
            self.resolved_ext_ids.clear();
            self.resolved_dot_records.clear();
            tracing::trace!(drive = %drive.letter, "no extension filter active for drive");
            return;
        }

        self.resolved_ext_ids = drive.resolve_ext_ids(&self.extensions);
        self.resolved_dot_records = drive.records_named(&self.dot_names);

        let requested_lower = self
            .extensions
            .iter()
            .map(|ext| ext.to_lowercase())
            .collect::<Vec<_>>();
        let lowercase_only_hits = requested_lower
            .iter()
            .filter(|ext| {
                drive
                    .ext_names
                    .iter()
                    .any(|name| name.as_ref() == ext.as_str())
            })
            .cloned()
            .collect::<Vec<_>>();
        let sample_ext_names = drive
            .ext_names
            .iter()
            .filter(|name| !name.is_empty())
            .take(8)
            .map(AsRef::as_ref)
            .collect::<Vec<_>>();

        tracing::debug!(
            drive = %drive.letter,
            requested_extensions = ?self.extensions,
            requested_lowercase = ?requested_lower,
            resolved_ext_ids = ?self.resolved_ext_ids,
            dot_name_records = self.resolved_dot_records.len(),
            lowercase_only_hits = ?lowercase_only_hits,
            ext_name_count = drive.ext_names.len(),
            ext_name_sample = ?sample_ext_names,
            "extension filter resolution for drive"
        );
    }

    /// Filter by the extensions a name pattern asked for (`*.rs`,
    /// `>\\.(rs|toml)$`): lowercase, no dot.
    ///
    /// Unlike `--ext rs`, such a pattern also matches the file named exactly
    /// `.rs`, which has no extension: a dotfile never has one.  Those names
    /// go into [`Self::dot_names`], so the filter returns what the pattern
    /// would.
    pub fn set_extensions_from_name_pattern(&mut self, extensions: Vec<String>) {
        self.dot_names = dot_names_of(&extensions);
        self.extensions = extensions;
    }

    /// Whether the extension filter, as last resolved, can match a record of
    /// that drive.
    pub(crate) const fn has_ext_candidates(&self) -> bool {
        !self.resolved_ext_ids.is_empty() || !self.resolved_dot_records.is_empty()
    }

    /// Visit each record of `drive` an extension-only search returns, until
    /// `visit` breaks or the search is cancelled: the extension buckets, then
    /// the dot-names.  The filter must be resolved for `drive`.
    ///
    /// A visited record is live and has passed `filter_mode`, `hide_system`
    /// and `hide_ads` - every check [`Self::is_ext_only`] leaves besides the
    /// extension itself.  A dot-name has no extension, so no record is
    /// visited twice.
    pub(crate) fn for_each_ext_candidate(
        &self,
        drive: &DriveCompactIndex,
        filter_mode: FilterMode,
        mut visit: impl FnMut(u32, &CompactRecord) -> ControlFlow<()>,
    ) {
        let buckets = self
            .resolved_ext_ids
            .iter()
            .map(|&ext_id| drive.records_with_ext(ext_id))
            .chain(core::iter::once(Cow::Borrowed(
                self.resolved_dot_records.as_slice(),
            )));
        let mut visited = 0_usize;
        for bucket in buckets {
            for &rec_idx in bucket.iter() {
                if self.cancelled_at(visited) {
                    return;
                }
                visited += 1;
                let Some(rec) = drive.records.get(rec_idx as usize) else {
                    continue;
                };
                if self.ext_candidate_passes(rec, &drive.names, filter_mode)
                    && visit(rec_idx, rec).is_break()
                {
                    return;
                }
            }
        }
    }

    /// The checks an extension-only search makes on a record its extension
    /// filter admits: live, `filter_mode`, `hide_system`, `hide_ads`.
    fn ext_candidate_passes(
        &self,
        rec: &CompactRecord,
        names: &[u8],
        filter_mode: FilterMode,
    ) -> bool {
        if rec.name_len == 0 {
            return false;
        }
        if matches!(filter_mode, FilterMode::FilesOnly) && rec.is_directory() {
            return false;
        }
        if self.hide_system && rec.is_system_metafile(names) {
            return false;
        }
        !(self.hide_ads && memchr::memchr(b':', rec.name(names).as_bytes()).is_some())
    }

    /// Whether `rec` passes the extension filter: no filter, an allowed
    /// extension, or - for a record without an extension - a dot-name.
    pub(super) fn admits_by_extension(
        &self,
        rec: &CompactRecord,
        names: &[u8],
        fold_buf: &mut Vec<u8>,
        fold: CaseFold,
    ) -> bool {
        self.extensions.is_empty()
            || self.has_allowed_extension(rec, names, fold_buf)
            || (rec.extension_id == 0 && self.is_dot_name(rec.name(names), fold))
    }

    /// Whether `rec`'s extension is one of [`Self::extensions`].
    fn has_allowed_extension(
        &self,
        rec: &CompactRecord,
        names: &[u8],
        fold_buf: &mut Vec<u8>,
    ) -> bool {
        if !self.resolved_ext_ids.is_empty() {
            // Fast path: compare pre-resolved u16 IDs (O(1) per record).
            return self.resolved_ext_ids.contains(&rec.extension_id);
        }
        // Fallback for callers that did not call resolve_ext_ids_for_drive.
        // Uses the same dot-gated extraction as `intern_extension` so a
        // dotless record (extension_id = 0 in the compact index) never
        // matches an `--ext foo` filter just because its name happens to
        // equal `foo`.  See `extract_extension_after_dot` for the
        // regression pin covering this behaviour.
        let ext = extract_extension_after_dot(rec.name(names));
        if ext.is_empty() {
            return false;
        }
        let normalized_ext = lowercase_into(ext, fold_buf);
        self.extensions
            .iter()
            .any(|allowed| extension_matches_filter(allowed, normalized_ext))
    }

    /// Whether `name` is one of [`Self::dot_names`], as NTFS compares names.
    pub(super) fn is_dot_name(&self, name: &str, fold: CaseFold) -> bool {
        self.dot_names
            .iter()
            .any(|dot_name| fold.cmp_str(name, dot_name).is_eq())
    }
}

/// The whole names an extension pattern matches beside its extensions:
/// `.rs` for `rs`.
pub(super) fn dot_names_of(extensions: &[String]) -> Vec<String> {
    extensions.iter().map(|ext| format!(".{ext}")).collect()
}

/// Lowercase a string into a reusable UTF-8 buffer and return the borrowed
/// string view.
pub(crate) fn lowercase_into<'a>(input: &str, buf: &'a mut Vec<u8>) -> &'a str {
    buf.clear();
    for ch in input.chars() {
        for lower in ch.to_lowercase() {
            let mut char_buf = [0_u8; 4];
            let encoded = lower.encode_utf8(&mut char_buf);
            buf.extend_from_slice(encoded.as_bytes());
        }
    }
    core::str::from_utf8(buf.as_slice()).map_or("", |lowered| lowered)
}

/// Return `true` if a normalized extension matches an allowed filter token.
///
/// The fast/common path compares already-lowercased strings directly. The
/// fallback branch keeps manual test fixtures and any direct struct
/// construction robust if a caller supplied mixed-case extension tokens.
#[must_use]
pub(in crate::search) fn extension_matches_filter(
    allowed: &str,
    normalized_extension: &str,
) -> bool {
    allowed == normalized_extension || allowed.to_lowercase() == normalized_extension
}

/// Extract the filename's extension using the same rules as
/// [`uffs_mft::index::MftIndex::intern_extension`]:
///
/// - Dotless names (e.g. `dbt`, `README`) have no extension.
/// - Hidden files (e.g. `.gitignore`) have no extension.
/// - Trailing-dot names (e.g. `foo.`) have no extension.
/// - Otherwise, the extension is the slice after the last `.`.
///
/// Returning `""` for dotless names keeps this helper aligned with the
/// MFT indexer's `extension_id = 0` assignment, so the fallback
/// `matches_record` path (used when `resolve_ext_ids_for_drive` wasn't
/// called by the caller) reports the same match set as the fast path
/// that compares pre-resolved `extension_id` values.
///
/// Regression pin (2026-04-21): the previous `name.rsplit('.').next().
/// unwrap_or("")` returned the whole name for dotless inputs, so a
/// directory literally named `dbt` matched `--ext dbt` even though the
/// indexer assigned it `extension_id = 0`.  See the `C:ext_rare` row
/// in `@/Users/rnio/Private/Github/UltraFastFileSearch/LOG/Output_cache_new:
/// 323,785`.
#[must_use]
#[inline]
pub(crate) fn extract_extension_after_dot(filename: &str) -> &str {
    let Some(dot_pos) = filename.rfind('.') else {
        return "";
    };
    // Exclude ".gitignore"-style hidden files (dot at start) and "foo."
    // (dot at end).  `filename.get(...)` preserves UTF-8 boundaries.
    if dot_pos == 0 || dot_pos >= filename.len() - 1 {
        return "";
    }
    filename.get(dot_pos + 1..).unwrap_or("")
}
