# pdf2mdbook

Convert a PDF to an editable [mdBook](https://rust-lang.github.io/mdBook/) project.
[Marker](https://github.com/datalab-to/marker) extracts Markdown, images and a
table of contents. The converter uses the heading levels from that table to
split pages and generate `src/SUMMARY.md`.

## Install

Use Python 3.11 or later. From the repository root, install the converter
with Marker and its `marker_single` command.

```sh
python3 -m pip install -e '.[pdf]'
```

For existing Markdown, `python3 -m pip install -e .` is sufficient. You can also
install Marker separately and put `marker_single` on `PATH`. The first extraction
may download models. The conversion step uses only the Python standard library.

Install [mdBook](https://rust-lang.github.io/mdBook/guide/installation.html) to render or preview the generated project.

## Convert a PDF

```sh
pdf2mdbook build input.pdf -o output --title "Book Title" --author "Author"
mdbook serve output --dest-dir "$(mktemp -d)"
```

`pdf2mdbook build` runs extraction and conversion. By default the intermediate files for `output` are kept in `.output-extracted/` next to it. Use `--work-dir` to choose a different location.

To run the steps independently, or reuse an existing extraction, use

```sh
pdf2mdbook extract input.pdf -o extracted
pdf2mdbook convert extracted -o output --title "Book Title" --repo https://github.com/owner/book
mdbook build output --dest-dir "$(mktemp -d)"
```

Both `build` and `extract` let Marker choose the mode by default. Use `--mode`
to select `auto`, `fast`, `balanced`, `vllm` or `no_ocr`. For a PDF with a reliable
text layer, try `--mode no_ocr` if the default mode gives every heading the
same level. This mode can miss equations and scanned content.

## Check the outline

Marker writes `extracted/input/input.md` and `extracted/input/input_meta.json`.
The converter matches Markdown headings with `table_of_contents` entries in
document order. Each matched entry supplies its `heading_level`. The shallowest
level becomes the chapter level, even when Marker starts at level 2.
Unmatched headings keep their Markdown levels. The converter reports mismatches
and warns when only one level is available for a nested book.

Review the intermediate files if the outline looks wrong. You can edit
`heading_level` in the metadata and run `convert` again without processing the PDF.
With no companion metadata, the converter uses the Markdown `#` headings directly.
It does not infer levels from chapter numbers or titles.

```sh
pdf2mdbook convert extracted/input/input.md -o revised --depth 2
```

If the directory contains multiple books, pass the specific Markdown file.
Directory conversion prefers a Markdown file with companion metadata, then
the largest file among equally ranked candidates. Both `build` and `convert`
accept repeated `--author` flags and an optional `--repo` link.

## Output

Both `build` and `convert` default to `--depth 2`. Chapters with sections
get a directory and an introduction page. Use `--depth 1` for one file per
chapter, or `--depth 3` to split subsections. Generate into a fresh directory
when changing depth.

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

- The converter skips recognized table-of-contents blocks. Text before the first heading becomes an Introduction. Only the mdBook sources and assets go into the output directory.
- Chapters retain Markdown headings, code, tables and relative image paths. The converter copies `images/`, `figures/`, `assets/` and adjacent image files into `src/`. Embedded Base64 images become files in `src/images/`.
- The generated project enables [MathJax](https://rust-lang.github.io/mdBook/format/mathjax.html). The converter adapts `$…$`, `$$…$$`, `\(…\)` and `\[…\]` for mdBook while preserving TeX commands. Inline code spans and fenced code blocks are left alone. The default HTML theme loads MathJax from a CDN.
- Rerunning conversion overwrites the configuration, summary and matching chapter files. Use a separate output directory for each book and keep manual edits under version control.

## Development

Run from the repository without installing the Python package

```sh
python3 -m src.cli --help
python3 -m unittest discover -s tests -v
```

The HTML integration test runs when `mdbook` is on `PATH`.
