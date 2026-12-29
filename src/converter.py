"""Write an mdBook project from extracted Markdown and its local assets."""

from __future__ import annotations

import base64
import json
import re
import shutil
from itertools import groupby
from pathlib import Path

from .splitter import fenced_lines, find_extracted_markdown, split_markdown_into_chapters


def _book_toml(title: str, authors: list[str], repository: str | None) -> str:
    def quote(value: str) -> str:
        return json.dumps(value, ensure_ascii=False).replace("\x7f", r"\u007f")

    lines = [
        "[book]",
        f"title = {quote(title)}",
        "authors = [" + ", ".join(map(quote, authors)) + "]",
        'src = "src"',
        "",
        "[output.html]",
        "mathjax-support = true",
        "no-section-label = true",
    ]
    if repository:
        lines.append(f"git-repository-url = {quote(repository)}")
    return "\n".join(lines) + "\n"


def _copy_assets(root: Path, src: Path) -> None:
    # Chapters live directly in src/ so the original relative URLs still work.
    for name in ("images", "figures", "assets"):
        folder = root / name
        if folder.is_dir():
            if folder.resolve() in src.parents:
                raise ValueError(f"Output cannot be inside the asset folder {folder}")
            shutil.copytree(folder, src / name, dirs_exist_ok=True)
    for image in root.iterdir():
        if image.is_file() and image.suffix.lower() in {".png", ".jpg", ".jpeg", ".svg", ".webp", ".gif"}:
            shutil.copy2(image, src / image.name)


# Match code spans before math so examples containing dollar signs survive.
_INLINE = re.compile(
    r"(?P<ticks>`+)(?!`)[^\n]*?(?<!`)(?P=ticks)(?!`)"
    r"|(?<=\])\(data:image/(?P<ext>[\w+.-]+);base64,(?P<data>[^)]+)\)"
    r"|(?<!\\)\$\$(?P<display>[\s\S]+?)(?<!\\)\$\$"
    r"|(?<![\\$])\$(?!\$)(?P<inline>(?:\\.|[^$\\\n])+)\$(?![\d$])"
    r"|(?<!\\)\\\[(?P<brackets>[\s\S]+?)\\\]"
    r"|(?<!\\)\\\((?P<parens>[^\n]+?)\\\)"
)


def _mathjax(formula: str, display: bool) -> str:
    # Markdown consumes backslash escapes and can turn math into emphasis or links.
    formula = re.sub(r"\\(?=[^A-Za-z])|(?<=\\)\\|[*_`\[\]<>|&]", r"\\\g<0>", formula)
    if display:
        return r"\\[" + formula + r"\\]"
    return r"\\(" + formula + r"\\)"


def _render_chapter(markdown: str, src: Path, slug: str) -> str:
    count = 0

    def replace(match: re.Match[str]) -> str:
        nonlocal count
        if match["ticks"]:
            return match[0]
        if match["data"]:
            try:
                data = base64.b64decode(re.sub(r"\s+", "", match["data"]), validate=True)
            except ValueError:
                return match[0]
            ext = match["ext"].lower()
            ext = {"jpeg": "jpg", "svg+xml": "svg"}.get(ext, ext)
            count += 1
            path = Path("images") / f"{slug}-inline-{count:03d}.{ext}"
            (src / path).parent.mkdir(parents=True, exist_ok=True)
            (src / path).write_bytes(data)
            return f"({path.as_posix()})"
        display = match["display"] or match["brackets"]
        return _mathjax(display or match["inline"] or match["parens"], bool(display))

    lines = markdown.splitlines(keepends=True)
    chunks = []
    for code, group in groupby(zip(fenced_lines(lines), lines), key=lambda pair: pair[0]):
        chunk = "".join(line for _, line in group)
        chunks.append(chunk if code else _INLINE.sub(replace, chunk))
    return "".join(chunks)


def convert_extracted_md(
    input_path: Path,
    output_dir: Path,
    title: str | None = None,
    authors: list[str] | None = None,
    repository: str | None = None,
) -> None:
    """Convert a MinerU/Marker output directory or Markdown file into an mdBook project."""
    src = output_dir.resolve() / "src"
    exclude_dir = src if input_path.resolve() in src.parents else None
    md_file, root = find_extracted_markdown(input_path, exclude_dir=exclude_dir)
    chapters = split_markdown_into_chapters(md_file.read_text(encoding="utf-8-sig"))
    if not chapters:
        raise ValueError(f"No content found in {md_file}")

    src.mkdir(parents=True, exist_ok=True)
    if root != src:
        _copy_assets(root, src)

    summary = ["# Summary", ""]
    for chapter in chapters:
        name = f"{chapter.slug}.md"
        label = re.sub(r"([\\\[\]])", r"\\\1", chapter.title)
        summary.append(f"- [{label}]({name})")
        body = _render_chapter(chapter.markdown, src, chapter.slug)
        (src / name).write_text(body, encoding="utf-8")

    (src / "SUMMARY.md").write_text("\n".join(summary) + "\n", encoding="utf-8")
    book_title = title or md_file.stem.replace("_", " ").replace("-", " ").title()
    config = _book_toml(book_title, authors or [], repository)
    (output_dir / "book.toml").write_text(config, encoding="utf-8")
