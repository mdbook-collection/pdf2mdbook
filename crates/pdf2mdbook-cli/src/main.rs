use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};
use pdf2mdbook_core::{
    build_html_book, convert_chunks, load_dotenv, parse_page_range, polish_chunks_files,
    probe_hardware, run_full_job, JobConfig,
};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "pdf2mdbook", about = "Convert PDF books to mdBook (Rust core)")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Detect GPU, VRAM, llama.cpp availability, and recommended concurrency settings.
    Probe,
    /// Convert existing Marker-compatible chunks JSON directory into an mdBook project.
    Convert {
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long)]
        html_tables: bool,
        #[arg(long)]
        build_html: bool,
        #[arg(long)]
        dest_dir: Option<PathBuf>,
    },
    /// Run LLM heading-level polish on an existing chunks JSON file.
    Polish {
        chunks_file: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long, default_value_t = 300)]
        timeout: u64,
    },
    /// Run full PDF -> Surya VLM (llama-server) -> optional LLM polish -> mdBook pipeline.
    Build {
        input_pdf: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long)]
        work_dir: Option<PathBuf>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long)]
        html_tables: bool,
        #[arg(long)]
        use_llm: bool,
        #[arg(long)]
        parallel: Option<usize>,
        #[arg(long)]
        page_range: Option<String>,
        #[arg(long)]
        llama_url: Option<String>,
        #[arg(long)]
        build_html: bool,
        #[arg(long)]
        dest_dir: Option<PathBuf>,
    },
    /// Build an existing mdBook project directory into HTML via embedded mdbook-driver.
    Html {
        book_dir: PathBuf,
        #[arg(long)]
        dest_dir: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    load_dotenv(None);
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Probe => {
            let profile = probe_hardware();
            println!("{}", serde_json::to_string_pretty(&profile)?);
        }
        Commands::Convert {
            input,
            output,
            title,
            depth,
            html_tables,
            build_html,
            dest_dir,
        } => {
            let stats = convert_chunks(
                &input,
                &output,
                title.as_deref(),
                &[],
                None,
                depth,
                html_tables,
            )?;
            println!(
                "Converted {} pages, {} images -> {}",
                stats.page_count,
                stats.image_count,
                output.display()
            );
            if build_html {
                let html_dir = build_html_book(&output, dest_dir.as_deref())?;
                println!("Built HTML -> {}", html_dir.display());
            }
        }
        Commands::Polish {
            chunks_file,
            model,
            base_url,
            timeout,
        } => {
            let mut cfg = JobConfig::default().llm;
            cfg.enabled = true;
            cfg.timeout_secs = timeout;
            if let Some(m) = model {
                cfg.model = m;
            }
            if let Some(u) = base_url {
                cfg.base_url = u;
            }
            let report = polish_chunks_files(&chunks_file, &cfg).await?;
            println!(
                "Polished {}/{} headings (tokens={}): {}",
                report.changed_headers, report.total_headers, report.tokens_used, report.correction_type
            );
        }
        Commands::Build {
            input_pdf,
            output,
            work_dir,
            title,
            depth,
            html_tables,
            use_llm,
            parallel,
            page_range,
            llama_url,
            build_html,
            dest_dir,
        } => {
            let mut cfg = JobConfig::default();
            cfg.input_pdf = input_pdf;
            cfg.output_dir = output;
            cfg.work_dir = work_dir;
            cfg.title = title;
            cfg.depth = depth;
            cfg.html_tables = html_tables;
            cfg.llm.enabled = use_llm;
            if let Some(p) = parallel {
                cfg.llama.parallel = p;
            }
            if let Some(url) = llama_url {
                cfg.llama.external_url = Some(url);
            }
            if let Some(spec) = page_range {
                cfg.page_range = Some(parse_page_range(&spec)?);
            }
            cfg.build_html = build_html;
            cfg.build_dest_dir = dest_dir;

            let summary = run_full_job(&cfg, None).await?;
            println!("{}", serde_json::to_string_pretty(&summary)?);
        }
        Commands::Html { book_dir, dest_dir } => {
            let out = build_html_book(&book_dir, dest_dir.as_deref())?;
            println!("Built HTML -> {}", out.display());
        }
    }
    Ok(())
}
