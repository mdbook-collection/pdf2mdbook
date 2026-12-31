use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::process::{Child, Command};
use tracing::info;

use crate::config::LlamaServerConfig;
use crate::model_manager::ensure_models;
use crate::surya::prompts::SURYA_MODEL_ALIAS;

/// Running handle to a `llama-server` instance (either attached externally or spawned by us).
pub struct LlamaServerHandle {
    pub base_url: String,
    child: Option<Child>,
    pub spawned_by_us: bool,
    #[cfg(windows)]
    _job_object: Option<WindowsJobObject>,
}

impl LlamaServerHandle {
    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

impl Drop for LlamaServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
struct WindowsJobObject(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for WindowsJobObject {}
#[cfg(windows)]
unsafe impl Sync for WindowsJobObject {}

#[cfg(windows)]
impl Drop for WindowsJobObject {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn bind_child_to_job_object(pid: u32) -> Option<WindowsJobObject> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_ALL_ACCESS};

    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            CloseHandle(job);
            return None;
        }
        let proc_handle = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
        if !proc_handle.is_null() {
            let _ = AssignProcessToJobObject(job, proc_handle);
            CloseHandle(proc_handle);
        }
        Some(WindowsJobObject(job))
    }
}

fn find_free_port(host: &str) -> Result<u16> {
    let listener = TcpListener::bind((host, 0))?;
    Ok(listener.local_addr()?.port())
}

pub fn resolve_llama_server_binary(cfg: &LlamaServerConfig) -> Result<PathBuf> {
    if let Some(ref p) = cfg.binary_path {
        if p.is_file() {
            return Ok(p.clone());
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(if cfg!(windows) {
                "llama-server.exe"
            } else {
                "llama-server"
            });
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let full = dir.join(name);
            if full.is_file() {
                return Ok(full);
            }
        }
    }
    anyhow::bail!("llama-server binary not found. Install ggml.llamacpp or set LLAMA_CPP_BINARY.")
}

async fn wait_for_health(base_url: &str, timeout_secs: u64) -> Result<()> {
    let health_url = format!("{}/health", base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    while Instant::now() < deadline {
        if let Ok(resp) = client.get(&health_url).send().await {
            if resp.status().is_success() {
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    anyhow::bail!("Timed out waiting for llama-server health at {health_url}");
}

/// Attach to an external `llama-server` URL if configured, otherwise spawn a managed child.
pub async fn start_or_attach(cfg: &LlamaServerConfig) -> Result<LlamaServerHandle> {
    if let Some(ref url) = cfg.external_url {
        let trimmed = url.trim().trim_end_matches('/').trim_end_matches("/v1");
        info!("Attaching to external llama-server at {trimmed}");
        wait_for_health(trimmed, 30).await?;
        return Ok(LlamaServerHandle {
            base_url: trimmed.to_string(),
            child: None,
            spawned_by_us: false,
            #[cfg(windows)]
            _job_object: None,
        });
    }

    let binary = resolve_llama_server_binary(cfg)?;
    let models = ensure_models(cfg, None).await?;
    let port = cfg.port.unwrap_or(find_free_port(&cfg.host)?);
    let ctx_size = cfg.effective_ctx_size();
    let parallel = cfg.parallel.max(1);

    info!(
        "Spawning llama-server (parallel={parallel}, ctx-size={ctx_size}, ngl={}) on {}:{}",
        cfg.n_gpu_layers, cfg.host, port
    );

    let mut cmd = Command::new(&binary);
    cmd.args([
        "-m",
        &models.model_path.to_string_lossy(),
        "--mmproj",
        &models.mmproj_path.to_string_lossy(),
        "-ngl",
        &cfg.n_gpu_layers.to_string(),
        "--host",
        &cfg.host,
        "--port",
        &port.to_string(),
        "--parallel",
        &parallel.to_string(),
        "--ctx-size",
        &ctx_size.to_string(),
        "--alias",
        SURYA_MODEL_ALIAS,
        "--jinja",
        "--special",
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true);

    let child = cmd
        .spawn()
        .with_context(|| format!("Failed spawning {}", binary.display()))?;
    #[cfg(windows)]
    let job_object = child.id().and_then(bind_child_to_job_object);

    let base_url = format!("http://{}:{port}", cfg.host);
    wait_for_health(&base_url, cfg.startup_timeout_secs).await?;
    info!("llama-server is ready at {base_url}");

    Ok(LlamaServerHandle {
        base_url,
        child: Some(child),
        spawned_by_us: true,
        #[cfg(windows)]
        _job_object: job_object,
    })
}

pub fn default_log_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| Path::new(".").to_path_buf());
    base.join("pdf2mdbook").join("logs")
}
