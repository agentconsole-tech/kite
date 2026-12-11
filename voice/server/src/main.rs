//! # voice (server)
//!
//! The one piece of Brain that still runs as its own process: speech to
//! text. Moonshine Base (via ONNX Runtime on CPU; `VOICE_ACCEL=coreml` opts
//! into CoreML, which is slower for this model) is loaded once
//! at startup and held for the life of the process. Keeping it here,
//! instead of inside the Kite app like the rest of Brain, keeps the model
//! out of the app's memory and the ONNX Runtime binary out of the app's
//! build.
//!
//! Endpoints:
//!   GET  /api/health
//!   POST /api/transcribe  raw body: 16kHz mono f32 PCM, little-endian → { "text": "..." }
//!   GET  /api/stats       { cpu_percent, memory_mb, num_cpus, stt: { loaded, size_mb } }
//!
//! The browser does all audio decode/resample (`app/src/lib/brain-voice.ts`)
//! and posts raw floats, so this never touches an audio container or codec.

use std::sync::{Arc, Mutex};

use axum::{
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use serde::Serialize;
use stt::{MoonshineTranscriber, Transcriber};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

struct AppState {
    /// Mutex because `Transcriber::transcribe` takes `&mut self` — ONNX
    /// Runtime's decoder session carries per-call KV-cache state.
    transcriber: Mutex<MoonshineTranscriber>,
    /// Reused across `/api/stats` calls: sysinfo's per-process CPU% is a
    /// diff against the previous refresh.
    sysinfo: Mutex<System>,
    pid: Pid,
    /// On-disk model size, a stand-in for the (CoreML) memory it holds —
    /// sysinfo has no per-process GPU usage on macOS.
    model_mb: f64,
}

#[derive(Serialize)]
struct ModelStats {
    loaded: bool,
    size_mb: f64,
}

#[derive(Serialize)]
struct StatsResponse {
    cpu_percent: f32,
    memory_mb: f64,
    num_cpus: usize,
    stt: ModelStats,
}

#[derive(Serialize)]
struct TranscribeResponse {
    text: String,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt::init();

    let port: u16 = std::env::var("VOICE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let model_path = std::env::var("MOONSHINE_MODEL_PATH").unwrap_or_else(|_| {
        std::env::current_dir()
            .expect("cwd")
            .join("models")
            .join("moonshine-base")
            .to_string_lossy()
            .into_owned()
    });

    // VOICE_ACCEL = cpu (default) | coreml | auto. CPU is the default because
    // CoreML takes only 389 of Moonshine Base's 743 nodes (84 partitions), and
    // the hand-offs made it ~1.7x slower with 4.5x the memory on an M-series Mac
    // (2026-12-11: 21 s clip 1.3 s vs 2.3 s, 518 MB vs 2.3 GB).
    let accel = std::env::var("VOICE_ACCEL").unwrap_or_else(|_| "cpu".into());
    match stt::set_accelerator(&accel) {
        Ok(chosen) => tracing::info!(accelerator = %chosen, available = ?stt::available_accelerators(), "onnx accelerator"),
        Err(e) => {
            tracing::warn!("VOICE_ACCEL={accel}: {e}; using cpu");
            let _ = stt::set_accelerator("cpu");
        }
    }
    tracing::info!(%model_path, "loading moonshine model");
    let model_mb = dir_size_mb(&model_path);
    let state = Arc::new(AppState {
        transcriber: Mutex::new(MoonshineTranscriber::load(&model_path).unwrap_or_else(|e| {
            panic!("failed to load moonshine model at {model_path}: {e:#} — run ./models/fetch.sh")
        })),
        sysinfo: Mutex::new(System::new_all()),
        pid: sysinfo::get_current_pid().expect("failed to get own pid"),
        model_mb,
    });

    let app = Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .route("/api/transcribe", post(transcribe))
        .route("/api/stats", get(stats))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("failed to bind port");
    tracing::info!("voice server listening on http://127.0.0.1:{port}");
    axum::serve(listener, app).await.expect("server error");
}

/// Sums the top-level file sizes in a model directory — a stand-in for the
/// (CoreML) memory Moonshine holds, same role the single-file size played
/// for the old whisper.cpp `.bin`.
fn dir_size_mb(dir: &str) -> f64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0.0 };
    let bytes: u64 = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum();
    bytes as f64 / (1024.0 * 1024.0)
}

/// Runs Moonshine inference on a blocking thread — it's CPU/GPU-bound, not
/// async I/O. The mutex lock is held only within that thread, serializing
/// concurrent requests (fine for a single-user desktop mic input).
async fn transcribe(State(state): State<Arc<AppState>>, body: Bytes) -> impl IntoResponse {
    if body.len() % 4 != 0 {
        return error(StatusCode::BAD_REQUEST, "body length must be a multiple of 4 (f32 samples)".into());
    }
    let samples: Vec<f32> = body.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();

    match tokio::task::spawn_blocking(move || {
        state.transcriber.lock().expect("transcriber mutex poisoned").transcribe(&samples)
    })
    .await
    {
        Ok(Ok(text)) => Json(TranscribeResponse { text }).into_response(),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("transcription task panicked: {e}")),
    }
}

async fn stats(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut sys = state.sysinfo.lock().expect("sysinfo mutex poisoned");
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[state.pid]),
        true,
        ProcessRefreshKind::nothing().with_cpu().with_memory(),
    );
    let (cpu_percent, memory_mb) = match sys.process(state.pid) {
        Some(p) => (p.cpu_usage(), p.memory() as f64 / (1024.0 * 1024.0)),
        None => (0.0, 0.0),
    };
    Json(StatsResponse {
        cpu_percent,
        memory_mb,
        num_cpus: sys.cpus().len(),
        stt: ModelStats { loaded: true, size_mb: state.model_mb },
    })
}

fn error(status: StatusCode, message: String) -> axum::response::Response {
    tracing::error!("{message}");
    (status, Json(ErrorResponse { error: message })).into_response()
}
