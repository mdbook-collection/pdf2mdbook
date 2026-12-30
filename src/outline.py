"""Group reading-order blocks into a nested mdBook page tree."""

from __future__ import annotations

import logging
import re
from dataclasses import dataclass, field, replace

from bs4 import BeautifulSoup

from .chunks import Block

logger = logging.getLogger(__name__)


def _slugify(idx: int, title: str) -> str:
    ascii_part = re.sub(r"[^a-z0-9]+", "-", title.lower()).strip("-")
    if ascii_part:
        return f"{idx:02d}-{ascii_part[:48].rstrip('-')}"
    return f"{idx:02d}-chapter"


def _heading_anchor(title: str) -> str:
    return re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")


def _extract_html_ids(html: str) -> list[str]:
    if "id=" not in html:
        return []
    soup = BeautifulSoup(html, "html.parser")
    return [tag["id"] for tag in soup.find_all(attrs={"id": True}) if isinstance(tag.get("id"), str) and tag["id"]]


@dataclass
class Page:
    title: str
    stem: str
    level: int
    blocks: list[Block] = field(default_factory=list)
    anchors: list[str] = field(default_factory=list)
    children: list[Page] = field(default_factory=list)

    @property
    def path(self) -> str:
        return self.stem + ("/index.md" if self.children else ".md")

    @property
    def has_body(self) -> bool:
        return any(block.block_type != "SectionHeader" for block in self.blocks)


def build_pages(blocks: list[Block], depth: int, *, has_metadata: bool = False) -> list[Page]:
    """Split blocks into pages according to heading levels and target split depth."""
    if depth < 1:
        raise ValueError("Depth must be positive")
    levels = [
        block.heading_level
        for block in blocks
        if block.block_type == "SectionHeader" and block.heading_level is not None
    ]
    first_level = min(levels, default=1)
    if has_metadata and depth > 1 and len(levels) > 1 and len(set(levels)) == 1:
        logger.warning(
            "Only one heading level found. Check heading_level in metadata if you expected nested sections."
        )

    pages: list[Page] = []
    roots: list[Page] = []
    stack: list[Page] = []
    for block in blocks:
        if block.block_type == "SectionHeader":
            raw_level = block.heading_level if block.heading_level is not None else first_level
            level = max(1, raw_level - (first_level - 1))
            title = block.heading_title or "Untitled"
            while stack and stack[-1].level >= level:
                stack.pop()
            if level <= depth or not stack:
                siblings = stack[-1].children if stack else roots
                slug = _slugify(len(siblings) + 1, title)
                stem = f"{stack[-1].stem}/{slug}" if stack else slug
                page = Page(title=title, stem=stem, level=level)
                siblings.append(page)
                stack.append(page)
                pages.append(page)
            page_level = min(6, max(1, level - stack[-1].level + 1))
            block = replace(block, heading_level=page_level)
            stack[-1].anchors.append(_heading_anchor(title))
        elif not stack:
            intro = Page(title="Introduction", stem="01-introduction", level=1)
            pages.append(intro)
            roots.append(intro)
            stack.append(intro)

        current = stack[-1]
        current.blocks.append(block)
        if block.id:
            current.anchors.append(block.id)
        current.anchors.extend(_extract_html_ids(block.html))
    return pages
