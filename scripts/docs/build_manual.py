#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
# Copyright (c) 2025-2026 SKY, LLC.
"""build_manual.py: the user manual as one document: a page, a PDF, an e-book.

The manual is a folder of chapters (`docs/user-manual/`), read on GitHub one
page at a time.  This script joins them, in the order the manual's README
lists them, into one Markdown file that stands on its own:

  * the README is the front page: its title opens the document (the
    wordmark that precedes it on GitHub follows it here), and its numbered
    chapter list becomes the table of contents, each entry a link into the
    document;
  * every chapter heading moves one level down, so the document has one
    title and each chapter is a section of it;
  * a link to another chapter (`filters.md#size-filters`), or within a
    chapter (`#size-filters`), becomes a link to that heading in the joined
    document, by the id the heading has there (two chapters may both have an
    "Examples" heading);
  * a link to any other file of the repository becomes a link to that file
    on GitHub, at the tag of the version when `--ref` names one;
  * an image is copied beside the output.

With `--html` the joined file is rendered by `md2html` to one HTML page
that carries everything it needs (styles, search, outline, its images and
diagrams) and reads offline.  The page is the source of the other two
forms: `--pdf` has md2html print it through Chrome, `--epub` has md2html
pack it as an EPUB 3 book; either implies the page, whose download menu
then offers them.  The files share one name, `UFFS-User-Manual` or, with
`--ref v1.2.3`, `UFFS-User-Manual-v1.2.3`, with `.md`, `.html`, `.pdf` and
`.epub`.  Nothing personal enters the page: glossaries other than the
document's own are left out.  The date the page shows is today's, or the
day `SOURCE_DATE_EPOCH` names (md2html reads it too, and then writes the
same page and the same book every time).

Usage:
    python3 -B scripts/docs/build_manual.py --check
    python3 -B scripts/docs/build_manual.py --out dist/manual
    python3 -B scripts/docs/build_manual.py --out dist/manual --html --pdf --epub --ref v0.6.49

`--check` joins into a temporary folder and writes nothing: it fails when a
chapter is missing from the README's list or a link of the manual has no
target in the joined document.  `--self-test` runs the script's own cases
(`build_manual_test.py`) first.

Exit status: 0 when the document (and every form asked for) was written
and every link in it resolves; 1 when a chapter is missing from the README
or from the folder, a link has no target, md2html has something to report
about the document (a diagram it cannot draw, an image it cannot read),
the rendered page does not carry the ids the links were written against,
or a PDF or EPUB asked for was not written or is not one (`epubcheck`
judges the book when it is installed); 2 on a usage error or when
`md2html` is not installed.
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from types import ModuleType

REPO_ROOT = Path(__file__).resolve().parents[2]


def load_link_checker() -> ModuleType:
    """The repository's Markdown link checker, as a module.

    It already reads Markdown the way GitHub renders it (fences, headings,
    heading ids); the manual is joined with the same rules, so the two
    cannot disagree."""
    path = REPO_ROOT / "scripts" / "ci" / "check_doc_links.py"
    spec = importlib.util.spec_from_file_location("check_doc_links", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    # Registered before it runs: its dataclasses look their module up by name.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


LINKS = load_link_checker()
ATX = LINKS.ATX
CODE_SPAN = LINKS.CODE_SPAN
FENCE = LINKS.FENCE
SCHEME = LINKS.SCHEME
heading_text = LINKS.heading_text
slug_base = LINKS.slug_base

MANUAL = Path("docs") / "user-manual"
README = "README.md"
GITHUB = "https://github.com/skyllc-ai/UltraFastFileSearch"
STEM = "UFFS-User-Manual"
DESCRIPTION = (
    "The UFFS user manual: installation, searching, filters, sorting, output, the daemon, "
    "the terminal UI, the MCP server, updating and troubleshooting."
)
# The forms md2html makes from the page, by the switch that asks for each.
BOOKS = {"--pdf": ".pdf", "--epub": ".epub"}
EPUB_MIMETYPE = b"application/epub+zip"
# The diagrams md2html draws itself, by the word a Mermaid block starts with.
MERMAID = "mermaid"
DRAWN = ("flowchart", "graph", "sequenceDiagram")
CHAPTER_ENTRY = re.compile(r"^\s*\d+\.\s+\[[^\]]+\]\(([^)#\s]+\.md)\)", re.MULTILINE)
INLINE_LINK = re.compile(r"(!?)\[((?:[^\[\]]|\[[^\[\]]*\])*)\]\(([^()\s]+)((?:\s+\"[^\"]*\")?)\)")
HEADING_ID = re.compile(r"<h[1-6][^>]*\sid=\"([^\"]*)\"")
PAGE_HREF = re.compile(r"href=\"#([^\"]*)\"")
# What `--ref` may be: it becomes part of a URL and of a file name.
REF = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
# The number a repeated heading id ends in.
NUMBERED = re.compile(r"-\d+$")


class ManualError(Exception):
    """The manual cannot be joined as it stands; the message says why."""


class Slugger:
    """Heading ids the way GitHub (and md2html) assigns them: the slug of the
    text, and `-1`, `-2`, ... for a text that was already used."""

    def __init__(self) -> None:
        self.occurrences: dict[str, int] = {}

    def add(self, text: str) -> str:
        base = slug_base(heading_text(text.strip()))
        slug = base
        if slug in self.occurrences:
            while True:
                self.occurrences[base] += 1
                slug = f"{base}-{self.occurrences[base]}"
                if slug not in self.occurrences:
                    break
        self.occurrences[slug] = 0
        return slug


@dataclass
class Line:
    """One source line: its text, and whether it is code (inside a fence)."""

    text: str
    code: bool
    heading_level: int = 0
    heading_text: str = ""
    # On the line that opens a fence: what follows the fence marks
    # (`mermaid`, `bash`, or nothing).  None on every other line.
    opens: str | None = None
    closes: bool = False


@dataclass
class Chapter:
    """One file of the manual, read and ready to be joined."""

    name: str
    lines: list[Line]
    # The id each of the chapter's own headings has on GitHub (within the
    # file) mapped to the id it has in the joined document.
    anchors: dict[str, str] = field(default_factory=dict)
    title_anchor: str = ""


def read_lines(text: str) -> list[Line]:
    """Split a Markdown file into lines, marking fenced code and headings."""
    lines: list[Line] = []
    fence = ""
    for raw in text.splitlines():
        opener = FENCE.match(raw)
        if fence:
            closes = bool(opener) and opener.group(1)[0] == fence[0] and len(opener.group(1)) >= len(fence)
            lines.append(Line(raw, code=True, closes=closes))
            if closes:
                fence = ""
            continue
        if opener:
            fence = opener.group(1)
            lines.append(Line(raw, code=True, opens=raw[opener.end() :].strip()))
            continue
        atx = ATX.match(raw)
        if atx:
            lines.append(Line(raw, code=False, heading_level=len(atx.group(1)), heading_text=atx.group(2) or ""))
        else:
            lines.append(Line(raw, code=False))
    if fence:
        raise ManualError("a code fence is never closed")
    return lines


def chapter_order(folder: Path) -> list[str]:
    """The chapters, in the order the README's numbered list links them."""
    order = CHAPTER_ENTRY.findall((folder / README).read_text(encoding="utf-8"))
    if not order:
        raise ManualError(f"{README} lists no chapters (expected a numbered list of links to .md files)")
    repeated = sorted({name for name in order if order.count(name) > 1})
    if repeated:
        raise ManualError(f"{README} lists a chapter twice: {', '.join(repeated)}")
    on_disk = sorted(path.name for path in folder.glob("*.md") if path.name != README)
    missing = sorted(set(order) - set(on_disk))
    unlisted = sorted(set(on_disk) - set(order))
    if missing:
        raise ManualError(f"{README} lists a chapter that is not in the folder: {', '.join(missing)}")
    if unlisted:
        raise ManualError(f"a chapter in the folder is not in {README}'s list: {', '.join(unlisted)}")
    return order


def load(folder: Path, names: list[str], renamed: dict[str, str]) -> list[Chapter]:
    """Read every file and give each heading its id in the joined document.

    The README keeps its heading levels (its `#` is the document's title);
    every chapter moves one level down.  `renamed` holds the ids the
    renderer gives a heading where it differs from GitHub's."""
    chapters: list[Chapter] = []
    joined = Slugger()
    for index, name in enumerate(names):
        try:
            chapter = Chapter(name, read_lines((folder / name).read_text(encoding="utf-8")))
        except ManualError as err:
            raise ManualError(f"{name}: {err}") from err
        own = Slugger()
        shift = 0 if index == 0 else 1
        for line in chapter.lines:
            if not line.heading_level:
                continue
            local = own.add(line.heading_text)
            level = line.heading_level + shift
            if level > 6:
                raise ManualError(f"{name}: a level-6 heading cannot move one level down: {line.heading_text!r}")
            anchor = joined.add(line.heading_text)
            anchor = renamed.get(anchor, anchor)
            chapter.anchors[local] = anchor
            if line.heading_level == 1 and not chapter.title_anchor:
                chapter.title_anchor = anchor
            line.heading_level = level
        if not chapter.title_anchor:
            raise ManualError(f"{name}: no level-1 heading to name the chapter by")
        chapters.append(chapter)
    return chapters


def diagram_problems(chapter: Chapter) -> list[str]:
    """The Mermaid blocks of `chapter` that md2html would not draw.

    md2html draws a flowchart and a sequence diagram itself, as SVG in the
    page; a block of another kind (a pie chart, a Gantt chart, a class
    diagram) would be printed as its source.  The kind is the first word of
    the block, after an optional `---` header that carries its title."""
    problems: list[str] = []
    for at, line in enumerate(chapter.lines):
        if line.opens != MERMAID:
            continue
        body: list[str] = []
        for inner in chapter.lines[at + 1 :]:
            if inner.closes:
                break
            body.append(inner.text.strip())
        if body and body[0] == "---" and "---" in body[1:]:
            body = body[body.index("---", 1) + 1 :]
        first = next((text for text in body if text), "")
        kind = first.split()[0] if first else ""
        if kind not in DRAWN:
            shown = f"`{kind}`" if kind else "no kind"
            problems.append(
                f"{chapter.name}:{at + 1}: a Mermaid block of {shown}: "
                f"md2html draws {', '.join(DRAWN)}; another kind is printed as code"
            )
    return problems


class Joiner:
    """Rewrites the links of one chapter for the joined document."""

    def __init__(self, root: Path, chapters: list[Chapter], out_dir: Path, ref: str) -> None:
        self.root = root.resolve()
        self.folder = self.root / MANUAL
        self.by_name = {chapter.name: chapter for chapter in chapters}
        self.out_dir = out_dir
        self.ref = ref
        self.problems: list[str] = []

    def anchor(self, source: Chapter, target: Chapter, fragment: str, where: str) -> str:
        if not fragment:
            return f"#{target.title_anchor}"
        joined = target.anchors.get(fragment)
        if joined is None:
            self.problems.append(f"{source.name}: {where} names no heading of {target.name}")
            return f"#{fragment}"
        return f"#{joined}"

    def destination(self, source: Chapter, image: bool, dest: str) -> str:
        if SCHEME.match(dest) or dest.startswith("//"):
            return dest
        path_part, _, fragment = dest.partition("#")
        if not path_part:
            return self.anchor(source, source, fragment, dest)
        target = (self.folder / path_part).resolve()
        if not target.exists():
            self.problems.append(f"{source.name}: {dest} points at nothing")
            return dest
        try:
            relative = target.relative_to(self.root)
        except ValueError:
            self.problems.append(f"{source.name}: {dest} leaves the repository")
            return dest
        if target.parent == self.folder and target.name in self.by_name:
            return self.anchor(source, self.by_name[target.name], fragment, dest)
        if image:
            images = self.out_dir / "images"
            images.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(target, images / target.name)
            return f"images/{target.name}"
        kind = "tree" if target.is_dir() else "blob"
        suffix = f"#{fragment}" if fragment else ""
        return f"{GITHUB}/{kind}/{self.ref}/{relative.as_posix()}{suffix}"

    def prose(self, source: Chapter, text: str) -> str:
        """Rewrite the links of a run of prose lines.

        A link's text may wrap over a line end, so the run is read as one
        piece.  A link that starts inside a code span is an example, not a
        link, and stays as written; a link whose text holds a code span is
        a link."""
        code = [(span.start(), span.end()) for span in CODE_SPAN.finditer(text)]

        def replace(match: re.Match[str]) -> str:
            if any(start <= match.start() < end for start, end in code):
                return match.group(0)
            bang, label, dest, title = match.groups()
            return f"{bang}[{label}]({self.destination(source, bool(bang), dest)}{title})"

        return INLINE_LINK.sub(replace, text)

    def chapter(self, source: Chapter) -> str:
        """The chapter's text for the joined document."""
        out: list[str] = []
        pending: list[str] = []

        def flush() -> None:
            if pending:
                out.append(self.prose(source, "\n".join(pending)))
                pending.clear()

        for line in source.lines:
            if line.code:
                flush()
                out.append(line.text)
            elif line.heading_level:
                flush()
                out.append(f"{'#' * line.heading_level} {self.prose(source, line.heading_text)}".rstrip())
            else:
                pending.append(line.text)
        flush()
        return "\n".join(out).strip("\n")


def join(root: Path, out_dir: Path, ref: str, renamed: dict[str, str] | None = None) -> tuple[Path, list[str]]:
    """Write the joined Markdown of the manual in the repository at `root`;
    return its path and the id of every heading, in document order."""
    folder = root / MANUAL
    chapters = load(folder, [README, *chapter_order(folder)], renamed or {})
    joiner = Joiner(root, chapters, out_dir, ref)
    out_dir.mkdir(parents=True, exist_ok=True)
    front = chapters[0]
    title_at = next(at for at, line in enumerate(front.lines) if line.heading_level == 1)
    # The title first: md2html makes the document's first block, when it is
    # a level-1 heading, the title of the page.
    front.lines.insert(0, front.lines.pop(title_at))
    front.lines.insert(1, Line("", code=False))
    parts: list[str] = []
    for chapter in chapters:
        joiner.problems += diagram_problems(chapter)
        parts.append(joiner.chapter(chapter))
    if joiner.problems:
        raise ManualError("\n".join(joiner.problems))
    document = out_dir / f"{stem(ref)}.md"
    document.write_text("\n\n".join(parts) + "\n", encoding="utf-8")
    expected = [anchor for chapter in chapters for anchor in chapter.anchors.values()]
    return document, expected


def stem(ref: str) -> str:
    """The name every form of one edition shares: the page's download menu
    offers the PDF and the book by name, beside the page."""
    return STEM if ref == "main" else f"{STEM}-{ref}"


def edition_line(ref: str) -> str:
    """The line above the title: the edition and its day.

    The day is `SOURCE_DATE_EPOCH`'s when that is set (a release sets it to
    its commit's), else today's, in UTC either way."""
    epoch = os.environ.get("SOURCE_DATE_EPOCH", "")
    day = datetime.fromtimestamp(int(epoch), timezone.utc) if epoch.isdigit() else datetime.now(timezone.utc)
    edition = ref if ref != "main" else "main (unreleased)"
    return f"UFFS {edition} \N{MIDDLE DOT} {day.day} {day:%B %Y}"


def md2html_base() -> list[str]:
    """md2html and what every call for the manual gives it."""
    md2html = shutil.which("md2html")
    if md2html is None:
        print("md2html is not installed (brew install githubrobbi/md2html/md2html)", file=sys.stderr)
        raise SystemExit(2)
    return [
        md2html,
        "--root",
        str(REPO_ROOT),
        # `$MFT`, `$RECYCLE.BIN`, `$J`: a dollar sign is a dollar sign here.
        "--no-math",
        # Only the document's own glossary: a shared one on the machine
        # that builds the manual has no place in it.
        "--no-glossary",
    ]


def md2html_command(document: Path, page: Path, ref: str, books: list[str] | None) -> list[str]:
    """The md2html call for the page.  `books` is None for the first, quick
    render; a list (which may be empty) makes the page the final one, with
    its images inside it and the forms the list names beside it."""
    edition = ref if ref != "main" else "main (unreleased)"
    settings = {
        "eyebrow": edition_line(ref),
        "kicker": "User Manual",
        "brand_link": GITHUB,
        "author": "SKY, LLC.",
        "description": DESCRIPTION,
    }
    command = [
        *md2html_base(),
        str(document),
        "--out",
        str(page),
        "--brand",
        "UFFS",
        "--footer",
        f"UFFS {edition}. Built from `docs/user-manual` of {GITHUB}.",
        "--css",
        str(Path(__file__).with_name("manual-print.css")),
        "--quiet",
    ]
    for key, value in settings.items():
        command += ["--set", f"{key}={value}"]
    if books is not None:
        command += ["--embed", *books]
    return command


def page_heading_ids(page: Path, expected: list[str]) -> list[str]:
    """The id each heading of the document has in the rendered page, in
    document order.

    The title is the page's header and has no id of its own: its anchor is
    the top of the page.  md2html may add sections after the document's
    (its glossary); those are not the document's and are left out.  A
    heading may get another number than GitHub would give it (`glossary-1`
    for `glossary`) but never another text: anything else is an error."""
    found = HEADING_ID.findall(page.read_text(encoding="utf-8"))
    if found[:1] != expected[:1]:
        found = ["top", *found]
    if len(found) < len(expected):
        raise ManualError(f"the page has {len(found)} headings, the document {len(expected)}")
    actual = found[: len(expected)]
    for old, new in zip(expected[1:], actual[1:]):
        if old != new and NUMBERED.sub("", old) != NUMBERED.sub("", new):
            raise ManualError(f"the page's headings are not the document's: expected {old!r}, the page has {new!r}")
    return actual


def run_md2html(command: list[str]) -> None:
    """Run md2html; its own message is the explanation when it fails."""
    done = subprocess.run(command, check=False)
    if done.returncode != 0:
        raise ManualError(f"md2html failed with status {done.returncode}")


def check_document(document: Path) -> None:
    """Have md2html say what it would warn about: a diagram of a kind it
    does not draw (it would be shown as code), an image it cannot read, a
    footnote without its note.  Anything it reports fails the build."""
    done = subprocess.run([*md2html_base(), "--check", str(document)], check=False)
    if done.returncode != 0:
        raise ManualError(f"md2html --check has something to fix in {document.name} (see above)")


def check_pdf(pdf: Path) -> None:
    """The PDF was written and is one."""
    if not pdf.is_file() or pdf.read_bytes()[:5] != b"%PDF-":
        raise ManualError(f"md2html wrote no PDF at {pdf} (is Chrome installed? MD2HTML_CHROME names it)")


def check_epub(book: Path) -> None:
    """The book is an EPUB container, and `epubcheck` passes it when that
    is installed.

    What is checked without epubcheck is what the EPUB container format
    fixes for every book, not how md2html lays one out: a zip whose first
    member is `mimetype`, stored, holding the EPUB media type, and a
    `META-INF/container.xml` that names the package."""
    if not book.is_file() or not zipfile.is_zipfile(book):
        raise ManualError(f"md2html wrote no EPUB at {book}")
    with zipfile.ZipFile(book) as container:
        first = container.infolist()[0]
        if first.filename != "mimetype" or first.compress_type != zipfile.ZIP_STORED:
            raise ManualError(f"{book.name}: the first member of an EPUB is `mimetype`, stored")
        if container.read(first) != EPUB_MIMETYPE:
            raise ManualError(f"{book.name}: `mimetype` does not hold {EPUB_MIMETYPE.decode()}")
        if "META-INF/container.xml" not in container.namelist():
            raise ManualError(f"{book.name}: no META-INF/container.xml")
    epubcheck = shutil.which("epubcheck")
    if epubcheck is None:
        print(f"{book.name}: an EPUB container; epubcheck is not installed, so only that was checked")
        return
    done = subprocess.run([epubcheck, "--quiet", str(book)], check=False)
    if done.returncode != 0:
        raise ManualError(f"epubcheck does not pass {book.name} (see above)")
    print(f"{book.name}: epubcheck passes it")


CHECKS = {"--pdf": check_pdf, "--epub": check_epub}


def render(root: Path, out_dir: Path, ref: str, books: list[str]) -> list[Path]:
    """Join the manual, render it to a page and to the forms `books` names
    (`--pdf`, `--epub`), check each, and return what was written.

    md2html keeps some ids for sections it adds itself (`glossary`), so a
    heading of the document can get another id than GitHub would give it.
    A first, quick render shows which ids the headings really get; the
    manual is joined again with its links written against those, and the
    second render is the result."""
    document, expected = join(root, out_dir, ref)
    page = document.with_suffix(".html")
    written = {switch: document.with_suffix(BOOKS[switch]) for switch in books}
    for stale in (page, *written.values()):
        stale.unlink(missing_ok=True)

    run_md2html(md2html_command(document, page, ref, None))
    actual = page_heading_ids(page, expected)
    renamed = {old: new for old, new in zip(expected, actual) if old != new}
    if renamed:
        join(root, out_dir, ref, renamed)

    check_document(document)
    run_md2html(md2html_command(document, page, ref, books))
    if page_heading_ids(page, actual) != actual:
        raise ManualError("the page's heading ids changed between two renders of the same headings")
    html = page.read_text(encoding="utf-8")
    # Every link into the page needs an element with that id: a heading, or
    # one md2html adds itself (the top of the page, a footnote, a figure).
    dangling = sorted({href for href in PAGE_HREF.findall(html) if f'id="{href}"' not in html})
    if dangling:
        raise ManualError(f"links into the page with no target: {', '.join(dangling)}")
    for switch, path in written.items():
        CHECKS[switch](path)
    return [page, *written.values()]


def self_test() -> int:
    """Run the cases in `build_manual_test.py`."""
    suite = unittest.defaultTestLoader.discover(str(Path(__file__).parent), pattern="build_manual_test.py")
    return 0 if unittest.TextTestRunner(verbosity=0).run(suite).wasSuccessful() else 1


def main() -> int:
    parser = argparse.ArgumentParser(description="Join the user manual into one document; optionally a page, a PDF and an EPUB.")
    parser.add_argument("--out", type=Path, help="the folder to write into")
    parser.add_argument("--ref", default="main", help="the tag or branch links to repository files point at (main)")
    parser.add_argument("--html", action="store_true", help="also render the document to one HTML page with md2html")
    parser.add_argument("--pdf", action="store_true", help="also a PDF, printed from the page (implies --html; needs Chrome)")
    parser.add_argument("--epub", action="store_true", help="also an EPUB, packed from the page (implies --html)")
    parser.add_argument("--check", action="store_true", help="join into a temporary folder and write nothing")
    parser.add_argument("--self-test", action="store_true", help="run the script's own cases first")
    args = parser.parse_args()
    if not REF.fullmatch(args.ref):
        parser.error(f"--ref {args.ref!r} is not a tag or branch name (letters, digits, '.', '_', '-')")
    if args.check == (args.out is not None):
        parser.error("give --out FOLDER to write the manual, or --check to only check that it joins")
    books = [switch for switch in BOOKS if getattr(args, switch.removeprefix("--"))]
    if args.check and (args.html or books):
        parser.error("--check writes nothing; --html, --pdf and --epub need --out")
    if args.self_test and self_test() != 0:
        return 1
    try:
        if args.check:
            with tempfile.TemporaryDirectory() as scratch:
                _, headings = join(REPO_ROOT, Path(scratch), args.ref)
            print(f"the manual joins: {len(headings)} headings, every link resolves")
            return 0
        out_dir = args.out.resolve()
        if args.html or books:
            for path in render(REPO_ROOT, out_dir, args.ref, books):
                print(f"{path} ({path.stat().st_size} bytes)")
        else:
            document, headings = join(REPO_ROOT, out_dir, args.ref)
            print(f"{document} ({len(headings)} headings)")
    except ManualError as err:
        print(f"build_manual: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
