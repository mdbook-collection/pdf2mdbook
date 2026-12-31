use std::collections::HashMap;
use std::io::Cursor;
use std::sync::LazyLock;

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use image::{imageops, DynamicImage, GenericImageView, ImageFormat};
use regex::Regex;
use scraper::{Html, Selector};
use serde_json::{json, Value};

use crate::model::RawBlock;
use crate::surya::prompts::{is_image_label, normalize_block_type};

static SURYA_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<\|([A-Za-z][A-Za-z0-9_-]*)\|><\|(\d+(?:\.\d+)?)\|><\|(\d+(?:\.\d+)?)\|><\|(\d+(?:\.\d+)?)\|><\|(\d+(?:\.\d+)?)\|>").unwrap()
});
static END_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<\|im_end!?\|>|<\|im_end!>|<\|endoftext\|>").unwrap());

/// Parse normalized `"x0 y0 x1 y1"` (0..=1000) bbox string.
pub fn parse_bbox(raw: &str) -> [f64; 4] {
    let nums: Vec<f64> = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if nums.len() == 4 {
        [
            nums[0].clamp(0.0, 1000.0),
            nums[1].clamp(0.0, 1000.0),
            nums[2].clamp(0.0, 1000.0),
            nums[3].clamp(0.0, 1000.0),
        ]
    } else {
        [0.0, 0.0, 1000.0, 1000.0]
    }
}

fn bbox_polygon(b: [f64; 4]) -> Value {
    json!([
        [b[0], b[1]],
        [b[2], b[1]],
        [b[2], b[3]],
        [b[0], b[3]]
    ])
}

fn crop_to_jpeg_base64(page_img: &DynamicImage, bbox: [f64; 4]) -> Option<String> {
    let (w, h) = page_img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let x0 = ((bbox[0] / 1000.0) * w as f64)
        .floor()
        .clamp(0.0, (w - 1) as f64) as u32;
    let y0 = ((bbox[1] / 1000.0) * h as f64)
        .floor()
        .clamp(0.0, (h - 1) as f64) as u32;
    let x1 = ((bbox[2] / 1000.0) * w as f64)
        .ceil()
        .clamp((x0 + 1) as f64, w as f64) as u32;
    let y1 = ((bbox[3] / 1000.0) * h as f64)
        .ceil()
        .clamp((y0 + 1) as f64, h as f64) as u32;
    let cw = x1.saturating_sub(x0);
    let ch = y1.saturating_sub(y0);
    if cw < 4 || ch < 4 {
        return None;
    }
    let cropped = imageops::crop_imm(page_img, x0, y0, cw, ch).to_image();
    let rgb = DynamicImage::ImageRgba8(cropped).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    rgb.write_to(&mut buf, ImageFormat::Jpeg).ok()?;
    Some(BASE64_STD.encode(buf.into_inner()))
}

fn strip_code_fences_and_end(raw: &str) -> String {
    let without_end = END_MARKER_RE.replace_all(raw, "");
    let trimmed = without_end.trim();
    if let Some(rest) = trimmed.strip_prefix("```html") {
        rest.trim_end_matches("```").trim().to_string()
    } else if let Some(rest) = trimmed.strip_prefix("```") {
        rest.trim_end_matches("```").trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn build_block(
    page_index: usize,
    counter: usize,
    label: &str,
    bbox: [f64; 4],
    inner_html: &str,
    page_img: &DynamicImage,
) -> RawBlock {
    let block_type = normalize_block_type(label);
    let id = format!("/page/{page_index}/{block_type}/{counter}");
    let mut images = HashMap::new();
    let html = if is_image_label(label) || is_image_label(&block_type) {
        if let Some(b64) = crop_to_jpeg_base64(page_img, bbox) {
            images.insert(id.clone(), b64);
            format!("<p><img src='{id}'></p>")
        } else {
            String::new()
        }
    } else {
        inner_html.trim().to_string()
    };

    RawBlock {
        id,
        block_type,
        html: Some(html),
        page: Some(json!(page_index)),
        polygon: Some(bbox_polygon(bbox)),
        bbox: Some(bbox.to_vec()),
        section_hierarchy: Some(json!({})),
        images: Some(images),
    }
}

fn parse_surya_tokens(page_index: usize, cleaned: &str, page_img: &DynamicImage) -> Vec<RawBlock> {
    let matches: Vec<_> = SURYA_TOKEN_RE.captures_iter(cleaned).collect();
    if matches.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(matches.len());
    for (idx, caps) in matches.iter().enumerate() {
        let full = caps.get(0).unwrap();
        let content_start = full.end();
        let content_end = matches
            .get(idx + 1)
            .map(|next| next.get(0).unwrap().start())
            .unwrap_or(cleaned.len());
        let label = &caps[1];
        let bbox = [
            caps[2].parse::<f64>().unwrap_or(0.0).clamp(0.0, 1000.0),
            caps[3].parse::<f64>().unwrap_or(0.0).clamp(0.0, 1000.0),
            caps[4].parse::<f64>().unwrap_or(1000.0).clamp(0.0, 1000.0),
            caps[5].parse::<f64>().unwrap_or(1000.0).clamp(0.0, 1000.0),
        ];
        let inner = cleaned[content_start..content_end].trim();
        out.push(build_block(page_index, idx, label, bbox, inner, page_img));
    }
    out
}

/// Convert a Surya VLM HTML page response (either `<|Label|><|x0|><|y0|><|x1|><|y1|>...`
/// or `<div data-label data-bbox>...</div>`) into Marker-compatible `RawBlock` entries,
/// cropping images from `page_img`.
pub fn parse_page_html(page_index: usize, raw_html: &str, page_img: &DynamicImage) -> Vec<RawBlock> {
    let cleaned = strip_code_fences_and_end(raw_html);

    // Primary format emitted by surya-ocr-2.5.gguf over llama-server.
    let token_blocks = parse_surya_tokens(page_index, &cleaned, page_img);
    if !token_blocks.is_empty() {
        return token_blocks;
    }

    // Secondary format: `<div data-label data-bbox="x0 y0 x1 y1">...</div>`.
    let doc = Html::parse_fragment(&cleaned);
    let sel = Selector::parse("div[data-label]").unwrap();
    let mut out = Vec::new();
    for (idx, el) in doc.select(&sel).enumerate() {
        let label = el.value().attr("data-label").unwrap_or("Text");
        let bbox_str = el.value().attr("data-bbox").unwrap_or("0 0 1000 1000");
        let bbox = parse_bbox(bbox_str);
        let inner = el.inner_html();
        out.push(build_block(page_index, idx, label, bbox, &inner, page_img));
    }

    if out.is_empty() && !cleaned.is_empty() {
        out.push(build_block(
            page_index,
            0,
            "Text",
            [0.0, 0.0, 1000.0, 1000.0],
            &cleaned,
            page_img,
        ));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_surya_25_special_token_stream() {
        let img = DynamicImage::new_rgb8(1000, 1000);
        let raw = "<|Section-Header|><|358|><|282|><|634|><|348|><h1>第1章</h1><|Image|><|403|><|145|><|570|><|260|><img alt=\"g\"/><|Text|><|10|><|20|><|900|><|100|><p>正文</p><|im_end!>";
        let blocks = parse_page_html(12, raw, &img);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].block_type, "SectionHeader");
        assert_eq!(blocks[0].html.as_deref(), Some("<h1>第1章</h1>"));
        assert_eq!(blocks[1].block_type, "Picture");
        assert_eq!(blocks[1].images.as_ref().unwrap().len(), 1);
        assert_eq!(blocks[2].block_type, "Text");
        assert_eq!(blocks[2].html.as_deref(), Some("<p>正文</p>"));
    }
}
