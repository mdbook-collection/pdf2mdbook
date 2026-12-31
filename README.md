# pdf2mdbook

Convert a PDF to an editable [mdBook](https://rust-lang.github.io/mdBook/) project.
[Marker](https://github.com/datalab-to/marker) extracts structured `chunks` JSON
blocks and outline metadata; `pdf2mdbook` filters non-body blocks, splits chapters
by heading hierarchy, converts block HTML to Markdown with MathJax escaping, and
writes `src/SUMMARY.md` and `book.toml`.

## Install

Use Python 3.11 or later. From the repository root, install the converter with
Marker and its `marker_single` command:

```sh
python3 -m pip install -e '.[pdf]'
```

For converting existing Marker `chunks` JSON output, `python3 -m pip install -e .`
is sufficient (only `beautifulsoup4` and `markdownify` are required). You can also
install Marker separately and put `marker_single` on `PATH`. The first extraction
may download models.

Install [mdBook](https://rust-lang.github.io/mdBook/guide/installation.html) to
render or preview the generated project.

## Configure and run

All runtime parameters are defined in `src/config.py`, and secrets /
machine-specific environment variables live in `.env` (copy from `.env.example`):

1. Copy `.env.example` to `.env` and fill in `OPENAI_API_KEY` (plus optional
   `OPENAI_BASE_URL`, `OPENAI_MODEL`, and `SURYA_INFERENCE_*` settings).
2. Edit `src/config.py` to set `COMMAND` (`"build"`, `"extract"`, or
   `"convert"`), `INPUT_PDF` / `INPUT_CHUNKS`, `OUTPUT_DIR`, `MODE`, `USE_LLM`,
   `TITLE`, `DEPTH`, etc.
3. Run with no arguments:

```sh
python src/main.py
# or: python -m src.main
# or: python -m pdf2mdbook
# or: pdf2mdbook
```

By default `COMMAND = "build"` runs extraction and conversion, keeping the
intermediate Marker output for `OUTPUT_DIR` in `.{OUTPUT_DIR.name}-extracted/`
next to it. Set `WORK_DIR` in `src/config.py` to choose a different location.

To run the steps independently, set `COMMAND = "extract"` or
`COMMAND = "convert"` in `src/config.py`, and preview with:

```sh
mdbook serve <output_dir> --dest-dir "$(mktemp -d)"
```

Both `build` and `extract` run `marker_single --output_format chunks` and let
Marker choose the mode by default. Set `MODE` to `auto`, `fast`, `balanced`,
`vllm` or `no_ocr`. For a PDF with a reliable text layer, try `no_ocr` if the
default mode gives every heading the same level. This mode can miss equations
and scanned content.

To enable Marker's LLM processors (for heading levels, tables, equations, etc.),
set `USE_LLM = True` and `LLM_SERVICE = "marker.services.openai.OpenAIService"`
in `src/config.py`, keep `OPENAI_IMAGE_FORMAT = "png"` for compatibility, and
put `OPENAI_API_KEY` (plus `OPENAI_BASE_URL` / `OPENAI_MODEL`) in `.env`.

## Check the outline

Marker writes `extracted/input/input.json` and `extracted/input/input_meta.json`.
`pdf2mdbook` parses page numbers from block IDs (`/page/<index>/...`), drops
`TableOfContents`, `PageHeader`, `PageFooter`, and empty blocks, and reads
`SectionHeader` levels from their `<h1..h6>` tags.

When `input_meta.json` contains `table_of_contents`, matched entries override
each `SectionHeader` block's `heading_level`. The shallowest level becomes the
chapter level, even when Marker starts at level 2. The converter warns when
entries cannot be matched cleanly or when only one level is available for a
nested book.

Review the intermediate files if the outline looks wrong. You can edit
`heading_level` in `input_meta.json` and run `convert` again without
reprocessing the PDF:

```sh
pdf2mdbook convert extracted/input/input.json -o revised --depth 2
```

If the directory contains multiple books, pass the specific chunks JSON file.
Directory conversion skips `*_meta.json`, prefers a JSON file with companion
metadata, then picks the largest candidate.

## Output

Both `build` and `convert` default to `--depth 2`. Chapters with sections get a
directory and an `index.md`. Use `--depth 1` for one file per chapter, or
`--depth 3` to split subsections. Pass `--html-tables` to keep raw HTML
`<table>` elements instead of converting tables to Markdown. Generate into a
fresh directory when changing depth.

```text
output/
├── book.toml
└── src/
    ├── SUMMARY.md
    ├── 01-introduction.md
    ├── 02-basics/
    │   ├── index.md
    │   └── 01-definitions.md
    └── images/
```

- Text before the first heading becomes `01-introduction.md`. Only the mdBook
  sources and assets go into the output directory.
- Base64 images in Marker's `images` dict (and `data:image/...` URLs) are
  decoded and written to `src/images/`, with relative links adjusted for each
  nested page. Adjacent `images/`, `figures/`, `assets/`, and image files are
  also copied into `src/`.
- The generated project enables [MathJax](https://rust-lang.github.io/mdBook/format/mathjax.html).
  HTML `<math>` elements are converted directly to `\\(…\\)` and `\\[…\\]` with
  escaping suitable for mdBook.
- Rerunning conversion overwrites `book.toml`, `src/SUMMARY.md`, and matching
  chapter files. Use a separate output directory for each book and keep manual
  edits under version control.

## Development

Package layout:

```text
src/
├── config.py     # Runtime parameters and .env loader
├── main.py       # Zero-argument entrypoint and orchestration
├── marker.py     # marker_single invocation and chunks JSON discovery
├── chunks.py     # chunks JSON / _meta.json loading and filtering
├── outline.py    # Page tree construction, slugs, and anchors
├── markdown.py   # Block HTML to mdBook Markdown (MathJax, tables, images)
└── mdbook.py     # Asset output, anchor relocation, SUMMARY.md, book.toml
```

Run from the repository after installing with `pip install -e .`, or run directly
without installing:

```sh
python src/main.py
```
