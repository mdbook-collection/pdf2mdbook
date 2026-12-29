# pdf2mdbook

Convert a PDF or extracted Markdown into an editable [mdBook](https://rust-lang.github.io/mdBook/) project. MinerU or Marker extracts Markdown and images from the PDF. The converter splits the Markdown into chapters and writes the book configuration and table of contents.

## Install

Use Python 3.11 or later. From the repository root, run

```sh
python3 -m pip install -e .
```

The Markdown converter uses only the Python standard library. For PDF extraction, install a supported CLI separately and make sure it is on `PATH`. The default backend checks for `mineru-kit`, `mineru`, then `magic-pdf`. Use `--backend marker` for `marker_single`.

Install [mdBook](https://rust-lang.github.io/mdBook/guide/installation.html) to render or preview the generated project.

## Convert a PDF

```sh
pdf2mdbook build input.pdf -o output --title "Book Title" --author "Author"
mdbook serve output
```

`pdf2mdbook build` runs extraction and conversion. By default the intermediate files for `output` are kept in `.output-extracted/` next to it. Use `--work-dir` to choose a different location.

To run the steps independently, or reuse an existing extraction, use

```sh
pdf2mdbook extract input.pdf -o extracted --backend mineru
pdf2mdbook convert extracted -o output --title "Book Title" --repo https://github.com/owner/book
mdbook build output
```

Both `build` and `convert` accept repeated `--author` flags and an optional `--repo` link for the book. Pass a specific Markdown file to `convert` if the extraction contains multiple books. With a directory input, the converter selects the largest `.md` file recursively.

## Output

```text
output/
├── book.toml
├── src/
│   ├── SUMMARY.md
│   ├── 01-introduction.md
│   ├── 02-basics.md
│   └── images/
└── book/                    # HTML produced by mdbook build
```

- The converter removes recognized table-of-contents sections and splits at top-level headings. It also recognizes some English and Chinese chapter-number patterns. Text before the first chapter becomes an Introduction.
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
