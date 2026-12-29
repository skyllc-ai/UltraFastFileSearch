// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! The rows the command line formats itself read the output flags the way
//! the daemon's writer does.

use serde_json::json;

use super::write_rows_into;

/// One row with a name and a size.
fn rows() -> Vec<serde_json::Value> {
    vec![json!({
        "drive": "C",
        "path": "C:\\Temp\\a.txt",
        "name": "a.txt",
        "size": 100_u64,
        "is_directory": false,
        "modified": 0_i64,
        "created": 0_i64,
        "accessed": 0_i64,
        "flags": 0_u32,
        "allocated": 128_u64,
        "descendants": 0_u32,
        "treesize": 0_u64,
        "tree_allocated": 0_u64,
    })]
}

/// Render [`rows`] as CSV with `flags` after the pattern.
fn csv(flags: &[&str]) -> String {
    let mut args: Vec<String> = ["*.txt", "--format", "csv", "--columns", "name,size"]
        .into_iter()
        .map(String::from)
        .collect();
    args.extend(flags.iter().copied().map(String::from));
    let mut out = Vec::new();
    write_rows_into(&mut out, &rows(), &args).expect("valid search arguments render");
    String::from_utf8(out).expect("CSV is UTF-8")
}

#[test]
fn separator_names_are_resolved() {
    assert_eq!(
        csv(&["--header", "false", "--sep", "TAB"]),
        "\"a.txt\"\t100\n"
    );
    assert_eq!(
        csv(&["--header", "false", "--sep", "space"]),
        "\"a.txt\" 100\n"
    );
    assert_eq!(csv(&["--header", "false", "--sep", ";"]), "\"a.txt\";100\n");
}

#[test]
fn header_takes_every_spelling_the_parser_takes() {
    let with_header = csv(&[]);
    assert!(
        with_header.starts_with("\"Name\",\"Size\"\n"),
        "{with_header}"
    );
    for off in ["false", "0", "no"] {
        assert_eq!(csv(&["--header", off]), "\"a.txt\",100\n", "--header {off}");
    }
    for on in ["true", "1", "yes"] {
        assert_eq!(csv(&["--header", on]), with_header, "--header {on}");
    }
}

#[test]
fn arguments_the_parser_refuses_are_an_error() {
    let args: Vec<String> = ["*.txt", "--sep", "';'"]
        .into_iter()
        .map(String::from)
        .collect();
    let err = write_rows_into(&mut Vec::new(), &rows(), &args)
        .expect_err("a separator still in its quotes is not rendered");
    assert!(err.to_string().starts_with("--sep: ';' arrived"), "{err}");
}
