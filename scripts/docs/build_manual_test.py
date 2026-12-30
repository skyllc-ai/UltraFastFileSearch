# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""Test cases for build_manual.py, run by `build_manual.py --self-test` or
directly with `python3 -B scripts/docs/build_manual_test.py`.

Each case writes a small manual into a temporary repository and joins it.
No case needs md2html: what the renderer does is checked by the build itself.
"""

from __future__ import annotations

import contextlib
import io
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

from build_manual import (
    BOOKS,
    EPUB_MIMETYPE,
    GITHUB,
    MANUAL,
    STEM,
    ManualError,
    check_epub,
    check_pdf,
    edition_line,
    join,
    md2html_command,
    page_heading_ids,
    stem,
)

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
        self.assertTrue((out_dir / f"{STEM}-v1.2.3.md").is_file())

    def test_flowcharts_and_sequence_diagrams_pass_and_stay_as_written(self) -> None:
        drawn = (
            "```mermaid\n---\ntitle: A to B\n---\nflowchart LR\n  a --> b\n```\n\n"
            "~~~mermaid\nsequenceDiagram\n  A->>B: hello\n~~~\n\n"
            "```bash\npie in the sky\n```\n"
        )
        text, _, _ = joined({**MANUAL_FILES, "second.md": SECOND + "\n" + drawn})
        self.assertIn(drawn, text)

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

    def test_a_diagram_md2html_does_not_draw(self) -> None:
        pie = '# First\n\n## Examples\n\n```mermaid\n---\ntitle: Pets\n---\npie\n  "Dogs" : 3\n```\n'
        message = self.refusal({**MANUAL_FILES, "first.md": pie})
        self.assertIn("first.md:5: a Mermaid block of `pie`", message)
        empty = "# First\n\n## Examples\n\n```mermaid\n```\n"
        self.assertIn("first.md:5: a Mermaid block of no kind", self.refusal({**MANUAL_FILES, "first.md": empty}))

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


class EditionCases(unittest.TestCase):
    """One name and one line above the title for every form of an edition."""

    def test_a_tag_is_part_of_every_file_name_and_main_of_none(self) -> None:
        self.assertEqual(stem("v1.2.3"), f"{STEM}-v1.2.3")
        self.assertEqual(stem("main"), STEM)

    def test_the_edition_line_takes_its_day_from_source_date_epoch(self) -> None:
        with mock.patch.dict(os.environ, {"SOURCE_DATE_EPOCH": "1798600000"}):
            self.assertEqual(edition_line("v1.2.3"), "UFFS v1.2.3 \N{MIDDLE DOT} 30 December 2026")
            self.assertEqual(edition_line("main"), "UFFS main (unreleased) \N{MIDDLE DOT} 30 December 2026")

    def test_an_unusable_source_date_epoch_gives_today(self) -> None:
        with mock.patch.dict(os.environ, {"SOURCE_DATE_EPOCH": "soon"}):
            self.assertRegex(edition_line("v1.2.3"), r"^UFFS v1\.2\.3 \N{MIDDLE DOT} \d{1,2} [A-Z][a-z]+ \d{4}$")

    def test_only_the_final_render_embeds_and_makes_the_books(self) -> None:
        document, page = Path("out") / "m.md", Path("out") / "m.html"
        with mock.patch("build_manual.shutil.which", return_value="/bin/md2html"):
            quick = md2html_command(document, page, "v1.2.3", None)
            final = md2html_command(document, page, "v1.2.3", list(BOOKS))
            page_only = md2html_command(document, page, "v1.2.3", [])
        self.assertNotIn("--embed", quick)
        self.assertEqual(final[-3:], ["--embed", "--pdf", "--epub"])
        self.assertEqual(page_only[-1], "--embed")
        self.assertIn("kicker=User Manual", final)


class BookCases(unittest.TestCase):
    """What a PDF and an EPUB must be before they are called written."""

    def epub(self, folder: Path, members: list[tuple[str, bytes, int]]) -> Path:
        book = folder / "m.epub"
        with zipfile.ZipFile(book, "w") as container:
            for name, data, how in members:
                container.writestr(zipfile.ZipInfo(name), data, compress_type=how)
        return book

    def test_a_container_with_its_mimetype_first_and_stored_passes(self) -> None:
        said = io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, mock.patch("build_manual.shutil.which", return_value=None):
            book = self.epub(
                Path(tmp),
                [
                    ("mimetype", EPUB_MIMETYPE, zipfile.ZIP_STORED),
                    ("META-INF/container.xml", b"<container/>", zipfile.ZIP_DEFLATED),
                ],
            )
            with contextlib.redirect_stdout(said):
                check_epub(book)
        # Without epubcheck the build says that only the container was checked.
        self.assertIn("m.epub: an EPUB container; epubcheck is not installed", said.getvalue())

    def test_what_is_not_an_epub_container_is_refused(self) -> None:
        stored, deflated = zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED
        container = ("META-INF/container.xml", b"<container/>", deflated)
        cases = {
            "the first member": [container, ("mimetype", EPUB_MIMETYPE, stored)],
            "stored": [("mimetype", EPUB_MIMETYPE, deflated), container],
            "does not hold": [("mimetype", b"application/zip", stored), container],
            "no META-INF/container.xml": [("mimetype", EPUB_MIMETYPE, stored)],
        }
        for said, members in cases.items():
            with self.subTest(said), tempfile.TemporaryDirectory() as tmp:
                with self.assertRaises(ManualError) as raised:
                    check_epub(self.epub(Path(tmp), members))
                self.assertIn(said, str(raised.exception))

    def test_a_missing_book_and_a_file_that_is_no_zip_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            for book in (Path(tmp) / "none.epub", Path(tmp) / "text.epub"):
                if book.name == "text.epub":
                    book.write_text("not a zip", encoding="utf-8")
                with self.assertRaises(ManualError):
                    check_epub(book)

    def test_a_pdf_starts_as_one(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            pdf = Path(tmp) / "m.pdf"
            with self.assertRaises(ManualError):
                check_pdf(pdf)
            pdf.write_bytes(b"<html>")
            with self.assertRaises(ManualError):
                check_pdf(pdf)
            pdf.write_bytes(b"%PDF-1.7 ...")
            check_pdf(pdf)


if __name__ == "__main__":
    unittest.main()
