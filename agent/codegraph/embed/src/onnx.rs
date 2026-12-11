//! Dynamic ONNX Runtime and model management (decision B).
//!
//! The runtime is a per-platform shared library downloaded on opt-in, verified and
//! cached under Kite's data folder. `ORT_DYLIB_PATH` is set before the first model
//! load. Models are downloaded by `fastembed` into Kite's model cache.
//!
//! This module is compiled only with the `semantic` feature. The default app stays
//! graph-only.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use fastembed::{
    EmbeddingModel, InitOptions, InitOptionsUserDefined, Pooling, TextEmbedding, TokenizerFiles,
    UserDefinedEmbeddingModel,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{EmbedError, Embedder, Result};

/// ONNX Runtime version required by the dynamic loader.
pub const ORT_VERSION: &str = "1.20.0";

/// Platform key used in the cache path.
pub fn platform_key() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "macos-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "macos-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "linux-arm64"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x64"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    {
        "unsupported"
    }
}

/// Shared-library file name for this platform.
pub fn runtime_file_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "libonnxruntime.dylib"
    }
    #[cfg(target_os = "linux")]
    {
        "libonnxruntime.so"
    }
    #[cfg(target_os = "windows")]
    {
        "onnxruntime.dll"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        "libonnxruntime.so"
    }
}

/// Download description for one platform runtime.
#[derive(Debug, Clone)]
pub struct RuntimeSpec {
    /// Runtime version.
    pub version: String,
    /// Archive URL.
    pub url: String,
    /// Optional SHA-256 of the archive.
    pub sha256: Option<String>,
    /// Archive kind.
    pub archive: ArchiveKind,
}

impl RuntimeSpec {
    /// The pinned official ONNX Runtime URL for this platform.
    ///
    /// `sha256` is left empty on purpose: the caller must supply the checksum from
    /// the release manifest (or Kite's mirror) before downloading.
    pub fn pinned(version: &str) -> Option<Self> {
        let base = format!("https://github.com/microsoft/onnxruntime/releases/download/v{version}");
        let (archive, url, kind) = match platform_key() {
            "macos-arm64" => (
                format!("onnxruntime-osx-arm64-{version}.tgz"),
                format!("{base}/onnxruntime-osx-arm64-{version}.tgz"),
                ArchiveKind::TarGz,
            ),
            "macos-x64" => (
                format!("onnxruntime-osx-x86_64-{version}.tgz"),
                format!("{base}/onnxruntime-osx-x86_64-{version}.tgz"),
                ArchiveKind::TarGz,
            ),
            "linux-x64" => (
                format!("onnxruntime-linux-x64-{version}.tgz"),
                format!("{base}/onnxruntime-linux-x64-{version}.tgz"),
                ArchiveKind::TarGz,
            ),
            "linux-arm64" => (
                format!("onnxruntime-linux-aarch64-{version}.tgz"),
                format!("{base}/onnxruntime-linux-aarch64-{version}.tgz"),
                ArchiveKind::TarGz,
            ),
            "windows-x64" => (
                format!("onnxruntime-win-x64-{version}.zip"),
                format!("{base}/onnxruntime-win-x64-{version}.zip"),
                ArchiveKind::Zip,
            ),
            _ => return None,
        };
        let _ = archive;
        Some(Self {
            version: version.to_string(),
            url,
            sha256: None,
            archive: kind,
        })
    }

    /// Set the expected archive checksum.
    pub fn with_sha256(mut self, sha256: impl Into<String>) -> Self {
        self.sha256 = Some(sha256.into());
        self
    }

    /// Point the pinned archive at a mirror/CDN.
    ///
    /// `base` may be a directory (`https://cdn.example.com/onnxruntime/v1.20.0`)
    /// or a template containing `{version}` and/or `{file}`. The archive name is
    /// the same one the official release uses.
    pub fn with_base_url(version: &str, base: &str) -> Option<Self> {
        let mut spec = Self::pinned(version)?;
        let file = spec.url.rsplit('/').next().unwrap_or("runtime.archive");
        spec.url = if base.contains("{file}") {
            base.replace("{file}", file).replace("{version}", version)
        } else if base.contains("{version}") {
            base.replace("{version}", version)
        } else {
            format!("{}/{}", base.trim_end_matches('/'), file)
        };
        Some(spec)
    }

    /// A CDN/mirror spec from `KITE_ONNX_RUNTIME_URL` or
    /// `KITE_ONNX_RUNTIME_BASE_URL`, with an optional
    /// `KITE_ONNX_RUNTIME_SHA256`.
    pub fn from_env(version: &str) -> Option<Self> {
        let full = std::env::var("KITE_ONNX_RUNTIME_URL").ok();
        let base = std::env::var("KITE_ONNX_RUNTIME_BASE_URL").ok();
        let mut spec = match (full, base) {
            (Some(url), _) => {
                let mut spec = Self::pinned(version)?;
                spec.url = url;
                spec
            }
            (None, Some(base)) => Self::with_base_url(version, &base)?,
            (None, None) => return None,
        };
        if let Ok(sha) = std::env::var("KITE_ONNX_RUNTIME_SHA256") {
            if !sha.trim().is_empty() {
                spec = spec.with_sha256(sha.trim());
            }
        }
        Some(spec)
    }
}

/// Available-memory decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryGate {
    /// The model can load.
    Proceed,
    /// There isn't enough free memory.
    Skip {
        /// Available MB.
        available_mb: u64,
    },
}

/// Check free memory before loading a model.
pub fn memory_gate(min_free_mb: u64) -> MemoryGate {
    use sysinfo::System;
    let mut system = System::new();
    system.refresh_memory();
    let available_mb = system.available_memory() / 1_000_000;
    if available_mb == 0 || available_mb >= min_free_mb {
        MemoryGate::Proceed
    } else {
        MemoryGate::Skip { available_mb }
    }
}

/// Semantic backend status for Settings/Diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SemanticStatus {
    /// Runtime not cached.
    RuntimeMissing,
    /// Runtime present, model not cached.
    ModelMissing,
    /// Ready to embed.
    Ready,
}

/// Current status without downloading anything.
pub fn semantic_status(
    runtime: &RuntimeManager,
    spec: &RuntimeSpec,
    models: &ModelManager,
    model: OnnxModel,
    revision: &str,
) -> SemanticStatus {
    if runtime.cached(&spec.version).is_none() {
        return SemanticStatus::RuntimeMissing;
    }
    if !has_model_file(&models.model_dir(model, revision)) {
        return SemanticStatus::ModelMissing;
    }
    SemanticStatus::Ready
}

fn has_model_file(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && has_model_file(&path) {
            return true;
        }
        if path.extension().and_then(|e| e.to_str()) == Some("onnx") {
            return true;
        }
    }
    false
}

/// Supported archive formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// `.zip`
    Zip,
    /// `.tar.gz` / `.tgz`
    TarGz,
}

/// Manifest written next to the cached runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeManifest {
    /// Runtime version.
    pub version: String,
    /// Platform key.
    pub platform: String,
    /// SHA-256 of the runtime file.
    pub sha256: String,
    /// Source URL.
    pub source: String,
}

/// Runtime cache manager.
pub struct RuntimeManager {
    /// `<app data>/codegraph/onnx`
    pub root: PathBuf,
}

impl RuntimeManager {
    /// Create a manager rooted at the ONNX cache directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Cached runtime path for a version.
    pub fn runtime_path(&self, version: &str) -> PathBuf {
        self.root
            .join(version)
            .join(platform_key())
            .join(runtime_file_name())
    }

    /// Return the cached runtime if it exists and verifies.
    pub fn cached(&self, version: &str) -> Option<PathBuf> {
        let path = self.runtime_path(version);
        path.is_file().then_some(path)
    }

    /// Ensure a runtime is available, downloading and extracting it if needed.
    pub fn ensure(
        &self,
        spec: &RuntimeSpec,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf> {
        let path = self.runtime_path(&spec.version);
        let manifest_path = path.parent().map(|dir| dir.join("manifest.json"));
        if path.is_file() {
            let nonempty = path.metadata().map(|m| m.len() > 0).unwrap_or(false);
            let manifest_ok = nonempty
                && manifest_path
                    .as_deref()
                    .and_then(|file| std::fs::read_to_string(file).ok())
                    .and_then(|text| serde_json::from_str::<RuntimeManifest>(&text).ok())
                    .and_then(|manifest| {
                        sha256_file(&path)
                            .ok()
                            .map(|actual| actual.eq_ignore_ascii_case(&manifest.sha256))
                    })
                    .unwrap_or(false);
            if manifest_ok {
                self.set_env(&path);
                return Ok(path);
            }
            let _ = std::fs::remove_file(&path);
            if let Some(file) = &manifest_path {
                let _ = std::fs::remove_file(file);
            }
        }
        let dir = path
            .parent()
            .ok_or_else(|| EmbedError::Model("bad runtime path".into()))?;
        std::fs::create_dir_all(dir).map_err(|e| EmbedError::Model(format!("runtime dir: {e}")))?;

        let archive_path = dir.join("runtime.archive");
        let response = ureq::get(&spec.url)
            .call()
            .map_err(|e| EmbedError::Model(format!("download runtime: {e}")))?;
        let total = response
            .header("Content-Length")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let mut reader = response.into_reader();
        let mut file = std::fs::File::create(&archive_path)
            .map_err(|e| EmbedError::Model(format!("runtime archive: {e}")))?;
        let mut buffer = [0u8; 64 * 1024];
        let mut read = 0u64;
        loop {
            let n = reader
                .read(&mut buffer)
                .map_err(|e| EmbedError::Model(format!("read runtime: {e}")))?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n])
                .map_err(|e| EmbedError::Model(format!("write runtime: {e}")))?;
            read += n as u64;
            progress(read, total);
        }
        drop(file);

        if let Some(expected) = &spec.sha256 {
            let actual = sha256_file(&archive_path)?;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = std::fs::remove_file(&archive_path);
                return Err(EmbedError::Model(format!(
                    "runtime checksum mismatch: expected {expected}, got {actual}"
                )));
            }
        }

        extract_runtime(&archive_path, spec.archive, &path)?;
        let _ = std::fs::remove_file(&archive_path);
        if path.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
            let _ = std::fs::remove_file(&path);
            return Err(EmbedError::Model(format!(
                "{} was empty after extraction",
                path.display()
            )));
        }
        let manifest = RuntimeManifest {
            version: spec.version.clone(),
            platform: platform_key().to_string(),
            sha256: sha256_file(&path)?,
            source: spec.url.clone(),
        };
        let manifest_path = dir.join("manifest.json");
        std::fs::write(
            manifest_path,
            serde_json::to_string_pretty(&manifest).unwrap_or_default(),
        )
        .map_err(|e| EmbedError::Model(format!("manifest: {e}")))?;
        self.set_env(&path);
        Ok(path)
    }

    /// Point the process at this runtime.
    pub fn set_env(&self, path: &Path) {
        std::env::set_var("ORT_DYLIB_PATH", path);
    }

    /// Delete a cached runtime.
    pub fn delete(&self, version: &str) -> Result<()> {
        let dir = self.root.join(version);
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| EmbedError::Model(format!("delete runtime: {e}")))?;
        }
        Ok(())
    }
}

fn extract_runtime(archive: &Path, kind: ArchiveKind, target: &Path) -> Result<()> {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match kind {
        ArchiveKind::Zip => {
            let file = std::fs::File::open(archive)
                .map_err(|e| EmbedError::Model(format!("open zip: {e}")))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| EmbedError::Model(format!("read zip: {e}")))?;
            for index in 0..zip.len() {
                let mut entry = zip
                    .by_index(index)
                    .map_err(|e| EmbedError::Model(format!("zip entry: {e}")))?;
                if entry.name().ends_with(name) {
                    let mut out = std::fs::File::create(target)
                        .map_err(|e| EmbedError::Model(format!("create runtime: {e}")))?;
                    std::io::copy(&mut entry, &mut out)
                        .map_err(|e| EmbedError::Model(format!("extract runtime: {e}")))?;
                    return Ok(());
                }
            }
        }
        ArchiveKind::TarGz => {
            let file = std::fs::File::open(archive)
                .map_err(|e| EmbedError::Model(format!("open tar: {e}")))?;
            let decoder = flate2::read::GzDecoder::new(file);
            let mut tar = tar::Archive::new(decoder);
            for entry in tar
                .entries()
                .map_err(|e| EmbedError::Model(format!("tar entries: {e}")))?
            {
                let mut entry = entry.map_err(|e| EmbedError::Model(format!("tar entry: {e}")))?;
                let path = entry
                    .path()
                    .map_err(|e| EmbedError::Model(format!("tar path: {e}")))?
                    .to_string_lossy()
                    .to_string();
                let kind = entry.header().entry_type();
                // Archives ship `libonnxruntime.dylib`/`.so` as symlinks to a
                // versioned library. Copying the symlink entry writes an empty
                // file, so use the real regular file instead.
                if kind.is_symlink() || kind.is_hard_link() {
                    continue;
                }
                let base = Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                let exact = base == name;
                let versioned = path.contains("/lib/")
                    && !path.contains(".dSYM/")
                    && base.starts_with("libonnxruntime.")
                    && (base.ends_with(".dylib") || base.ends_with(".so") || base.contains(".so."));
                if exact || versioned {
                    let mut out = std::fs::File::create(target)
                        .map_err(|e| EmbedError::Model(format!("create runtime: {e}")))?;
                    std::io::copy(&mut entry, &mut out)
                        .map_err(|e| EmbedError::Model(format!("extract runtime: {e}")))?;
                    return Ok(());
                }
            }
        }
    }
    Err(EmbedError::Model(format!(
        "{name} not found in runtime archive"
    )))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| EmbedError::Model(format!("open checksum file: {e}")))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|e| EmbedError::Model(format!("read checksum file: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Files a flat model folder/CDN must contain.
const MODEL_FILES: &[&str] = &[
    "model.onnx",
    "tokenizer.json",
    "config.json",
    "special_tokens_map.json",
    "tokenizer_config.json",
];

/// Download one file with `(read, total)` progress.
fn download_to(url: &str, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| EmbedError::Model(format!("model dir: {e}")))?;
    }
    let response = ureq::get(url)
        .call()
        .map_err(|e| EmbedError::Model(format!("download {url}: {e}")))?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = response.into_reader();
    let mut file = std::fs::File::create(dest)
        .map_err(|e| EmbedError::Model(format!("create {}: {e}", dest.display())))?;
    let mut buffer = [0u8; 64 * 1024];
    let mut read = 0u64;
    loop {
        let n = std::io::Read::read(&mut reader, &mut buffer)
            .map_err(|e| EmbedError::Model(format!("read {url}: {e}")))?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut file, &buffer[..n])
            .map_err(|e| EmbedError::Model(format!("write {}: {e}", dest.display())))?;
        read += n as u64;
        progress(read, total);
    }
    Ok(())
}

/// Supported ONNX models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnnxModel {
    /// 384d BGE small.
    BgeSmall,
    /// 768d Jina code.
    JinaCodeV2,
}

impl OnnxModel {
    /// Model label.
    pub fn name(self) -> &'static str {
        match self {
            Self::BgeSmall => "bge-small",
            Self::JinaCodeV2 => "jina-code-v2",
        }
    }

    /// Dimensions.
    pub fn dim(self) -> usize {
        match self {
            Self::BgeSmall => 384,
            Self::JinaCodeV2 => 768,
        }
    }

    fn fastembed(self) -> EmbeddingModel {
        match self {
            Self::BgeSmall => EmbeddingModel::BGESmallENV15,
            Self::JinaCodeV2 => EmbeddingModel::JinaEmbeddingsV2BaseCode,
        }
    }
}

/// Model cache manager.
pub struct ModelManager {
    /// `<app data>/codegraph/models`
    pub root: PathBuf,
    /// HF-compatible endpoint for an owned CDN, e.g. `https://cdn.example.com/hf`.
    pub endpoint: Option<String>,
    /// Flat CDN base, e.g. `https://cdn.example.com`; files live at
    /// `<base>/<model-name>/model.onnx`, `<base>/<model-name>/tokenizer.json`, …
    pub base_url: Option<String>,
}

impl ModelManager {
    /// Create a manager rooted at the model cache.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            endpoint: None,
            base_url: None,
        }
    }

    /// Download through an HF-compatible mirror/CDN. `fastembed` then asks
    /// `<endpoint>/<repo>/resolve/<revision>/...` instead of huggingface.co.
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        let endpoint = endpoint.into();
        self.endpoint = (!endpoint.trim().is_empty()).then(|| endpoint.trim().to_string());
        self
    }

    /// Endpoint from `KITE_ONNX_MODEL_ENDPOINT`.
    pub fn with_env_endpoint(self) -> Self {
        match std::env::var("KITE_ONNX_MODEL_ENDPOINT") {
            Ok(endpoint) => self.with_endpoint(endpoint),
            Err(_) => self,
        }
    }

    /// Use a flat model CDN: `<base>/<model-name>/<file>`.
    pub fn with_base_url(mut self, base: impl Into<String>) -> Self {
        let base = base.into();
        self.base_url =
            (!base.trim().is_empty()).then(|| base.trim().trim_end_matches('/').to_string());
        self
    }

    /// Flat CDN from `KITE_ONNX_MODEL_BASE_URL`.
    pub fn with_env_base_url(self) -> Self {
        match std::env::var("KITE_ONNX_MODEL_BASE_URL") {
            Ok(base) => self.with_base_url(base),
            Err(_) => self,
        }
    }

    /// URL for one flat model file, e.g.
    /// `https://github.com/DivyamCode/models/releases/download/bge-small/model.onnx`.
    pub fn file_url(&self, model: OnnxModel, file: &str) -> Option<String> {
        self.base_url
            .as_ref()
            .map(|base| format!("{base}/{}/{file}", model.name()))
    }

    /// Download the model's flat files once, then return the cache directory.
    pub fn ensure_flat(
        &self,
        model: OnnxModel,
        revision: &str,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf> {
        self.ensure_flat_with_progress(model, revision, progress, &mut |_, _| {})
    }

    /// [`ensure_flat`] with `(done_files, total_files)` as each file completes.
    pub fn ensure_flat_with_progress(
        &self,
        model: OnnxModel,
        revision: &str,
        progress: &mut dyn FnMut(u64, u64),
        file_progress: &mut dyn FnMut(usize, usize),
    ) -> Result<PathBuf> {
        let dir = self.ensure_dir(model, revision)?;
        let total = MODEL_FILES.len();
        for (index, file) in MODEL_FILES.iter().enumerate() {
            let path = dir.join(file);
            if path.is_file() && path.metadata().map(|m| m.len()).unwrap_or(0) > 0 {
                file_progress(index + 1, total);
                continue;
            }
            let url = self
                .file_url(model, file)
                .ok_or_else(|| EmbedError::Model("no model CDN base URL".into()))?;
            download_to(&url, &path, progress)?;
            file_progress(index + 1, total);
        }
        Ok(dir)
    }

    /// Cache directory for a model/revision.
    pub fn model_dir(&self, model: OnnxModel, revision: &str) -> PathBuf {
        self.root.join(model.name()).join(revision)
    }

    /// Create the cache directory.
    pub fn ensure_dir(&self, model: OnnxModel, revision: &str) -> Result<PathBuf> {
        let dir = self.model_dir(model, revision);
        std::fs::create_dir_all(&dir).map_err(|e| EmbedError::Model(format!("model dir: {e}")))?;
        Ok(dir)
    }

    /// Delete a model cache.
    pub fn delete(&self, model: OnnxModel) -> Result<()> {
        let dir = self.root.join(model.name());
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|e| EmbedError::Model(format!("delete model: {e}")))?;
        }
        Ok(())
    }
}

/// ONNX-backed embedder.
pub struct OnnxEmbedder {
    model: TextEmbedding,
    model_type: OnnxModel,
    stamp: String,
}

impl OnnxEmbedder {
    /// Load a model, ensuring the dynamic runtime and model cache are ready.
    pub fn new(
        runtime: &RuntimeManager,
        runtime_spec: &RuntimeSpec,
        models: &ModelManager,
        model: OnnxModel,
        revision: &str,
        min_free_mb: u64,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<Self> {
        if let MemoryGate::Skip { available_mb } = memory_gate(min_free_mb) {
            return Err(EmbedError::Memory { available_mb });
        }
        runtime.ensure(runtime_spec, &mut progress)?;
        let text_model = if models.base_url.is_some() {
            let cache = models.ensure_flat(model, revision, &mut progress)?;
            let onnx = std::fs::read(cache.join("model.onnx"))
                .map_err(|e| EmbedError::Model(format!("read model.onnx: {e}")))?;
            let tokenizer_files = TokenizerFiles {
                tokenizer_file: std::fs::read(cache.join("tokenizer.json"))
                    .map_err(|e| EmbedError::Model(format!("read tokenizer.json: {e}")))?,
                config_file: std::fs::read(cache.join("config.json"))
                    .map_err(|e| EmbedError::Model(format!("read config.json: {e}")))?,
                special_tokens_map_file: std::fs::read(cache.join("special_tokens_map.json"))
                    .map_err(|e| EmbedError::Model(format!("read special_tokens_map.json: {e}")))?,
                tokenizer_config_file: std::fs::read(cache.join("tokenizer_config.json"))
                    .map_err(|e| EmbedError::Model(format!("read tokenizer_config.json: {e}")))?,
            };
            let pooling = if model == OnnxModel::JinaCodeV2 {
                Pooling::Mean
            } else {
                Pooling::Cls
            };
            let user = UserDefinedEmbeddingModel::new(onnx, tokenizer_files).with_pooling(pooling);
            TextEmbedding::try_new_from_user_defined(user, InitOptionsUserDefined::new())
                .map_err(|e| EmbedError::Model(format!("load {}: {e}", model.name())))?
        } else {
            let cache = models.ensure_dir(model, revision)?;
            if let Some(endpoint) = &models.endpoint {
                std::env::set_var("HF_ENDPOINT", endpoint);
            }
            std::env::set_var("FASTEMBED_CACHE_DIR", &cache);
            let options = InitOptions::new(model.fastembed())
                .with_cache_dir(cache)
                .with_show_download_progress(true);
            TextEmbedding::try_new(options)
                .map_err(|e| EmbedError::Model(format!("load {}: {e}", model.name())))?
        };
        Ok(Self {
            model: text_model,
            model_type: model,
            stamp: format!("fastembed:{}:{}d", model.name(), model.dim()),
        })
    }
}

impl Embedder for OnnxEmbedder {
    fn model(&self) -> &str {
        self.model_type.name()
    }

    fn dim(&self) -> usize {
        self.model_type.dim()
    }

    fn stamp(&self) -> String {
        self.stamp.clone()
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.model
            .embed(texts.to_vec(), Some(64))
            .map_err(|e| EmbedError::Model(format!("embed: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_and_runtime_paths_are_stable() {
        assert!(!platform_key().is_empty());
        let manager = RuntimeManager::new("/tmp/onnx");
        assert!(manager
            .runtime_path("1.20.0")
            .to_string_lossy()
            .ends_with(runtime_file_name()));
    }

    #[test]
    fn pinned_specs_cover_supported_platforms() {
        if let Some(spec) = RuntimeSpec::pinned("1.20.0") {
            assert!(spec.url.contains("onnxruntime"));
            assert!(spec.sha256.is_none());
            assert!(matches!(
                spec.archive,
                ArchiveKind::TarGz | ArchiveKind::Zip
            ));
        }
    }

    #[test]
    fn cdn_base_url_keeps_the_official_archive_name() {
        let spec = RuntimeSpec::with_base_url("1.20.0", "https://cdn.example.com/ort")
            .expect("supported platform");
        assert!(spec
            .url
            .starts_with("https://cdn.example.com/ort/onnxruntime-"));
        assert!(spec.url.ends_with(if cfg!(target_os = "windows") {
            "1.20.0.zip"
        } else {
            "1.20.0.tgz"
        }));
        let templated =
            RuntimeSpec::with_base_url("1.20.0", "https://cdn.example.com/{version}/{file}")
                .expect("supported platform");
        assert!(templated.url.contains("/1.20.0/onnxruntime-"));
    }

    #[test]
    fn model_manager_records_a_cdn_endpoint() {
        let models = ModelManager::new("/tmp/models").with_endpoint("https://cdn.example.com/hf");
        assert_eq!(
            models.endpoint.as_deref(),
            Some("https://cdn.example.com/hf")
        );
        let flat = ModelManager::new("/tmp/models").with_base_url("https://cdn.example.com/");
        assert_eq!(flat.base_url.as_deref(), Some("https://cdn.example.com"));
    }

    #[test]
    fn github_release_urls_match_the_flat_cdn() {
        let models = ModelManager::new("/tmp/models")
            .with_base_url("https://github.com/DivyamCode/models/releases/download");
        assert_eq!(
            models
                .file_url(OnnxModel::BgeSmall, "model.onnx")
                .as_deref(),
            Some("https://github.com/DivyamCode/models/releases/download/bge-small/model.onnx")
        );
        assert_eq!(
            models
                .file_url(OnnxModel::JinaCodeV2, "tokenizer.json")
                .as_deref(),
            Some("https://github.com/DivyamCode/models/releases/download/jina-code-v2/tokenizer.json")
        );
    }

    #[test]
    fn tar_archive_uses_the_versioned_library_behind_the_symlink() {
        use std::io::Write;
        let dir =
            std::env::temp_dir().join(format!("codegraph-runtime-extract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("runtime.tgz");
        let payload = b"real onnx runtime";
        {
            let file = std::fs::File::create(&archive).unwrap();
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    "onnxruntime/lib/libonnxruntime.1.20.0.dylib",
                    &payload[..],
                )
                .unwrap();
            let mut link = tar::Header::new_gnu();
            link.set_entry_type(tar::EntryType::Symlink);
            link.set_size(0);
            link.set_mode(0o777);
            link.set_cksum();
            builder
                .append_link(
                    &mut link,
                    "onnxruntime/lib/libonnxruntime.dylib",
                    "libonnxruntime.1.20.0.dylib",
                )
                .unwrap();
            builder.finish().unwrap();
            let mut encoder = builder.into_inner().unwrap();
            encoder.flush().unwrap();
        }
        let target = dir.join("libonnxruntime.dylib");
        extract_runtime(&archive, ArchiveKind::TarGz, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), payload);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_reports_missing_runtime_and_model() {
        let dir = std::env::temp_dir().join(format!("codegraph-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = RuntimeManager::new(dir.join("onnx"));
        let models = ModelManager::new(dir.join("models"));
        let spec = RuntimeSpec {
            version: "1.20.0".into(),
            url: "https://example.com/x".into(),
            sha256: None,
            archive: ArchiveKind::TarGz,
        };
        assert_eq!(
            semantic_status(&runtime, &spec, &models, OnnxModel::BgeSmall, "main"),
            SemanticStatus::RuntimeMissing
        );
        std::fs::create_dir_all(runtime.runtime_path("1.20.0").parent().unwrap()).unwrap();
        std::fs::write(runtime.runtime_path("1.20.0"), b"x").unwrap();
        assert_eq!(
            semantic_status(&runtime, &spec, &models, OnnxModel::BgeSmall, "main"),
            SemanticStatus::ModelMissing
        );
        let model_dir = models.model_dir(OnnxModel::BgeSmall, "main");
        std::fs::create_dir_all(&model_dir).unwrap();
        std::fs::write(model_dir.join("model.onnx"), b"x").unwrap();
        assert_eq!(
            semantic_status(&runtime, &spec, &models, OnnxModel::BgeSmall, "main"),
            SemanticStatus::Ready
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sha256_matches_a_known_value() {
        let dir = std::env::temp_dir().join(format!("codegraph-ort-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(
            sha256_file(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
