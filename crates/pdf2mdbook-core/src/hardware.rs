use std::process::Command;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::GpuBackend;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub gpu_name: Option<String>,
    pub total_vram_mib: u64,
    pub free_vram_mib: u64,
    pub backend: GpuBackend,
    pub llama_server_found: bool,
    pub llama_cli_found: bool,
    pub recommended_parallel: usize,
    pub recommended_ctx_size: usize,
    pub recommend_q8_quant: bool,
    pub recommended_n_gpu_layers: i32,
    pub summary: String,
}

fn find_in_path(exe: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if dir.join(exe).is_file() {
                return true;
            }
        }
    }
    false
}

fn query_nvidia_smi() -> Option<(String, u64, u64)> {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    let mut parts = line.split(',').map(str::trim);
    let name = parts.next()?.to_string();
    let total = parts.next()?.parse::<u64>().ok()?;
    let free = parts.next()?.parse::<u64>().ok()?;
    Some((name, total, free))
}

fn query_llama_cli_devices() -> Option<(String, u64, u64)> {
    let exe = if cfg!(windows) {
        "llama-cli.exe"
    } else {
        "llama-cli"
    };
    let output = Command::new(exe).arg("--list-devices").output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let re = Regex::new(r"(Vulkan\d+|Metal\d+|CUDA\d+):\s*(.+?)\s*\((\d+)\s*MiB,\s*(\d+)\s*MiB\s*free\)").ok()?;
    let caps = re.captures(&combined)?;
    let name = caps[2].trim().to_string();
    let total = caps[3].parse::<u64>().ok()?;
    let free = caps[4].parse::<u64>().ok()?;
    Some((name, total, free))
}

/// Probe local GPU / llama.cpp availability and recommend safe concurrency settings.
pub fn probe_hardware() -> HardwareProfile {
    let llama_server_exe = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let llama_cli_exe = if cfg!(windows) {
        "llama-cli.exe"
    } else {
        "llama-cli"
    };
    let llama_server_found = find_in_path(llama_server_exe);
    let llama_cli_found = find_in_path(llama_cli_exe);

    let gpu_info = query_nvidia_smi().or_else(|| {
        if llama_cli_found {
            query_llama_cli_devices()
        } else {
            None
        }
    });

    let (gpu_name, total_vram_mib, free_vram_mib, backend) = match gpu_info {
        Some((name, total, free)) => {
            #[cfg(target_os = "macos")]
            let backend = GpuBackend::Metal;
            #[cfg(not(target_os = "macos"))]
            let backend = GpuBackend::Vulkan;
            (Some(name), total, free, backend)
        }
        None => (None, 0, 0, GpuBackend::Cpu),
    };

    // Conservative VRAM heuristic based on GTX 1080 benchmarks:
    // - BF16 model + mmproj ≈ 1.5 GiB baseline
    // - Q8_0 model + mmproj ≈ 0.9 GiB baseline
    // - Each parallel slot (12288 ctx) ≈ 350 MiB overhead
    let (recommended_parallel, recommend_q8_quant, recommended_n_gpu_layers) = match backend {
        GpuBackend::Cpu => (1, true, 0),
        _ => {
            if free_vram_mib >= 7000 {
                (8, false, 99)
            } else if free_vram_mib >= 3500 {
                (6, false, 99)
            } else if free_vram_mib >= 2200 {
                (3, false, 99)
            } else if free_vram_mib >= 1500 {
                (2, true, 99)
            } else {
                (1, true, 0)
            }
        }
    };
    let recommended_ctx_size = (recommended_parallel * 12_288).max(16_384);

    let summary = match &gpu_name {
        Some(name) => format!(
            "检测到 {name}（空闲 {free_vram_mib} MiB / 总计 {total_vram_mib} MiB），推荐 parallel={recommended_parallel}，ctx-size={recommended_ctx_size}{}",
            if recommend_q8_quant { "（建议开启 Q8_0）" } else { "" }
        ),
        None => "未检测到独立 GPU，推荐纯 CPU 模式（Q8_0, parallel=1）".to_string(),
    };

    HardwareProfile {
        gpu_name,
        total_vram_mib,
        free_vram_mib,
        backend,
        llama_server_found,
        llama_cli_found,
        recommended_parallel,
        recommended_ctx_size,
        recommend_q8_quant,
        recommended_n_gpu_layers,
        summary,
    }
}
