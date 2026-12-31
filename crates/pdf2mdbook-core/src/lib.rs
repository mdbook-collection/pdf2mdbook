pub mod config;
pub mod hardware;
pub mod llama_server;
pub mod llm_polish;
pub mod markdown;
pub mod mdbook;
pub mod model;
pub mod model_manager;
pub mod outline;
pub mod pdf;
pub mod pipeline;
pub mod surya;

pub use config::{load_dotenv, parse_page_range, GpuBackend, JobConfig, LlamaServerConfig, LlmConfig};
pub use hardware::{probe_hardware, HardwareProfile};
pub use llm_polish::{polish_chunks_files, PolishReport};
pub use mdbook::{build_html_book, convert_chunks, ConvertStats};
pub use pipeline::{run_full_job, JobSummary, ProgressEvent};
