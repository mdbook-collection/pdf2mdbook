use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackend {
    Vulkan,
    Cuda,
    Metal,
    Cpu,
}

impl Default for GpuBackend {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Metal
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::Vulkan
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout_secs: u64,
    pub max_retries: usize,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-flash".to_string(),
            api_key: None,
            timeout_secs: 300,
            max_retries: 2,
        }
    }
}

impl LlmConfig {
    pub fn resolve_api_key(&self) -> Option<String> {
        self.api_key
            .clone()
            .filter(|k| !k.trim().is_empty())
            .or_else(|| std::env::var("OPENAI_API_KEY").ok().filter(|k| !k.trim().is_empty()))
    }

    pub fn resolve_base_url(&self) -> String {
        if let Ok(url) = std::env::var("OPENAI_BASE_URL") {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                return trimmed.trim_end_matches('/').to_string();
            }
        }
        self.base_url.trim_end_matches('/').to_string()
    }

    pub fn resolve_model(&self) -> String {
        if let Ok(model) = std::env::var("OPENAI_MODEL") {
            let trimmed = model.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        self.model.clone()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlamaServerConfig {
    /// If set, attach to an already-running OpenAI-compatible llama-server instead of spawning.
    pub external_url: Option<String>,
    pub binary_path: Option<PathBuf>,
    pub cli_binary_path: Option<PathBuf>,
    pub model_path: Option<PathBuf>,
    pub mmproj_path: Option<PathBuf>,
    pub hf_endpoint: String,
    pub use_q8_quant: bool,
    pub gpu_backend: GpuBackend,
    pub n_gpu_layers: i32,
    pub parallel: usize,
    pub ctx_per_slot: usize,
    pub ctx_size: Option<usize>,
    pub host: String,
    pub port: Option<u16>,
    pub startup_timeout_secs: u64,
    pub request_timeout_secs: u64,
}

impl Default for LlamaServerConfig {
    fn default() -> Self {
        Self {
            external_url: std::env::var("SURYA_INFERENCE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            binary_path: std::env::var("LLAMA_CPP_BINARY").ok().map(PathBuf::from),
            cli_binary_path: None,
            model_path: std::env::var("SURYA_GGUF_LOCAL_MODEL_PATH")
                .ok()
                .map(PathBuf::from),
            mmproj_path: std::env::var("SURYA_GGUF_LOCAL_MMPROJ_PATH")
                .ok()
                .map(PathBuf::from),
            hf_endpoint: std::env::var("HF_ENDPOINT")
                .unwrap_or_else(|_| "https://huggingface.co".to_string()),
            use_q8_quant: false,
            gpu_backend: GpuBackend::default(),
            n_gpu_layers: 99,
            parallel: std::env::var("SURYA_INFERENCE_PARALLEL")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6),
            ctx_per_slot: 12_288,
            ctx_size: std::env::var("SURYA_INFERENCE_CTX_SIZE")
                .ok()
                .and_then(|v| v.parse().ok()),
            host: "127.0.0.1".to_string(),
            port: None,
            startup_timeout_secs: 600,
            request_timeout_secs: 600,
        }
    }
}

impl LlamaServerConfig {
    pub fn effective_ctx_size(&self) -> usize {
        self.ctx_size
            .unwrap_or_else(|| (self.parallel.max(1) * self.ctx_per_slot).max(16_384))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct JobConfig {
    pub input_pdf: PathBuf,
    pub output_dir: PathBuf,
    pub work_dir: Option<PathBuf>,
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub repository: Option<String>,
    pub depth: usize,
    pub html_tables: bool,
    pub render_dpi: u16,
    /// Optional 0-indexed inclusive page list; None means all pages.
    pub page_range: Option<Vec<usize>>,
    /// If true, run `mdbook_driver::MDBook::build()` after generating sources.
    pub build_html: bool,
    pub build_dest_dir: Option<PathBuf>,
    pub llm: LlmConfig,
    pub llama: LlamaServerConfig,
}

impl Default for JobConfig {
    fn default() -> Self {
        Self {
            input_pdf: PathBuf::new(),
            output_dir: PathBuf::from("output"),
            work_dir: None,
            title: None,
            authors: Vec::new(),
            repository: None,
            depth: 2,
            html_tables: false,
            render_dpi: 192,
            page_range: None,
            build_html: false,
            build_dest_dir: None,
            llm: LlmConfig::default(),
            llama: LlamaServerConfig::default(),
        }
    }
}

impl JobConfig {
    pub fn resolved_work_dir(&self) -> PathBuf {
        if let Some(dir) = &self.work_dir {
            return dir.clone();
        }
        let parent = self.output_dir.parent().unwrap_or_else(|| Path::new("."));
        let name = self
            .output_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("output");
        parent.join(format!(".{name}-extracted"))
    }
}

/// Load a `.env` file if present without overriding existing process env vars.
pub fn load_dotenv(path: Option<&Path>) {
    match path {
        Some(p) if p.is_file() => {
            let _ = dotenvy::from_path(p);
        }
        None => {
            let _ = dotenvy::dotenv();
        }
        _ => {}
    }
}

/// Parse a Marker-style page range string like `"0,5-10,20"` (0-indexed inclusive).
pub fn parse_page_range(spec: &str) -> anyhow::Result<Vec<usize>> {
    let mut pages = Vec::new();
    for part in spec.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = trimmed.split_once('-') {
            let start: usize = start_s.trim().parse()?;
            let end: usize = end_s.trim().parse()?;
            if end < start {
                anyhow::bail!("Invalid page range segment '{trimmed}': end < start");
            }
            pages.extend(start..=end);
        } else {
            pages.push(trimmed.parse()?);
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}
