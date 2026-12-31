use std::path::PathBuf;

use anyhow::Result;
use pdf2mdbook_core::{
    build_html_book, convert_chunks, load_dotenv, parse_page_range, polish_chunks_files,
    probe_hardware, run_full_job, JobConfig, ProgressEvent,
};
use tokio::sync::mpsc;

use crate::frb_generated::StreamSink;

/// Initialize tracing/dotenv defaults once from Flutter startup.
#[flutter_rust_bridge::frb(sync)]
pub fn init_app() {
    load_dotenv(None);
}

/// Detect local GPU, VRAM, llama.cpp binaries, and recommended concurrency settings.
/// Returns a JSON-encoded `HardwareProfile`.
pub fn api_probe_hardware_json() -> Result<String> {
    load_dotenv(None);
    let profile = probe_hardware();
    Ok(serde_json::to_string(&profile)?)
}

/// Convert an existing Marker-compatible chunks directory into an mdBook project.
/// Returns JSON summary `{ page_count, image_count, html_build_dir }`.
pub fn api_convert_chunks(
    input_path: String,
    output_dir: String,
    title: Option<String>,
    depth: u32,
    html_tables: bool,
    build_html: bool,
) -> Result<String> {
    let out = PathBuf::from(&output_dir);
    let stats = convert_chunks(
        &PathBuf::from(input_path),
        &out,
        title.as_deref().filter(|s| !s.trim().is_empty()),
        &[],
        None,
        depth.max(1) as usize,
        html_tables,
    )?;
    let html_dir = if build_html {
        Some(build_html_book(&out, None)?.to_string_lossy().to_string())
    } else {
        None
    };
    Ok(serde_json::to_string(&serde_json::json!({
        "page_count": stats.page_count,
        "image_count": stats.image_count,
        "summary_path": stats.summary_path.to_string_lossy(),
        "html_build_dir": html_dir,
    }))?)
}

/// Run standalone LLM heading-level polish on an existing chunks JSON file.
/// Returns JSON summary report.
pub async fn api_polish_chunks(
    chunks_file: String,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    timeout_secs: u64,
) -> Result<String> {
    load_dotenv(None);
    let mut cfg = JobConfig::default().llm;
    cfg.enabled = true;
    cfg.timeout_secs = timeout_secs.max(30);
    if let Some(u) = base_url.filter(|s| !s.trim().is_empty()) {
        cfg.base_url = u;
    }
    if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
        cfg.model = m;
    }
    if let Some(k) = api_key.filter(|s| !s.trim().is_empty()) {
        cfg.api_key = Some(k);
    }
    let report = polish_chunks_files(&PathBuf::from(chunks_file), &cfg).await?;
    Ok(serde_json::to_string(&serde_json::json!({
        "total_headers": report.total_headers,
        "changed_headers": report.changed_headers,
        "tokens_used": report.tokens_used,
        "correction_type": report.correction_type,
        "analysis": report.analysis,
    }))?)
}

/// Run the full pure-Rust PDF -> Surya VLM -> optional LLM polish -> mdBook pipeline,
/// streaming JSON-encoded `ProgressEvent` items and ending with a `Summary` JSON event.
#[allow(clippy::too_many_arguments)]
pub async fn api_run_job_stream(
    sink: StreamSink<String>,
    input_pdf: String,
    output_dir: String,
    title: Option<String>,
    depth: u32,
    html_tables: bool,
    build_html: bool,
    page_range: Option<String>,
    llama_url: Option<String>,
    parallel: u32,
    use_q8_quant: bool,
    use_llm: bool,
    llm_base_url: Option<String>,
    llm_model: Option<String>,
    llm_api_key: Option<String>,
    llm_timeout_secs: u64,
) -> Result<()> {
    load_dotenv(None);
    let mut cfg = JobConfig::default();
    cfg.input_pdf = PathBuf::from(input_pdf);
    cfg.output_dir = PathBuf::from(output_dir);
    cfg.title = title.filter(|s| !s.trim().is_empty());
    cfg.depth = depth.max(1) as usize;
    cfg.html_tables = html_tables;
    cfg.build_html = build_html;
    if let Some(spec) = page_range.filter(|s| !s.trim().is_empty()) {
        cfg.page_range = Some(parse_page_range(&spec)?);
    }
    cfg.llama.external_url = llama_url.filter(|s| !s.trim().is_empty());
    cfg.llama.parallel = parallel.max(1) as usize;
    cfg.llama.use_q8_quant = use_q8_quant;
    cfg.llm.enabled = use_llm;
    cfg.llm.timeout_secs = llm_timeout_secs.max(30);
    if let Some(u) = llm_base_url.filter(|s| !s.trim().is_empty()) {
        cfg.llm.base_url = u;
    }
    if let Some(m) = llm_model.filter(|s| !s.trim().is_empty()) {
        cfg.llm.model = m;
    }
    if let Some(k) = llm_api_key.filter(|s| !s.trim().is_empty()) {
        cfg.llm.api_key = Some(k);
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<ProgressEvent>();
    let sink_clone = sink.clone();
    let forwarder = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let Ok(json_str) = serde_json::to_string(&ev) {
                let _ = sink_clone.add(json_str);
            }
        }
    });

    let res = run_full_job(&cfg, Some(tx)).await;
    let _ = forwarder.await;

    match res {
        Ok(summary) => {
            let payload = serde_json::json!({
                "Summary": summary
            });
            let _ = sink.add(serde_json::to_string(&payload)?);
            Ok(())
        }
        Err(err) => {
            let _ = sink.add(
                serde_json::to_string(&ProgressEvent::Error {
                    message: format!("{err:#}"),
                })
                .unwrap_or_default(),
            );
            Err(err)
        }
    }
}
