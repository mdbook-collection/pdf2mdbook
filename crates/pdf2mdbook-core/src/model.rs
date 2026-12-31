use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use similar::{capture_diff_slices, Algorithm, DiffOp};
use tracing::warn;
use walkdir::WalkDir;

static BLOCK_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/page/(\d+)/([^/]+)/(\d+)$").unwrap());
static HEADING_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^h([1-6])$").unwrap());
static TITLE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s*_`\\]+").unwrap());
static ANY_HEADING_SEL: LazyLock<Selector> =
    LazyLock::new(|| Selector::parse("h1, h2, h3, h4, h5, h6").unwrap());

const SKIP_BLOCK_TYPES: &[&str] = &["TableOfContents", "PageHeader", "PageFooter"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Block {
    pub id: String,
    pub block_type: String,
    pub html: String,
    pub page: usize,
    #[serde(default)]
    pub bbox: [f64; 4],
    #[serde(default)]
    pub images: HashMap<String, String>,
    #[serde(default)]
    pub section_hierarchy: HashMap<i32, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_level: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunksDocument {
    pub blocks: Vec<RawBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawBlock {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub block_type: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub page: Option<Value>,
    #[serde(default)]
    pub polygon: Option<Value>,
    #[serde(default)]
    pub bbox: Option<Vec<f64>>,
    #[serde(default)]
    pub section_hierarchy: Option<Value>,
    #[serde(default)]
    pub images: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MetadataDocument {
    #[serde(default)]
    pub table_of_contents: Vec<TocEntry>,
    #[serde(default)]
    pub page_stats: Vec<Value>,
    #[serde(default)]
    pub debug_data_path: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TocEntry {
    pub title: String,
    pub heading_level: Option<u8>,
    #[serde(default)]
    pub page_id: Option<usize>,
    #[serde(default)]
    pub polygon: Option<Value>,
}

pub fn metadata_path(chunks_file: &Path) -> PathBuf {
    let stem = chunks_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("book");
    chunks_file.with_file_name(format!("{stem}_meta.json"))
}

pub fn strip_utf8_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

pub fn parse_page_index(block_id: &str, fallback: Option<&Value>) -> usize {
    if let Some(caps) = BLOCK_ID_RE.captures(block_id) {
        if let Ok(idx) = caps[1].parse::<usize>() {
            return idx;
        }
    }
    if let Some(Value::Number(n)) = fallback {
        if let Some(idx) = n.as_u64() {
            return idx as usize;
        }
    }
    0
}

fn parse_section_hierarchy(raw: Option<&Value>) -> HashMap<i32, String> {
    let mut out = HashMap::new();
    let Some(Value::Object(map)) = raw else {
        return out;
    };
    for (k, v) in map {
        if let (Ok(level), Some(s)) = (k.parse::<i32>(), v.as_str()) {
            out.insert(level, s.to_string());
        }
    }
    out
}

pub fn parse_heading(html: &str, section_hierarchy: &HashMap<i32, String>) -> (u8, String) {
    let doc = Html::parse_fragment(html);
    let mut level: Option<u8> = None;
    if let Some(el) = doc.select(&ANY_HEADING_SEL).next() {
        if let Some(caps) = HEADING_TAG_RE.captures(el.value().name()) {
            level = caps[1].parse::<u8>().ok();
        }
    }
    if level.is_none() {
        if let Some(&max_lv) = section_hierarchy.keys().max() {
            if (1..=6).contains(&max_lv) {
                level = Some(max_lv as u8);
            }
        }
    }
    let level = level.unwrap_or(2);
    let title = doc
        .root_element()
        .text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (level, title)
}

pub fn title_key(title: &str) -> String {
    TITLE_KEY_RE.replace_all(title, "").to_lowercase()
}

fn apply_toc_overrides(blocks: &mut [Block], meta_file: &Path) -> Result<()> {
    if !meta_file.is_file() {
        return Ok(());
    }
    let raw_text = fs::read_to_string(meta_file)
        .with_context(|| format!("Failed reading metadata {}", meta_file.display()))?;
    let data: Value = serde_json::from_str(strip_utf8_bom(&raw_text))
        .with_context(|| format!("Invalid Marker metadata in {}", meta_file.display()))?;
    let toc_val = data.get("table_of_contents");
    let Some(Value::Array(toc_items)) = toc_val else {
        if toc_val.is_none() || toc_val == Some(&Value::Null) {
            warn!(
                "{} has no table of contents. Using heading tags from chunks.",
                meta_file.file_name().unwrap_or_default().to_string_lossy()
            );
            return Ok(());
        }
        anyhow::bail!(
            "Expected a table_of_contents list in {}",
            meta_file.display()
        );
    };
    if toc_items.is_empty() {
        warn!(
            "{} has no table of contents. Using heading tags from chunks.",
            meta_file.file_name().unwrap_or_default().to_string_lossy()
        );
        return Ok(());
    }

    let entries: Vec<(u8, String, Option<usize>)> = toc_items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let title = obj.get("title")?.as_str()?.trim().to_string();
            if title.is_empty() {
                return None;
            }
            let level = obj.get("heading_level")?.as_u64()?;
            if !(1..=6).contains(&level) {
                return None;
            }
            let page_id = obj
                .get("page_id")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            Some((level as u8, title, page_id))
        })
        .collect();

    let header_positions: Vec<usize> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.block_type == "SectionHeader")
        .map(|(i, _)| i)
        .collect();

    if header_positions.is_empty() || entries.is_empty() {
        return Ok(());
    }

    let has_pages = entries.iter().all(|(_, _, p)| p.is_some());
    let mut matched = 0usize;

    if has_pages {
        let toc_keys: Vec<(usize, String)> = entries
            .iter()
            .map(|(_, t, p)| (p.unwrap_or(0), title_key(t)))
            .collect();
        let hdr_keys: Vec<(usize, String)> = header_positions
            .iter()
            .map(|&pos| {
                (
                    blocks[pos].page,
                    title_key(blocks[pos].heading_title.as_deref().unwrap_or("")),
                )
            })
            .collect();
        let ops = capture_diff_slices(Algorithm::Myers, &toc_keys, &hdr_keys);
        for op in ops {
            if let DiffOp::Equal {
                old_index,
                new_index,
                len,
            } = op
            {
                for i in 0..len {
                    let pos = header_positions[new_index + i];
                    blocks[pos].heading_level = Some(entries[old_index + i].0);
                }
                matched += len;
            }
        }
    } else {
        let toc_keys: Vec<String> = entries.iter().map(|(_, t, _)| title_key(t)).collect();
        let hdr_keys: Vec<String> = header_positions
            .iter()
            .map(|&pos| title_key(blocks[pos].heading_title.as_deref().unwrap_or("")))
            .collect();
        let ops = capture_diff_slices(Algorithm::Myers, &toc_keys, &hdr_keys);
        for op in ops {
            if let DiffOp::Equal {
                old_index,
                new_index,
                len,
            } = op
            {
                for i in 0..len {
                    let pos = header_positions[new_index + i];
                    blocks[pos].heading_level = Some(entries[old_index + i].0);
                }
                matched += len;
            }
        }
    }

    if matched != toc_items.len() || matched != header_positions.len() {
        warn!(
            "{}: matched {} of {} TOC entries to {} SectionHeader blocks. Unmatched headings keep their tag levels.",
            meta_file.file_name().unwrap_or_default().to_string_lossy(),
            matched,
            toc_items.len(),
            header_positions.len()
        );
    }

    Ok(())
}

/// Load filtered reading-order blocks from a Marker chunks JSON file.
/// Returns `(blocks, has_metadata)`.
pub fn load_chunks(chunks_file: &Path) -> Result<(Vec<Block>, bool)> {
    let raw_text = fs::read_to_string(chunks_file)
        .with_context(|| format!("Failed reading chunks JSON {}", chunks_file.display()))?;
    let data: ChunksDocument = serde_json::from_str(strip_utf8_bom(&raw_text))
        .with_context(|| format!("Invalid chunks JSON in {}", chunks_file.display()))?;

    let mut blocks = Vec::new();
    for raw in data.blocks {
        if SKIP_BLOCK_TYPES.contains(&raw.block_type.as_str()) {
            continue;
        }
        let html = raw.html.unwrap_or_default();
        let images = raw.images.unwrap_or_default();
        if html.trim().is_empty() && images.is_empty() {
            continue;
        }
        let page = parse_page_index(&raw.id, raw.page.as_ref());
        let bbox = match raw.bbox {
            Some(b) if b.len() == 4 => [b[0], b[1], b[2], b[3]],
            _ => [0.0, 0.0, 0.0, 0.0],
        };
        let hierarchy = parse_section_hierarchy(raw.section_hierarchy.as_ref());
        let (heading_level, heading_title) = if raw.block_type == "SectionHeader" {
            let (lv, title) = parse_heading(&html, &hierarchy);
            if title.is_empty() {
                continue;
            }
            (Some(lv), Some(title))
        } else {
            (None, None)
        };
        blocks.push(Block {
            id: raw.id,
            block_type: raw.block_type,
            html,
            page,
            bbox,
            images,
            section_hierarchy: hierarchy,
            heading_level,
            heading_title,
        });
    }

    let meta_file = metadata_path(chunks_file);
    let has_metadata = meta_file.is_file();
    if has_metadata {
        apply_toc_overrides(&mut blocks, &meta_file)?;
    }

    Ok((blocks, has_metadata))
}

/// Locate a Marker chunks JSON file from either a direct file path or an output directory.
pub fn find_chunks_json(input_path: &Path, exclude_dir: Option<&Path>) -> Result<PathBuf> {
    let input = fs::canonicalize(input_path)
        .with_context(|| format!("Input path not found: {}", input_path.display()))?;
    if input.is_file() {
        return Ok(input);
    }
    if !input.is_dir() {
        anyhow::bail!("Input path not found: {}", input.display());
    }

    let excluded = exclude_dir.and_then(|d| fs::canonicalize(d).ok());
    let mut best: Option<(bool, u64, PathBuf)> = None;

    for entry in WalkDir::new(&input).into_iter().filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !name.ends_with(".json") || name.ends_with("_meta.json") {
            continue;
        }
        if let Some(ref ex) = excluded {
            if path.starts_with(ex) {
                continue;
            }
        }
        let has_meta = metadata_path(path).is_file();
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let candidate = (has_meta, size, path.to_path_buf());
        if best
            .as_ref()
            .map(|b| (candidate.0, candidate.1) > (b.0, b.1))
            .unwrap_or(true)
        {
            best = Some(candidate);
        }
    }

    best.map(|(_, _, p)| p)
        .with_context(|| format!("No chunks JSON file found under {}", input.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_page_from_id_before_fallback() {
        let v = serde_json::json!(99);
        assert_eq!(parse_page_index("/page/12/SectionHeader/3", Some(&v)), 12);
        assert_eq!(parse_page_index("weird-id", Some(&v)), 99);
    }

    #[test]
    fn parses_heading_tag_and_text() {
        let (lv, title) = parse_heading("<h3>1.1.1 <span>人工智能</span></h3>", &HashMap::new());
        assert_eq!(lv, 3);
        assert_eq!(title, "1.1.1 人工智能");
    }
}
