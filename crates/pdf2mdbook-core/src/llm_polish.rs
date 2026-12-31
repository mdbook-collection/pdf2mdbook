use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::info;

use crate::config::LlmConfig;
use crate::model::{metadata_path, strip_utf8_bom};

static HEADING_LEVEL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<h([1-6])\b").unwrap());
static OPEN_CLOSE_H_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<(/?)h[1-6]\b").unwrap());
static TAG_STRIP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static TITLE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\s*_`\\<>]+").unwrap());

/// Exact prompt contract from Marker's `LLMSectionHeaderProcessor.page_prompt`.
pub const SECTION_HEADER_PROMPT_TEMPLATE: &str = r#"You're a text correction expert specializing in accurately analyzing complex PDF documents. You will be given a list of all of the section headers from a document, along with their page number and approximate dimensions.  The headers will be formatted like below, and will be presented in order.

```json
[
    {
        "bbox": [x1, y1, x2, y2],
        "width": x2 - x1,
        "height": y2 - y1,
        "page": 0,
        "id": "/page/0/SectionHeader/1",
        "html": "<h1>Introduction</h1>",
    }, ...
]
```

Bboxes have been normalized to 0-1000.

Your goal is to make sure that the section headers have the correct levels (h1, h2, h3, h4, h5, or h6).  If a section header does not have the right level, edit the html to fix it.

Guidelines:
- Edit the blocks to ensure that the section headers have the correct levels.
- Only edit the h1, h2, h3, h4, h5, and h6 tags.  Do not change any other tags or content in the headers.
- Only output the headers that changed (if nothing changed, output nothing).
- Every header you output needs to have one and only one level tag (h1, h2, h3, h4, h5, or h6).

**Instructions:**
1. Carefully examine the provided section headers and JSON.
2. Identify any changes you'll need to make, and write a short analysis.
3. Output "no_corrections", or "corrections_needed", depending on whether you need to make changes.
4. If corrections are needed, output any blocks that need updates.  Only output the block ids and html, like this:
        ```json
        [
            {
                "id": "/page/0/SectionHeader/1",
                "html": "<h2>Introduction</h2>"
            },
            ...
        ]
        ```

**Example:**
Input:
Section Headers
```json
[
    {
        "bbox": [x1, y1, x2, y2],
        "id": "/page/0/SectionHeader/1",
        "page": 0,
        "html": "1 Vector Operations",
    },
    {
        "bbox": [x1, y1, x2, y2],
        "id": "/page/0/SectionHeader/2",
        "page": 0,
        "html": "1.1 Vector Addition",
    },
]
```
Output:
Analysis: The first section header is missing the h1 tag, and the second section header is missing the h2 tag.
```json
[
    {
        "id": "/page/0/SectionHeader/1",
        "html": "<h1>1 Vector Operations</h1>"
    },
    {
        "id": "/page/0/SectionHeader/2",
        "html": "<h2>1.1 Vector Addition</h2>"
    }
]
```

**Input:**
Section Headers
```json
{{section_header_json}}
```
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderPayloadItem {
    pub bbox: [f64; 4],
    pub width: f64,
    pub height: f64,
    pub page: String,
    pub id: String,
    pub html: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockCorrection {
    pub id: String,
    pub html: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionHeaderResponse {
    pub analysis: String,
    pub correction_type: String,
    pub blocks: Vec<BlockCorrection>,
}

#[derive(Debug, Clone)]
pub struct PolishReport {
    pub total_headers: usize,
    pub changed_headers: usize,
    pub tokens_used: u64,
    pub analysis: String,
    pub correction_type: String,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn extract_page_str(id: &str) -> String {
    id.split('/').nth(2).unwrap_or("0").to_string()
}

fn extract_level(html: &str) -> Option<u8> {
    HEADING_LEVEL_RE
        .captures(html)
        .and_then(|c| c[1].parse::<u8>().ok())
}

fn rewrite_h_level(html: &str, level: u8) -> String {
    OPEN_CLOSE_H_RE
        .replace_all(html, |caps: &regex::Captures| {
            format!("<{}h{level}", &caps[1])
        })
        .into_owned()
}

fn title_key(text: &str) -> String {
    TITLE_KEY_RE.replace_all(text, "").to_lowercase()
}

fn section_header_json_schema() -> Value {
    json!({
        "type": "json_schema",
        "json_schema": {
            "name": "SectionHeaderSchema",
            "strict": true,
            "schema": {
                "type": "object",
                "properties": {
                    "analysis": { "type": "string" },
                    "correction_type": { "type": "string" },
                    "blocks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "html": { "type": "string" }
                            },
                            "required": ["id", "html"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["analysis", "correction_type", "blocks"],
                "additionalProperties": false
            }
        }
    })
}

fn chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/chat/completions")
    }
}

/// Polish `SectionHeader` heading levels using an OpenAI-compatible LLM (e.g. DeepSeek).
/// Sends UTF-8 JSON directly (avoiding Python's `ensure_ascii=True` bloat).
pub async fn polish_section_headers(
    items: Vec<HeaderPayloadItem>,
    cfg: &LlmConfig,
) -> Result<(Vec<BlockCorrection>, SectionHeaderResponse, u64)> {
    let api_key = cfg
        .resolve_api_key()
        .context("LLM enabled, but OPENAI_API_KEY is not set in environment or config.")?;
    let base_url = cfg.resolve_base_url();
    let model = cfg.resolve_model();
    let url = chat_completions_url(&base_url);

    let json_utf8 = serde_json::to_string(&items)?;
    let prompt = SECTION_HEADER_PROMPT_TEMPLATE.replace("{{section_header_json}}", &json_utf8);

    let body = json!({
        "model": model,
        "messages": [
            { "role": "user", "content": prompt }
        ],
        "response_format": section_header_json_schema(),
        "temperature": 0.0
    });

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(cfg.timeout_secs.max(10)))
        .build()?;

    let mut last_err = None;
    let total_attempts = cfg.max_retries + 1;
    for attempt in 1..=total_attempts {
        info!(
            "Sending {} section headers ({} chars UTF-8) to {} (model={}, attempt {}/{})",
            items.len(),
            json_utf8.len(),
            url,
            model,
            attempt,
            total_attempts
        );
        match client
            .post(&url)
            .bearer_auth(&api_key)
            .json(&body)
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    last_err = Some(anyhow::anyhow!("LLM HTTP {status}: {text}"));
                } else {
                    let parsed: Value = serde_json::from_str(&text)
                        .with_context(|| format!("Invalid JSON envelope from LLM: {text}"))?;
                    let tokens = parsed
                        .pointer("/usage/total_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let content = parsed
                        .pointer("/choices/0/message/content")
                        .and_then(Value::as_str)
                        .with_context(|| format!("Missing choices[0].message.content in {text}"))?;
                    let result: SectionHeaderResponse = serde_json::from_str(content)
                        .with_context(|| format!("Invalid structured response content: {content}"))?;
                    let updates = if result.correction_type == "no_corrections" {
                        Vec::new()
                    } else {
                        result.blocks.clone()
                    };
                    return Ok((updates, result, tokens));
                }
            }
            Err(err) => {
                last_err = Some(anyhow::Error::from(err));
            }
        }
        if attempt < total_attempts {
            tokio::time::sleep(Duration::from_secs((attempt * 3) as u64)).await;
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("LLM request failed")))
}

/// Apply LLM heading-level corrections directly to a Marker-compatible chunks JSON + `_meta.json`.
pub async fn polish_chunks_files(chunks_file: &Path, cfg: &LlmConfig) -> Result<PolishReport> {
    let raw_chunks = fs::read_to_string(chunks_file)
        .with_context(|| format!("Failed reading {}", chunks_file.display()))?;
    let mut data: Value = serde_json::from_str(strip_utf8_bom(&raw_chunks))?;

    let blocks = data
        .get_mut("blocks")
        .and_then(Value::as_array_mut)
        .context("Chunks JSON missing 'blocks' array")?;

    let mut items = Vec::new();
    let mut header_indices = Vec::new();
    for (idx, b) in blocks.iter().enumerate() {
        if b.get("block_type").and_then(Value::as_str) != Some("SectionHeader") {
            continue;
        }
        let id = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let html = b.get("html").and_then(Value::as_str).unwrap_or("").to_string();
        let bbox_vec = b.get("bbox").and_then(Value::as_array);
        let bbox = match bbox_vec {
            Some(v) if v.len() == 4 => [
                round1(v[0].as_f64().unwrap_or(0.0)),
                round1(v[1].as_f64().unwrap_or(0.0)),
                round1(v[2].as_f64().unwrap_or(0.0)),
                round1(v[3].as_f64().unwrap_or(0.0)),
            ],
            _ => [0.0; 4],
        };
        items.push(HeaderPayloadItem {
            bbox,
            width: round1(bbox[2] - bbox[0]),
            height: round1(bbox[3] - bbox[1]),
            page: extract_page_str(&id),
            id,
            html,
        });
        header_indices.push(idx);
    }

    if items.is_empty() {
        return Ok(PolishReport {
            total_headers: 0,
            changed_headers: 0,
            tokens_used: 0,
            analysis: "No section headers found.".to_string(),
            correction_type: "no_corrections".to_string(),
        });
    }

    let (updates, full_resp, tokens_used) = polish_section_headers(items, cfg).await?;
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    for &idx in &header_indices {
        if let Some(id) = blocks[idx].get("id").and_then(Value::as_str) {
            idx_by_id.insert(id.to_string(), idx);
        }
    }

    let mut changed_levels: HashMap<String, u8> = HashMap::new();
    for upd in &updates {
        let id = upd.id.trim();
        let Some(&idx) = idx_by_id.get(id) else {
            continue;
        };
        let old_html = blocks[idx]
            .get("html")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let old_lv = extract_level(&old_html);
        let new_lv = extract_level(&upd.html);
        if let Some(lv) = new_lv {
            if Some(lv) != old_lv {
                let updated_html = rewrite_h_level(&old_html, lv);
                blocks[idx]["html"] = Value::String(updated_html);
                changed_levels.insert(id.to_string(), lv);
            }
        }
    }

    // Snapshot header ids + html before ending mutable borrow on `data`.
    let header_snapshots: Vec<(String, String)> = header_indices
        .iter()
        .map(|&bidx| {
            let id = blocks[bidx]
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let html = blocks[bidx]
                .get("html")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (id, html)
        })
        .collect();

    // Persist updated chunks JSON
    fs::write(chunks_file, serde_json::to_string_pretty(&data)?)?;

    // Sync companion `_meta.json` if present
    let meta_file = metadata_path(chunks_file);
    if meta_file.is_file() && !changed_levels.is_empty() {
        let raw_meta = fs::read_to_string(&meta_file)?;
        let mut meta: Value = serde_json::from_str(strip_utf8_bom(&raw_meta))?;
        if let Some(toc) = meta.get_mut("table_of_contents").and_then(Value::as_array_mut) {
            if toc.len() == header_snapshots.len() {
                for (toc_item, (id, _)) in toc.iter_mut().zip(header_snapshots.iter()) {
                    if let Some(&lv) = changed_levels.get(id) {
                        toc_item["heading_level"] = json!(lv);
                    }
                }
            } else {
                let mut lookup: HashMap<(usize, String), u8> = HashMap::new();
                for (id, html) in &header_snapshots {
                    if let Some(&lv) = changed_levels.get(id) {
                        let pg: usize = extract_page_str(id).parse().unwrap_or(0);
                        let key = title_key(&TAG_STRIP_RE.replace_all(html, ""));
                        lookup.insert((pg, key), lv);
                    }
                }
                for toc_item in toc.iter_mut() {
                    let pg = toc_item.get("page_id").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let title = toc_item.get("title").and_then(Value::as_str).unwrap_or("");
                    if let Some(&lv) = lookup.get(&(pg, title_key(title))) {
                        toc_item["heading_level"] = json!(lv);
                    }
                }
            }
            fs::write(&meta_file, serde_json::to_string_pretty(&meta)?)?;
        }
    }

    Ok(PolishReport {
        total_headers: header_indices.len(),
        changed_headers: changed_levels.len(),
        tokens_used,
        analysis: full_resp.analysis,
        correction_type: full_resp.correction_type,
    })
}
