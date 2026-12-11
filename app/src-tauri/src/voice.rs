//! Kite's voice input (speech-to-text) runs as a bundled **sidecar** process,
//! not inside the app: the Moonshine Base model and ONNX Runtime stay out of
//! the app's binary and its dependency graph (which would otherwise collide
//! with the optional code-embeddings ONNX runtime). This module spawns the
//! `voice` server at startup and kills it when Kite exits, so the webview just
//! talks to it over HTTP on the loopback port, with no `voice/dev.sh` to run.
//!
//! The ~250 MB model is not bundled: a fresh install downloads it once into the
//! app-data dir ([`rust_voice_download_model`]), after which the sidecar is
//! spawned. [`VoiceStatus`] is the one picture of voice the UI renders (Brain
//! Settings' Voice row, the mic button): its `state` and a ready-to-show
//! `label` / `detail` are computed here. Every change (download start, each
//! whole percent, done, failure, removal) is emitted as `voice:status`.
//!
//! Model lookup (first hit wins): `MOONSHINE_MODEL_PATH`, the dev tree
//! (`voice/models/moonshine-base`), the app-data download, then a bundled
//! `resources/models/moonshine-base`. Binary lookup: `KITE_VOICE_BIN`, the dev
//! tree (`voice/target/{release,debug}/voice`), then the bundled `resources/voice`.

use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::AsyncWriteExt;

/// The loopback port the sidecar listens on (the webview's `VOICE_API` default).
const VOICE_PORT: u16 = 8787;

/// The voice sidecar's process and download state, managed by Tauri.
pub struct VoiceState {
    /// The spawned sidecar, killed on app exit.
    child: Mutex<Option<Child>>,
    /// The download in flight (bytes so far, bytes expected), or `None`.
    download: Mutex<Option<(u64, u64)>>,
    /// Why the last download failed, cleared when a new one starts.
    last_error: Mutex<Option<String>>,
}

/// Where voice stands, from the UI's point of view.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum VoicePhase {
    /// Model present and the server answers: the mic works.
    Ready,
    /// Model present, server loading it (or restarting).
    Starting,
    /// The one-time model download is running.
    Downloading,
    /// The last download failed; `detail` says why. Download again to retry.
    Failed,
    /// No model yet; the first mic press (or Settings) downloads it.
    NotDownloaded,
    /// No voice server binary in this build: voice can't run at all.
    Unavailable,
}

/// The one picture of voice the UI renders: Brain Settings' Voice row and the
/// mic button. `label` is the short status ("Downloaded · 239 MB",
/// "Downloading… 42%"), `detail` a sentence under it; both are display-ready.
#[derive(Serialize, Clone)]
pub struct VoiceStatus {
    state: VoicePhase,
    label: String,
    detail: String,
    /// 0–100 while downloading, else `None`.
    percent: Option<f64>,
    /// Size of the model on disk (MB), 0 when absent.
    size_mb: f64,
    /// The download's approximate size (MB), for "Download (~250 MB)".
    download_mb: f64,
    /// Where the model is, when present.
    model_dir: Option<String>,
    /// The model is Kite's own download (not a dev or env copy), so Remove applies.
    removable: bool,
}

/// The three files `transcribe-rs` needs, where Hugging Face serves them, and
/// their size in bytes (used to weigh progress before a file's length is known).
const MODEL_FILES: [(&str, &str, u64); 3] = [
    (
        "encoder_model.onnx",
        "https://huggingface.co/onnx-community/moonshine-base-ONNX/resolve/main/onnx/encoder_model.onnx",
        80_818_781,
    ),
    (
        "decoder_model_merged.onnx",
        "https://huggingface.co/onnx-community/moonshine-base-ONNX/resolve/main/onnx/decoder_model_merged.onnx",
        166_211_345,
    ),
    ("tokenizer.json", "https://huggingface.co/onnx-community/moonshine-base-ONNX/resolve/main/tokenizer.json", 3_761_754),
];

/// The whole download's expected size in bytes.
fn expected_bytes() -> u64 {
    MODEL_FILES.iter().map(|f| f.2).sum()
}

fn has_model(dir: &Path) -> bool {
    dir.join("tokenizer.json").is_file()
}

/// Where the one-time download lands: `<app data>/voice/moonshine-base`.
fn download_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_data_dir().map(|d| d.join("voice").join("moonshine-base")).map_err(|e| e.to_string())
}

/// The `voice/` folder in the source tree, for dev runs. Anchored to the crate
/// (not cwd) because `pnpm dev:tauri` launches with cwd `app/`, not the repo root.
fn dev_voice_dir() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("voice");
    dir.is_dir().then(|| dir)
}

/// The model to run, first hit wins.
fn active_model(app: &AppHandle) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MOONSHINE_MODEL_PATH") {
        if has_model(Path::new(&p)) {
            return Some(PathBuf::from(p));
        }
    }
    if let Some(voice) = dev_voice_dir() {
        let dir = voice.join("models").join("moonshine-base");
        if has_model(&dir) {
            return Some(dir);
        }
    }
    if let Ok(dir) = download_dir(app) {
        if has_model(&dir) {
            return Some(dir);
        }
    }
    if let Ok(resources) = app.path().resource_dir() {
        let dir = resources.join("models").join("moonshine-base");
        if has_model(&dir) {
            return Some(dir);
        }
    }
    None
}

/// The voice server binary, or `None` if neither a bundled nor a dev binary exists.
fn voice_bin(app: &AppHandle) -> Option<PathBuf> {
    if let Ok(path) = std::env::var("KITE_VOICE_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    // Dev tree first: `pnpm dev:tauri` has no build hook, so use the binary
    // the developer just built under voice/target.
    if let Some(voice) = dev_voice_dir() {
        for profile in ["release", "debug"] {
            let bin = voice.join("target").join(profile).join("voice");
            if bin.is_file() {
                return Some(bin);
            }
        }
    }
    // Packaged: the sidecar shipped in the app's resources.
    if let Ok(resources) = app.path().resource_dir() {
        let bin = resources.join("voice");
        if bin.is_file() {
            return Some(bin);
        }
    }
    None
}


/// Whether the spawned sidecar is still alive; reaps it (clears the slot) if it exited.
fn sidecar_running(state: &VoiceState) -> bool {
    let Ok(mut guard) = state.child.lock() else { return false };
    match guard.as_mut().map(|c| c.try_wait()) {
        Some(Ok(None)) => true,
        Some(Ok(Some(code))) => {
            eprintln!("voice: sidecar exited ({code})");
            *guard = None;
            false
        }
        Some(Err(_)) => {
            *guard = None;
            false
        }
        None => false,
    }
}

/// Whether something answers on the voice port (our sidecar, or a `voice/dev.sh` server).
fn server_answers() -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], VOICE_PORT)), Duration::from_millis(150)).is_ok()
}

/// Spawns the sidecar if it isn't already running and a model is available.
/// A sidecar that exited (crash, port taken) is replaced.
fn spawn_sidecar(app: &AppHandle, state: &VoiceState) {
    if sidecar_running(state) {
        return;
    }
    let Some(bin) = voice_bin(app) else {
        eprintln!("voice: no sidecar binary (set KITE_VOICE_BIN or build voice/) — skipping");
        return;
    };
    let Some(model) = active_model(app) else {
        eprintln!("voice: no Moonshine model yet — will spawn after download");
        return;
    };
    let mut cmd = std::process::Command::new(&bin);
    cmd.env("MOONSHINE_MODEL_PATH", &model).env("VOICE_PORT", VOICE_PORT.to_string());
    match cmd.spawn() {
        Ok(child) => {
            if let Ok(mut guard) = state.child.lock() {
                *guard = Some(child);
            }
        }
        Err(e) => eprintln!("voice: failed to spawn {}: {e}", bin.display()),
    }
}

/// Kills our sidecar, if any (a `voice/dev.sh` server isn't ours and is left alone).
fn kill_sidecar(state: &VoiceState) {
    let Ok(mut guard) = state.child.lock() else { return };
    if let Some(mut child) = guard.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Registers the state and spawns the sidecar if the model is already present.
pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(VoiceState { child: Mutex::new(None), download: Mutex::new(None), last_error: Mutex::new(None) });
    let state = app.state::<VoiceState>();
    spawn_sidecar(app, state.inner());
    Ok(())
}

/// Kills the sidecar so it never outlives Kite (mirrors `agent::shutdown`).
pub fn shutdown(app: &AppHandle) {
    kill_sidecar(app.state::<VoiceState>().inner());
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Builds the status the UI renders. Pure read: it never spawns anything.
fn compute_status(app: &AppHandle, state: &VoiceState) -> VoiceStatus {
    let download_mb = mb(expected_bytes()).round();
    let model = active_model(app);
    let size_mb = model.as_deref().map(dir_size_mb).unwrap_or(0.0);
    let removable = match (&model, download_dir(app)) {
        (Some(m), Ok(d)) => *m == d,
        _ => false,
    };
    let model_dir = model.as_ref().map(|d| d.display().to_string());
    let make = |state: VoicePhase, label: String, detail: String, percent: Option<f64>| VoiceStatus {
        state,
        label,
        detail,
        percent,
        size_mb,
        download_mb,
        model_dir: model_dir.clone(),
        removable,
    };

    if let Some((received, total)) = state.download.lock().ok().and_then(|g| *g) {
        let pct = if total > 0 { (received as f64 / total as f64 * 100.0).min(100.0) } else { 0.0 };
        return make(
            VoicePhase::Downloading,
            format!("Downloading… {}%", pct.floor()),
            format!("{:.0} of {:.0} MB. One time only; you can keep using Kite meanwhile.", mb(received), mb(total)),
            Some(pct),
        );
    }
    if voice_bin(app).is_none() {
        return make(
            VoicePhase::Unavailable,
            "Not available in this build".into(),
            "The voice server isn't built. Run `cargo build -p voice` in voice/, then reopen Brain.".into(),
            None,
        );
    }
    if model.is_none() {
        if let Some(err) = state.last_error.lock().ok().and_then(|g| g.clone()) {
            return make(VoicePhase::Failed, "Download failed".into(), format!("{err}. Try again."), None);
        }
        return make(
            VoicePhase::NotDownloaded,
            "Not downloaded".into(),
            format!("Voice input needs a {download_mb:.0} MB speech model, downloaded once and run on this Mac."),
            None,
        );
    }
    let detail = "Runs on this Mac; audio never leaves it.".to_string();
    if server_answers() {
        make(VoicePhase::Ready, format!("Downloaded · {size_mb:.0} MB"), detail, None)
    } else {
        make(VoicePhase::Starting, "Downloaded · starting…".into(), "Loading the model, a few seconds.".into(), None)
    }
}

/// Sends the current status to every window as `voice:status`.
fn emit_status(app: &AppHandle, state: &VoiceState) {
    let _ = app.emit("voice:status", compute_status(app, state));
}

/// Voice's current status for the UI. Side effect: when the model and binary
/// are there but the sidecar isn't running (it exited, or the model arrived
/// another way), it is started, so asking for status also self-heals.
#[tauri::command]
pub fn rust_voice_status(app: AppHandle, state: State<'_, VoiceState>) -> VoiceStatus {
    let idle = state.download.lock().map(|g| g.is_none()).unwrap_or(true);
    if idle && !server_answers() {
        spawn_sidecar(&app, state.inner());
    }
    compute_status(&app, state.inner())
}

/// Downloads the Moonshine model once (into app-data), emitting `voice:status`
/// as it goes, then spawns the sidecar. A second call while one runs errors.
/// Returns the status afterwards; on failure the error is also kept in the status.
#[tauri::command]
pub async fn rust_voice_download_model(app: AppHandle, state: State<'_, VoiceState>) -> Result<VoiceStatus, String> {
    {
        let mut dl = state.download.lock().map_err(|e| e.to_string())?;
        if dl.is_some() {
            return Err("The voice model is already downloading".into());
        }
        *dl = Some((0, expected_bytes()));
    }
    if let Ok(mut e) = state.last_error.lock() {
        *e = None;
    }
    emit_status(&app, state.inner());
    let result = download_all(&app, state.inner()).await;
    if let Ok(mut dl) = state.download.lock() {
        *dl = None;
    }
    if let Err(err) = &result {
        if let Ok(mut e) = state.last_error.lock() {
            *e = Some(err.clone());
        }
    } else {
        spawn_sidecar(&app, state.inner());
    }
    emit_status(&app, state.inner());
    result.map(|_| compute_status(&app, state.inner()))
}

/// Deletes Kite's own model download (frees ~240 MB) and stops the sidecar.
/// Refused while downloading, and for a model Kite didn't download (env or dev tree).
#[tauri::command]
pub fn rust_voice_remove_model(app: AppHandle, state: State<'_, VoiceState>) -> Result<VoiceStatus, String> {
    if state.download.lock().map(|g| g.is_some()).unwrap_or(false) {
        return Err("The voice model is still downloading".into());
    }
    let dir = download_dir(&app)?;
    if active_model(&app).as_ref() != Some(&dir) {
        return Err("This voice model wasn't downloaded by Kite, so Kite won't delete it".into());
    }
    kill_sidecar(state.inner());
    std::fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't delete {}: {e}", dir.display()))?;
    emit_status(&app, state.inner());
    Ok(compute_status(&app, state.inner()))
}

async fn download_all(app: &AppHandle, state: &VoiceState) -> Result<(), String> {
    let dir = download_dir(app)?;
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    // No overall timeout (the files are large); a stalled read fails instead of hanging.
    let client = reqwest::Client::builder()
        .user_agent("kite-voice/0.1")
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let mut done = 0u64;
    for (name, url, size) in MODEL_FILES {
        // A file from an earlier, interrupted attempt is complete (it was renamed
        // from `.part` only after its last byte), so a retry resumes from the next.
        let path = dir.join(name);
        if path.is_file() {
            done += std::fs::metadata(&path).map(|m| m.len()).unwrap_or(size);
            continue;
        }
        done += download_one(app, state, &client, url, &dir, name, done).await?;
    }
    Ok(())
}

/// Streams one file to `<name>.part`, updating the overall progress (`before`
/// = bytes of the files already done), then renames it into place. Returns its size.
async fn download_one(
    app: &AppHandle,
    state: &VoiceState,
    client: &reqwest::Client,
    url: &str,
    dir: &Path,
    name: &str,
    before: u64,
) -> Result<u64, String> {
    let fail = |e: &dyn std::fmt::Display| format!("Couldn't download {name}: {e}");
    let res = client.get(url).send().await.map_err(|e| fail(&e))?;
    if !res.status().is_success() {
        return Err(fail(&format!("HTTP {}", res.status())));
    }
    let part = dir.join(format!("{name}.part"));
    let mut file = tokio::fs::File::create(&part).await.map_err(|e| fail(&e))?;
    let mut stream = res.bytes_stream();
    let mut received = 0u64;
    let mut last_pct = -1i64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| fail(&e))?;
        file.write_all(&chunk).await.map_err(|e| fail(&e))?;
        received += chunk.len() as u64;
        let total = expected_bytes().max(before + received);
        if let Ok(mut dl) = state.download.lock() {
            *dl = Some((before + received, total));
        }
        // One event per whole percent, not per chunk.
        let pct = ((before + received) * 100 / total) as i64;
        if pct != last_pct {
            last_pct = pct;
            emit_status(app, state);
        }
    }
    file.flush().await.map_err(|e| fail(&e))?;
    drop(file);
    tokio::fs::rename(&part, dir.join(name)).await.map_err(|e| fail(&e))?;
    Ok(received)
}

/// Sums the top-level file sizes in a model directory.
fn dir_size_mb(dir: &Path) -> f64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0.0 };
    let bytes: u64 = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum();
    mb(bytes)
}
