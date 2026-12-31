"""Central configuration and .env loader for pdf2mdbook."""

from __future__ import annotations

import os
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
ENV_FILE = PROJECT_ROOT / ".env"

# ---------------------------------------------------------------------------
# Run mode: "build" (extract + convert), "extract" (PDF -> chunks), "convert"
# ---------------------------------------------------------------------------
COMMAND: str = "build"

# ---------------------------------------------------------------------------
# Paths
# ---------------------------------------------------------------------------
INPUT_PDF: Path = PROJECT_ROOT / "tests" / "3203839.pdf"
INPUT_CHUNKS: Path = PROJECT_ROOT / "tests" / ".book-surya-extracted" / "3203839"
OUTPUT_DIR: Path = PROJECT_ROOT / "tests" / "book-surya"
# None defaults to OUTPUT_DIR.parent / f".{OUTPUT_DIR.name}-extracted"
WORK_DIR: Path | None = None

# ---------------------------------------------------------------------------
# Marker extraction options (used by "extract" and "build")
# ---------------------------------------------------------------------------
# One of: "auto", "fast", "balanced", "vllm", "no_ocr", or None (Marker default)
MODE: str | None = "balanced"

USE_LLM: bool = False
LLM_SERVICE: str | None = "marker.services.openai.OpenAIService"
# Recommended "png" for better compatibility across OpenAI-compatible services
OPENAI_IMAGE_FORMAT: str | None = "png"

# ---------------------------------------------------------------------------
# mdBook conversion options (used by "convert" and "build")
# ---------------------------------------------------------------------------
TITLE: str | None = None
AUTHORS: list[str] = []
REPOSITORY: str | None = None
# 1 = chapters only, 2 = sections (default), 3 = subsections
DEPTH: int = 2
HTML_TABLES: bool = False


def load_env_file(env_path: Path = ENV_FILE) -> None:
    """Load simple KEY=VALUE pairs from a .env file into os.environ.

    Existing environment variables are preserved.
    """
    if not env_path.is_file():
        return
    for raw_line in env_path.read_text(encoding="utf-8-sig").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].strip()
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        value = value.strip()
        if not key:
            continue
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
            value = value[1:-1]
        if key not in os.environ:
            os.environ[key] = value
