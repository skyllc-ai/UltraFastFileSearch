// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! What `uffs-mft <subcommand> --help` prints, read back from clap.
//!
//! Clap joins the lines of a doc-comment paragraph. A fenced example block
//! or a list written in one came out as a single run-on line, with the
//! fence markers and the `# Examples` heading in it. These tests read the
//! rendered help of every subcommand, so a doc comment that brings that
//! back fails here.

use clap::CommandFactory as _;

use super::{Cli, examples};

/// The long help of every subcommand, as `(name, text)`.
fn long_help_of_every_subcommand() -> Vec<(String, String)> {
    let mut command = Cli::command();
    command.build();
    command
        .get_subcommands_mut()
        .map(|sub| {
            (
                sub.get_name().to_owned(),
                sub.render_long_help().to_string(),
            )
        })
        .collect()
}

/// The long help of the subcommand `name`.
fn long_help(name: &str) -> String {
    long_help_of_every_subcommand()
        .into_iter()
        .find_map(|(sub, text)| (sub == name).then_some(text))
        .unwrap_or_else(|| panic!("there is no subcommand `{name}`"))
}

#[test]
fn no_help_text_shows_markdown_markup() {
    let all = long_help_of_every_subcommand();
    assert!(all.len() >= 28, "only {} subcommands were read", all.len());
    for (name, text) in all {
        assert!(
            !text.contains("```"),
            "`{name} --help` shows a code fence:\n{text}"
        );
        for line in text.lines() {
            assert!(
                !line.trim_start().starts_with("# "),
                "`{name} --help` shows a Markdown heading: {line}"
            );
        }
    }
}

#[test]
fn every_example_is_a_line_of_its_own() {
    for (name, block) in [
        ("save", examples::SAVE),
        ("load", examples::LOAD),
        ("benchmark-mft", examples::BENCHMARK_MFT),
        ("benchmark-index", examples::BENCHMARK_INDEX),
        ("benchmark-index-lean", examples::BENCHMARK_INDEX_LEAN),
        ("benchmark-tree", examples::BENCHMARK_TREE),
        ("benchmark-multi-volume", examples::BENCHMARK_MULTI_VOLUME),
        ("usn-info", examples::USN_INFO),
        ("usn-read", examples::USN_READ),
        ("index-save", examples::INDEX_SAVE),
        ("index-load", examples::INDEX_LOAD),
        ("cache-status", examples::CACHE_STATUS),
        ("cache-get", examples::CACHE_GET),
        ("cache-clear", examples::CACHE_CLEAR),
        ("index-update", examples::INDEX_UPDATE),
        ("index-all", examples::INDEX_ALL),
    ] {
        let text = long_help(name);
        let shown: Vec<&str> = text.lines().map(str::trim_end).collect();
        let mut wanted = block.lines();
        assert_eq!(wanted.next(), Some("Examples:"), "the examples of `{name}`");
        let mut count = 0_usize;
        for example in wanted {
            assert!(
                example.starts_with(&format!("  uffs-mft {name}")),
                "an example of `{name}` calls something else: {example}"
            );
            assert!(
                shown.contains(&example),
                "`{name} --help` does not show this example on a line of its own: {example}"
            );
            count += 1;
        }
        assert!(count > 0, "`{name}` has no example");
        assert!(
            shown.contains(&"Examples:"),
            "`{name} --help` has no Examples heading"
        );
    }
}

#[test]
fn a_list_keeps_one_item_per_line() {
    let load = long_help("load");
    assert!(
        load.lines()
            .any(|line| line.trim()
                == "- UFFS-IOCP: IOCP capture format (chunks in completion order)"),
        "`load --help` does not show its formats one per line:\n{load}"
    );
    for name in ["read", "benchmark-index-lean"] {
        let text = long_help(name);
        assert!(
            text.lines().any(|line| line.trim()
                == "- parallel: Read all chunks then parse in parallel (best for SSD)"),
            "`{name} --help` does not show its read modes one per line:\n{text}"
        );
    }
}
