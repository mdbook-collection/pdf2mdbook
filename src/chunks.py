"""Load and normalize Marker chunks JSON blocks and companion metadata."""

from __future__ import annotations

import json
import logging
import re
from dataclasses import dataclass, field, replace
from difflib import SequenceMatcher
from pathlib import Path

from bs4 import BeautifulSoup

from .marker import metadata_path

logger = logging.getLogger(__name__)

_BLOCK_ID_RE = re.compile(r"^/page/(\d+)/([^/]+)/(\d+)$")
_HEADING_TAG_RE = re.compile(r"^h([1-6])$", re.IGNORECASE)
_SKIP_BLOCK_TYPES = frozenset({"TableOfContents", "PageHeader", "PageFooter"})


@dataclass(frozen=True)
class Block:
    id: str
    block_type: str
    html: str
    page: int
    images: dict[str, str] = field(default_factory=dict)
    section_hierarchy: dict[int, str] = field(default_factory=dict)
    heading_level: int | None = None
    heading_title: str | None = None


def _parse_page_index(block_id: str, fallback: object) -> int:
    # Marker 2.2.1 ChunkRenderer writes the Page block's trailing counter into `page`
    # instead of the page index; always prefer the `/page/<idx>/` segment of `id`.
    if match := _BLOCK_ID_RE.match(block_id):
        return int(match.group(1))
    if type(fallback) is int:
        return fallback
    return 0


def _parse_section_hierarchy(raw: object) -> dict[int, str]:
    if not isinstance(raw, dict):
        return {}
    result: dict[int, str] = {}
    for key, value in raw.items():
        try:
            level = int(key)
        except (TypeError, ValueError):
            continue
        if isinstance(value, str):
            result[level] = value
    return result


def _parse_heading(html: str, section_hierarchy: dict[int, str]) -> tuple[int, str]:
    soup = BeautifulSoup(html, "html.parser")
    heading = soup.find(_HEADING_TAG_RE)
    level: int | None = None
    if heading is not None:
        match = _HEADING_TAG_RE.match(heading.name)
        if match:
            level = int(match.group(1))
    if level is None and section_hierarchy:
        level = max(section_hierarchy)
    if level is None:
        level = 2
    title = soup.get_text(" ", strip=True)
    return level, title


def _title_key(title: str) -> str:
    return re.sub(r"[\s*_`\\]+", "", title).casefold()


def _apply_toc_overrides(blocks: list[Block], metadata_file: Path) -> list[Block]:
    if not metadata_file.is_file():
        return blocks
    try:
        data = json.loads(metadata_file.read_text(encoding="utf-8-sig"))
    except ValueError as exc:
        raise ValueError(f"Invalid Marker metadata in {metadata_file}: {exc}") from exc
    toc = data.get("table_of_contents") if isinstance(data, dict) else None
    if toc is None or toc == []:
        logger.warning("%s has no table of contents. Using heading tags from chunks.", metadata_file.name)
        return blocks
    if not isinstance(toc, list):
        raise TypeError(f"Expected a table_of_contents list in {metadata_file}")

    entries = [
        (
            item["heading_level"],
            item["title"],
            item["page_id"] if type(item.get("page_id")) is int else None,
        )
        for item in toc
        if isinstance(item, dict)
        and isinstance(item.get("title"), str)
        and item["title"].strip()
        and type(item.get("heading_level")) is int
        and 1 <= item["heading_level"] <= 6
    ]
    header_positions = [i for i, b in enumerate(blocks) if b.block_type == "SectionHeader"]
    if not header_positions or not entries:
        return blocks

    has_pages = all(page_id is not None for _, _, page_id in entries)
    if has_pages:
        toc_keys = [(page_id, _title_key(title)) for _, title, page_id in entries]
        hdr_keys = [(blocks[pos].page, _title_key(blocks[pos].heading_title or "")) for pos in header_positions]
    else:
        toc_keys = [_title_key(title) for _, title, _ in entries]
        hdr_keys = [_title_key(blocks[pos].heading_title or "") for pos in header_positions]

    updated = list(blocks)
    matcher = SequenceMatcher(None, toc_keys, hdr_keys, autojunk=False)
    matched = 0
    for start, offset, size in matcher.get_matching_blocks():
        for i in range(size):
            pos = header_positions[offset + i]
            updated[pos] = replace(updated[pos], heading_level=entries[start + i][0])
        matched += size
    if matched != len(toc) or matched != len(header_positions):
        logger.warning(
            "%s: matched %d of %d TOC entries to %d SectionHeader blocks. Unmatched headings keep their tag levels.",
            metadata_file.name,
            matched,
            len(toc),
            len(header_positions),
        )
    return updated


def load_chunks(chunks_file: Path) -> tuple[list[Block], bool]:
    """Load filtered reading-order blocks from a Marker chunks JSON file.

    Returns `(blocks, has_metadata)`.
    """
    try:
        data = json.loads(chunks_file.read_text(encoding="utf-8-sig"))
    except ValueError as exc:
        raise ValueError(f"Invalid chunks JSON in {chunks_file}: {exc}") from exc
    if not isinstance(data, dict) or not isinstance(data.get("blocks"), list):
        raise ValueError(f"Expected a Marker chunks JSON object with a 'blocks' list in {chunks_file}")

    blocks: list[Block] = []
    for raw in data["blocks"]:
        if not isinstance(raw, dict):
            continue
        block_type = str(raw.get("block_type") or "")
        if block_type in _SKIP_BLOCK_TYPES:
            continue
        html = raw.get("html") or ""
        if not isinstance(html, str):
            continue
        raw_images = raw.get("images")
        images = (
            {k: v for k, v in raw_images.items() if isinstance(k, str) and isinstance(v, str)}
            if isinstance(raw_images, dict)
            else {}
        )
        if not html.strip() and not images:
            continue
        block_id = str(raw.get("id") or "")
        page = _parse_page_index(block_id, raw.get("page"))
        hierarchy = _parse_section_hierarchy(raw.get("section_hierarchy"))
        heading_level: int | None = None
        heading_title: str | None = None
        if block_type == "SectionHeader":
            heading_level, heading_title = _parse_heading(html, hierarchy)
            if not heading_title:
                continue
        blocks.append(
            Block(
                id=block_id,
                block_type=block_type,
                html=html,
                page=page,
                images=images,
                section_hierarchy=hierarchy,
                heading_level=heading_level,
                heading_title=heading_title,
            )
        )

    meta_file = metadata_path(chunks_file)
    has_metadata = meta_file.is_file()
    if has_metadata:
        blocks = _apply_toc_overrides(blocks, meta_file)
    return blocks, has_metadata
