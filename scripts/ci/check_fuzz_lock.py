#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""check_fuzz_lock.py: the fuzz crate builds the dependency versions the workspace does.

`crates/uffs-mft/fuzz` is a workspace of its own (cargo-fuzz needs that), so it
has its own `Cargo.lock`.  `cargo vet`, `cargo deny` and the tests all read the
root `Cargo.lock`; nothing reads the fuzz one.  This check ties the two
together:

1. every package the fuzz lock shares with the root lock is there in the same
   version, from the same source, with the same checksum.  A package only the
   fuzz crate needs (libfuzzer-sys and what it brings) is not in the root lock
   and is left alone;
2. the fuzz lock satisfies the manifests as they are now (`cargo metadata
   --locked`), so a build does not quietly rewrite it.

`just fuzz-lock` writes the fuzz lock again from the root one.

Usage:
    python3 scripts/ci/check_fuzz_lock.py              # check
    python3 scripts/ci/check_fuzz_lock.py --self-test  # its own cases, then check

Exit status: 0 when the two locks agree, 1 when they do not (each difference
is printed), 2 when a lock cannot be read.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT_LOCK = Path("Cargo.lock")
FUZZ_DIR = Path("crates/uffs-mft/fuzz")
FUZZ_LOCK = FUZZ_DIR / "Cargo.lock"

# What identifies one locked package besides its name.
Pin = tuple[str, str | None, str | None]


def pins(lock: dict) -> dict[str, set[Pin]]:
    """The pins of every package of a parsed `Cargo.lock`, by package name."""
    found: dict[str, set[Pin]] = {}
    for package in lock.get("package", []):
        pin = (package["version"], package.get("source"), package.get("checksum"))
        found.setdefault(package["name"], set()).add(pin)
    return found


def describe(pin: Pin) -> str:
    version, source, checksum = pin
    where = source if source is not None else "a path in this repository"
    sum_text = f", checksum {checksum[:12]}" if checksum is not None else ""
    return f"{version} ({where}{sum_text})"


def out_of_step(root_lock: dict, fuzz_lock: dict) -> list[str]:
    """One line for each package the fuzz lock pins differently from the root lock."""
    root = pins(root_lock)
    findings = []
    for name, fuzz_pins in sorted(pins(fuzz_lock).items()):
        root_pins = root.get(name)
        if root_pins is None:
            continue  # only the fuzz crate needs it
        for pin in sorted(fuzz_pins - root_pins, key=describe):
            have = " or ".join(describe(known) for known in sorted(root_pins, key=describe))
            findings.append(f"{FUZZ_LOCK}: {name} {describe(pin)}; {ROOT_LOCK} has {have}")
    return findings


def lock_fits_manifests(root: Path) -> str | None:
    """None when the fuzz lock satisfies the manifests, else what cargo said."""
    done = subprocess.run(
        [
            "cargo",
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
            str(FUZZ_DIR / "Cargo.toml"),
        ],
        cwd=root,
        check=False,
        capture_output=True,
        text=True,
    )
    if done.returncode == 0:
        return None
    return done.stderr.strip()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="run the checker's own test cases before checking the two locks",
    )
    args = parser.parse_args()
    if args.self_test:
        import unittest

        sys.path.insert(0, str(Path(__file__).resolve().parent))
        suite = unittest.defaultTestLoader.loadTestsFromName("check_fuzz_lock_test")
        result = unittest.TextTestRunner(stream=sys.stderr, verbosity=0).run(suite)
        if not result.wasSuccessful():
            return 1
    root = Path(__file__).resolve().parents[2]
    try:
        root_lock = tomllib.loads((root / ROOT_LOCK).read_text(encoding="utf-8"))
        fuzz_lock = tomllib.loads((root / FUZZ_LOCK).read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as err:
        print(f"fuzz-lock: cannot read a lock: {err}", file=sys.stderr)
        return 2
    findings = out_of_step(root_lock, fuzz_lock)
    for finding in findings:
        print(finding)
    refused = lock_fits_manifests(root)
    if refused is not None:
        print(f"{FUZZ_LOCK}: does not satisfy the manifests:\n{refused}")
    if findings or refused is not None:
        print("fuzz-lock: the fuzz lock is out of step; run `just fuzz-lock`", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
