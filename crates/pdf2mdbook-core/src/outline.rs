use std::collections::HashSet;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use scraper::{Html, Selector};
use tracing::warn;

use crate::model::Block;

static SLUG_NON_ALNUM_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
static ANCHOR_STRIP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\w -]").unwrap());
static ID_SEL: LazyLock<Selector> = LazyLock::new(|| Selector::parse("[id]").unwrap());

#[derive(Debug, Clone)]
pub struct Page {
    pub title: String,
    pub stem: String,
    pub level: u8,
    pub blocks: Vec<Block>,
    pub anchors: Vec<String>,
    pub children: Vec<PageChildRef>,
}

#[derive(Debug, Clone)]
pub struct PageChildRef {
    pub title: String,
    pub path: String,
}

impl Page {
    pub fn path(&self) -> String {
        if self.children.is_empty() {
            format!("{}.md", self.stem)
        } else {
            format!("{}/index.md", self.stem)
        }
    }

    pub fn has_body(&self) -> bool {
        self.blocks.iter().any(|b| b.block_type != "SectionHeader")
    }
}

pub fn slugify(idx: usize, title: &str) -> String {
    let lower = title.to_lowercase();
    let replaced = SLUG_NON_ALNUM_RE.replace_all(&lower, "-");
    let trimmed = replaced.trim_matches('-');
    if !trimmed.is_empty() {
        let prefix: String = trimmed.chars().take(48).collect();
        format!("{idx:02}-{}", prefix.trim_end_matches('-'))
    } else {
        format!("{idx:02}-chapter")
    }
}

pub fn heading_anchor(title: &str) -> String {
    let lower = title.to_lowercase();
    ANCHOR_STRIP_RE.replace_all(&lower, "").replace(' ', "-")
}

fn extract_html_ids(html: &str) -> Vec<String> {
    if !html.contains("id=") {
        return Vec::new();
    }
    let doc = Html::parse_fragment(html);
    doc.select(&ID_SEL)
        .filter_map(|el| el.value().attr("id"))
        .filter(|id| !id.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// Split blocks into nested pages according to heading levels and target split depth.
pub fn build_pages(blocks: Vec<Block>, depth: usize, has_metadata: bool) -> Result<Vec<Page>> {
    if depth < 1 {
        anyhow::bail!("Depth must be positive");
    }

    let levels: Vec<u8> = blocks
        .iter()
        .filter(|b| b.block_type == "SectionHeader")
        .filter_map(|b| b.heading_level)
        .collect();
    let first_level = levels.iter().copied().min().unwrap_or(1);
    let distinct: HashSet<u8> = levels.iter().copied().collect();

    if has_metadata && depth > 1 && levels.len() > 1 && distinct.len() == 1 {
        warn!("Only one heading level found. Check heading_level in metadata if you expected nested sections.");
    }

    let mut pages: Vec<Page> = Vec::new();
    let mut root_count = 0usize;
    // Stack holds indices into `pages`.
    let mut stack: Vec<usize> = Vec::new();

    for mut block in blocks {
        if block.block_type == "SectionHeader" {
            let raw_level = block.heading_level.unwrap_or(first_level);
            let level = (raw_level.saturating_sub(first_level.saturating_sub(1))).max(1);
            let title = block
                .heading_title
                .clone()
                .unwrap_or_else(|| "Untitled".to_string());

            while let Some(&top_idx) = stack.last() {
                if pages[top_idx].level >= level {
                    stack.pop();
                } else {
                    break;
                }
            }

            if usize::from(level) <= depth || stack.is_empty() {
                let (stem, parent_idx) = if let Some(&parent_idx) = stack.last() {
                    let sibling_idx = pages[parent_idx].children.len() + 1;
                    let slug = slugify(sibling_idx, &title);
                    let stem = format!("{}/{slug}", pages[parent_idx].stem);
                    (stem, Some(parent_idx))
                } else {
                    root_count += 1;
                    (slugify(root_count, &title), None)
                };
                let new_page = Page {
                    title: title.clone(),
                    stem,
                    level,
                    blocks: Vec::new(),
                    anchors: Vec::new(),
                    children: Vec::new(),
                };
                let new_idx = pages.len();
                let child_path = format!("{}.md", new_page.stem);
                if let Some(pidx) = parent_idx {
                    pages[pidx].children.push(PageChildRef {
                        title: title.clone(),
                        path: child_path,
                    });
                }
                pages.push(new_page);
                stack.push(new_idx);
            }

            let cur_idx = *stack.last().unwrap();
            let cur_level = pages[cur_idx].level;
            let page_level = (level.saturating_sub(cur_level) + 1).clamp(1, 6);
            block.heading_level = Some(page_level);
            pages[cur_idx].anchors.push(heading_anchor(&title));
        } else if stack.is_empty() {
            root_count += 1;
            let intro = Page {
                title: "Introduction".to_string(),
                stem: "01-introduction".to_string(),
                level: 1,
                blocks: Vec::new(),
                anchors: Vec::new(),
                children: Vec::new(),
            };
            pages.push(intro);
            stack.push(pages.len() - 1);
        }

        let cur_idx = *stack.last().unwrap();
        if !block.id.is_empty() {
            pages[cur_idx].anchors.push(block.id.clone());
        }
        pages[cur_idx]
            .anchors
            .extend(extract_html_ids(&block.html));
        pages[cur_idx].blocks.push(block);
    }

    // Update child paths if any child itself got children (becomes .../index.md).
    let path_by_stem: std::collections::HashMap<String, String> = pages
        .iter()
        .map(|p| (p.stem.clone(), p.path()))
        .collect();
    for page in &mut pages {
        for child in &mut page.children {
            let stem = child.path.trim_end_matches(".md").trim_end_matches("/index");
            if let Some(actual) = path_by_stem.get(stem) {
                child.path = actual.clone();
            }
        }
    }

    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugifies_chinese_and_english() {
        assert_eq!(slugify(1, "第1章"), "01-1");
        assert_eq!(slugify(2, "全面知晓，人工智能"), "02-chapter");
        assert_eq!(slugify(3, "1.1 人工智能基本知识概述"), "03-1-1");
    }
}
