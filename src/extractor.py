"""Extract Markdown, heading metadata and images with Marker."""

import shutil
import subprocess
from pathlib import Path


def extract_pdf(pdf_path: Path, output_dir: Path, *, mode: str | None = None) -> Path:
    """Return the directory Marker created for this PDF."""
    marker = shutil.which("marker_single")
    if not marker:
        raise FileNotFoundError("Install marker-pdf and ensure marker_single is on PATH.")
    pdf_path = pdf_path.resolve()
    output_dir = output_dir.resolve()
    output_dir.mkdir(parents=True, exist_ok=True)
    cmd = [marker, str(pdf_path), "--output_dir", str(output_dir), "--output_format", "markdown"]
    if mode:
        cmd.extend(["--mode", mode])
    subprocess.run(cmd, check=True)
    book_dir = output_dir / pdf_path.stem
    if not (book_dir / f"{pdf_path.stem}.md").is_file():
        raise FileNotFoundError(f"Marker produced no Markdown for {pdf_path.name} in {book_dir}")
    return book_dir
