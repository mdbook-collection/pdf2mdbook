use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use scraper::{ElementRef, Html, Node};

use crate::model::Block;

static C0_CONTROL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x08\x0b\x0c\x0e-\x1f]").unwrap());
static MULTI_NEWLINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());
static BLANK_SPACED_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\n\s){3,}").unwrap());
static WS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\r\n\t ]+").unwrap());
static MATHJAX_ESC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\[^A-Za-z]|\\$|[*_`\[\]<>|&]").unwrap());
static MD_ESC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_\\$]").unwrap());
static LINK_TEXT_ESC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([\[\]()])").unwrap());
static TRAILING_HYPHEN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-—¬]\s?$").unwrap());
static HEADING_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^h[1-6]$").unwrap());

const HYPHENS: &[char] = &['-', '—', '¬'];

/// Format TeX for mdBook MathJax without Markdown mangling escapes or delimiters.
pub fn mathjax(formula: &str, display: bool) -> String {
    let trimmed = formula.trim();
    let mut out = String::with_capacity(trimmed.len() + 8);
    let chars: Vec<char> = trimmed.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        let should_escape = match ch {
            '\\' => {
                let next = chars.get(i + 1).copied();
                let prev = if i > 0 { Some(chars[i - 1]) } else { None };
                prev == Some('\\') || matches!(next, Some(n) if !n.is_ascii_alphabetic())
            }
            '*' | '_' | '`' | '[' | ']' | '<' | '>' | '|' | '&' => true,
            _ => false,
        };
        if should_escape {
            out.push('\\');
        }
        out.push(ch);
    }
    let _ = &*MATHJAX_ESC_RE;
    if display {
        format!(r"\\[{out}\\]")
    } else {
        format!(r"\\({out}\\)")
    }
}

pub fn cleanup_markdown(text: &str) -> String {
    let s = C0_CONTROL_RE.replace_all(text, "");
    let s = MULTI_NEWLINE_RE.replace_all(&s, "\n\n");
    let s = BLANK_SPACED_LINE_RE.replace_all(&s, "\n\n");
    s.trim().to_string()
}

fn ends_with_hyphenated_word(text: &str) -> bool {
    let stripped = text.trim_end();
    let mut chars = stripped.chars().rev();
    let Some(last) = chars.next() else {
        return false;
    };
    let Some(prev) = chars.next() else {
        return false;
    };
    HYPHENS.contains(&last) && (prev.is_lowercase() || prev.is_ascii_digit())
}

fn escape_md_text(text: &str) -> String {
    MD_ESC_RE.replace_all(text, r"\$0").into_owned()
}

fn is_inline_math_neighbor_alnum(node: Option<ego_tree::NodeRef<'_, Node>>, before: bool) -> bool {
    let Some(n) = node else {
        return false;
    };
    let Node::Text(t) = n.value() else {
        return false;
    };
    let s: &str = t;
    let ch = if before {
        s.chars().last()
    } else {
        s.chars().next()
    };
    ch.map(|c| c.is_alphanumeric()).unwrap_or(false)
}

struct Converter<'a> {
    image_resolver: Option<&'a mut dyn FnMut(&str) -> Option<String>>,
    html_tables: bool,
}

impl<'a> Converter<'a> {
    fn convert_fragment(&mut self, html: &str) -> String {
        let doc = Html::parse_fragment(html);
        self.convert_children(doc.root_element(), &RenderCtx::default())
    }

    fn convert_children(&mut self, el: ElementRef<'_>, ctx: &RenderCtx) -> String {
        let mut out = String::new();
        for child in el.children() {
            out.push_str(&self.convert_node(child, ctx));
        }
        out
    }

    fn convert_node(&mut self, node: ego_tree::NodeRef<'_, Node>, ctx: &RenderCtx) -> String {
        match node.value() {
            Node::Text(t) => {
                let raw: &str = t;
                let normalized = if ctx.in_pre {
                    raw.to_string()
                } else {
                    WS_RE.replace_all(raw, " ").into_owned()
                };
                if ctx.in_raw {
                    normalized
                } else {
                    escape_md_text(&normalized)
                }
            }
            Node::Element(_) => {
                let Some(el) = ElementRef::wrap(node) else {
                    return String::new();
                };
                self.convert_element(el, node, ctx)
            }
            _ => String::new(),
        }
    }

    fn convert_element(
        &mut self,
        el: ElementRef<'_>,
        node: ego_tree::NodeRef<'_, Node>,
        ctx: &RenderCtx,
    ) -> String {
        let tag = el.value().name().to_ascii_lowercase();
        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let lv: usize = tag[1..].parse().unwrap_or(2);
                let inner = self.convert_children(el, ctx);
                let inner = inner.trim();
                if inner.is_empty() {
                    String::new()
                } else {
                    format!("\n\n{} {}\n\n", "#".repeat(lv), inner)
                }
            }
            "p" => {
                let text = self.convert_children(el, ctx);
                let text = text.trim();
                if text.is_empty() {
                    return String::new();
                }
                let has_cont = el
                    .value()
                    .attr("class")
                    .map(|c| c.split_whitespace().any(|w| w == "has-continuation"))
                    .unwrap_or(false);
                if has_cont && el.next_sibling().is_some() {
                    let bt = el.value().attr("block-type").unwrap_or("");
                    if bt == "Text" || bt == "TextInlineMath" {
                        if ends_with_hyphenated_word(text) {
                            return TRAILING_HYPHEN_RE.replace(text, "").into_owned();
                        }
                        return format!("{text} ");
                    }
                    if bt == "ListGroup" {
                        return text.to_string();
                    }
                }
                format!("{text}\n\n")
            }
            "br" => "\n".to_string(),
            "hr" => "\n\n---\n\n".to_string(),
            "b" | "strong" => {
                let inner = self.convert_children(el, ctx);
                let trimmed = inner.trim();
                if trimmed.is_empty() {
                    inner
                } else {
                    format!("**{trimmed}**")
                }
            }
            "i" | "em" => {
                let inner = self.convert_children(el, ctx);
                let trimmed = inner.trim();
                if trimmed.is_empty() {
                    inner
                } else {
                    format!("*{trimmed}*")
                }
            }
            "del" | "s" => {
                let inner = self.convert_children(el, ctx);
                let trimmed = inner.trim();
                if trimmed.is_empty() {
                    inner
                } else {
                    format!("~~{trimmed}~~")
                }
            }
            "sub" => format!("<sub>{}</sub>", self.convert_children(el, ctx)),
            "sup" => format!("<sup>{}</sup>", self.convert_children(el, ctx)),
            "code" => {
                if ctx.in_pre {
                    self.convert_children(el, &ctx.with_raw())
                } else {
                    let inner = self.convert_children(el, &ctx.with_raw());
                    if inner.contains('`') {
                        format!("`` {inner} ``")
                    } else {
                        format!("`{inner}`")
                    }
                }
            }
            "pre" => {
                let lang = el
                    .value()
                    .attr("class")
                    .and_then(|c| c.split_whitespace().find_map(|w| w.strip_prefix("language-")))
                    .unwrap_or("");
                let content = self.convert_children(el, &ctx.with_pre());
                format!("\n\n```{lang}\n{}\n```\n\n", content.trim_end_matches('\n'))
            }
            "chem" => {
                let content = self.convert_children(el, &ctx.with_raw());
                let trimmed = content.trim();
                if trimmed.is_empty() {
                    String::new()
                } else {
                    format!("\n```chem\n{trimmed}\n```\n")
                }
            }
            "math" => {
                let formula: String = el.text().collect();
                let is_block = el.value().attr("display") == Some("block");
                if is_block {
                    format!("\n\n{}\n\n", mathjax(&formula, true))
                } else {
                    let prefix = if is_inline_math_neighbor_alnum(node.prev_sibling(), true) {
                        " "
                    } else {
                        ""
                    };
                    let suffix = if is_inline_math_neighbor_alnum(node.next_sibling(), false) {
                        " "
                    } else {
                        ""
                    };
                    format!("{prefix}{}{suffix}", mathjax(&formula, false))
                }
            }
            "img" => {
                let src = el.value().attr("src").unwrap_or("");
                let alt = el.value().attr("alt").unwrap_or("");
                if !src.is_empty() {
                    if let Some(resolver) = self.image_resolver.as_deref_mut() {
                        if let Some(resolved) = resolver(src) {
                            return format!("\n\n![{alt}]({resolved})\n\n");
                        }
                    }
                    return format!("\n\n![{alt}]({src})\n\n");
                }
                String::new()
            }
            "a" => {
                let href = el.value().attr("href").unwrap_or("");
                let text = self.convert_children(el, ctx);
                let escaped = LINK_TEXT_ESC_RE.replace_all(&text, r"\$1");
                if href.is_empty() {
                    escaped.into_owned()
                } else {
                    format!("[{escaped}]({href})")
                }
            }
            "span" => {
                let inner = self.convert_children(el, ctx);
                if let Some(id) = el.value().attr("id").filter(|s| !s.is_empty()) {
                    format!("<span id=\"{id}\">{inner}</span>")
                } else {
                    inner
                }
            }
            "blockquote" => {
                let inner = cleanup_markdown(&self.convert_children(el, ctx));
                if inner.is_empty() {
                    String::new()
                } else {
                    let quoted = inner
                        .lines()
                        .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
                        .collect::<Vec<_>>()
                        .join("\n");
                    format!("\n\n{quoted}\n\n")
                }
            }
            "ul" => {
                let mut out = String::new();
                for child in el.children() {
                    if let Some(li) = ElementRef::wrap(child) {
                        if li.value().name().eq_ignore_ascii_case("li") {
                            let content = cleanup_markdown(&self.convert_children(li, ctx));
                            let indent = "  ".repeat(ctx.list_depth);
                            out.push_str(&format!("{indent}- {}\n", indent_continuation(&content, ctx.list_depth + 1)));
                        }
                    }
                }
                if ctx.list_depth == 0 {
                    format!("\n\n{out}\n")
                } else {
                    format!("\n{out}")
                }
            }
            "ol" => {
                let mut out = String::new();
                let mut idx = 1usize;
                for child in el.children() {
                    if let Some(li) = ElementRef::wrap(child) {
                        if li.value().name().eq_ignore_ascii_case("li") {
                            let content = cleanup_markdown(&self.convert_children(li, ctx));
                            let indent = "  ".repeat(ctx.list_depth);
                            out.push_str(&format!(
                                "{indent}{idx}. {}\n",
                                indent_continuation(&content, ctx.list_depth + 1)
                            ));
                            idx += 1;
                        }
                    }
                }
                if ctx.list_depth == 0 {
                    format!("\n\n{out}\n")
                } else {
                    format!("\n{out}")
                }
            }
            "li" => self.convert_children(el, &ctx.with_deeper_list()),
            "table" => self.convert_table(el, ctx),
            "div" => {
                let inner = self.convert_children(el, ctx);
                if inner.trim().is_empty() {
                    String::new()
                } else {
                    format!("\n\n{}\n\n", inner.trim())
                }
            }
            _ => self.convert_children(el, ctx),
        }
    }

    fn format_table_cell(&mut self, cell: ElementRef<'_>, ctx: &RenderCtx) -> String {
        let mut parts = Vec::new();
        for child in cell.children() {
            match child.value() {
                Node::Text(t) => {
                    let s = t.trim();
                    if !s.is_empty() {
                        parts.push(s.replace('$', r"\$").replace('|', r"\|"));
                    }
                }
                Node::Element(_) => {
                    let Some(el) = ElementRef::wrap(child) else {
                        continue;
                    };
                    let tag = el.value().name().to_ascii_lowercase();
                    if tag == "br" {
                        parts.push("<br>".to_string());
                    } else if tag == "math" {
                        let formula: String = el.text().collect();
                        let is_block = el.value().attr("display") == Some("block");
                        parts.push(mathjax(&formula, is_block));
                    } else {
                        let s = self
                            .convert_element(el, child, ctx)
                            .trim()
                            .replace('\n', " ")
                            .replace('|', r"\|");
                        if !s.is_empty() {
                            parts.push(s);
                        }
                    }
                }
                _ => {}
            }
        }
        let mut out = String::new();
        for (i, part) in parts.iter().enumerate() {
            if part == "<br>" || i == 0 || parts[i - 1] == "<br>" {
                out.push_str(part);
            } else {
                out.push(' ');
                out.push_str(part);
            }
        }
        out.replace('\n', " ").trim().to_string()
    }

    fn convert_table(&mut self, table: ElementRef<'_>, ctx: &RenderCtx) -> String {
        if self.html_tables {
            return format!("\n\n{}\n\n", table.html());
        }
        let row_sel = scraper::Selector::parse("tr").unwrap();
        let cell_sel = scraper::Selector::parse("td, th").unwrap();
        let rows: Vec<ElementRef<'_>> = table.select(&row_sel).collect();
        let total_rows = rows.len();
        if total_rows == 0 {
            return String::new();
        }

        let mut rowspan_cols: HashMap<usize, usize> = HashMap::new();
        let mut total_cols = 0usize;
        for (i, row) in rows.iter().enumerate() {
            let mut row_cols = *rowspan_cols.get(&i).unwrap_or(&0);
            for cell in row.select(&cell_sel) {
                let colspan: usize = cell
                    .value()
                    .attr("colspan")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                let rowspan: usize = cell
                    .value()
                    .attr("rowspan")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                row_cols += colspan;
                for r in 1..rowspan {
                    if i + r < total_rows {
                        *rowspan_cols.entry(i + r).or_insert(0) += colspan;
                    }
                }
            }
            total_cols = total_cols.max(row_cols);
        }
        if total_cols == 0 {
            return String::new();
        }

        let mut grid: Vec<Vec<Option<String>>> = vec![vec![None; total_cols]; total_rows];
        for (row_idx, tr) in rows.iter().enumerate() {
            let mut col_idx = 0usize;
            for cell in tr.select(&cell_sel) {
                while col_idx < total_cols && grid[row_idx][col_idx].is_some() {
                    col_idx += 1;
                }
                if col_idx >= total_cols {
                    continue;
                }
                let value = self.format_table_cell(cell, ctx);
                let rowspan: usize = cell
                    .value()
                    .attr("rowspan")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                let colspan: usize = cell
                    .value()
                    .attr("colspan")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1)
                    .max(1);
                for r in 0..rowspan {
                    for c in 0..colspan {
                        if row_idx + r < total_rows && col_idx + c < total_cols {
                            grid[row_idx + r][col_idx + c] = if r == 0 && c == 0 {
                                Some(value.clone())
                            } else {
                                Some(String::new())
                            };
                        }
                    }
                }
                col_idx += colspan;
            }
        }

        let col_widths: Vec<usize> = (0..total_cols)
            .map(|c| {
                grid.iter()
                    .map(|row| row[c].as_deref().unwrap_or("").chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();

        let mut md_lines = Vec::new();
        let separator = format!(
            "|{}|",
            col_widths
                .iter()
                .map(|w| "-".repeat(w + 2))
                .collect::<Vec<_>>()
                .join("|")
        );
        let mut added_header = false;
        for row in &grid {
            if !added_header && row.iter().all(|c| c.as_deref().unwrap_or("").is_empty()) {
                continue;
            }
            let cells: Vec<String> = row
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let s = c.as_deref().unwrap_or("");
                    let pad = col_widths[i].saturating_sub(s.chars().count());
                    format!(" {s}{} ", " ".repeat(pad))
                })
                .collect();
            md_lines.push(format!("|{}|", cells.join("|")));
            if !added_header {
                md_lines.push(separator.clone());
                added_header = true;
            }
        }
        if total_rows == 1 && added_header {
            md_lines.push(separator);
        }
        format!("\n\n{}\n\n", md_lines.join("\n"))
    }
}

fn indent_continuation(text: &str, depth: usize) -> String {
    let pad = "  ".repeat(depth);
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return String::new();
    };
    let mut out = first.to_string();
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
struct RenderCtx {
    in_pre: bool,
    in_raw: bool,
    list_depth: usize,
}

impl RenderCtx {
    fn with_pre(self) -> Self {
        Self {
            in_pre: true,
            in_raw: true,
            ..self
        }
    }
    fn with_raw(self) -> Self {
        Self {
            in_raw: true,
            ..self
        }
    }
    fn with_deeper_list(self) -> Self {
        Self {
            list_depth: self.list_depth + 1,
            ..self
        }
    }
}

fn rewrite_heading_tag(html: &str, level: u8) -> String {
    let clamped = level.clamp(1, 6);
    let tag_name = format!("h{clamped}");
    static OPEN_CLOSE_H_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<(/?)h[1-6]\b").unwrap());
    let _ = &*HEADING_TAG_RE;
    if OPEN_CLOSE_H_RE.is_match(html) {
        OPEN_CLOSE_H_RE
            .replace_all(html, |caps: &regex::Captures| {
                format!("<{}{tag_name}", &caps[1])
            })
            .into_owned()
    } else {
        format!("<{tag_name}>{html}</{tag_name}>")
    }
}

fn is_continuation_block(block: &Block) -> bool {
    if !matches!(block.block_type.as_str(), "Text" | "TextInlineMath")
        || !block.html.contains("has-continuation")
    {
        return false;
    }
    let doc = Html::parse_fragment(&block.html);
    let sel = scraper::Selector::parse("p.has-continuation").unwrap();
    doc.select(&sel).next().is_some()
}

pub fn render_page_markdown(
    blocks: &[Block],
    image_resolver: &mut dyn FnMut(&HashMap<String, String>, &str) -> Option<String>,
    html_tables: bool,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut pending_continuation = false;

    for block in blocks {
        let html = if block.block_type == "SectionHeader" {
            if let Some(lv) = block.heading_level {
                rewrite_heading_tag(&block.html, lv)
            } else {
                block.html.clone()
            }
        } else {
            block.html.clone()
        };

        let images = &block.images;
        let mut resolve_one = |src: &str| image_resolver(images, src);
        let mut conv = Converter {
            image_resolver: Some(&mut resolve_one),
            html_tables,
        };
        let rendered = cleanup_markdown(&conv.convert_fragment(&html));
        if rendered.is_empty() {
            continue;
        }
        if pending_continuation && matches!(block.block_type.as_str(), "Text" | "TextInlineMath") {
            if let Some(prev) = parts.last_mut() {
                if ends_with_hyphenated_word(prev) {
                    let stripped = TRAILING_HYPHEN_RE.replace(prev, "").into_owned();
                    *prev = format!("{stripped}{rendered}");
                } else {
                    *prev = format!("{prev} {rendered}");
                }
            } else {
                parts.push(rendered);
            }
        } else {
            parts.push(rendered);
        }
        pending_continuation = is_continuation_block(block);
    }

    format!("{}\n", cleanup_markdown(&parts.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_mathjax_for_mdbook() {
        assert_eq!(mathjax("x_1 + y^*", false), r"\\(x\_1 + y^\*\\)");
        assert_eq!(mathjax(r"a \\ b", true), r"\\[a \\\\ b\\]");
    }

    #[test]
    fn converts_heading_and_table() {
        let b = Block {
            id: "/page/0/SectionHeader/0".into(),
            block_type: "SectionHeader".into(),
            html: "<h2>Hello</h2>".into(),
            page: 0,
            bbox: [0.0; 4],
            images: HashMap::new(),
            section_hierarchy: HashMap::new(),
            heading_level: Some(1),
            heading_title: Some("Hello".into()),
        };
        let md = render_page_markdown(&[b], &mut |_, _| None, false);
        assert_eq!(md, "# Hello\n");
    }
}
