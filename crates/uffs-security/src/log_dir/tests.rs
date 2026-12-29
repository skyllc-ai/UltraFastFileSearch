// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Tests for log-directory resolution.
//!
//! These deliberately avoid mutating the process-global environment
//! (`std::env::set_var` is `unsafe` under the Rust 2024 edition and
//! racy across the test thread pool).  The env-driven branch is
//! exercised by passing values directly into the pure helpers.

use std::path::{Path, PathBuf};

use super::*;
use crate::test_child::{ChildTest, child_report};

/// Child side of the environment-driven tests below: reports `log_dir()` and
/// `native_log_dir()` of this process, one per line.
#[test]
fn child_reports_log_dirs() {
    let Some(report) = child_report("log_dir::tests::child_reports_log_dirs") else {
        return;
    };
    let lines = format!("{}\n{}", log_dir().display(), native_log_dir().display());
    report.send(lines.as_bytes());
}

/// `(log_dir, native_log_dir)` as seen by a child process set up by
/// `configure`.
fn log_dirs_of<Configure>(configure: Configure) -> (PathBuf, PathBuf)
where
    Configure: FnOnce(ChildTest) -> ChildTest,
{
    let reported = configure(ChildTest::new("log_dir::tests::child_reports_log_dirs")).run();
    let text = String::from_utf8(reported).expect("paths are UTF-8 in these tests");
    let (resolved, native) = text.split_once('\n').expect("two lines");
    (PathBuf::from(resolved), PathBuf::from(native))
}

#[test]
fn log_dir_env_override_is_used_verbatim() {
    let custom = tempfile::tempdir().expect("tempdir");
    let wanted = custom.path().join("my logs");

    let (resolved, native) = log_dirs_of(|child| child.env(LOG_DIR_ENV, &wanted));

    assert_eq!(resolved, wanted, "UFFS_LOG_DIR wins");
    assert_ne!(native, wanted, "the native location ignores the override");
}

#[test]
fn log_dir_without_override_is_the_native_dir() {
    let (resolved, native) = log_dirs_of(|child| child.env_remove(LOG_DIR_ENV));

    assert_eq!(resolved, native);
    assert!(
        native.ends_with("logs") || native.ends_with("uffs"),
        "unexpected native log dir: {}",
        native.display()
    );
}

#[test]
fn log_dir_empty_override_is_ignored() {
    let (resolved, native) = log_dirs_of(|child| child.env(LOG_DIR_ENV, ""));

    assert_eq!(resolved, native, "an empty UFFS_LOG_DIR means: not set");
    assert_ne!(resolved, Path::new(""), "never an empty path");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_native_dir_follows_the_home_directory() {
    let home = tempfile::tempdir().expect("tempdir");

    let (_, native) = log_dirs_of(|child| child.env("HOME", home.path()));

    assert_eq!(
        native,
        home.path().join("Library").join("Logs").join("uffs")
    );
}

#[test]
fn native_log_dir_is_absolute_or_relative_fallback() {
    // On any machine with a home dir the native path is absolute and
    // ends in the platform-appropriate suffix.  Without a home dir it
    // falls back to the relative `logs`.  Either way it ends with a
    // recognizable UFFS log segment.
    let dir = native_log_dir();
    let ends_ok = dir.ends_with("logs") || dir.ends_with("uffs");
    assert!(ends_ok, "unexpected native log dir: {}", dir.display());
}

#[test]
fn log_dir_env_const_is_stable() {
    // The override variable name is part of the cross-binary contract
    // (and is mirrored by the products-repo TUI); pin it.
    assert_eq!(LOG_DIR_ENV, "UFFS_LOG_DIR");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_uses_library_logs() {
    let dir = native_log_dir();
    // When a home dir exists, the path is `<home>/Library/Logs/uffs`.
    if let Some(home) = dirs_next::home_dir() {
        assert_eq!(dir, home.join("Library").join("Logs").join("uffs"));
    }
}

#[cfg(target_os = "windows")]
#[test]
fn windows_uses_local_appdata_logs() {
    let dir = native_log_dir();
    if let Some(local) = dirs_next::data_local_dir() {
        assert_eq!(dir, local.join("uffs").join("logs"));
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod linux {
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn absolute_xdg_state_home_is_used_verbatim() {
        let raw = Some(std::ffi::OsString::from("/custom/state"));
        let home = Some(PathBuf::from("/home/user"));
        assert_eq!(xdg_state_home(raw, home), Path::new("/custom/state"));
    }

    #[test]
    fn relative_xdg_state_home_is_ignored_per_spec() {
        // A relative XDG_STATE_HOME must be ignored; fall back to
        // `~/.local/state`.
        let raw = Some(std::ffi::OsString::from("relative/path"));
        let home = Some(PathBuf::from("/home/user"));
        assert_eq!(
            xdg_state_home(raw, home),
            Path::new("/home/user/.local/state")
        );
    }

    #[test]
    fn unset_xdg_state_home_falls_back_to_local_state() {
        let home = Some(PathBuf::from("/home/user"));
        assert_eq!(
            xdg_state_home(None, home),
            Path::new("/home/user/.local/state")
        );
    }

    #[test]
    fn no_home_and_no_xdg_yields_current_dir() {
        assert_eq!(xdg_state_home(None, None), Path::new("."));
    }

    #[test]
    fn linux_native_dir_follows_xdg_state_home_then_home() {
        let home = tempfile::tempdir().expect("tempdir");
        let state = tempfile::tempdir().expect("tempdir");

        let (_, from_xdg) = log_dirs_of(|child| {
            child
                .env("HOME", home.path())
                .env("XDG_STATE_HOME", state.path())
        });
        assert_eq!(from_xdg, state.path().join("uffs").join("logs"));

        let (_, from_home) =
            log_dirs_of(|child| child.env("HOME", home.path()).env_remove("XDG_STATE_HOME"));
        assert_eq!(
            from_home,
            home.path()
                .join(".local")
                .join("state")
                .join("uffs")
                .join("logs")
        );

        let (_, relative_ignored) = log_dirs_of(|child| {
            child
                .env("HOME", home.path())
                .env("XDG_STATE_HOME", "relative/state")
        });
        assert_eq!(relative_ignored, from_home, "a relative value is ignored");
    }

    #[test]
    fn linux_native_dir_ends_with_uffs_logs() {
        // Full path assembled by the public helper ends in uffs/logs
        // regardless of which fallback fired.
        let dir = native_log_dir();
        assert!(
            dir.ends_with(Path::new("uffs/logs")),
            "unexpected linux log dir: {}",
            dir.display()
        );
    }
}
