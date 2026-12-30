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
pub mod tinyasr;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
pub use tinyasr::{TINYASR_VAD_FILENAME, TinyAsrTranscriber};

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

/// How awaiting an external process or request ended before it completed.
pub(crate) enum Interruptible<T> {
    Done(T),
    Cancelled,
    TimedOut,
}

/// Await `future` until it completes, cancellation is requested, or the
/// timeout elapses.
pub(crate) async fn run_interruptible<F: std::future::Future>(
    future: F,
    cancel: Option<&CancelToken>,
    timeout: Option<Duration>,
) -> Interruptible<F::Output> {
    tokio::pin!(future);
    tokio::select! {
        biased;
        _ = wait_for_cancel(cancel) => Interruptible::Cancelled,
        _ = wait_for_timeout(timeout) => Interruptible::TimedOut,
        output = &mut future => Interruptible::Done(output),
    }
}

pub(crate) async fn wait_for_timeout(timeout: Option<Duration>) {
    match timeout {
        Some(timeout) => tokio::time::sleep(timeout).await,
        None => std::future::pending::<()>().await,
    }
}

/// Kill the child and reap it so no zombie process is left behind.
pub(crate) async fn terminate_child(child: &mut tokio::process::Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

/// Stderr captured so far from an external process, trimmed for errors.
pub(crate) fn stderr_detail(stderr: &Arc<Mutex<Vec<u8>>>) -> String {
    let bytes = match stderr.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    if text.is_empty() {
        "no error output".to_string()
    } else {
        text
    }
}

/// Parse a timeout override in whole seconds (`None` when absent, zero or invalid).
pub(crate) fn parse_timeout_override(value: Option<&str>) -> Option<Duration> {
    let secs = value?.trim().parse::<u64>().ok()?;
    if secs == 0 {
        None
    } else {
        Some(Duration::from_secs(secs))
    }
}
