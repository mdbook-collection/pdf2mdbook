use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use mdbook_driver::MDBook;
use regex::Regex;
use walkdir::WalkDir;

use crate::markdown::render_page_markdown;
use crate::model::{find_chunks_json, load_chunks};
use crate::outline::{build_pages, Page};

static FENCE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(`{3,}|~{3,})").unwrap());
static LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\]\((?P<url>[^\s)]+)\)").unwrap());
static DATA_IMAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)^data:image/(?P<ext>[\w+.-]+);base64,(?P<data>.+)$").unwrap()
});
static LABEL_ESC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([\\\[\]])").unwrap());
static WS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

fn book_toml(title: &str, authors: &[String], repository: Option<&str>) -> String {
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let authors_str = authors
        .iter()
        .map(|a| quote(a))
        .collect::<Vec<_>>()
        .join(", ");
    let mut lines = vec![
        "[book]".to_string(),
        format!("title = {}", quote(title)),
        format!("authors = [{authors_str}]"),
        "src = \"src\"".to_string(),
        String::new(),
        "[output.html]".to_string(),
        "mathjax-support = true".to_string(),
        "no-section-label = true".to_string(),
    ];
    if let Some(repo) = repository.filter(|r| !r.is_empty()) {
        lines.push(format!("git-repository-url = {}", quote(repo)));
    }
    format!("{}\n", lines.join("\n"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    for entry in WalkDir::new(src).into_iter().filter_map(Result::ok) {
        let rel = entry.path().strip_prefix(src)?;
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn copy_assets(root: &Path, src: &Path) -> Result<()> {
    for name in ["images", "figures", "assets"] {
        let folder = root.join(name);
        if folder.is_dir() {
            let folder_canon = fs::canonicalize(&folder)?;
            let src_canon = fs::canonicalize(src)?;
            if src_canon.starts_with(&folder_canon) {
                anyhow::bail!("Output cannot be inside the asset folder {}", folder.display());
            }
            copy_dir_recursive(&folder, &src.join(name))?;
        }
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "svg" | "webp" | "gif") {
                fs::copy(&path, src.join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

fn detect_image_ext(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "jpg"
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "gif"
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        "webp"
    } else {
        let head = data
            .iter()
            .take(256)
            .copied()
            .skip_while(|b| b.is_ascii_whitespace())
            .collect::<Vec<_>>();
        if head.starts_with(b"<svg") || head.starts_with(b"<?xml") {
            "svg"
        } else {
            "png"
        }
    }
}

fn decode_base64(payload: &str) -> Option<Vec<u8>> {
    let cleaned = WS_RE.replace_all(payload, "");
    BASE64_STD.decode(cleaned.as_bytes()).ok()
}

fn posix_dirname(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

fn posix_relpath(target: &str, base_dir: &str) -> String {
    if base_dir.is_empty() {
        return target.to_string();
    }
    let t_parts: Vec<&str> = target.split('/').filter(|s| !s.is_empty()).collect();
    let b_parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0usize;
    while common < t_parts.len() && common < b_parts.len() && t_parts[common] == b_parts[common] {
        common += 1;
    }
    let mut out = Vec::new();
    for _ in common..b_parts.len() {
        out.push("..");
    }
    for &p in &t_parts[common..] {
        out.push(p);
    }
    if out.is_empty() {
        ".".to_string()
    } else {
        out.join("/")
    }
}

fn relocate_links(body: &str, page: &Page, anchors: &HashMap<String, String>) -> String {
    let page_path = page.path();
    let folder = posix_dirname(&page_path);
    let mut fence = String::new();
    let mut out = String::with_capacity(body.len());

    for line in body.split_inclusive('\n') {
        let stripped = line.trim_start();
        let is_code = if !fence.is_empty() {
            let fence_char = fence.chars().next().unwrap_or('`');
            if stripped.starts_with(&fence)
                && stripped.trim_end().chars().all(|c| c == fence_char)
            {
                fence.clear();
            }
            true
        } else if let Some(caps) = FENCE_RE.captures(stripped) {
            fence = caps[1].to_string();
            true
        } else {
            false
        };

        if is_code {
            out.push_str(line);
            continue;
        }

        let rewritten = LINK_RE.replace_all(line, |caps: &regex::Captures| {
            let raw_url = &caps["url"];
            if raw_url.contains("://")
                || raw_url.starts_with("mailto:")
                || raw_url.starts_with('/')
                || raw_url.starts_with("data:")
            {
                return caps[0].to_string();
            }
            let (path_part, frag_part) = match raw_url.split_once('#') {
                Some((p, f)) => (p, Some(f)),
                None => (raw_url, None),
            };
            let mut target = path_part.to_string();
            if target.is_empty() {
                if let Some(frag) = frag_part {
                    if let Some(found) = anchors.get(frag) {
                        if found != &page_path {
                            target = found.clone();
                        }
                    }
                }
            }
            if !target.is_empty() {
                target = posix_relpath(&target, folder);
            }
            match frag_part {
                Some(f) => format!("]({target}#{f})"),
                None => format!("]({target})"),
            }
        });
        out.push_str(&rewritten);
    }
    out
}

fn escape_label(title: &str) -> String {
    LABEL_ESC_RE.replace_all(title, r"\$1").into_owned()
}

pub struct ConvertStats {
    pub page_count: usize,
    pub image_count: usize,
    pub summary_path: PathBuf,
    pub book_toml_path: PathBuf,
}

pub fn convert_chunks(
    input_path: &Path,
    output_dir: &Path,
    title: Option<&str>,
    authors: &[String],
    repository: Option<&str>,
    depth: usize,
    html_tables: bool,
) -> Result<ConvertStats> {
    if depth < 1 {
        anyhow::bail!("Depth must be positive");
    }
    let output_abs = if output_dir.is_absolute() {
        output_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(output_dir)
    };
    let src = output_abs.join("src");
    let input_abs = fs::canonicalize(input_path)
        .with_context(|| format!("Input path not found: {}", input_path.display()))?;
    let exclude_dir = if src.starts_with(&input_abs) {
        Some(src.as_path())
    } else {
        None
    };

    let chunks_file = find_chunks_json(&input_abs, exclude_dir)?;
    let (blocks, has_metadata) = load_chunks(&chunks_file)?;
    let pages = build_pages(blocks, depth, has_metadata)?;
    if pages.is_empty() {
        anyhow::bail!("No content found in {}", chunks_file.display());
    }

    fs::create_dir_all(&src)?;
    if let Some(parent) = chunks_file.parent() {
        if parent != src {
            copy_assets(parent, &src)?;
        }
    }

    let mut anchors: HashMap<String, String> = HashMap::new();
    for page in &pages {
        let p = page.path();
        for anchor in &page.anchors {
            anchors.entry(anchor.clone()).or_insert_with(|| p.clone());
        }
    }

    let mut summary = vec!["# Summary".to_string(), String::new()];
    let mut total_images = 0usize;

    for page in &pages {
        let indent = "  ".repeat(page.stem.matches('/').count());
        let page_path = page.path();
        summary.push(format!(
            "{indent}- [{}]({page_path})",
            escape_label(&page.title)
        ));

        let page_slug = page.stem.replace('/', "-");
        let mut saved_count = 0usize;
        let mut resolve_image = |images: &HashMap<String, String>, img_src: &str| -> Option<String> {
            let (bytes, explicit_ext) = if let Some(b64) = images.get(img_src) {
                (decode_base64(b64)?, None)
            } else if let Some(caps) = DATA_IMAGE_RE.captures(img_src) {
                let data = decode_base64(&caps["data"])?;
                let raw_ext = caps["ext"].to_ascii_lowercase();
                let mapped = match raw_ext.as_str() {
                    "jpeg" => "jpg".to_string(),
                    "svg+xml" => "svg".to_string(),
                    other => other.to_string(),
                };
                (data, Some(mapped))
            } else {
                return None;
            };
            saved_count += 1;
            total_images += 1;
            let ext = explicit_ext.unwrap_or_else(|| detect_image_ext(&bytes).to_string());
            let rel = format!("images/{page_slug}-img-{saved_count:03}.{ext}");
            let dest = src.join(&rel);
            if let Some(parent) = dest.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::write(&dest, &bytes).is_ok() {
                Some(rel)
            } else {
                None
            }
        };

        let mut body = render_page_markdown(&page.blocks, &mut resolve_image, html_tables);
        body = relocate_links(&body, page, &anchors);
        if !page.children.is_empty() && !page.has_body() {
            body.push('\n');
            for child in &page.children {
                body.push_str(&format!(
                    "- [{}]({})\n",
                    escape_label(&child.title),
                    posix_relpath(&child.path, &page.stem)
                ));
            }
        }

        let target = src.join(&page_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, body)?;
    }

    let summary_path = src.join("SUMMARY.md");
    fs::write(&summary_path, format!("{}\n", summary.join("\n")))?;

    let default_title = chunks_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Book")
        .replace(['_', '-'], " ");
    let book_title = title.unwrap_or(&default_title);
    let book_toml_path = output_abs.join("book.toml");
    fs::write(&book_toml_path, book_toml(book_title, authors, repository))?;

    // Keep unused warning clean for Component import if needed on future path guards.
    let _ = Component::Normal;

    Ok(ConvertStats {
        page_count: pages.len(),
        image_count: total_images,
        summary_path,
        book_toml_path,
    })
}

/// Build an mdBook directory into static HTML using the embedded `mdbook-driver` crate.
pub fn build_html_book(book_dir: &Path, dest_dir: Option<&Path>) -> Result<PathBuf> {
    let mut md = MDBook::load(book_dir)
        .with_context(|| format!("Failed loading mdBook from {}", book_dir.display()))?;
    let out_dir = if let Some(dest) = dest_dir {
        md.config.build.build_dir = dest.to_path_buf();
        dest.to_path_buf()
    } else {
        book_dir.join(&md.config.build.build_dir)
    };
    md.build()
        .with_context(|| format!("mdBook build failed for {}", book_dir.display()))?;
    Ok(out_dir)
}
