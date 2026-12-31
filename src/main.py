"""Zero-argument entrypoint for pdf2mdbook driven by config.py and .env."""

from __future__ import annotations

import os
import sys
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
    from src import config
    from src.marker import extract_pdf
    from src.mdbook import convert_chunks
else:
    from . import config
    from .marker import extract_pdf
    from .mdbook import convert_chunks

_OPENAI_SERVICE = "marker.services.openai.OpenAIService"
_VALID_COMMANDS = frozenset({"extract", "convert", "build"})
_VALID_MODES = frozenset({"auto", "fast", "balanced", "vllm", "no_ocr"})


def _build_llm_kwargs() -> dict[str, object]:
    if not config.USE_LLM:
        return {}
    llm_service = config.LLM_SERVICE
    if llm_service is None and config.OPENAI_IMAGE_FORMAT:
        llm_service = _OPENAI_SERVICE
    openai_base_url: str | None = None
    openai_model: str | None = None
    openai_api_key: str | None = None
    if llm_service == _OPENAI_SERVICE:
        openai_api_key = os.getenv("OPENAI_API_KEY") or None
        if not openai_api_key:
            raise RuntimeError(
                "USE_LLM is True with OpenAIService, but OPENAI_API_KEY is not set in .env or environment."
            )
        openai_base_url = os.getenv("OPENAI_BASE_URL") or None
        openai_model = os.getenv("OPENAI_MODEL") or None
    return {
        "use_llm": True,
        "llm_service": llm_service,
        "openai_base_url": openai_base_url,
        "openai_model": openai_model,
        "openai_api_key": openai_api_key,
        "openai_image_format": config.OPENAI_IMAGE_FORMAT,
    }


def main() -> int:
    config.load_env_file()

    command = config.COMMAND
    if command not in _VALID_COMMANDS:
        raise ValueError(f"Invalid COMMAND {command!r}; expected one of {sorted(_VALID_COMMANDS)}.")
    if config.MODE is not None and config.MODE not in _VALID_MODES:
        raise ValueError(f"Invalid MODE {config.MODE!r}; expected None or one of {sorted(_VALID_MODES)}.")

    llm_kwargs = _build_llm_kwargs() if command in ("extract", "build") else {}

    if command == "extract":
        extract_pdf(config.INPUT_PDF, config.OUTPUT_DIR, mode=config.MODE, **llm_kwargs)
        return 0

    if config.DEPTH < 1:
        raise ValueError("DEPTH must be positive.")

    if command == "build":
        work_dir = config.WORK_DIR or (config.OUTPUT_DIR.parent / f".{config.OUTPUT_DIR.name}-extracted")
        input_path = extract_pdf(config.INPUT_PDF, work_dir, mode=config.MODE, **llm_kwargs)
    else:
        input_path = config.INPUT_CHUNKS

    convert_chunks(
        input_path,
        config.OUTPUT_DIR,
        title=config.TITLE,
        authors=config.AUTHORS,
        repository=config.REPOSITORY,
        depth=config.DEPTH,
        html_tables=config.HTML_TABLES,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
