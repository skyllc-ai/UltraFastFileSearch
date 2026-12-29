// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! A name pattern that asks for an extension returns what the pattern
//! matches.
//!
//! `*.git` and `>\.git$` are answered from the extension index
//! (`uffs_mft::platform::ext_pattern`).  The index knows the extension
//! `git`; the pattern also matches the name `.git`, which has none.  These
//! tests run each pattern through every sort that has its own fast path and
//! compare with the names the pattern matches.

use alloc::sync::Arc;

use uffs_mft::index::{IndexNameRef, MftIndex, ROOT_FRS};
use uffs_mft::platform::DriveLetter;

use super::backend::{DisplayRow, DriveIndex, FilterMode, SearchRequest, search_index};
use super::field::FieldId;
use super::filters::{SearchFilterParams, SearchFilters};
use crate::compact::{DriveCompactIndex, build_compact_index};

/// Every sort an extension search can take, each with its own scan: the
/// name sort, two numeric ones, the two path ones.
const SORTS: [FieldId; 5] = [
    FieldId::Name,
    FieldId::Size,
    FieldId::Modified,
    FieldId::Path,
    FieldId::PathOnly,
];

/// A drive whose root holds an entry for each of `names`; a name ending in
/// `/` is a directory.
fn drive_with(letter: DriveLetter, names: &[&str]) -> DriveCompactIndex {
    let mut idx = MftIndex::new(letter);
    let root_off = idx.add_name(".");
    let root = idx.get_or_create(ROOT_FRS.into());
    root.stdinfo.set_directory(true);
    root.first_name.name = IndexNameRef::new(root_off, 1, true, IndexNameRef::NO_EXTENSION);
    root.first_name.parent_frs = Into::into(ROOT_FRS);

    for (frs, entry) in (200_u64..).zip(names) {
        let (name, is_dir) = entry
            .strip_suffix('/')
            .map_or((*entry, false), |dir| (dir, true));
        let n_off = idx.add_name(name);
        let n_ext = idx.intern_extension(name);
        let rec = idx.get_or_create(frs.into());
        rec.first_name.name = IndexNameRef::new(
            n_off,
            u16::try_from(name.len()).expect("name too long"),
            true,
            n_ext,
        );
        rec.first_name.parent_frs = Into::into(ROOT_FRS);
        if is_dir {
            rec.stdinfo.set_directory(true);
        } else {
            rec.stdinfo.flags = 0x20;
        }
    }
    build_compact_index(letter, &idx).0
}

/// A one-drive index over `names`.
fn index_with(names: &[&str]) -> DriveIndex {
    DriveIndex {
        drives: vec![Arc::new(drive_with(DriveLetter::C, names))],
    }
}

/// The names `request` returns under `sort`, in name order.
fn names_found(
    index: &DriveIndex,
    pattern: &str,
    filters: &mut SearchFilters,
    filter_mode: FilterMode,
    sort: FieldId,
    sort_desc: bool,
) -> Vec<String> {
    let mut request = SearchRequest::new(pattern, filters);
    request.filter_mode = filter_mode;
    let result = search_index(index, request, sort, sort_desc, &[]).expect("search runs");
    let mut names: Vec<String> = result
        .rows
        .iter()
        .map(|row| DisplayRow::name(row).to_owned())
        .collect();
    names.sort_unstable();
    names
}

/// `pattern` over `index` returns `expected` under every sort, both ways.
fn assert_pattern_finds(index: &DriveIndex, pattern: &str, expected: &[&str]) {
    for sort in SORTS {
        for sort_desc in [false, true] {
            let mut filters = SearchFilters::default();
            assert_eq!(
                names_found(
                    index,
                    pattern,
                    &mut filters,
                    FilterMode::All,
                    sort,
                    sort_desc
                ),
                expected,
                "{pattern} sorted by {sort:?} (desc: {sort_desc})"
            );
        }
    }
}

/// `>^\.git$` asks for the name `.git`. It used to be answered as "the
/// extension `git`": `bare.git` came back and `.git` did not.
#[test]
fn anchored_dot_name_regex_finds_that_name_only() {
    let index = index_with(&[".git", "bare.git", "HEAD", "a.git.txt"]);
    assert_pattern_finds(&index, ">^\\.git$", &[".git"]);

    let mut filters = SearchFilters::default();
    let _names = names_found(
        &index,
        ">^\\.git$",
        &mut filters,
        FilterMode::All,
        FieldId::Name,
        false,
    );
    assert!(filters.extensions.is_empty(), "not an extension search");
}

/// The glob and the regex for "ends in `.git`" match the name `.git` as
/// well as `bare.git`.  Answered from the extension index alone, `.git` was
/// left out: it has no extension.
#[test]
fn extension_pattern_also_finds_the_dot_name() {
    let index = index_with(&[".git", "bare.git", "HEAD", "a.git.txt", "git"]);
    for pattern in [
        "*.git",
        "*.GIT",
        ">\\.git$",
        ">.*\\.git$",
        ">^.*\\.git$",
        ">\\.(git|zzz)$",
    ] {
        assert_pattern_finds(&index, pattern, &[".git", "bare.git"]);
    }
}

/// The dot-name is found on a drive where nothing carries the extension:
/// no bucket in the extension index, no extension in the bloom.
#[test]
fn dot_name_is_found_where_the_extension_is_unknown() {
    let index = index_with(&[".gitignore", "HEAD", "notes.txt"]);
    assert_pattern_finds(&index, "*.gitignore", &[".gitignore"]);
    assert_pattern_finds(&index, ">\\.gitignore$", &[".gitignore"]);
    assert_pattern_finds(&index, "*.dll", &[]);
}

/// A drive that holds only the dot-name is searched beside one that holds
/// only the extension.
#[test]
fn dot_name_and_extension_on_different_drives() {
    let index = DriveIndex {
        drives: vec![
            Arc::new(drive_with(DriveLetter::C, &[".git", "HEAD"])),
            Arc::new(drive_with(DriveLetter::D, &["bare.git", "readme.md"])),
            Arc::new(drive_with(DriveLetter::E, &["readme.md"])),
        ],
    };
    assert_pattern_finds(&index, "*.git", &[".git", "bare.git"]);
}

/// Names are compared as NTFS compares them, and a name too short for the
/// trigram index (`.c`) is still found.
#[test]
fn dot_name_ignores_case_and_may_be_two_characters() {
    let index = index_with(&[".C", "main.c", "c", ".cc", "x.h"]);
    assert_pattern_finds(&index, "*.c", &[".C", "main.c"]);

    let upper = index_with(&[".GitIgnore", "a.GITIGNORE"]);
    assert_pattern_finds(&upper, "*.gitignore", &[".GitIgnore", "a.GITIGNORE"]);
}

/// `.git` is usually a directory.  The files-only and directories-only
/// filters apply to the dot-name as to any other match.
#[test]
fn dot_name_respects_the_file_and_directory_filter() {
    let index = index_with(&[".git/", "bare.git", "mirror.git/"]);
    for sort in SORTS {
        for (filter_mode, expected) in [
            (FilterMode::All, vec![".git", "bare.git", "mirror.git"]),
            (FilterMode::FilesOnly, vec!["bare.git"]),
            (FilterMode::DirsOnly, vec![".git", "mirror.git"]),
        ] {
            let mut filters = SearchFilters::default();
            assert_eq!(
                names_found(&index, "*.git", &mut filters, filter_mode, sort, false),
                expected,
                "*.git with {filter_mode:?} sorted by {sort:?}"
            );
        }
    }
}

/// `--ext git` asks for the extension, and a dotfile has none: `.git` stays
/// out.  Only a pattern brings the dot-name in.
#[test]
fn explicit_extension_filter_leaves_the_dot_name_out() {
    let index = index_with(&[".git", "bare.git", "HEAD"]);
    for sort in SORTS {
        let mut filters = SearchFilters::from_params(&SearchFilterParams {
            ext_filter: Some("git"),
            ..SearchFilterParams::default()
        });
        assert_eq!(filters.dot_names, Vec::<String>::new());
        assert_eq!(
            names_found(&index, "*", &mut filters, FilterMode::All, sort, false),
            ["bare.git"],
            "--ext git sorted by {sort:?}"
        );
    }
}

/// The CLI sends an extension pattern as `ext` plus the
/// `ext_from_name_pattern` flag; the filters built from that return the
/// dot-name too, and take each token as an extension, never a collection.
#[test]
fn extension_list_from_a_pattern_carries_its_dot_names() {
    let index = index_with(&[".git", "bare.git", ".code", "x.code", "main.rs"]);
    for sort in SORTS {
        let mut filters = SearchFilters::from_params(&SearchFilterParams {
            ext_filter: Some("git,code"),
            ext_from_name_pattern: true,
            ..SearchFilterParams::default()
        });
        assert_eq!(
            filters.extensions,
            ["git", "code"],
            "`code` is not expanded"
        );
        assert_eq!(filters.dot_names, [".git", ".code"]);
        assert_eq!(
            names_found(&index, "*", &mut filters, FilterMode::All, sort, false),
            [".code", ".git", "bare.git", "x.code"],
            "sorted by {sort:?}"
        );
    }
}

/// A type that is a list of extensions excludes the dot-name: the file
/// `.rs` has no extension and so is not source code.
#[test]
fn extension_type_filter_drops_the_dot_name() {
    let filters = SearchFilters::from_params(&SearchFilterParams {
        ext_filter: Some("rs"),
        ext_from_name_pattern: true,
        type_filter: Some("code"),
        ..SearchFilterParams::default()
    });
    assert_eq!(filters.extensions, ["rs"]);
    assert_eq!(filters.dot_names, Vec::<String>::new());
}

/// A further filter that takes the search off the extension-only fast path
/// still admits the dot-name (the per-record check).
#[test]
fn dot_name_passes_the_per_record_filter() {
    let index = index_with(&[".git", "bare.git", "HEAD"]);
    for sort in SORTS {
        let mut filters = SearchFilters {
            max_size: Some(u64::MAX),
            ..SearchFilters::default()
        };
        assert_eq!(
            names_found(&index, "*.git", &mut filters, FilterMode::All, sort, false),
            [".git", "bare.git"],
            "*.git with a size bound sorted by {sort:?}"
        );
    }
}
