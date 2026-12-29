# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""Test cases for build_manual.py, run by `build_manual.py --self-test` or
directly with `python3 -B scripts/docs/build_manual_test.py`.

Each case writes a small manual into a temporary repository and joins it.
No case needs md2html: what the renderer does is checked by the build itself.
"""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from build_manual import GITHUB, MANUAL, STEM, ManualError, join, page_heading_ids

README = """\
![Logo](../../assets/logo.png)

# The Manual

1. [First](first.md): the first chapter.
2. [Second](second.md): the second chapter.

## Getting help

See [the first chapter's examples](first.md#examples).
"""

FIRST = """\
# First

Start here, then read [Second](second.md).

## Examples

A link to [this section](#examples) and to
[a heading of the other
chapter](second.md#examples).

```text
# not a heading
[not a link](second.md)
```
"""

SECOND = """\
# Second

Written as `[text](first.md)`, a link looks like [`first`](first.md).

## Examples

The [contributing guide](../../CONTRIBUTING.md#style), the
[scripts](../../scripts) and [elsewhere](https://example.com/a.md).
"""


def joined(files: dict[str, str], ref: str = "v1.2.3", renamed: dict[str, str] | None = None) -> tuple[str, list[str], Path]:
    """Join a manual made of `files` (names within the manual folder); return
    the document's text, its heading ids and the folder it was written to."""
    tmp = tempfile.TemporaryDirectory()
    root = Path(tmp.name) / "repo"
    (root / MANUAL).mkdir(parents=True)
    (root / "assets").mkdir()
    (root / "scripts").mkdir()
    (root / "assets" / "logo.png").write_bytes(b"\x89PNG")
    (root / "CONTRIBUTING.md").write_text("# Contributing\n\n## Style\n", encoding="utf-8")
    for name, text in files.items():
        (root / MANUAL / name).write_text(text, encoding="utf-8")
    out_dir = Path(tmp.name) / "out"
    try:
        document, headings = join(root, out_dir, ref, renamed)
        text = document.read_text(encoding="utf-8")
    except ManualError:
        tmp.cleanup()
        raise
    # The folder lives as long as the case that asked for it.
    unittest.addModuleCleanup(tmp.cleanup)
    return text, headings, out_dir


MANUAL_FILES = {"README.md": README, "first.md": FIRST, "second.md": SECOND}


class JoinCases(unittest.TestCase):
    def test_the_title_opens_the_document_and_chapters_move_one_level_down(self) -> None:
        text, headings, _ = joined(MANUAL_FILES)
        self.assertTrue(text.startswith("# The Manual\n"))
        self.assertIn("\n## First\n", text)
        self.assertIn("\n### Examples\n", text)
        self.assertEqual(text.count("\n# "), 1, "only code may hold another `# ` line")
        self.assertEqual(
            headings,
            ["the-manual", "getting-help", "first", "examples", "second", "examples-1"],
        )

    def test_the_chapter_list_becomes_links_into_the_document(self) -> None:
        text, _, _ = joined(MANUAL_FILES)
        self.assertIn("1. [First](#first): the first chapter.", text)
        self.assertIn("2. [Second](#second): the second chapter.", text)

    def test_a_link_follows_its_heading_to_the_id_it_has_in_the_document(self) -> None:
        text, _, _ = joined(MANUAL_FILES)
        # Both chapters have an "Examples": the second one's is `examples-1`.
        self.assertIn("[the first chapter's examples](#examples)", text)
        self.assertIn("[this section](#examples)", text)
        self.assertIn("[a heading of the other\nchapter](#examples-1)", text)
        self.assertIn("read [Second](#second).", text)

    def test_code_is_left_as_written(self) -> None:
        text, _, _ = joined(MANUAL_FILES)
        self.assertIn("```text\n# not a heading\n[not a link](second.md)\n```", text)
        self.assertIn("Written as `[text](first.md)`, a link looks like [`first`](#first).", text)

    def test_other_files_of_the_repository_are_linked_on_github_at_the_ref(self) -> None:
        text, _, _ = joined(MANUAL_FILES)
        self.assertIn(f"[contributing guide]({GITHUB}/blob/v1.2.3/CONTRIBUTING.md#style)", text)
        self.assertIn(f"[scripts]({GITHUB}/tree/v1.2.3/scripts)", text)
        self.assertIn("[elsewhere](https://example.com/a.md)", text)

    def test_an_image_is_copied_beside_the_document(self) -> None:
        text, _, out_dir = joined(MANUAL_FILES)
        self.assertIn("![Logo](images/logo.png)", text)
        self.assertEqual((out_dir / "images" / "logo.png").read_bytes(), b"\x89PNG")
        self.assertTrue((out_dir / f"{STEM}.md").is_file())

    def test_a_renamed_heading_takes_its_links_along(self) -> None:
        text, headings, _ = joined(MANUAL_FILES, renamed={"second": "second-1"})
        self.assertIn("2. [Second](#second-1): the second chapter.", text)
        self.assertIn("read [Second](#second-1).", text)
        self.assertEqual(headings[4], "second-1")


class RefusalCases(unittest.TestCase):
    def refusal(self, files: dict[str, str]) -> str:
        with self.assertRaises(ManualError) as raised:
            joined(files)
        return str(raised.exception)

    def test_a_chapter_the_readme_does_not_list(self) -> None:
        message = self.refusal({**MANUAL_FILES, "third.md": "# Third\n"})
        self.assertIn("not in README.md's list: third.md", message)

    def test_a_listed_chapter_that_is_not_there(self) -> None:
        files = {name: text for name, text in MANUAL_FILES.items() if name != "second.md"}
        files["first.md"] = "# First\n"
        self.assertIn("not in the folder: second.md", self.refusal(files))

    def test_a_chapter_listed_twice(self) -> None:
        readme = README.replace("2. [Second](second.md)", "2. [Second](first.md)")
        files = {"README.md": readme, "first.md": "# First\n\n## Examples\n"}
        self.assertIn("lists a chapter twice: first.md", self.refusal(files))

    def test_a_link_to_a_heading_that_does_not_exist(self) -> None:
        files = {**MANUAL_FILES, "first.md": FIRST.replace("second.md#examples", "second.md#nowhere")}
        self.assertIn("first.md: second.md#nowhere names no heading of second.md", self.refusal(files))

    def test_a_link_to_a_file_that_does_not_exist(self) -> None:
        files = {**MANUAL_FILES, "second.md": SECOND.replace("../../scripts", "../../nowhere")}
        self.assertIn("second.md: ../../nowhere points at nothing", self.refusal(files))

    def test_a_link_out_of_the_repository(self) -> None:
        files = {**MANUAL_FILES, "second.md": SECOND.replace("../../scripts", "../../..")}
        self.assertIn("second.md: ../../.. leaves the repository", self.refusal(files))

    def test_a_chapter_without_a_title(self) -> None:
        files = {**MANUAL_FILES, "second.md": "## Examples\n"}
        self.assertIn("second.md: no level-1 heading", self.refusal(files))

    def test_a_code_fence_left_open(self) -> None:
        files = {**MANUAL_FILES, "second.md": "# Second\n\n## Examples\n\n```text\nopen\n"}
        self.assertIn("second.md: a code fence is never closed", self.refusal(files))


class PageCases(unittest.TestCase):
    def ids(self, html: str, expected: list[str]) -> list[str]:
        with tempfile.TemporaryDirectory() as tmp:
            page = Path(tmp) / "page.html"
            page.write_text(html, encoding="utf-8")
            return page_heading_ids(page, expected)

    def test_the_title_is_the_top_of_the_page(self) -> None:
        html = '<h1>T</h1><h2 id="first">First</h2><h2 id="glossary-1">G</h2><h2 id="glossary">Words</h2>'
        self.assertEqual(self.ids(html, ["t", "first", "glossary"]), ["top", "first", "glossary-1"])

    def test_another_heading_than_the_documents_is_refused(self) -> None:
        html = '<h1>T</h1><h2 id="first">First</h2><h2 id="other">Other</h2>'
        with self.assertRaises(ManualError) as raised:
            self.ids(html, ["t", "first", "second"])
        self.assertIn("expected 'second', the page has 'other'", str(raised.exception))

    def test_a_page_with_fewer_headings_is_refused(self) -> None:
        with self.assertRaises(ManualError):
            self.ids('<h1>T</h1><h2 id="first">First</h2>', ["t", "first", "second"])


if __name__ == "__main__":
    unittest.main()
