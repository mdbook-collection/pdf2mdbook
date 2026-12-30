"""Tests for the Markdown converter and the PDF command pipeline."""

import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from src.cli import main
from src.converter import convert_extracted_md
from src.extractor import extract_pdf
from src.splitter import split_pages


class TestPdf2MdBook(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.extracted = self.root / "extracted" / "my_book"
        self.extracted.mkdir(parents=True)
        self.md = self.extracted / "my_book.md"
        self.out = self.root / "out"
        self.src = self.out / "src"

    def write_toc(self, *entries):
        toc = [{"title": title, "heading_level": level, "page_id": i}
               for i, (title, level) in enumerate(entries)]
        self.md.with_name("my_book_meta.json").write_text(json.dumps({"table_of_contents": toc}))

    def test_split_drops_toc_and_ignores_code_comments(self):
        md = (
            "# Contents\n\n1. Intro .... 1\n2. Basics .... 5\n\n"
            "# 1. Introduction\n\nText.\n\n```python\n# not a heading\n```\n\n"
            "# 2. Basics\n\n## 2.1. Sub\n\nMath: $a \\le b$.\n"
        )
        self.md.write_text(md)
        chapters = split_pages(self.md, depth=1)
        self.assertEqual([c.title for c in chapters], ["1. Introduction", "2. Basics"])
        self.assertIn("# not a heading", chapters[0].lines)

    def test_convert_directory_to_project(self):
        self.md.write_text(
            "\ufeff# 目录\n\n第一章 .... 1\n\n"
            "## 1. 逻辑基础 [上]\n\n图见 ![图1](images/fig1.png)。\n\n"
            "## 1.1 命题\n\n公式 $\\forall x \\in \\mathbb{N}, x \\ge 0$。\n\n"
            "```lean\n#check Nat\n```\n\n"
            "# 2. Basics\n\n![](cover.webp)\n\n![](data:image/png;base64,cG5n)\n",
            encoding="utf-8",
        )
        self.write_toc(("目录", 1), ("1. 逻辑基础 [上]", 1), ("1.1 命题", 2), ("2. Basics", 1))
        (self.extracted / "other.md").write_text("Longer" * 500)
        (self.extracted / "images").mkdir()
        (self.extracted / "images/fig1.png").write_bytes(b"png")
        (self.extracted / "cover.webp").write_bytes(b"webp")
        result = main([
            "convert", str(self.root / "extracted"), "-o", str(self.out),
            "--title", '逻辑 "入门"', "--author", "A", "--author", "B",
            "--repo", "https://example.com/book", "--depth", "1",
        ])
        self.assertEqual(result, 0)
        config = (self.out / "book.toml").read_text(encoding="utf-8")
        self.assertIn(r'title = "逻辑 \"入门\""', config)
        self.assertIn('authors = ["A", "B"]', config)
        self.assertIn('git-repository-url = "https://example.com/book"', config)
        self.assertIn("mathjax-support = true", config)
        self.assertEqual(
            (self.src / "SUMMARY.md").read_text(encoding="utf-8"),
            "# Summary\n\n- [1. 逻辑基础 \\[上\\]](01-1.md)\n- [2. Basics](02-2-basics.md)\n",
        )
        first = (self.src / "01-1.md").read_text(encoding="utf-8")
        self.assertTrue(first.startswith("# 1. 逻辑基础 [上]"))
        self.assertIn("## 1.1 命题", first)
        self.assertIn("![图1](images/fig1.png)", first)
        self.assertEqual((self.src / "images/fig1.png").read_bytes(), b"png")
        self.assertIn(r"\\(\forall x \in \mathbb{N}, x \ge 0\\)", first)
        self.assertIn("```lean\n#check Nat\n```", first)
        second = (self.src / "02-2-basics.md").read_text(encoding="utf-8")
        self.assertIn("![](cover.webp)", second)
        self.assertEqual((self.src / "cover.webp").read_bytes(), b"webp")
        self.assertIn("![](images/02-2-basics-inline-001.png)", second)
        self.assertEqual((self.src / "images/02-2-basics-inline-001.png").read_bytes(), b"png")

    def test_nested_sections(self):
        self.md.write_text(
            "# Start\n\nSee [later](#end).\n\n## First\n\n![Fig](pic.svg)\n"
            "### Details\n\n`[x](pic.svg)`\n\n~~~md\n## Example\n[x](pic.svg)\n~~~\n\n"
            "## First\n\n[Home](#start)\n\n# Next\n\n## Finish {#end}\n\nDone."
        )
        (self.extracted / "pic.svg").write_text("<svg/>")
        main(["convert", str(self.md), "-o", str(self.out)])
        summary = (self.src / "SUMMARY.md").read_text()
        self.assertIn("- [Start](01-start/index.md)", summary)
        self.assertIn("  - [First](01-start/02-first.md)", summary)
        self.assertIn("[later](../02-next/01-finish.md#end)", (self.src / "01-start/index.md").read_text())
        first = (self.src / "01-start/01-first.md").read_text()
        self.assertIn("# First\n\n![Fig](../pic.svg)", first)
        self.assertIn("## Details", first)
        self.assertIn("`[x](pic.svg)`", first)
        self.assertIn("## Example\n[x](pic.svg)", first)
        self.assertIn("[Home](index.md#start)", (self.src / "01-start/02-first.md").read_text())
        deep = self.root / "deep"
        convert_extracted_md(self.md, deep, depth=3)
        self.assertTrue((deep / "src/01-start/01-first/01-details.md").is_file())
        self.assertIn("../../pic.svg", (deep / "src/01-start/01-first/index.md").read_text())
        if shutil.which("mdbook"):
            subprocess.run(["mdbook", "build", str(deep)], check=True)

    def test_math_and_code(self):
        code = "````md\n```\n# Contents\n$x$ and ![](data:image/png;base64,cG5n)\n```\n````"
        text = r"`$x$`, \$5, $5 and $10, \\(x\\)"
        self.md.write_text(
            text + "\n\n" + code + "\n\n$$\n\\frac{a}{b}\n$$\n\n" + r"\(x\) and \[y\]",
            encoding="utf-8",
        )
        convert_extracted_md(self.md, self.out)
        body = (self.src / "01-introduction.md").read_text(encoding="utf-8")
        self.assertIn(text, body)
        self.assertIn(code, body)
        self.assertFalse((self.src / "images").exists())
        self.assertIn("\\\\[\n\\frac{a}{b}\n\\\\]", body)
        self.assertIn(r"\\(x\\) and \\[y\\]", body)
        self.assertIn('title = "My Book"', (self.out / "book.toml").read_text())

    def test_empty_input(self):
        self.md.write_text("# Contents\n\n1. Intro .... 1\n")
        with self.assertRaisesRegex(ValueError, "No content"):
            convert_extracted_md(self.md, self.out)

    def test_repeat_conversion_inside_input(self):
        out = self.extracted / "out"
        self.md.write_text("# First\n\nText.")
        convert_extracted_md(self.extracted, out)
        self.md.write_text("# First\n\nNew.")
        convert_extracted_md(self.extracted, out)
        self.assertEqual((out / "src/01-first.md").read_text(), "# First\n\nNew.\n")
        self.assertEqual((out / "src/SUMMARY.md").read_text(), "# Summary\n\n- [First](01-first.md)\n")

    def test_metadata_controls_depth_and_duplicate_titles(self):
        self.md.write_text(
            "Preface text.\n\n## One\n\n## Examples\n\nBody.\n\n"
            "## Detail\n\n## Two\n\n## Examples\n\nRepeated.\n"
        )
        self.write_toc(("One", 2), ("Examples", 3), ("Detail", 4), ("Two", 2), ("Examples", 3))
        convert_extracted_md(self.md, self.out)
        self.assertEqual((self.src / "01-introduction.md").read_text(), "Preface text.\n")
        self.assertEqual((self.src / "02-one/01-examples.md").read_text(),
                         "# Examples\n\nBody.\n\n## Detail\n")
        self.assertEqual((self.src / "03-two/01-examples.md").read_text(), "# Examples\n\nRepeated.\n")
        self.assertIn("[Examples](01-examples.md)", (self.src / "02-one/index.md").read_text())
        self.assertFalse(list(self.out.rglob("*.json")))
        deep = self.root / "deep"
        convert_extracted_md(self.md, deep, depth=3)
        self.assertTrue((deep / "src/02-one/01-examples/01-detail.md").is_file())

    def test_mismatched_metadata_preserves_unmatched_headings(self):
        self.md.write_text("# One\n\n## Local\n\nKeep me.\n\n## Two\n\n# **Part** {#p}\n")
        self.write_toc(("One", 1), ("Missing", 2), ("Local", None), ("Two", 1), ("Part", 2))
        with self.assertLogs("src.splitter", level="WARNING") as messages:
            convert_extracted_md(self.md, self.out)
        self.assertIn("matched 3", messages.output[0])
        self.assertIn("Keep me.", (self.src / "01-one/01-local.md").read_text())
        self.assertTrue((self.src / "02-two/01-part.md").is_file())

    def test_flat_metadata_keeps_headings_at_same_level(self):
        self.md.write_text("## Basics\n\n## 1.1 Examples\n\n## Next\n")
        self.write_toc(("Basics", 2), ("1.1 Examples", 2), ("Next", 2))
        with self.assertLogs("src.splitter", level="WARNING") as messages:
            convert_extracted_md(self.md, self.out)
        self.assertIn("Only one heading level", messages.output[0])
        self.assertTrue((self.src / "01-basics.md").is_file())
        self.assertTrue((self.src / "02-1-1-examples.md").is_file())
        self.assertTrue((self.src / "03-next.md").is_file())

    def test_invalid_metadata(self):
        self.md.write_text("# Start")
        self.md.with_name("my_book_meta.json").write_text("{")
        with self.assertRaisesRegex(ValueError, "my_book_meta.json"):
            convert_extracted_md(self.md, self.out)
        self.assertFalse(self.out.exists())

    @patch("src.extractor.shutil.which", return_value="/bin/marker_single")
    @patch("src.extractor.subprocess.run")
    def test_build_from_pdf(self, run, which):
        pdf = self.root / "book.pdf"
        work = self.root / ".out-extracted"

        def write_output(cmd, check):
            self.assertTrue(check)
            folder = work / "book"
            folder.mkdir()
            (work / "unrelated.md").write_text("Unrelated" * 200)
            (folder / "book.md").write_text("## Book\n\n## Start\n\nText.")
            (folder / "book_meta.json").write_text(json.dumps({"table_of_contents": [
                {"title": "Book", "heading_level": 1}, {"title": "Start", "heading_level": 2}
            ]}))

        run.side_effect = write_output
        main(["build", str(pdf), "-o", str(self.out)])
        which.assert_called_once_with("marker_single")
        run.assert_called_once_with([
            "/bin/marker_single", str(pdf.resolve()), "--output_dir", str(work.resolve()),
            "--output_format", "markdown",
        ], check=True)
        self.assertTrue((self.src / "01-book/01-start.md").exists())

    @patch("src.extractor.shutil.which", return_value=None)
    def test_missing_marker(self, which):
        with self.assertRaisesRegex(FileNotFoundError, "marker-pdf"):
            extract_pdf(self.root / "book.pdf", self.out)
        which.assert_called_once_with("marker_single")

    @patch("src.extractor.shutil.which", return_value="/bin/marker_single")
    @patch("src.extractor.subprocess.run")
    def test_extract_with_mode(self, run, which):
        self.md.write_text("# Extracted")
        pdf = self.root / "my_book.pdf"
        main(["extract", str(pdf), "-o", str(self.extracted.parent), "--mode", "no_ocr"])
        self.assertEqual(run.call_args.args[0][-2:], ["--mode", "no_ocr"])
        self.assertFalse((self.extracted / "book.toml").exists())

    @unittest.skipUnless(shutil.which("mdbook"), "mdbook executable required")
    def test_render_html(self):
        self.md.write_text(
            "# Intro [A]\n\n$x_1*a*b$ and ![](pic.svg)\n\n"
            "$$\n\\begin{cases} a & x < 1 \\\\ b \\end{cases}\n$$\n\n# Next\n\nText.",
            encoding="utf-8",
        )
        (self.extracted / "pic.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
        convert_extracted_md(self.md, self.out)
        subprocess.run(["mdbook", "build", str(self.out)], check=True)
        html = (self.out / "book/index.html").read_text(encoding="utf-8")
        self.assertIn(r"\(x_1*a*b\)", html)
        self.assertIn(r"\begin{cases} a &amp; x &lt; 1 \\ b \end{cases}", html)
        self.assertIn('src="pic.svg"', html)
        self.assertTrue((self.out / "book/pic.svg").is_file())
        self.assertTrue((self.out / "book/02-next.html").is_file())


if __name__ == "__main__":
    unittest.main()
