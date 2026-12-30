"""Run Marker in chunks JSON mode and locate its output files."""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path


def metadata_path(chunks_file: Path) -> Path:
    return chunks_file.with_name(f"{chunks_file.stem}_meta.json")


def extract_pdf(pdf_path: Path, output_dir: Path, *, mode: str | None = None) -> Path:
    """Run `marker_single --output_format chunks` and return the created book directory."""
    marker = shutil.which("marker_single")
    if not marker:
        raise FileNotFoundError("Install marker-pdf (or pdf2mdbook[pdf]) and ensure marker_single is on PATH.")
    pdf_path = pdf_path.resolve()
    output_dir = output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    cmd = [marker, str(pdf_path), "--output_dir", str(output_dir), "--output_format", "chunks"]
    if mode:
        cmd.extend(["--mode", mode])
    subprocess.run(cmd, check=True)
    book_dir = output_dir / pdf_path.stem
    if not (book_dir / f"{pdf_path.stem}.json").is_file():
        raise FileNotFoundError(f"Marker produced no chunks JSON for {pdf_path.name} in {book_dir}")
    return book_dir


def find_chunks_json(input_path: Path, *, exclude_dir: Path | None = None) -> Path:
    """Locate a Marker chunks JSON file from either a direct file path or an output directory."""
    input_path = input_path.resolve()
    if input_path.is_file():
        return input_path
    if not input_path.is_dir():
        raise FileNotFoundError(f"Input path not found: {input_path}")

    candidates = (
        path
        for path in input_path.rglob("*.json")
        if path.is_file()
        and not path.name.endswith("_meta.json")
        and (exclude_dir is None or exclude_dir not in path.parents)
    )
    chunks_file = max(candidates, key=lambda p: (metadata_path(p).is_file(), p.stat().st_size), default=None)
    if chunks_file is None:
        raise FileNotFoundError(f"No chunks JSON file found under {input_path}")
    return chunks_file
