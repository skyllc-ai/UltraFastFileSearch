// SPDX-License-Identifier: MPL-2.0
// Copyright (c) 2025-2026 SKY, LLC.

//! Is an update warranted? Compares the detected install with the latest
//! release. Non-mutating.

use super::model::{DetectionReport, InstallRoot};
use super::{acquire, binaries, normalize_tag, report};

/// Whether an update is warranted, and the target tag.
pub(super) enum UpdateAssessment {
    /// Installed matches the latest release and there is no version skew.
    UpToDate {
        /// The latest release tag (e.g. `v0.6.5`).
        latest: String,
    },
    /// An update is available (a newer release, or a skewed install to
    /// realign).
    Available {
        /// The latest release tag to move to.
        latest: String,
    },
    /// The release feed could not be reached (offline) — cannot decide.
    Offline,
}

/// Compare the detected install against the latest release (one non-mutating
/// metadata fetch via the helper) to decide whether an update is warranted.
pub(super) fn assess(report: &DetectionReport) -> UpdateAssessment {
    let installed = report::distinct_versions(report);
    let skewed = installed.len() > 1;
    // A core binary missing from a real install root makes it *incomplete* —
    // an update reconciles the full core set back into place.
    let incomplete = has_missing_core(report);
    let Some(latest) = acquire::latest_version() else {
        return UpdateAssessment::Offline;
    };
    let newer = match installed.as_slice() {
        // A single clean version: update only if the release is different.
        [only] => normalize_tag(&latest) != *only,
        // Zero or mixed versions → an update realigns the install.
        _ => true,
    };
    if skewed || newer || incomplete {
        UpdateAssessment::Available { latest }
    } else {
        UpdateAssessment::UpToDate { latest }
    }
}

/// True when any **unmanaged** install root is missing a core binary — i.e.
/// the install is incomplete relative to the canonical set
/// (`binaries::KNOWN_BINARIES`, the single source of truth). `WinGet` roots are
/// delegated to `winget upgrade`, so they are not reconciled here.
///
/// `uffs-broker` is **excluded** from the required set: it is a Windows
/// `LocalSystem` service installed *once* (via the winget package or
/// `uffs-broker --install`), so it legitimately does not live in every
/// hand-placed CLI root. Requiring it would mark a perfectly current install
/// "incomplete" and trigger a pointless update + UAC prompt every time the
/// broker sits in a different (e.g. winget) root than the CLI.
fn has_missing_core(report: &DetectionReport) -> bool {
    report
        .roots
        .iter()
        .filter(|root| root.channel.label() == "unmanaged")
        .any(|root| root_missing_core(root, &binaries::KNOWN_BINARIES))
}

/// Binary stem of the Access Broker — excluded from [`root_missing_core`]
/// because it is a once-installed Windows service, not a per-root binary.
const BROKER_STEM: &str = "uffs-broker";

/// Whether `root` lacks any *required* core binary, treating the broker as
/// optional (see [`has_missing_core`]). Split out as a pure function so the
/// broker-exclusion is testable off Windows, where `KNOWN_BINARIES` omits the
/// broker anyway.
fn root_missing_core(root: &InstallRoot, required: &[&str]) -> bool {
    required
        .iter()
        .filter(|stem| **stem != BROKER_STEM)
        .any(|stem| !root.binaries.iter().any(|bin| bin.name == *stem))
}

#[cfg(test)]
mod tests {
    use super::super::model::{Anchor, BinaryInfo, Channel, InstallRoot, Scope};
    use super::root_missing_core;

    /// An unmanaged root holding exactly the given binary stems.
    fn unmanaged_root(stems: &[&str]) -> InstallRoot {
        InstallRoot {
            dir: "/nonexistent/bin".into(),
            channel: Channel::Unmanaged,
            scope: Scope::Unknown,
            anchored_by: vec![Anchor::Cli],
            binaries: stems
                .iter()
                .map(|name| BinaryInfo {
                    name: (*name).to_owned(),
                    version: Some("0.6.20".to_owned()),
                })
                .collect(),
        }
    }

    // The Windows core set (broker included) — the case the exclusion fixes.
    const CORE_WITH_BROKER: [&str; 6] = [
        "uffs",
        "uffsd",
        "uffsmcp",
        "uffs-update",
        "uffs-mft",
        "uffs-broker",
    ];

    #[test]
    fn absent_broker_does_not_mark_root_incomplete() {
        // Every non-broker core binary present, broker absent (it lives in the
        // winget root / as the service) → NOT incomplete, so no pointless
        // update.
        let root = unmanaged_root(&["uffs", "uffsd", "uffsmcp", "uffs-update", "uffs-mft"]);
        assert!(
            !root_missing_core(&root, &CORE_WITH_BROKER),
            "a missing broker must not count as an incomplete install"
        );
    }

    #[test]
    fn absent_non_broker_core_marks_root_incomplete() {
        // A genuine gap (no uffsd) is still incomplete, broker present or not.
        let root = unmanaged_root(&["uffs", "uffsmcp", "uffs-update", "uffs-mft", "uffs-broker"]);
        assert!(
            root_missing_core(&root, &CORE_WITH_BROKER),
            "a missing non-broker core binary must count as incomplete"
        );
    }
}
