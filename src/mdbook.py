"""Write an mdBook project from Marker chunks JSON blocks."""

from __future__ import annotations

import base64
import json
import posixpath
import re
import shutil
from collections.abc import Iterator
from pathlib import Path
from urllib.parse import unquote, urlsplit

from .chunks import load_chunks
from .markdown import ImageHandler, render_page_markdown
from .marker import find_chunks_json
from .outline import Page, build_pages

_FENCE_RE = re.compile(r"^(`{3,}|~{3,})")
_LINK_RE = re.compile(r"(?P<ticks>`+)(?!`).*?(?<!`)(?P=ticks)(?!`)|(?<=\]\()(?P<url>[^\s)]+)")
_DATA_IMAGE_RE = re.compile(r"^data:image/(?P<ext>[\w+.-]+);base64,(?P<data>.+)$", re.DOTALL)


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
    for name in ("images", "figures", "assets"):
        folder = root / name
        if folder.is_dir():
            if folder.resolve() in src.parents:
                raise ValueError(f"Output cannot be inside the asset folder {folder}")
            shutil.copytree(folder, src / name, dirs_exist_ok=True)
    for image in root.iterdir():
        if image.is_file() and image.suffix.lower() in {".png", ".jpg", ".jpeg", ".svg", ".webp", ".gif"}:
            shutil.copy2(image, src / image.name)


def _detect_image_ext(data: bytes) -> str:
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if data.startswith(b"\xff\xd8\xff"):
        return "jpg"
    if data.startswith((b"GIF87a", b"GIF89a")):
        return "gif"
    if data.startswith(b"RIFF") and data[8:12] == b"WEBP":
        return "webp"
    head = data[:256].lstrip()
    if head.startswith((b"<svg", b"<?xml")):
        return "svg"
    return "png"


def _decode_base64(payload: str) -> bytes | None:
    try:
        return base64.b64decode(re.sub(r"\s+", "", payload), validate=True)
    except ValueError:
        return None


def _fenced_lines(lines: list[str]) -> Iterator[bool]:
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


def _relocate_links(body: str, page: Page, anchors: dict[str, str]) -> str:
    folder = posixpath.dirname(page.path)

    def rewrite(match: re.Match[str]) -> str:
        raw_url = match["url"]
        if not raw_url:
            return match[0]
        url = urlsplit(raw_url)
        if url.scheme or url.netloc or url.path.startswith("/"):
            return match[0]
        target = url.path
        if target == "" and url.fragment:
            target = anchors.get(unquote(url.fragment), "")
            if target == page.path:
                target = ""
        if target:
            target = posixpath.relpath(target, folder)
        return url._replace(path=target).geturl()

    lines = body.splitlines(keepends=True)
    return "".join(
        line if code else _LINK_RE.sub(rewrite, line)
        for line, code in zip(lines, _fenced_lines(lines))
    )


def _label(title: str) -> str:
    return re.sub(r"([\\\[\]])", r"\\\1", title)


def _make_page_image_handler_factory(src: Path, page: Page):
    page_slug = page.stem.replace("/", "-")
    saved_count = 0

    def save_bytes(data: bytes, ext: str | None = None) -> str:
        nonlocal saved_count
        saved_count += 1
        final_ext = ext or _detect_image_ext(data)
        rel_path = Path("images") / f"{page_slug}-img-{saved_count:03d}.{final_ext}"
        dest = src / rel_path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
        # Return src-relative path; `_relocate_links` rebases all local links once.
        return rel_path.as_posix()

    def for_block(images: dict[str, str]) -> ImageHandler:
        def resolve(img_src: str) -> str | None:
            if img_src in images:
                data = _decode_base64(images[img_src])
                if data is not None:
                    return save_bytes(data)
            if match := _DATA_IMAGE_RE.match(img_src):
                data = _decode_base64(match["data"])
                if data is not None:
                    ext = match["ext"].lower()
                    ext = {"jpeg": "jpg", "svg+xml": "svg"}.get(ext, ext)
                    return save_bytes(data, ext=ext)
            return None

        return resolve

    return for_block


def convert_chunks(
    input_path: Path,
    output_dir: Path,
    *,
    title: str | None = None,
    authors: list[str] | None = None,
    repository: str | None = None,
    depth: int = 2,
    html_tables: bool = False,
) -> None:
    """Convert a Marker output directory or chunks JSON file into an mdBook project."""
    if depth < 1:
        raise ValueError("Depth must be positive")
    src = output_dir.resolve() / "src"
    exclude_dir = src if input_path.resolve() in src.parents else None
    chunks_file = find_chunks_json(input_path, exclude_dir=exclude_dir)
    blocks, has_metadata = load_chunks(chunks_file)
    pages = build_pages(blocks, depth, has_metadata=has_metadata)
    if not pages:
        raise ValueError(f"No content found in {chunks_file}")

    src.mkdir(parents=True, exist_ok=True)
    if chunks_file.parent != src:
        _copy_assets(chunks_file.parent, src)

    anchors: dict[str, str] = {}
    for page in pages:
        for anchor in page.anchors:
            anchors.setdefault(anchor, page.path)

    summary = ["# Summary", ""]
    for page in pages:
        indent = "  " * page.stem.count("/")
        summary.append(f"{indent}- [{_label(page.title)}]({page.path})")
        body = render_page_markdown(
            page.blocks,
            image_handler_for=_make_page_image_handler_factory(src, page),
            html_tables=html_tables,
        )
        body = _relocate_links(body, page, anchors)
        if page.children and not page.has_body:
            body += "\n" + "".join(
                f"- [{_label(child.title)}]({posixpath.relpath(child.path, page.stem)})\n"
                for child in page.children
            )
        target = src / page.path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(body, encoding="utf-8")

    (src / "SUMMARY.md").write_text("\n".join(summary) + "\n", encoding="utf-8")
    book_title = title or chunks_file.stem.replace("_", " ").replace("-", " ").title()
    config = _book_toml(book_title, authors or [], repository)
    (output_dir / "book.toml").write_text(config, encoding="utf-8")
