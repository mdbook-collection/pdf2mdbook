use std::io::Cursor;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use image::{imageops::FilterType, DynamicImage, GenericImageView, ImageFormat};
use serde_json::{json, Value};

use crate::surya::prompts::{HIGH_ACCURACY_BBOX_PROMPT, SURYA_MODEL_ALIAS};

/// Keep dimensions bounded so vision tokens stay within llama-server slot budget.
fn scale_to_fit(img: &DynamicImage, max_side: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w <= max_side && h <= max_side {
        return img.clone();
    }
    let ratio = (max_side as f64) / (w.max(h) as f64);
    let nw = ((w as f64) * ratio).round().max(1.0) as u32;
    let nh = ((h as f64) * ratio).round().max(1.0) as u32;
    img.resize_exact(nw, nh, FilterType::Lanczos3)
}

fn encode_png_base64(img: &DynamicImage) -> Result<String> {
    let scaled = scale_to_fit(img, 2048);
    let mut buf = Cursor::new(Vec::new());
    scaled.write_to(&mut buf, ImageFormat::Png)?;
    Ok(BASE64_STD.encode(buf.into_inner()))
}

#[derive(Clone)]
pub struct SuryaClient {
    http: reqwest::Client,
    openai_base_url: String,
    model_name: String,
    max_tokens: u32,
}

impl SuryaClient {
    pub fn new(base_url: &str, timeout_secs: u64) -> Result<Self> {
        let trimmed = base_url.trim_end_matches('/');
        let openai_base_url = if trimmed.ends_with("/v1") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/v1")
        };
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs.max(30)))
            .build()?;
        Ok(Self {
            http,
            openai_base_url,
            model_name: SURYA_MODEL_ALIAS.to_string(),
            max_tokens: 8192,
        })
    }

    /// Run full-page OCR returning `<div data-label data-bbox>...</div>` HTML.
    pub async fn ocr_page(&self, img: &DynamicImage) -> Result<String> {
        let b64 = encode_png_base64(img)?;
        let url = format!("{}/chat/completions", self.openai_base_url);
        let body = json!({
            "model": self.model_name,
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "image_url",
                            "image_url": {
                                "url": format!("data:image/png;base64,{b64}")
                            }
                        },
                        {
                            "type": "text",
                            "text": HIGH_ACCURACY_BBOX_PROMPT
                        }
                    ]
                }
            ],
            "temperature": 0.0,
            "max_tokens": self.max_tokens
        });

        let mut last_err = None;
        for attempt in 1..=2 {
            match self.http.post(&url).json(&body).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if !status.is_success() {
                        last_err = Some(anyhow::anyhow!("Surya server HTTP {status}: {text}"));
                    } else {
                        let parsed: Value = serde_json::from_str(&text)
                            .with_context(|| format!("Invalid JSON from llama-server: {text}"))?;
                        let content = parsed
                            .pointer("/choices/0/message/content")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        return Ok(content);
                    }
                }
                Err(e) => {
                    last_err = Some(anyhow::Error::from(e));
                }
            }
            if attempt < 2 {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Surya OCR failed")))
    }
}
