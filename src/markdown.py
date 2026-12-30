"""Convert Marker block HTML into mdBook-compatible Markdown."""

from __future__ import annotations

import re
from collections import defaultdict
from collections.abc import Callable
from typing import Any

from bs4 import BeautifulSoup, NavigableString
from markdownify import MarkdownConverter, re_whitespace

from .chunks import Block

_C0_CONTROL_RE = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f]")
_HEADING_TAG_RE = re.compile(r"^h[1-6]$", re.IGNORECASE)
_HYPHENS = "-—¬"
_TRAILING_HYPHEN_RE = re.compile(rf"[{_HYPHENS}]\s?$")

ImageHandler = Callable[[str], str | None]


def mathjax(formula: str, display: bool) -> str:
    """Format TeX for mdBook MathJax without Markdown mangling escapes or delimiters."""
    escaped = re.sub(r"\\(?=[^A-Za-z])|(?<=\\)\\|[*_`\[\]<>|&]", r"\\\g<0>", formula.strip())
    if display:
        return r"\\[" + escaped + r"\\]"
    return r"\\(" + escaped + r"\\)"


def cleanup_markdown(text: str) -> str:
    text = _C0_CONTROL_RE.sub("", text)
    text = re.sub(r"\n{3,}", "\n\n", text)
    text = re.sub(r"(\n\s){3,}", "\n\n", text)
    return text.strip()


def _ends_with_hyphenated_word(text: str) -> bool:
    stripped = text.rstrip()
    if len(stripped) < 2 or stripped[-1] not in _HYPHENS:
        return False
    prev = stripped[-2]
    return prev.islower() or prev.isdigit()


def _needs_inline_space(neighbor: Any, *, before: bool) -> bool:
    if not isinstance(neighbor, NavigableString):
        return False
    s = str(neighbor)
    if not s:
        return False
    ch = s[-1] if before else s[0]
    if ch.isspace():
        return False
    if before:
        return ch.isalnum()
    return ch.isalnum()


class BlockMarkdownConverter(MarkdownConverter):
    """Lightweight HTML-to-Markdown converter tailored for Marker chunks HTML."""

    def __init__(self, *, image_handler: ImageHandler | None = None, html_tables: bool = False):
        super().__init__(
            heading_style="ATX",
            bullets="-",
            escape_misc=False,
            escape_underscores=True,
            escape_asterisks=True,
            escape_dollars=True,
            sub_symbol="<sub>",
            sup_symbol="<sup>",
        )
        self.image_handler = image_handler
        self.html_tables = html_tables

    def _format_table_cell(self, element: Any) -> str:
        parts: list[str] = []
        for content in element.contents:
            if content is None:
                continue
            if isinstance(content, NavigableString):
                stripped = content.strip()
                if stripped:
                    parts.append(stripped.replace("$", r"\$").replace("|", r"\|"))
            elif content.name == "br":
                parts.append("<br>")
            elif content.name == "math":
                is_block = content.has_attr("display") and content["display"] == "block"
                parts.append(mathjax(content.get_text(), display=is_block))
            else:
                parts.append(self.convert_soup(content).strip().replace("\n", " ").replace("|", r"\|"))
        out = ""
        for i, part in enumerate(parts):
            if part == "<br>" or i == 0 or parts[i - 1] == "<br>":
                out += part
            else:
                out += " " + part
        return out.replace("\n", " ").strip()

    def convert_p(self, el: Any, text: str, parent_tags: set[str]) -> str:
        if not text:
            return ""
        if el.has_attr("class") and "has-continuation" in el["class"]:
            if el.next_sibling is None:
                return f"{text}\n\n"
            block_type = el.get("block-type", "")
            if block_type in ("Text", "TextInlineMath"):
                if _ends_with_hyphenated_word(text):
                    return _TRAILING_HYPHEN_RE.split(text)[0]
                return f"{text} "
            if block_type == "ListGroup":
                return text
        return f"{text}\n\n"

    def convert_chem(self, el: Any, text: str, parent_tags: set[str]) -> str:
        content = text.strip()
        if not content:
            return ""
        return f"\n```chem\n{content}\n```\n"

    def convert_math(self, el: Any, text: str, parent_tags: set[str]) -> str:
        formula = el.get_text()
        if el.has_attr("display") and el["display"] == "block":
            return f"\n\n{mathjax(formula, display=True)}\n\n"
        prefix = " " if _needs_inline_space(el.previous_sibling, before=True) else ""
        suffix = " " if _needs_inline_space(el.next_sibling, before=False) else ""
        return f"{prefix}{mathjax(formula, display=False)}{suffix}"

    def convert_img(self, el: Any, text: str, parent_tags: set[str]) -> str:
        src = el.get("src", "")
        alt = el.get("alt") or ""
        if self.image_handler and src:
            resolved = self.image_handler(src)
            if resolved is not None:
                return f"\n\n![{alt}]({resolved})\n\n"
        return super().convert_img(el, text, parent_tags)

    def convert_table(self, el: Any, text: str, parent_tags: set[str]) -> str:
        if self.html_tables:
            return f"\n\n{el}\n\n"

        rows = el.find_all("tr")
        total_rows = len(rows)
        if total_rows == 0:
            return ""

        colspans: list[int] = []
        rowspan_cols: dict[int, int] = defaultdict(int)
        for i, row in enumerate(rows):
            row_cols = rowspan_cols[i]
            for cell in row.find_all(["td", "th"]):
                colspan = int(cell.get("colspan", 1))
                row_cols += colspan
                for r in range(int(cell.get("rowspan", 1)) - 1):
                    if i + r + 1 < total_rows:
                        rowspan_cols[i + r + 1] += colspan
            colspans.append(row_cols)
        total_cols = max(colspans, default=0)
        if total_cols == 0:
            return ""

        grid: list[list[str | None]] = [[None for _ in range(total_cols)] for _ in range(total_rows)]
        for row_idx, tr in enumerate(rows):
            col_idx = 0
            for cell in tr.find_all(["td", "th"]):
                while col_idx < total_cols and grid[row_idx][col_idx] is not None:
                    col_idx += 1
                if col_idx >= total_cols:
                    continue
                value = self._format_table_cell(cell)
                rowspan = int(cell.get("rowspan", 1))
                colspan = int(cell.get("colspan", 1))
                for r in range(rowspan):
                    for c in range(colspan):
                        if row_idx + r < total_rows and col_idx + c < total_cols:
                            grid[row_idx + r][col_idx + c] = value if (r == 0 and c == 0) else ""
                col_idx += colspan

        col_widths = [
            max((len(row[c] or "") for row in grid), default=0)
            for c in range(total_cols)
        ]
        md_lines: list[str] = []

        def add_separator() -> None:
            md_lines.append("|" + "|".join("-" * (w + 2) for w in col_widths) + "|")

        added_header = False
        for row in grid:
            if all(not cell for cell in row) and not added_header:
                continue
            cells = [f" {(cell or '').ljust(col_widths[i])} " for i, cell in enumerate(row)]
            md_lines.append("|" + "|".join(cells) + "|")
            if not added_header:
                add_separator()
                added_header = True
        if total_rows == 1 and added_header:
            add_separator()
        return "\n\n" + "\n".join(md_lines) + "\n\n"

    def convert_a(self, el: Any, text: str, parent_tags: set[str]) -> str:
        text = self.escape(text)
        text = re.sub(r"([\[\]()])", r"\\\1", text)
        return super().convert_a(el, text, parent_tags)

    def convert_span(self, el: Any, text: str, parent_tags: set[str]) -> str:
        span_id = el.get("id")
        if span_id:
            return f'<span id="{span_id}">{text}</span>'
        return text

    def escape(self, text: str, parent_tags: set[str] | None = None) -> str:
        text = super().escape(text, parent_tags)
        if self.options["escape_dollars"]:
            text = text.replace("$", r"\$")
        return text

    def process_text(self, el: Any, parent_tags: set[str] | None = None) -> str:
        text = str(el) or ""
        if not el.find_parent("pre"):
            text = re_whitespace.sub(" ", text)
        if not el.find_parent(["pre", "code", "kbd", "samp", "math"]):
            text = self.escape(text)
        if el.parent and el.parent.name == "li" and (
            not el.next_sibling or getattr(el.next_sibling, "name", None) in ("ul", "ol")
        ):
            text = text.rstrip()
        return text


def _rewrite_heading_tag(html: str, level: int) -> str:
    soup = BeautifulSoup(html, "html.parser")
    tag_name = f"h{max(1, min(6, level))}"
    heading = soup.find(_HEADING_TAG_RE)
    if heading is not None:
        heading.name = tag_name
        return str(soup)
    return f"<{tag_name}>{html}</{tag_name}>"


def _is_continuation_block(block: Block) -> bool:
    if block.block_type not in ("Text", "TextInlineMath") or "has-continuation" not in block.html:
        return False
    soup = BeautifulSoup(block.html, "html.parser")
    p = soup.find("p")
    return bool(p and p.has_attr("class") and "has-continuation" in p["class"])


def render_page_markdown(
    blocks: list[Block],
    *,
    image_handler_for: Callable[[dict[str, str]], ImageHandler] | None = None,
    html_tables: bool = False,
) -> str:
    """Render a page's ordered blocks into cleaned mdBook Markdown."""
    parts: list[str] = []
    pending_continuation = False

    for block in blocks:
        html = block.html
        if block.block_type == "SectionHeader" and block.heading_level is not None:
            html = _rewrite_heading_tag(html, block.heading_level)
        handler = image_handler_for(block.images) if image_handler_for else None
        converter = BlockMarkdownConverter(image_handler=handler, html_tables=html_tables)
        rendered = cleanup_markdown(converter.convert(html))
        if not rendered:
            continue
        if pending_continuation and block.block_type in ("Text", "TextInlineMath") and parts:
            prev = parts[-1]
            if _ends_with_hyphenated_word(prev):
                parts[-1] = _TRAILING_HYPHEN_RE.split(prev)[0] + rendered
            else:
                parts[-1] = f"{prev} {rendered}"
        else:
            parts.append(rendered)
        pending_continuation = _is_continuation_block(block)

    return cleanup_markdown("\n\n".join(parts)) + "\n"
