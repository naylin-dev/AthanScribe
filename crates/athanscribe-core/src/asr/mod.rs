//! Pluggable speech-recognition (ASR) interface.
//!
//! The pipeline talks to any backend through the async [`Transcriber`] trait.
//! Real local runners (GGUF/ONNX) and optional Python sidecars plug in behind
//! the same boundary without pulling ML dependencies into `athanscribe-core`.

pub mod mock;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod qwen3_asr;
pub mod runners;

use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::audio::CancelToken;
use crate::error::Result;

pub use mock::{MOCK_SAMPLE_TEXTS, MockTranscriber};
#[cfg(feature = "onnx")]
pub use onnx::{
    OnnxCtcTranscriber, decode_ctc_ids, decode_ctc_logits, load_ctc_vocab,
};
pub use qwen3_asr::{
    DEFAULT_QWEN3_TIMEOUT, LLAMA_SERVER_ENV, QWEN3_TIMEOUT_ENV, Qwen3AsrTranscriber,
};
pub use runners::{LocalModelRunner, PythonSidecarTranscriber, SIDECAR_SCRIPT};

/// One audio chunk handed to a transcriber.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionRequest {
    /// Index of the chunk within the job's chunk sequence.
    pub chunk_index: u32,
    /// Path of the normalized WAV chunk on disk.
    pub audio_path: PathBuf,
    /// Start offset of the chunk on the job timeline, in milliseconds.
    pub start_ms: i64,
    /// End offset of the chunk on the job timeline, in milliseconds.
    pub end_ms: i64,
    /// BCP-47-ish language code (for example `my` for Burmese).
    pub language: String,
}

impl TranscriptionRequest {
    /// Duration of this chunk in milliseconds.
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// One transcript segment produced by a transcriber.
///
/// Timestamps are absolute offsets on the job timeline (not relative to the
/// chunk), so the pipeline can persist them directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribedSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub speaker: Option<String>,
}

/// Result of transcribing one chunk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkTranscription {
    pub segments: Vec<TranscribedSegment>,
}

impl ChunkTranscription {
    /// Build a transcription from segments.
    pub fn new(segments: Vec<TranscribedSegment>) -> Self {
        Self { segments }
    }

    /// Whether the transcriber produced no speech.
    pub fn is_empty(&self) -> bool {
        self.segments.iter().all(|s| s.text.trim().is_empty())
    }
}

/// Async speech-recognition backend.
///
/// Implementations must be `Send + Sync` so they can be shared across tasks
/// (for example behind an `Arc<dyn Transcriber>` in the desktop app).
#[async_trait]
pub trait Transcriber: Send + Sync {
    /// Human-readable backend name (for logs and UI).
    fn name(&self) -> &str;

    /// Prepare job-scoped state before the first chunk is transcribed.
    ///
    /// Backends that can keep a model loaded across chunks (the Python
    /// sidecar worker) start their session here, so the model is loaded once
    /// per job instead of once per chunk. The pipeline calls this once per job
    /// and always follows it with [`Transcriber::end_job`]. Default: nothing
    /// to do.
    async fn begin_job(&self, cancel: Option<&CancelToken>) -> Result<()> {
        let _ = cancel;
        Ok(())
    }

    /// Release job-scoped state after the last chunk, including after errors
    /// and cancellation. Best-effort; the pipeline ignores failures.
    async fn end_job(&self) {}

    /// Transcribe one audio chunk.
    ///
    /// `cancel` is the pipeline's cancellation token. Backends that can abort
    /// an in-flight chunk (the sidecar adapter kills its child process) return
    /// [`crate::error::CoreError::Cancelled`] promptly; backends that cannot
    /// interrupt an in-flight inference (blocking native ONNX Runtime calls)
    /// check it before and after each chunk and document that limit.
    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription>;
}

/// Resolves as soon as `cancel` is cancelled; pends forever when `None`.
pub(crate) async fn wait_for_cancel(cancel: Option<&CancelToken>) {
    match cancel {
        Some(token) => token.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}
