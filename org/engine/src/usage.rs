//! Local runtime resources for the Code page: how much CPU and memory Kite (and
//! therefore the local embedding/indexing work) is using right now.
//!
//! This is a sample, not a history. It reads the process and system with
//! `sysinfo`; nothing is stored or sent anywhere.

use serde::Serialize;
use sysinfo::{Pid, System};

/// One sample of Kite's local runtime.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeUsage {
    /// This process's CPU use across all cores (can exceed 100 on multi-core).
    pub cpu_percent: f32,
    /// Logical cores, so the UI can explain a value above 100%.
    pub cpu_cores: usize,
    /// Resident memory.
    pub memory_mb: u64,
    /// Virtual memory.
    pub virtual_memory_mb: u64,
    /// Machine RAM.
    pub system_total_mb: u64,
    /// Machine RAM currently free.
    pub system_available_mb: u64,
    /// Embedding model actually in use.
    pub embedder: String,
    /// Vector dimensions.
    pub embedder_dim: usize,
    /// The ONNX backend was compiled in.
    pub onnx_compiled: bool,
    /// The ONNX backend is the active embedder.
    pub onnx_active: bool,
}

/// Sample the process and machine.
pub fn sample(embedder: &str, dim: usize, onnx_compiled: bool, onnx_active: bool) -> RuntimeUsage {
    let mut system = System::new_all();
    system.refresh_all();
    let pid = Pid::from_u32(std::process::id());
    // CPU needs two samples; this is the shortest interval sysinfo recommends.
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    system.refresh_cpu_usage();
    system.refresh_processes();
    system.refresh_memory();
    let process = system.process(pid);
    let available = system.available_memory();
    let free = system.free_memory();
    RuntimeUsage {
        cpu_percent: process.map(|p| p.cpu_usage()).unwrap_or(0.0),
        cpu_cores: system.cpus().len().max(1),
        memory_mb: process.map(|p| p.memory() / 1_000_000).unwrap_or(0),
        virtual_memory_mb: process.map(|p| p.virtual_memory() / 1_000_000).unwrap_or(0),
        system_total_mb: system.total_memory() / 1_000_000,
        // macOS can report 0 available under pressure; free is the fallback.
        system_available_mb: available.max(free) / 1_000_000,
        embedder: embedder.to_string(),
        embedder_dim: dim,
        onnx_compiled,
        onnx_active,
    }
}
