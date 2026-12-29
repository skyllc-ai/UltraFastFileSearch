// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The drive's bloom and path trie keep up with [`super::apply_usn_patch`].
//!
//! Both are built with the index and then asked before a search opens the
//! drive.  They used to stay as built: the journal added files to the
//! records and the bloom went on answering for the drive as it had been.
//!
//! Sibling file (the `compact_loader_tests.rs` pattern) so both stay under
//! the workspace file-size policy. Reuses that sibling's synthetic-drive
//! fixture via `super::tests::make_synthetic_drive`.

use uffs_mft::usn::FileChange;

use super::apply_usn_patch;
use super::tests::make_synthetic_drive;

/// The bloom is asked "can this drive hold this extension, this name" before
/// a search opens the drive, and a "no" skips the drive.  A file the USN
/// journal creates or renames must therefore reach the bloom with the same
/// patch that adds it to the records: a bloom left as it was built answered
/// "no" for an extension first seen after the build, and `--ext pdf` skipped
/// the one drive that held the new `report.pdf`.
#[test]
fn apply_usn_patch_adds_created_and_renamed_names_to_the_bloom() {
    let mut drive = make_synthetic_drive();
    // An empty bloom holds nothing, so every key found below was put there
    // by the patch.
    drive.bloom = Some(crate::bloom::Bloom::with_capacity_and_fpr(64, 0.01));

    let changes = vec![
        FileChange {
            frs: 13_u64.into(),
            parent_frs: 5_u64.into(),
            filename: "report.pdf".to_owned(),
            created: true,
            ..FileChange::default()
        },
        FileChange {
            frs: 11_u64.into(),
            parent_frs: 5_u64.into(),
            filename: "notes.org".to_owned(),
            renamed: true,
            ..FileChange::default()
        },
    ];
    let stats = apply_usn_patch(&mut drive, &changes);
    assert_eq!((stats.created, stats.renamed), (1, 1), "both changes apply");

    let bloom = drive.bloom.as_ref().expect("bloom present");
    for key in ["pdf", "REPORT.PDF", "org", "NOTES.ORG"] {
        assert!(
            bloom.contains(key.as_bytes()),
            "the bloom must hold {key:?}"
        );
    }
}

/// Folding the overlay back into the bases rebuilds the bloom and the path
/// trie with them, so the cache written next holds filters that describe
/// the records beside them.
#[test]
fn compact_base_rebuilds_the_bloom_and_the_path_trie() {
    let mut drive = make_synthetic_drive();
    drive.bloom = Some(crate::bloom::Bloom::with_capacity_and_fpr(1, 0.01));
    drive.path_trie = Some(crate::path_trie::PathTrie::build(&[], &[]));
    drive.fold_delta_for_save();
    assert!(
        !drive
            .bloom
            .as_ref()
            .is_some_and(|bloom| bloom.contains(b"FOO.TXT")),
        "no overlay, nothing to fold: the filters are left alone"
    );

    let stats = apply_usn_patch(&mut drive, &[FileChange {
        frs: 13_u64.into(),
        parent_frs: 5_u64.into(),
        filename: "report.pdf".to_owned(),
        created: true,
        ..FileChange::default()
    }]);
    assert_eq!(stats.created, 1, "the create should have applied");
    drive.fold_delta_for_save();

    let bloom = drive.bloom.as_ref().expect("bloom present");
    // (The fixture interns no extensions of its own; `pdf` came with the
    // patch.)
    for key in ["FOO.TXT", "BAR.RS", "REPORT.PDF", "pdf"] {
        assert!(
            bloom.contains(key.as_bytes()),
            "rebuilt bloom holds {key:?}"
        );
    }
    assert_eq!(
        drive
            .path_trie
            .as_ref()
            .map(crate::path_trie::PathTrie::len),
        Some(1),
        "the rebuilt path trie holds the drive's one directory"
    );
}

/// A dotfile the journal creates is found by name through the overlay: the
/// lookup behind `*.gitignore` on a drive that was indexed before the file
/// existed.  A two-character name takes the scan instead of the trigrams.
#[test]
fn records_named_finds_a_dot_name_the_journal_created() {
    let mut drive = make_synthetic_drive();
    drive.bloom = Some(drive.build_bloom());
    let dot_names = [".gitignore".to_owned(), ".c".to_owned()];
    assert_eq!(drive.records_named(&dot_names), Vec::<u32>::new());

    let first_new = u32::try_from(drive.records.len()).expect("idx fits u32");
    let stats = apply_usn_patch(&mut drive, &[
        FileChange {
            frs: 13_u64.into(),
            parent_frs: 5_u64.into(),
            filename: ".GitIgnore".to_owned(),
            created: true,
            ..FileChange::default()
        },
        FileChange {
            frs: 14_u64.into(),
            parent_frs: 5_u64.into(),
            filename: ".c".to_owned(),
            created: true,
            ..FileChange::default()
        },
    ]);
    assert_eq!(stats.created, 2, "both creates apply");

    let mut found = drive.records_named(&dot_names);
    found.sort_unstable();
    assert_eq!(found, [first_new, first_new + 1]);
}
