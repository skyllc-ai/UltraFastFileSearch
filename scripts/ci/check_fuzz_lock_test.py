# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""Test cases for check_fuzz_lock.py, run by `check_fuzz_lock.py --self-test`
(the `fuzz-lock` gate) or directly with `python3 scripts/ci/check_fuzz_lock_test.py`.

Each case compares two small locks written out as TOML, as cargo writes them.
"""

from __future__ import annotations

import tomllib
import unittest

from check_fuzz_lock import out_of_step

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def lock(*packages: tuple[str, str, str | None, str | None]) -> dict:
    """A parsed `Cargo.lock` holding the packages given as (name, version, source, checksum)."""
    text = "version = 4\n"
    for name, version, source, checksum in packages:
        text += f'\n[[package]]\nname = "{name}"\nversion = "{version}"\n'
        if source is not None:
            text += f'source = "{source}"\n'
        if checksum is not None:
            text += f'checksum = "{checksum}"\n'
    return tomllib.loads(text)


class FuzzLockCases(unittest.TestCase):
    def test_the_same_pins_agree(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"), ("uffs-mft", "0.6.48", None, None))
        fuzz = lock(("zstd", "0.13.3", REGISTRY, "aaaa"), ("uffs-mft", "0.6.48", None, None))
        self.assertEqual(out_of_step(root, fuzz), [])

    def test_a_package_only_the_fuzz_crate_needs_is_left_alone(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"))
        fuzz = lock(("zstd", "0.13.3", REGISTRY, "aaaa"), ("libfuzzer-sys", "0.4.10", REGISTRY, "bbbb"))
        self.assertEqual(out_of_step(root, fuzz), [])

    def test_a_package_the_root_lock_has_and_the_fuzz_lock_does_not_is_fine(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"), ("clap", "4.5.0", REGISTRY, "cccc"))
        fuzz = lock(("zstd", "0.13.3", REGISTRY, "aaaa"))
        self.assertEqual(out_of_step(root, fuzz), [])

    def test_another_version_is_reported_with_the_one_the_root_lock_has(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"))
        fuzz = lock(("zstd", "0.13.2", REGISTRY, "dddd"))
        found = out_of_step(root, fuzz)
        self.assertEqual(len(found), 1)
        self.assertIn("zstd 0.13.2", found[0])
        self.assertIn("Cargo.lock has 0.13.3", found[0])

    def test_the_same_version_with_another_checksum_is_reported(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"))
        fuzz = lock(("zstd", "0.13.3", REGISTRY, "eeee"))
        self.assertEqual(len(out_of_step(root, fuzz)), 1)

    def test_the_same_version_from_another_source_is_reported(self) -> None:
        root = lock(("zstd", "0.13.3", REGISTRY, "aaaa"))
        fuzz = lock(("zstd", "0.13.3", "git+https://example.invalid/zstd#0123", None))
        self.assertEqual(len(out_of_step(root, fuzz)), 1)

    def test_a_workspace_crate_left_at_the_version_before_a_bump_is_reported(self) -> None:
        root = lock(("uffs-mft", "0.6.48", None, None))
        fuzz = lock(("uffs-mft", "0.6.47", None, None))
        found = out_of_step(root, fuzz)
        self.assertEqual(len(found), 1)
        self.assertIn("uffs-mft 0.6.47 (a path in this repository)", found[0])

    def test_one_of_two_versions_the_root_lock_holds_is_enough(self) -> None:
        root = lock(("hashbrown", "0.15.5", REGISTRY, "aaaa"), ("hashbrown", "0.16.1", REGISTRY, "bbbb"))
        fuzz = lock(("hashbrown", "0.16.1", REGISTRY, "bbbb"))
        self.assertEqual(out_of_step(root, fuzz), [])


if __name__ == "__main__":
    unittest.main()
