use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use futures::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;
use tracing::info;

use crate::config::JobConfig;
use crate::llama_server::start_or_attach;
use crate::llm_polish::polish_chunks_files;
use crate::mdbook::{build_html_book, convert_chunks};
use crate::model::{ChunksDocument, RawBlock};
use crate::pdf::{inspect_pdf, render_page_image};
use crate::surya::client::SuryaClient;
use crate::surya::parser::parse_page_html;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProgressEvent {
    Started {
        total_pages: usize,
        message: String,
    },
    PageCompleted {
        completed: usize,
        total: usize,
        page_index: usize,
        elapsed_secs: f64,
        cached: bool,
    },
    Stage {
        name: String,
        message: String,
    },
    Finished {
        output_dir: PathBuf,
        page_count: usize,
        image_count: usize,
        elapsed_secs: f64,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSummary {
    pub chunks_file: PathBuf,
    pub output_dir: PathBuf,
    pub pdf_pages_processed: usize,
    pub mdbook_pages: usize,
    pub images_extracted: usize,
    pub llm_headers_changed: usize,
    pub llm_tokens_used: u64,
    pub html_build_dir: Option<PathBuf>,
    pub elapsed_secs: f64,
}

fn emit(tx: &Option<mpsc::UnboundedSender<ProgressEvent>>, ev: ProgressEvent) {
    if let Some(sender) = tx {
        let _ = sender.send(ev);
    }
}

/// Execute the full end-to-end Rust pipeline:
/// PDF render -> concurrent Surya VLM (`llama-server`) -> optional DeepSeek heading polish -> mdBook output.
pub async fn run_full_job(
    cfg: &JobConfig,
    progress: Option<mpsc::UnboundedSender<ProgressEvent>>,
) -> Result<JobSummary> {
    let t0 = Instant::now();
    let pdf_path = fs::canonicalize(&cfg.input_pdf)
        .with_context(|| format!("Input PDF not found: {}", cfg.input_pdf.display()))?;
    let stem = pdf_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("book")
        .to_string();

    let work_dir = cfg.resolved_work_dir();
    let book_work_dir = work_dir.join(&stem);
    let pages_cache_dir = book_work_dir.join("pages_cache");
    fs::create_dir_all(&pages_cache_dir)?;

    let info = inspect_pdf(&pdf_path)?;
    let target_pages: Vec<usize> = match &cfg.page_range {
        Some(list) => list
            .iter()
            .copied()
            .filter(|&p| p < info.page_count)
            .collect(),
        None => (0..info.page_count).collect(),
    };
    if target_pages.is_empty() {
        anyhow::bail!("No valid pages to process in {}", pdf_path.display());
    }

    emit(
        &progress,
        ProgressEvent::Started {
            total_pages: target_pages.len(),
            message: format!(
                "共 {} 页（内嵌文本页 {}/{}），开始 OCR",
                target_pages.len(),
                info.pages_with_text,
                info.page_count
            ),
        },
    );

    let uncached_exists = target_pages
        .iter()
        .any(|&p| !pages_cache_dir.join(format!("page_{p:04}.json")).is_file());

    let server_handle = if uncached_exists {
        emit(
            &progress,
            ProgressEvent::Stage {
                name: "server".into(),
                message: "连接/启动 llama-server...".into(),
            },
        );
        Some(start_or_attach(&cfg.llama).await?)
    } else {
        None
    };

    let client = server_handle
        .as_ref()
        .map(|h| SuryaClient::new(&h.base_url, cfg.llama.request_timeout_secs))
        .transpose()?;

    let parallel = cfg.llama.parallel.max(1);
    let total = target_pages.len();
    let completed = Arc::new(AtomicUsize::new(0));
    let pdf_path_arc = Arc::new(pdf_path.clone());
    let cache_dir_arc = Arc::new(pages_cache_dir.clone());
    let dpi = cfg.render_dpi;
    let progress_ref = progress.clone();

    let results: Vec<Result<(usize, Vec<RawBlock>)>> = stream::iter(target_pages.iter().copied())
        .map(|page_idx| {
            let pdf_p = Arc::clone(&pdf_path_arc);
            let cache_p = Arc::clone(&cache_dir_arc);
            let done = Arc::clone(&completed);
            let cli = client.clone();
            let prog = progress_ref.clone();
            async move {
                let cache_file = cache_p.join(format!("page_{page_idx:04}.json"));
                if cache_file.is_file() {
                    let raw = fs::read_to_string(&cache_file)?;
                    let blocks: Vec<RawBlock> = serde_json::from_str(&raw)?;
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    emit(
                        &prog,
                        ProgressEvent::PageCompleted {
                            completed: n,
                            total,
                            page_index: page_idx,
                            elapsed_secs: t0.elapsed().as_secs_f64(),
                            cached: true,
                        },
                    );
                    return Ok((page_idx, blocks));
                }

                let cli = cli.context("llama-server client missing for uncached page")?;
                let img = tokio::task::spawn_blocking(move || render_page_image(&pdf_p, page_idx, dpi))
                    .await??;
                let html = cli.ocr_page(&img).await?;
                let blocks = tokio::task::spawn_blocking(move || parse_page_html(page_idx, &html, &img))
                    .await?;
                fs::write(&cache_file, serde_json::to_string(&blocks)?)?;

                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                emit(
                    &prog,
                    ProgressEvent::PageCompleted {
                        completed: n,
                        total,
                        page_index: page_idx,
                        elapsed_secs: t0.elapsed().as_secs_f64(),
                        cached: false,
                    },
                );
                Ok((page_idx, blocks))
            }
        })
        .buffer_unordered(parallel)
        .collect()
        .await;

    if let Some(mut handle) = server_handle {
        handle.stop();
    }

    let mut pages_blocks: Vec<(usize, Vec<RawBlock>)> = Vec::with_capacity(results.len());
    for res in results {
        pages_blocks.push(res?);
    }
    pages_blocks.sort_by_key(|(idx, _)| *idx);

    let mut all_blocks = Vec::new();
    let mut toc_entries = Vec::new();
    for (page_idx, blocks) in pages_blocks {
        for b in &blocks {
            if b.block_type == "SectionHeader" {
                let html = b.html.as_deref().unwrap_or("");
                let (lv, title) = crate::model::parse_heading(html, &std::collections::HashMap::new());
                if !title.is_empty() {
                    toc_entries.push(json!({
                        "title": title,
                        "heading_level": lv,
                        "page_id": page_idx,
                        "polygon": b.polygon.clone().unwrap_or(json!([])),
                    }));
                }
            }
        }
        all_blocks.extend(blocks);
    }

    let chunks_file = book_work_dir.join(format!("{stem}.json"));
    let meta_file = book_work_dir.join(format!("{stem}_meta.json"));
    fs::write(
        &chunks_file,
        serde_json::to_string_pretty(&ChunksDocument { blocks: all_blocks })?,
    )?;
    fs::write(
        &meta_file,
        serde_json::to_string_pretty(&json!({
            "table_of_contents": toc_entries,
            "page_stats": [],
            "debug_data_path": null
        }))?,
    )?;

    let mut llm_headers_changed = 0usize;
    let mut llm_tokens_used = 0u64;
    if cfg.llm.enabled {
        emit(
            &progress,
            ProgressEvent::Stage {
                name: "llm_polish".into(),
                message: "正在调用 LLM 校准标题层级...".into(),
            },
        );
        let report = polish_chunks_files(&chunks_file, &cfg.llm).await?;
        llm_headers_changed = report.changed_headers;
        llm_tokens_used = report.tokens_used;
        info!(
            "LLM polish changed {}/{} headings ({} tokens)",
            report.changed_headers, report.total_headers, report.tokens_used
        );
    }

    emit(
        &progress,
        ProgressEvent::Stage {
            name: "convert".into(),
            message: "正在生成 mdBook 工程...".into(),
        },
    );
    let conv_stats = convert_chunks(
        &book_work_dir,
        &cfg.output_dir,
        cfg.title.as_deref(),
        &cfg.authors,
        cfg.repository.as_deref(),
        cfg.depth,
        cfg.html_tables,
    )?;

    let html_build_dir = if cfg.build_html {
        emit(
            &progress,
            ProgressEvent::Stage {
                name: "mdbook_build".into(),
                message: "正在构建 HTML（mdbook-driver）...".into(),
            },
        );
        Some(build_html_book(&cfg.output_dir, cfg.build_dest_dir.as_deref())?)
    } else {
        None
    };

    let elapsed_secs = t0.elapsed().as_secs_f64();
    emit(
        &progress,
        ProgressEvent::Finished {
            output_dir: cfg.output_dir.clone(),
            page_count: conv_stats.page_count,
            image_count: conv_stats.image_count,
            elapsed_secs,
        },
    );

    Ok(JobSummary {
        chunks_file,
        output_dir: cfg.output_dir.clone(),
        pdf_pages_processed: target_pages.len(),
        mdbook_pages: conv_stats.page_count,
        images_extracted: conv_stats.image_count,
        llm_headers_changed,
        llm_tokens_used,
        html_build_dir,
        elapsed_secs,
    })
}
