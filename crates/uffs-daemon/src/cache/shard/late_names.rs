// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Names the journal reported for a parked drive after its bloom was taken.
//!
//! A parked drive keeps a bloom so that a search for an extension the drive
//! does not hold can leave it parked.  The bloom is a snapshot of the body
//! at the moment it was released, and the journal keeps reporting changes
//! afterwards: they cannot be applied without a body, so they are held for
//! the next promote.  A file created in that time is on the drive and not in
//! the bloom, and a search for its extension skipped the only drive that
//! held it.
//!
//! [`LateNames`] closes that: every change that reaches a parked drive adds
//! its name here, and the skip decision asks both.  It only ever makes a
//! search promote a drive it would have skipped, never the reverse.

use std::sync::{Mutex, PoisonError};

use uffs_core::CaseFold;
use uffs_core::bloom::Bloom;
use uffs_core::search::bloom_skip::{BloomDecision, decide_for_ext_filter};
use uffs_core::search::filters::ExtTerms;
use uffs_mft::usn::FileChange;

/// Changes the bloom is sized for.  Past it the false-positive rate rises,
/// which costs a needless promote and never a missed file.
const SIZED_FOR_CHANGES: usize = 100_000;

/// Target false-positive rate, the one the drive blooms use.
const TARGET_FPR: f64 = 0.01;

/// The names of the changes a parked drive has been sent.
#[derive(Debug)]
pub(crate) struct LateNames {
    /// `None` until the first change: a drive nobody writes to pays nothing.
    bloom: Mutex<Option<Bloom>>,
}

impl LateNames {
    /// No change noted.
    pub(crate) const fn new() -> Self {
        Self {
            bloom: Mutex::new(None),
        }
    }

    /// Add the names `changes` bring to the drive.  A deletion brings none.
    pub(crate) fn note(&self, fold: CaseFold, changes: &[FileChange]) {
        let mut named = changes
            .iter()
            .filter(|change| !change.deleted && !change.filename.is_empty())
            .peekable();
        if named.peek().is_none() {
            return;
        }
        let mut fold_buf: Vec<u8> = Vec::new();
        let mut guard = self.bloom.lock().unwrap_or_else(PoisonError::into_inner);
        // A name and its extension per change.
        let bloom = guard.get_or_insert_with(|| {
            Bloom::with_capacity_and_fpr(SIZED_FOR_CHANGES.saturating_mul(2), TARGET_FPR)
        });
        for change in named {
            uffs_core::compact::bloom_insert_name(bloom, fold, &change.filename, &mut fold_buf);
        }
        drop(guard);
    }

    /// Whether a name noted so far can match `terms`.  [`BloomDecision::Skip`]
    /// when no change has been noted.
    pub(crate) fn decide(&self, fold: CaseFold, terms: ExtTerms<'_>) -> BloomDecision {
        let guard = self.bloom.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().map_or(BloomDecision::Skip, |bloom| {
            decide_for_ext_filter(Some(bloom), fold, terms)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A created or renamed file's extension and name are found; a deleted
    /// file adds nothing.
    #[test]
    fn notes_created_and_renamed_names_only() {
        let late = LateNames::new();
        let fold = CaseFold::default_table();
        let pdf = vec!["pdf".to_owned()];
        let tmp = vec!["tmp".to_owned()];
        assert_eq!(
            late.decide(fold, ExtTerms::extensions(&pdf)),
            BloomDecision::Skip,
            "nothing noted yet"
        );

        late.note(fold, &[
            FileChange {
                filename: "Report.PDF".to_owned(),
                created: true,
                ..FileChange::default()
            },
            FileChange {
                filename: "gone.tmp".to_owned(),
                deleted: true,
                ..FileChange::default()
            },
        ]);

        assert_eq!(
            late.decide(fold, ExtTerms::extensions(&pdf)),
            BloomDecision::Keep
        );
        assert_eq!(
            late.decide(fold, ExtTerms::extensions(&tmp)),
            BloomDecision::Skip,
            "a deletion brings no name to the drive"
        );
    }

    /// A dot-name term finds the dotfile a change created.
    #[test]
    fn notes_a_dot_name() {
        let late = LateNames::new();
        let fold = CaseFold::default_table();
        late.note(fold, &[FileChange {
            filename: ".gitignore".to_owned(),
            created: true,
            ..FileChange::default()
        }]);
        let extensions = vec!["gitignore".to_owned()];
        let dot_names = vec![".gitignore".to_owned()];
        assert_eq!(
            late.decide(fold, ExtTerms {
                extensions: &extensions,
                dot_names: &dot_names,
            }),
            BloomDecision::Keep
        );
        assert_eq!(
            late.decide(fold, ExtTerms::extensions(&extensions)),
            BloomDecision::Skip,
            "`.gitignore` has no extension"
        );
    }
}
