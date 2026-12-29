#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""notes_signed_macos.py: the release notes of a release whose macOS files are signed.

release.yml writes release-notes.md for a release whose macOS binaries carry
an ad-hoc signature and whose every asset carries the build provenance.  When
the LANE_CODESIGN repository variable is `true`, the macOS files are signed
with the Developer ID and notarized before the release is published
(`just release-sign-macos`), and two statements of those notes are no longer
true: that Gatekeeper warns about an unsigned bundle, and that every asset
verifies against the attestation.  This script rewrites exactly those two
places of the notes file, in place.

It is a step of its own, run only with LANE_CODESIGN on, so that the notes of
a release built with the lane off are the bytes release.yml always wrote.

Usage:
    python3 scripts/release/notes_signed_macos.py release-notes.md
    python3 scripts/release/notes_signed_macos.py --check-workflow .github/workflows/release.yml

The second form changes nothing.  It reads the workflow that writes the
notes and says whether both places are in it exactly once, so that a change
to the notes that this script cannot follow is found when it is made (the
tests of the release scripts run it) and not by the first signed release.

Exit status: 0 when both places were rewritten (or, with --check-workflow,
are there), 1 when either is not in the file exactly once (the notes in
release.yml changed: change this script with them), 2 on a usage error.
"""

from __future__ import annotations

import sys
from pathlib import Path

# The sentence about the first launch of an unsigned bundle ...
UNSIGNED_LAUNCH = (
    "First launch: Gatekeeper warns because the bundle is unsigned — "
    "right-click → Open to confirm, or run "
    "`xattr -dr com.apple.quarantine UFFS.app`."
)
# ... and what is true of a signed one.
SIGNED_LAUNCH = (
    "The bundle and every macOS binary are signed with the Developer ID of "
    "SKY, LLC. and notarized by Apple, so they open without a Gatekeeper "
    "warning."
)

# The end of the paragraph that says what the attestation proves ...
PROVENANCE_END = (
    "A successful verification proves the bytes were produced by\n"
    "this exact workflow run on this exact commit.\n"
)
# ... and the exception that follows it: signing changes the bytes.
MACOS_EXCEPTION = """
**The macOS files are the exception.**  They were built by the same
workflow run and verified against that attestation, then signed with
the Developer ID Application certificate of SKY, LLC. and notarized by
Apple on the maintainer's Mac.  A signature changes the bytes, so the
attestation no longer matches the `*-macos-arm64` binaries, the three
`uffs-macos-arm64*.zip` archives, `CHECKSUMS.txt` and `SHA256SUMS`
(the two lists name the signed files).  Verify a macOS binary by its
signature instead:
```bash
codesign --verify --strict --verbose=2 uffs-macos-arm64
spctl --assess --type open --context context:primary-signature --verbose=2 uffs-macos-arm64
```
`spctl` answers `source=Notarized Developer ID` for a file Apple
notarized.
"""


def require_places(notes: str) -> None:
    """Raise ValueError naming the place that is not in the notes exactly once."""
    for name, place in (("the Gatekeeper sentence", UNSIGNED_LAUNCH), ("the provenance paragraph", PROVENANCE_END)):
        found = notes.count(place)
        if found != 1:
            raise ValueError(f"{name} is in the notes {found} times, not once")


def rewrite(notes: str) -> str:
    """Return the notes of a signed release, or raise ValueError naming the place that is missing."""
    require_places(notes)
    notes = notes.replace(UNSIGNED_LAUNCH, SIGNED_LAUNCH)
    return notes.replace(PROVENANCE_END, PROVENANCE_END + MACOS_EXCEPTION)


def workflow_notes(workflow: str) -> str:
    """Return the workflow's text as its heredoc writes it: every line without its indentation."""
    return "".join(line.lstrip(" ") for line in workflow.splitlines(keepends=True))


def main(argv: list[str]) -> int:
    """Rewrite the notes file named on the command line."""
    if len(argv) == 3 and argv[1] == "--check-workflow":
        path = Path(argv[2])
        try:
            require_places(workflow_notes(path.read_text(encoding="utf-8")))
        except (OSError, ValueError) as error:
            print(f"notes_signed_macos.py: {path}: {error}", file=sys.stderr)
            return 1
        return 0
    if len(argv) != 2 or argv[1].startswith("--"):
        print("usage: notes_signed_macos.py NOTES | --check-workflow WORKFLOW", file=sys.stderr)
        return 2
    path = Path(argv[1])
    try:
        signed = rewrite(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        print(f"notes_signed_macos.py: {path}: {error}", file=sys.stderr)
        return 1
    path.write_text(signed, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
