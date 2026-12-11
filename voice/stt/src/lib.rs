//! # stt
//!
//! A plug-and-play contract for turning audio into text — the speech
//! equivalent of `llm::LlmClient`. The trait is `Transcriber`; the one
//! implementation today runs Moonshine Base in-process via the
//! `transcribe-rs` crate, which loads the model's ONNX graphs through
//! ONNX Runtime (the `ort` crate). That's what "no Python runtime, no
//! external API server" actually means here: the model runs inside this
//! process, not behind a subprocess or an HTTP call. Unlike whisper.cpp,
//! `ort` ships prebuilt binaries, so there's no cmake build step either.
//!
//! This crate knows nothing about audio capture, resampling, or file
//! formats — it takes 16kHz mono `f32` PCM samples and nothing else.
//! Getting audio into that shape is the caller's job, same as mapping
//! `Episode` into `ChatMessage` is the caller's job for `llm`.

use std::path::Path;

use anyhow::anyhow;
use transcribe_rs::onnx::moonshine::{MoonshineModel, MoonshineVariant};
use transcribe_rs::onnx::Quantization;
use transcribe_rs::{SpeechModel, TranscribeOptions};

/// The whole contract: samples in, text out. `&mut self` because ONNX
/// Runtime sessions carry inference state (e.g. the decoder's KV cache)
/// that `transcribe_rs::SpeechModel` mutates per call.
pub trait Transcriber: Send {
    /// `samples` must be 16kHz, mono, `f32` PCM — Moonshine's required
    /// input shape. Blocking and CPU/GPU-bound, not async: there's no
    /// I/O here to wait on, just inference. Callers on an async runtime
    /// should run this via `spawn_blocking`.
    fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<String>;
}

/// Picks the ONNX Runtime accelerator for every model loaded after this call.
/// `"cpu"` forces CPU (the server's default: faster for Moonshine Base);
/// `"coreml"` forces CoreML; `"auto"` lets ONNX Runtime pick (CoreML on macOS).
/// Unset, transcribe-rs uses `"auto"`. Returns the
/// accelerator chosen, or an error naming the bad value.
pub fn set_accelerator(name: &str) -> anyhow::Result<String> {
    let pref: transcribe_rs::OrtAccelerator = name.parse().map_err(|e: String| anyhow!(e))?;
    transcribe_rs::set_ort_accelerator(pref);
    Ok(pref.to_string())
}

/// The accelerators this build can use (always includes CPU; CoreML when
/// built with the `ort-coreml` feature, which this crate enables).
pub fn available_accelerators() -> Vec<String> {
    transcribe_rs::OrtAccelerator::available().iter().map(|a| a.to_string()).collect()
}

/// Runs Moonshine Base (the English checkpoint) via `transcribe-rs`'s ONNX
/// Runtime backend.
pub struct MoonshineTranscriber {
    model: MoonshineModel,
}

impl MoonshineTranscriber {
    /// Loads a Moonshine model directory (`encoder_model.onnx`,
    /// `decoder_model_merged.onnx`, `tokenizer.json` — see
    /// `models/fetch.sh`). This only reads and validates the ONNX graphs,
    /// so one `MoonshineTranscriber` can be built once at startup and
    /// reused for every request.
    pub fn load(model_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let model_dir = model_dir.as_ref();
        let model = MoonshineModel::load(model_dir, MoonshineVariant::Base, &Quantization::default())
            .map_err(|e| anyhow!("failed to load Moonshine model at {}: {e}", model_dir.display()))?;
        Ok(Self { model })
    }
}

impl Transcriber for MoonshineTranscriber {
    fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<String> {
        // Moonshine only accepts 0.1s-64s of audio per call (see
        // transcribe-rs's `generate()`); the browser-side recorder (see
        // `app/src/lib/brain-voice.ts`) keeps mic utterances well under that.
        let result = self
            .model
            .transcribe(samples, &TranscribeOptions::default())
            .map_err(|e| anyhow!("moonshine inference failed: {e}"))?;
        Ok(result.text.trim().to_string())
    }
}
