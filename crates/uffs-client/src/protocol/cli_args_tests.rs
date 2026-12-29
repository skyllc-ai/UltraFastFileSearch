// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for the search argument parser: the flags whose meaning the parser
//! itself decides (`--word`, `--exclude` with `--not-contains`, `--`), and
//! the values it refuses (single quotes `cmd.exe` did not strip).

use super::{CliArgsError, SearchParams, split_end_of_options};

/// Parse an argument vector given as string slices.
fn parse(args: &[&str]) -> Result<SearchParams, CliArgsError> {
    let owned: Vec<String> = args.iter().copied().map(String::from).collect();
    SearchParams::from_cli_args(&owned)
}

#[test]
fn word_flag_turns_on_whole_word_matching() {
    let with = parse(&["test", "--word"]).expect("valid search");
    assert!(
        with.whole_word,
        "--word must reach the daemon as whole_word"
    );
    let without = parse(&["test"]).expect("valid search");
    assert!(!without.whole_word, "whole_word stays off without --word");
}

#[test]
fn exclude_and_not_contains_become_one_alternation() {
    let params = parse(&["*", "--exclude", "*.tmp", "--not-contains", "draft"]).expect("valid");
    assert_eq!(params.exclude.as_deref(), Some("*.tmp|*draft*"));
    let only_nc = parse(&["*", "--not-contains", "draft"]).expect("valid");
    assert_eq!(only_nc.exclude.as_deref(), Some("*draft*"));
    let only_ex = parse(&["*", "--exclude", "*.tmp|*.bak"]).expect("valid");
    assert_eq!(only_ex.exclude.as_deref(), Some("*.tmp|*.bak"));
    let neither = parse(&["*"]).expect("valid");
    assert_eq!(neither.exclude, None);
}

#[test]
fn double_dash_makes_a_leading_dash_pattern_an_operand() {
    let params = parse(&["--", "--draft*"]).expect("pattern after -- must parse");
    assert_eq!(params.pattern, "--draft*");
    let with_flags = parse(&["--files-only", "--", "-x"]).expect("valid");
    assert_eq!(with_flags.pattern, "-x");
    assert_eq!(
        with_flags.filter.as_deref(),
        Some("files"),
        "options before -- still apply"
    );
}

#[test]
fn double_dash_still_takes_one_pattern() {
    let err = parse(&["a", "--", "b"]).expect_err("two patterns must error");
    assert!(
        matches!(err, CliArgsError::UnexpectedArgument { .. }),
        "{err}"
    );
}

#[test]
fn split_end_of_options_separates_options_from_operands() {
    let args: Vec<String> = ["--out", "x", "--", "--out"]
        .into_iter()
        .map(String::from)
        .collect();
    let (options, operands) = split_end_of_options(&args);
    assert_eq!(options, ["--out", "x"]);
    assert_eq!(operands, ["--out"]);
    let plain: Vec<String> = vec!["*.rs".to_owned()];
    assert_eq!(split_end_of_options(&plain), (plain.as_slice(), &[][..]));
}

#[test]
fn removed_no_op_flags_are_unknown() {
    for flag in [
        "--query-mode",
        "--no-bitmap",
        "--debug-tree",
        "--chaos-seed",
        "--reserved-allocated",
    ] {
        let err = parse(&["*", flag]).expect_err("a flag that does nothing is refused");
        assert!(
            matches!(err, CliArgsError::UnknownFlag { .. }),
            "{flag}: {err}"
        );
    }
}

/// The value `cmd.exe` hands over for `--sep ';'`, the pattern for
/// `'*.csv'`: issue #650, where the CSV came out with `';'` between columns.
#[test]
fn a_value_still_in_single_quotes_is_refused() {
    for args in [
        ["*.csv", "--sep", "';'"].as_slice(),
        ["*.csv", "--sep=';'"].as_slice(),
        ["*", "--exclude", "'*.tmp'"].as_slice(),
        ["*", "--out", "'out.csv'"].as_slice(),
        ["*", "--limit", "'5'"].as_slice(),
        ["*", "--quotes", "''"].as_slice(),
    ] {
        let err = parse(args).expect_err("a value in single quotes is not searched");
        assert!(
            matches!(&err, CliArgsError::SingleQuoted { what, value }
                if what.starts_with("--") && value.starts_with('\'')),
            "{args:?}: {err}"
        );
    }

    for args in [["'*.csv'"].as_slice(), ["--", "'-draft*'"].as_slice()] {
        let err = parse(args).expect_err("a pattern in single quotes is not searched");
        assert!(
            matches!(&err, CliArgsError::SingleQuoted { what, .. } if what == "pattern"),
            "{args:?}: {err}"
        );
    }

    let message = parse(&["*.csv", "--sep", "';'"])
        .expect_err("refused")
        .to_string();
    assert!(
        message.starts_with("--sep: ';' arrived with its quote characters."),
        "the message names the flag and the value: {message}"
    );
    assert!(message.contains("double quotes"), "{message}");
}

/// A quote character inside a value, or alone, is the user's own.
#[test]
fn single_quotes_that_do_not_wrap_the_value_are_kept() {
    let quote_char = parse(&["*.csv", "--sep", ";", "--quotes", "'"]).expect("a lone quote");
    assert_eq!(quote_char.output_quote.as_deref(), Some("'"));
    assert_eq!(quote_char.output_separator.as_deref(), Some(";"));

    let apostrophe = parse(&["*o'brien*"]).expect("an apostrophe in a name");
    assert_eq!(apostrophe.pattern, "*o'brien*");

    let leading = parse(&["'tis*"]).expect("a leading apostrophe");
    assert_eq!(leading.pattern, "'tis*");

    let regex = parse(&[">^'.*'$"]).expect("the regex for a quoted name");
    assert_eq!(regex.pattern, ">^'.*'$");
}
