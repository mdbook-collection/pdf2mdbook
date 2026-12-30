"""CLI entrypoint for pdf2mdbook."""

from __future__ import annotations

import argparse
from pathlib import Path

from .marker import extract_pdf
from .mdbook import convert_chunks


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="pdf2mdbook",
        description="Convert PDF books to mdBook using Marker chunks JSON output.",
    )
    sub = parser.add_subparsers(dest="command", required=True)
    extract = sub.add_parser("extract", help="Extract chunks JSON and metadata with Marker")
    convert = sub.add_parser("convert", help="Convert Marker chunks JSON to mdBook")
    build = sub.add_parser("build", help="Run Marker and convert the chunks output to mdBook")

    for command in (extract, build):
        command.add_argument("pdf_path", type=Path, help="Input PDF")
        command.add_argument(
            "--mode",
            choices=["auto", "fast", "balanced", "vllm", "no_ocr"],
            help="Marker mode (default: let Marker choose). Only use no_ocr for text PDFs.",
        )
    convert.add_argument("input_path", type=Path, help="Marker output directory or chunks .json file")
    build.add_argument("--work-dir", type=Path, help="Intermediate Marker output directory")
    for command in (extract, convert, build):
        command.add_argument("-o", "--output", type=Path, required=True, help="Output directory")
    for command in (convert, build):
        command.add_argument("--title", help="Book title")
        command.add_argument("--author", action="append", default=[], help="Book author (repeatable)")
        command.add_argument("--repo", help="Upstream repository URL")
        command.add_argument("--depth", type=int, default=2, help="1 chapters, 2 sections (default), 3 subsections")
        command.add_argument(
            "--html-tables",
            action="store_true",
            help="Keep tables as raw HTML instead of converting them to Markdown",
        )

    args = parser.parse_args(argv)
    if args.command == "extract":
        extract_pdf(args.pdf_path, args.output, mode=args.mode)
        return 0
    if args.depth < 1:
        parser.error("--depth must be positive")
    if args.command == "build":
        work_dir = args.work_dir or (args.output.parent / f".{args.output.name}-extracted")
        input_path = extract_pdf(args.pdf_path, work_dir, mode=args.mode)
    else:
        input_path = args.input_path
    convert_chunks(
        input_path,
        args.output,
        title=args.title,
        authors=args.author,
        repository=args.repo,
        depth=args.depth,
        html_tables=args.html_tables,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
