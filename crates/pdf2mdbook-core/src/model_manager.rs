use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use futures::StreamExt;
use tracing::info;
use walkdir::WalkDir;

use crate::config::LlamaServerConfig;

pub const SURYA_GGUF_REPO: &str = "datalab-to/surya-ocr-2.5-gguf";
pub const SURYA_MODEL_BF16: &str = "surya-2.5.gguf";
pub const SURYA_MODEL_Q8: &str = "surya-2.5-Q8_0.gguf";
pub const SURYA_MMPROJ_FILE: &str = "surya-2.5-mmproj.gguf";

pub struct ModelFiles {
    pub model_path: PathBuf,
    pub mmproj_path: PathBuf,
}

pub fn default_models_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("pdf2mdbook").join("models");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache").join("pdf2mdbook").join("models");
    }
    PathBuf::from("models")
}

/// Reuse existing Hugging Face hub snapshot cache if the file is already downloaded.
pub fn find_in_hf_cache(filename: &str) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    let repo_dir = home
        .join(".cache")
        .join("huggingface")
        .join("hub")
        .join("models--datalab-to--surya-ocr-2.5-gguf")
        .join("snapshots");
    if !repo_dir.is_dir() {
        return None;
    }
    for entry in WalkDir::new(repo_dir).max_depth(3).into_iter().filter_map(Result::ok) {
        let p = entry.path();
        if p.file_name().and_then(|s| s.to_str()) == Some(filename) {
            if let Ok(meta) = fs::metadata(p) {
                if meta.len() > 10_000_000 {
                    return Some(p.to_path_buf());
                }
            }
        }
    }
    None
}

async fn download_with_resume(
    url: &str,
    dest: &Path,
    on_progress: &mut Option<&mut (dyn FnMut(u64, Option<u64>) + Send)>,
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = dest.with_extension("part");
    let existing = fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);

    let client = reqwest::Client::new();
    let mut req = client.get(url);
    if existing > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    let resp = req
        .send()
        .await
        .with_context(|| format!("Failed downloading {url}"))?;
    if !resp.status().is_success() && resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        anyhow::bail!("Download failed with HTTP {} for {url}", resp.status());
    }
    let resume = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    let total = resp
        .content_length()
        .map(|len| if resume { len + existing } else { len });

    let mut file = if resume {
        OpenOptions::new().append(true).open(&partial)?
    } else {
        fs::File::create(&partial)?
    };
    let mut downloaded = if resume { existing } else { 0 };
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        file.write_all(&bytes)?;
        downloaded += bytes.len() as u64;
        if let Some(cb) = on_progress.as_deref_mut() {
            cb(downloaded, total);
        }
    }
    file.flush()?;
    drop(file);
    fs::rename(&partial, dest)?;
    Ok(())
}

/// Ensure Surya GGUF model + mmproj files are available locally.
pub async fn ensure_models(
    cfg: &LlamaServerConfig,
    mut on_progress: Option<&mut (dyn FnMut(u64, Option<u64>) + Send)>,
) -> Result<ModelFiles> {
    let model_filename = if cfg.use_q8_quant {
        SURYA_MODEL_Q8
    } else {
        SURYA_MODEL_BF16
    };
    let base_endpoint = cfg.hf_endpoint.trim_end_matches('/');
    let models_dir = default_models_dir();

    let model_path = if let Some(ref p) = cfg.model_path {
        p.clone()
    } else if let Some(cached) = find_in_hf_cache(model_filename) {
        info!("Reusing cached model: {}", cached.display());
        cached
    } else {
        let local = models_dir.join(model_filename);
        if !local.is_file() {
            let url = format!("{base_endpoint}/{SURYA_GGUF_REPO}/resolve/main/{model_filename}");
            info!("Downloading {model_filename} from {url}");
            download_with_resume(&url, &local, &mut on_progress).await?;
        }
        local
    };

    let mmproj_path = if let Some(ref p) = cfg.mmproj_path {
        p.clone()
    } else if let Some(cached) = find_in_hf_cache(SURYA_MMPROJ_FILE) {
        info!("Reusing cached mmproj: {}", cached.display());
        cached
    } else {
        let local = models_dir.join(SURYA_MMPROJ_FILE);
        if !local.is_file() {
            let url =
                format!("{base_endpoint}/{SURYA_GGUF_REPO}/resolve/main/{SURYA_MMPROJ_FILE}");
            info!("Downloading {SURYA_MMPROJ_FILE} from {url}");
            download_with_resume(&url, &local, &mut on_progress).await?;
        }
        local
    };

    Ok(ModelFiles {
        model_path,
        mmproj_path,
    })
}
