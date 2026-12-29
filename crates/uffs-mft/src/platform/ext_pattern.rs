// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Search patterns that ask for files by extension.
//!
//! `*.dll` and `>.*\.(jpg|png)$` name a set of extensions. The CLI parse layer
//! (`uffs_client::protocol::cli_args`) and the daemon dispatch safety net
//! (`uffs_core::search::dispatch`) both turn such a pattern into an extension
//! filter, which is answered from the extension index instead of a scan of
//! every name. This module is the one place that decides which patterns
//! qualify, so both agree.
//!
//! Each layer used to carry its own copy. Both accepted `>^\.git$`, which is
//! not an extension pattern: it is the one name `.git`.
//!
//! ## What the filter must return
//!
//! The filter replaces the pattern, so it has to return what the pattern
//! would. Two rules follow, and whoever applies the rewrite owns both:
//!
//! - **The dot-name.** `*.gitignore` and `>\.gitignore$` match the file named
//!   exactly `.gitignore`, and that file has no extension: a dotfile never has
//!   one (`MftIndex::intern_extension`). The filter therefore also admits the
//!   whole name `.<ext>` for each extension, which `--ext gitignore` does not.
//!   On the wire that is `SearchParams::ext_from_name_pattern`; in the engine,
//!   `SearchFilters::dot_names`.
//! - **When not to rewrite.** With `--case` the extension index, which is
//!   case-folded, would return more than the pattern; a path pattern is matched
//!   against the whole path, not the name; and an explicit `--ext` is not to be
//!   replaced. In those three cases the pattern stays a pattern.

/// The extensions `pattern` asks for, lower-cased, when it is one of the two
/// extension shapes: the glob `*.<ext>` or the regex `>.*\.(e1|e2)$`. `None`
/// for every other pattern.
///
/// The glob is `*.` followed by one word of ASCII letters, digits and
/// underscores (`*.dll`, `*.7z`); `*.*`, `*.d??`, `*.tar.gz` and `**/*.dll`
/// stay patterns. The regex is `.*\.(e1|e2)$`, with or without the leading
/// `.*`, `^.*` or `(?i)` (`>\.rs$`, `>.*\.(jpg|png)$`); a regex for one whole
/// name (`>^\.git$`), one without `$`, or one with a wildcard, a class or a
/// dot in the extension stays a regex.
///
/// The module documentation says what the caller owes when it filters by
/// the result.
#[must_use]
pub fn extensions_of_name_pattern(pattern: &str) -> Option<Vec<String>> {
    if is_pure_ext_glob(pattern) {
        return pattern
            .strip_prefix("*.")
            .map(|extension| vec![extension.to_ascii_lowercase()]);
    }
    extract_extensions_from_regex(pattern)
}

/// Whether `pattern` is exactly `*.<ext>`, where `<ext>` is ASCII letters,
/// digits and underscores.
///
/// Accepted: `*.dll`, `*.rs`, `*.tar_gz`, `*.7z`, `*.1`.
///
/// Rejected (these stay name patterns):
/// - `*.*`      — any extension
/// - `*.d??`, `*.[ch]`, `*.dll*` — a wildcard in the extension
/// - `*.tar.gz` — two segments
/// - `**/*.dll` — a path pattern
/// - `*.`       — no extension
fn is_pure_ext_glob(pattern: &str) -> bool {
    pattern.strip_prefix("*.").is_some_and(is_extension_word)
}

/// The extensions a `>regex` pattern asks for, lower-cased, when it has the
/// shape `.*\.(e1|e2|...)$`; `None` for any other regex.
///
/// Accepted:
/// - `>.*\.(jpg|png|heic)$` → `["jpg", "png", "heic"]`
/// - `>\.rs$`               → `["rs"]` (an unanchored regex matches any prefix)
/// - `>^.*\.rs$`            → `["rs"]`
/// - `>(?i).*\.(DLL|EXE)$`  → `["dll", "exe"]`
///
/// Rejected (these stay on the regex scan):
/// - `>^\.git$`             — the whole name: `.git` only, never `bare.git`
/// - `>.*\.jpg`             — no `$`: also matches `a.jpg.txt`
/// - `>.*\.(tar\.gz|zip)$` — a dot inside the alternation
/// - `>.*\.(jp.?)$`, `>.*\.[ch]$` — a wildcard or class in the extension
/// - `>C:\\Users\\.*\.dll$`, `>foo.*\.dll$` — a literal prefix
/// - `>.*\.(jpg|)$`         — an empty alternative
fn extract_extensions_from_regex(pattern: &str) -> Option<Vec<String>> {
    let regex = pattern.strip_prefix('>')?;
    let unflagged = regex.strip_prefix("(?i)").unwrap_or(regex);
    // A start anchor is redundant only in front of `.*`. Without the `.*`
    // the anchors enclose the whole name.
    let from_dot = match unflagged.strip_prefix('^') {
        Some(anchored) => anchored.strip_prefix(".*")?,
        None => unflagged.strip_prefix(".*").unwrap_or(unflagged),
    };
    let alternatives = from_dot.strip_prefix("\\.")?.strip_suffix('$')?;
    let extensions: Vec<&str> = alternatives
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .map_or_else(|| vec![alternatives], |group| group.split('|').collect());
    extensions
        .iter()
        .all(|extension| is_extension_word(extension))
        .then(|| {
            extensions
                .iter()
                .map(|extension| extension.to_ascii_lowercase())
                .collect()
        })
}

/// Whether `text` can be an extension in one of these patterns: non-empty,
/// ASCII letters, digits and underscores only.
fn is_extension_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::{extensions_of_name_pattern, extract_extensions_from_regex, is_pure_ext_glob};

    #[test]
    fn pure_extension_globs_accepted() {
        for pattern in ["*.dll", "*.rs", "*.tar_gz", "*.7z", "*.1"] {
            assert!(is_pure_ext_glob(pattern), "{pattern}");
        }
    }

    #[test]
    fn other_globs_rejected() {
        for pattern in [
            "*.*", "*.d??", "*.[ch]", "*.tar.gz", "*.dll*", "**/*.dll", "*.", "dll", "",
        ] {
            assert!(!is_pure_ext_glob(pattern), "{pattern}");
        }
    }

    #[test]
    fn regex_alternation_anchored() {
        assert_eq!(
            extract_extensions_from_regex(">.*\\.(jpg|png|heic)$"),
            Some(vec!["jpg".into(), "png".into(), "heic".into()]),
        );
    }

    #[test]
    fn regex_single_ext_anchored() {
        assert_eq!(
            extract_extensions_from_regex(">.*\\.dll$"),
            Some(vec!["dll".into()]),
        );
    }

    #[test]
    fn regex_alternation_no_star_prefix() {
        assert_eq!(
            extract_extensions_from_regex(">\\.(a|b|c)$"),
            Some(vec!["a".into(), "b".into(), "c".into()]),
        );
    }

    #[test]
    fn regex_start_anchor_before_any_prefix_accepted() {
        assert_eq!(
            extract_extensions_from_regex(">^.*\\.(rs)$"),
            Some(vec!["rs".into()]),
        );
        assert_eq!(
            extract_extensions_from_regex(">(?i)^.*\\.rs$"),
            Some(vec!["rs".into()]),
        );
    }

    #[test]
    fn regex_for_one_whole_name_rejected() {
        // `^\.git$` is the name `.git` and nothing else. As an extension it
        // would return `bare.git` and leave `.git` out: the opposite set.
        assert_eq!(extract_extensions_from_regex(">^\\.git$"), None);
        assert_eq!(extract_extensions_from_regex(">^\\.(git|svn)$"), None);
        assert_eq!(extract_extensions_from_regex(">(?i)^\\.git$"), None);
    }

    #[test]
    fn regex_case_insensitive_flag_accepted() {
        assert_eq!(
            extract_extensions_from_regex(">(?i).*\\.(JPG|PNG)$"),
            Some(vec!["jpg".into(), "png".into()]),
        );
    }

    #[test]
    fn regex_uppercase_extensions_lowercased() {
        assert_eq!(
            extract_extensions_from_regex(">\\.(Dll|EXE)$"),
            Some(vec!["dll".into(), "exe".into()]),
        );
    }

    #[test]
    fn regex_missing_dollar_anchor_rejected() {
        // Without `$` the regex matches `.jpg` anywhere in the name
        // (e.g. `foo.jpg.txt`), which the ext-index cannot replicate.
        assert_eq!(extract_extensions_from_regex(">.*\\.jpg"), None);
        assert_eq!(extract_extensions_from_regex(">.*\\.(jpg|png)"), None);
        assert_eq!(extract_extensions_from_regex(">\\.rs"), None);
    }

    #[test]
    fn regex_multisegment_extension_rejected() {
        // `tar.gz` contains a literal dot inside the alternation — this
        // is NOT a single NTFS extension (the ext-index would only
        // match `gz`), so the full regex path stays.
        assert_eq!(extract_extensions_from_regex(">.*\\.(tar\\.gz|zip)$"), None,);
    }

    #[test]
    fn regex_wildcard_inside_alternation_rejected() {
        assert_eq!(extract_extensions_from_regex(">.*\\.(jp.?)$"), None);
        assert_eq!(extract_extensions_from_regex(">.*\\.(j.g|png)$"), None);
    }

    #[test]
    fn regex_character_class_rejected() {
        assert_eq!(extract_extensions_from_regex(">.*\\.[ch]$"), None);
    }

    #[test]
    fn regex_literal_prefix_rejected() {
        // A path-anchored regex like `>C:\Users\...\.dll$` must stay on
        // the regex scan path so the path-anchor constraint is honoured.
        // The ext-index rewrite would widen to all `.dll` files.
        assert_eq!(
            extract_extensions_from_regex(">C:\\\\Users\\\\.*\\.(jpg|png)$"),
            None,
        );
        assert_eq!(extract_extensions_from_regex(">foo.*\\.dll$"), None);
    }

    #[test]
    fn regex_empty_body_rejected() {
        assert_eq!(extract_extensions_from_regex(">"), None);
    }

    #[test]
    fn regex_without_leading_sentinel_rejected() {
        // No `>` prefix — this is not a regex pattern in UFFS parlance.
        assert_eq!(extract_extensions_from_regex(".*\\.jpg$"), None);
        assert_eq!(extract_extensions_from_regex("\\.dll$"), None);
    }

    #[test]
    fn regex_empty_extension_in_alternation_rejected() {
        // Empty extension via trailing `|` or `||` means "any file
        // with a trailing dot" — reject to avoid surprising matches.
        assert_eq!(extract_extensions_from_regex(">.*\\.(jpg|)$"), None);
        assert_eq!(extract_extensions_from_regex(">.*\\.(||)$"), None);
    }

    #[test]
    fn name_pattern_covers_both_shapes() {
        assert_eq!(
            extensions_of_name_pattern("*.DLL"),
            Some(vec!["dll".into()])
        );
        assert_eq!(
            extensions_of_name_pattern(">.*\\.(JPG|png)$"),
            Some(vec!["jpg".into(), "png".into()]),
        );
        for pattern in ["*", "*.*", "*.tar.gz", ">^\\.git$", "report", ""] {
            assert_eq!(extensions_of_name_pattern(pattern), None, "{pattern}");
        }
    }
}
