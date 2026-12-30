"""Split Marker Markdown using the heading levels from its companion metadata."""

from __future__ import annotations

import json
import logging
import re
from collections.abc import Iterator
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from pathlib import Path

logger = logging.getLogger(__name__)

_ANY_HEADING_RE = re.compile(r"^(#{1,6})\s+(.+?)\s*$")
_FENCE_RE = re.compile(r"^(`{3,}|~{3,})")
_TOC_TITLES = {"contents", "table of contents", "目录", "目 录"}


def _slugify(idx: int, title: str) -> str:
    ascii_part = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
    if ascii_part:
        return f"{idx:02d}-{ascii_part[:48].rstrip('-')}"
    return f"{idx:02d}-chapter"


def fenced_lines(lines: list[str]) -> Iterator[bool]:
    """Mark code lines, including both fences, even when a shorter fence is nested."""
    fence = ""
    for line in lines:
        stripped = line.lstrip()
        if fence:
            if stripped.startswith(fence) and not stripped.rstrip().strip(fence[0]):
                fence = ""
            yield True
        elif match := _FENCE_RE.match(stripped):
            fence = match[1]
            yield True
        else:
            yield False


@dataclass
class Page:
    title: str
    stem: str
    level: int
    lines: list[str] = field(default_factory=list)
    anchors: list[str] = field(default_factory=list)
    children: list[Page] = field(default_factory=list)

    @property
    def path(self) -> str:
        return self.stem + ("/index.md" if self.children else ".md")


def metadata_path(markdown: Path) -> Path:
    return markdown.with_name(f"{markdown.stem}_meta.json")


def _title_key(title: str) -> str:
    # Marker stores plain text in the TOC but may style or link the Markdown heading.
    title = re.sub(r" \{#[^}]+\}$", "", title)
    title = re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", title)
    return re.sub(r"[\s*_`\\]+", "", title).casefold()


def _apply_marker_levels(headings: dict[int, tuple[int, str]], metadata: Path) -> None:
    if not metadata.is_file():
        return
    try:
        data = json.loads(metadata.read_text(encoding="utf-8-sig"))
    except ValueError as exc:
        raise ValueError(f"Invalid Marker metadata in {metadata}: {exc}") from exc
    toc = data.get("table_of_contents") if isinstance(data, dict) else None
    if toc is None or toc == []:
        logger.warning("%s has no table of contents. Using Markdown headings.", metadata.name)
        return
    if not isinstance(toc, list):
        raise TypeError(f"Expected a table_of_contents list in {metadata}")

    # Align in document order so repeated titles keep their own levels and an
    # omitted heading cannot shift every following entry onto the wrong text.
    entries = [
        (item["heading_level"], item["title"]) for item in toc
        if isinstance(item, dict) and isinstance(item.get("title"), str) and item["title"].strip()
        and type(item.get("heading_level")) is int and 1 <= item["heading_level"] <= 6
    ]
    positions = list(headings)
    matcher = SequenceMatcher(
        None, [_title_key(t) for _, t in entries],
        [_title_key(t) for _, t in headings.values()], autojunk=False,
    )
    matched = 0
    for start, offset, size in matcher.get_matching_blocks():
        for i in range(size):
            pos = positions[offset + i]
            headings[pos] = (entries[start + i][0], headings[pos][1])
        matched += size
    if matched != len(toc) or matched != len(headings):
        logger.warning(
            f"{metadata.name}: matched {matched} of {len(toc)} Marker entries to "
            f"{len(headings)} Markdown headings. Unmatched headings keep their Markdown levels."
        )


def split_pages(markdown: Path, depth: int) -> list[Page]:
    """Keep introductory text on its parent page and preserve deeper headings."""
    lines = markdown.read_text(encoding="utf-8-sig").splitlines()
    headings = {}
    for pos, code in enumerate(fenced_lines(lines)):
        if not code and (match := _ANY_HEADING_RE.match(lines[pos])):
            headings[pos] = (len(match[1]), match[2])
    metadata = metadata_path(markdown)
    _apply_marker_levels(headings, metadata)
    # Marker sometimes starts at H2. Treat the shallowest content level as chapters.
    levels = [level for level, title in headings.values() if title.casefold() not in _TOC_TITLES]
    first_level = min(levels, default=1)
    if metadata.is_file() and depth > 1 and len(levels) > 1 and len(set(levels)) == 1:
        logger.warning(
            "Only one heading level found. Check heading_level in %s if you expected sections.",
            metadata.name,
        )
    pages: list[Page] = []
    roots: list[Page] = []
    stack: list[Page] = []
    skip_toc = False
    for pos, line in enumerate(lines):
        if pos in headings:
            level, raw_title = headings[pos]
            skip_toc = raw_title.casefold() in _TOC_TITLES
            if skip_toc:
                continue
            level -= first_level - 1
            explicit = re.search(r" \{#([^}]+)\}$", raw_title)
            title = raw_title[:explicit.start()] if explicit else raw_title
            while stack and stack[-1].level >= level:
                stack.pop()
            if level <= depth or not stack:
                siblings = stack[-1].children if stack else roots
                slug = _slugify(len(siblings) + 1, title)
                stem = f"{stack[-1].stem}/{slug}" if stack else slug
                page = Page(title, stem, level)
                siblings.append(page)
                stack.append(page)
                pages.append(page)
            anchor = explicit[1] if explicit else re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")
            stack[-1].anchors.append(anchor)
            line = "#" * (level - stack[-1].level + 1) + " " + raw_title
        elif skip_toc:
            continue
        elif not stack:
            if not line.strip():
                continue
            intro = Page("Introduction", "01-introduction", 1)
            pages.append(intro)
            roots.append(intro)
            stack.append(intro)
        stack[-1].lines.append(line)
    return pages


def find_extracted_markdown(input_path: Path, *, exclude_dir: Path | None = None) -> tuple[Path, Path]:
    """
    Locate `(md_file, assets_root)` from either a direct `.md` file
    or a Marker output directory.
    """
    input_path = input_path.resolve()
    if input_path.is_file():
        return input_path, input_path.parent

    if not input_path.is_dir():
        raise FileNotFoundError(f"Input path not found: {input_path}")

    # A repeated conversion must not pick its own SUMMARY.md or a generated chapter.
    candidates = (
        path for path in input_path.rglob("*.md")
        if path.is_file() and exclude_dir not in path.parents
    )
    md_file = max(candidates, key=lambda p: (metadata_path(p).is_file(), p.stat().st_size), default=None)
    if md_file is None:
        raise FileNotFoundError(f"No .md file found under {input_path}")
    return md_file, md_file.parent
