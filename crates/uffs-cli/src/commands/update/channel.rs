// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Per-root install-channel classification — path-based and testable
//! (Phase A.3 of the self-update design).
//!
//! Each discovered install *root* is classified independently: a `WinGet`
//! root and a hand-placed root can coexist in one update run, so the
//! update strategy is chosen per root, not globally.
//!
//! [`classify`] reads the root's own path and nothing else. A Homebrew
//! install needs one look at the file system on top of that: Homebrew keeps
//! the programs in its keg (`<prefix>/Cellar/uffs/<version>/bin`) and links
//! them into `<prefix>/bin`, so the directory a user runs `uffs` from says
//! nothing about Homebrew until the links are followed. [`classify_root`]
//! does that, and is what detection calls.

use std::path::{Path, PathBuf};

use super::binaries;
use super::model::{BinaryInfo, Channel, Scope};

/// Classify a discovered root that holds `programs`: by its own path
/// ([`classify`]), and by where those programs really are once links are
/// followed (see [`classify_with_targets`]).
pub(crate) fn classify_root(dir: &Path, programs: &[BinaryInfo]) -> (Channel, Scope) {
    let targets: Vec<PathBuf> = programs
        .iter()
        .filter_map(|program| {
            std::fs::canonicalize(dir.join(binaries::exe_file_name(&program.name))).ok()
        })
        .collect();
    classify_with_targets(dir, &targets)
}

/// [`classify_root`] without the file system: `targets` are the real paths of
/// the root's programs, links followed.
///
/// A root that would be hand-placed by its own path is [`Channel::Homebrew`]
/// when any of its programs is a link into a Homebrew keg: `<prefix>/bin`
/// holds links for every formula, and replacing or deleting one there would
/// leave Homebrew's record of the install wrong. One linked program decides
/// the whole root, so nothing in it is ever overwritten.
fn classify_with_targets(dir: &Path, targets: &[PathBuf]) -> (Channel, Scope) {
    let by_path = classify(dir);
    if matches!(by_path.0, Channel::Unmanaged)
        && targets
            .iter()
            .any(|target| is_homebrew_keg(&target.to_string_lossy().to_ascii_lowercase()))
    {
        return (Channel::Homebrew, Scope::Unknown);
    }
    by_path
}

/// Classify the install [`Channel`] and [`Scope`] of a directory purely
/// from its path.
///
/// Heuristics (case-insensitive):
/// - `…\WinGet\Packages\…` → [`Channel::WinGet`] (scope from the path root).
/// - a `…/Cellar/uffs…/…` segment pair (a Homebrew keg) →
///   [`Channel::Homebrew`].
/// - a `…\target\debug\…` or `…\target\release\…` segment →
///   [`Channel::DevBuild`].
/// - anything else → [`Channel::Unmanaged`].
fn classify(dir: &Path) -> (Channel, Scope) {
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    if lower.contains("\\winget\\packages\\") || lower.contains("/winget/packages/") {
        return (Channel::WinGet, winget_scope(&lower));
    }
    if is_homebrew_keg(&lower) {
        return (Channel::Homebrew, Scope::Unknown);
    }
    if is_dev_build(&lower) {
        return (Channel::DevBuild, Scope::Unknown);
    }
    (Channel::Unmanaged, Scope::Unknown)
}

/// Infer `WinGet` install scope from a lower-cased path.
///
/// Machine-wide installs live under `Program Files`; per-user installs
/// under the local app-data tree.
fn winget_scope(lower: &str) -> Scope {
    if lower.contains("program files") {
        Scope::Machine
    } else if lower.contains("\\appdata\\local\\") || lower.contains("/appdata/local/") {
        Scope::User
    } else {
        Scope::Unknown
    }
}

/// Return `true` when the lower-cased path lies in a Homebrew keg of UFFS:
/// a `Cellar` directory followed by the formula's own, `uffs` or a versioned
/// `uffs@…` (`/opt/homebrew/Cellar/uffs/0.6.48/bin` on Apple silicon,
/// `/home/linuxbrew/.linuxbrew/Cellar/uffs/…` on Linux). The formula's
/// directory must end there (`/` or `@`), so the keg of another formula whose
/// name merely starts with `uffs` does not match.
fn is_homebrew_keg(lower: &str) -> bool {
    /// `Cellar`, then the start of the formula's directory.
    const MARKER: &str = "/cellar/uffs";
    lower.match_indices(MARKER).any(|(pos, _)| {
        lower
            .get(pos + MARKER.len()..)
            .is_some_and(|after| after.starts_with('/') || after.starts_with('@'))
    })
}

/// Return `true` when the lower-cased path contains a cargo
/// `target/{debug,release}` segment — either as the final segment
/// (`…\target\release`) or with children (`…/target/debug/deps`).
///
/// Separators are normalised to `/` first; the marker must be followed
/// by end-of-string or `/` so `target/release-notes` does not match.
fn is_dev_build(lower: &str) -> bool {
    let norm = lower.replace('\\', "/");
    ["/target/debug", "/target/release"].iter().any(|marker| {
        norm.find(marker).is_some_and(|pos| {
            norm.get(pos + marker.len()..)
                .is_some_and(|after| after.is_empty() || after.starts_with('/'))
        })
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Channel, Scope, classify, classify_with_targets};

    #[test]
    fn winget_user_scope() {
        let path = Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\Sky.UFFS_abc\uffs-windows-x64",
        );
        assert_eq!(classify(path), (Channel::WinGet, Scope::User));
    }

    #[test]
    fn winget_machine_scope() {
        let path = Path::new(r"C:\Program Files\WinGet\Packages\Sky.UFFS_abc");
        assert_eq!(classify(path), (Channel::WinGet, Scope::Machine));
    }

    #[test]
    fn unmanaged_plain_dir() {
        assert_eq!(
            classify(Path::new(r"C:\uffs-test")),
            (Channel::Unmanaged, Scope::Unknown)
        );
    }

    #[test]
    fn dev_build_target_tree() {
        assert_eq!(
            classify(Path::new(r"D:\src\uffs\target\release")),
            (Channel::DevBuild, Scope::Unknown)
        );
        assert_eq!(
            classify(Path::new("/home/me/uffs/target/debug")),
            (Channel::DevBuild, Scope::Unknown)
        );
    }

    #[test]
    fn forward_slash_winget() {
        let path = Path::new("/c/Users/me/AppData/Local/Microsoft/WinGet/Packages/Sky.UFFS_x");
        assert_eq!(classify(path), (Channel::WinGet, Scope::User));
    }

    #[test]
    fn homebrew_keg_on_each_prefix() {
        for keg in [
            "/opt/homebrew/Cellar/uffs/0.6.48/bin",
            "/usr/local/Cellar/uffs/0.6.48/bin",
            "/home/linuxbrew/.linuxbrew/Cellar/uffs/0.6.48/bin",
            "/opt/homebrew/Cellar/uffs@0.6/0.6.48/bin",
        ] {
            assert_eq!(
                classify(Path::new(keg)),
                (Channel::Homebrew, Scope::Unknown),
                "{keg} is a Homebrew keg of UFFS"
            );
        }
    }

    #[test]
    fn another_formula_or_a_plain_bin_is_not_a_uffs_keg() {
        for dir in [
            // Homebrew's shared bin: only the links in it say Homebrew.
            "/opt/homebrew/bin",
            // Another formula whose name starts with ours.
            "/opt/homebrew/Cellar/uffs-tools/1.0/bin",
            // The Cellar itself, and a hand-made folder named like one.
            "/opt/homebrew/Cellar",
            "/home/me/cellar/uffsx",
        ] {
            assert_eq!(
                classify(Path::new(dir)),
                (Channel::Unmanaged, Scope::Unknown),
                "{dir} is not a Homebrew keg of UFFS"
            );
        }
    }

    #[test]
    fn a_root_whose_program_links_into_the_keg_is_homebrew() {
        // What a user runs: `/opt/homebrew/bin/uffs`, a link into the keg.
        let targets = [PathBuf::from("/opt/homebrew/Cellar/uffs/0.6.48/bin/uffs")];
        assert_eq!(
            classify_with_targets(Path::new("/opt/homebrew/bin"), &targets),
            (Channel::Homebrew, Scope::Unknown)
        );
    }

    #[test]
    fn one_linked_program_decides_a_mixed_root() {
        // A hand-placed uffsd beside a Homebrew-linked uffs: the root is left
        // to Homebrew whole, so nothing in it is overwritten.
        let targets = [
            PathBuf::from("/usr/local/bin/uffsd"),
            PathBuf::from("/usr/local/Cellar/uffs/0.6.48/bin/uffs"),
        ];
        assert_eq!(
            classify_with_targets(Path::new("/usr/local/bin"), &targets),
            (Channel::Homebrew, Scope::Unknown)
        );
    }

    #[test]
    fn a_root_of_real_files_stays_hand_placed() {
        let targets = [
            PathBuf::from("/home/me/.local/bin/uffs"),
            PathBuf::from("/home/me/.local/bin/uffsd"),
        ];
        assert_eq!(
            classify_with_targets(Path::new("/home/me/.local/bin"), &targets),
            (Channel::Unmanaged, Scope::Unknown)
        );
        assert_eq!(
            classify_with_targets(Path::new("/home/me/.local/bin"), &[]),
            (Channel::Unmanaged, Scope::Unknown)
        );
    }

    #[test]
    fn links_do_not_change_a_winget_or_dev_build_root() {
        let keg = [PathBuf::from("/opt/homebrew/Cellar/uffs/0.6.48/bin/uffs")];
        assert_eq!(
            classify_with_targets(Path::new("/home/me/uffs/target/release"), &keg),
            (Channel::DevBuild, Scope::Unknown)
        );
        assert_eq!(
            classify_with_targets(
                Path::new(r"C:\Program Files\WinGet\Packages\Sky.UFFS_abc"),
                &keg
            ),
            (Channel::WinGet, Scope::Machine)
        );
    }

    /// The whole of [`super::classify_root`], on a real file system: a `bin`
    /// directory whose `uffs` is a link into a keg, as `brew link` makes it.
    #[cfg(unix)]
    #[test]
    fn classify_root_follows_the_links_brew_makes() {
        use super::super::model::BinaryInfo;
        use super::classify_root;

        let prefix = tempfile::tempdir().expect("a temporary Homebrew prefix");
        let keg_bin = prefix.path().join("Cellar/uffs/0.6.48/bin");
        let bin = prefix.path().join("bin");
        std::fs::create_dir_all(&keg_bin).expect("the keg's bin");
        std::fs::create_dir_all(&bin).expect("the prefix's bin");
        std::fs::write(keg_bin.join("uffs"), b"program").expect("the program in the keg");
        std::os::unix::fs::symlink(keg_bin.join("uffs"), bin.join("uffs"))
            .expect("the link in the prefix's bin");
        let programs = [BinaryInfo {
            name: "uffs".to_owned(),
            version: None,
        }];

        assert_eq!(
            classify_root(&bin, &programs),
            (Channel::Homebrew, Scope::Unknown),
            "the prefix's bin holds a link into the keg"
        );
        assert_eq!(
            classify_root(&keg_bin, &programs),
            (Channel::Homebrew, Scope::Unknown),
            "the keg's own bin"
        );

        // The same program copied, not linked: a hand-placed install.
        let copied = prefix.path().join("copied");
        std::fs::create_dir_all(&copied).expect("a plain folder");
        std::fs::write(copied.join("uffs"), b"program").expect("a copy of the program");
        assert_eq!(
            classify_root(&copied, &programs),
            (Channel::Unmanaged, Scope::Unknown),
            "a copy is not Homebrew's"
        );
    }
}
