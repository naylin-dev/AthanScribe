//! Adapters for real local runners and optional external sidecars.
//!
//! [`PythonSidecarTranscriber`] is a real execution path: it spawns an
//! external sidecar process, checks that the program, script and model file
//! exist, and speaks the JSON protocol described in
//! `crates/athanscribe-core/sidecar/athanscribe_sidecar.py` (bundled as
//! [`SIDECAR_SCRIPT`]). In worker mode (the default) one long-lived
//! `--worker` process per job loads the model once and transcribes every
//! chunk over a line-per-message JSON protocol; legacy scripts that only
//! support one process per chunk can opt out with
//! [`PythonSidecarTranscriber::with_per_chunk`].
//!
//! [`LocalModelRunner`] remains an in-process adapter stub for future native
//! GGUF/ONNX execution without an external process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::asr::{
    ChunkTranscription, Interruptible, TranscribedSegment, Transcriber, TranscriptionRequest,
    parse_timeout_override, run_interruptible, stderr_detail, terminate_child, wait_for_cancel,
    wait_for_timeout,
};
use crate::audio::CancelToken;
use crate::error::{CoreError, Result};
use crate::models::ModelBackend;

/// The bundled reference sidecar script (Python, stdlib only).
pub const SIDECAR_SCRIPT: &str = include_str!("../../sidecar/athanscribe_sidecar.py");

/// Environment variable overriding the per-chunk sidecar timeout, in seconds.
pub const SIDECAR_TIMEOUT_ENV: &str = "ATHANSCRIBE_SIDECAR_TIMEOUT_SECS";

/// Default per-chunk sidecar timeout used when none is configured.
pub const DEFAULT_SIDECAR_TIMEOUT: Duration = Duration::from_secs(600);

/// Per-chunk timeout from [`SIDECAR_TIMEOUT_ENV`], else [`DEFAULT_SIDECAR_TIMEOUT`].
fn default_sidecar_timeout() -> Duration {
    let Ok(value) = std::env::var(SIDECAR_TIMEOUT_ENV) else {
        return DEFAULT_SIDECAR_TIMEOUT;
    };
    parse_timeout_override(Some(&value)).unwrap_or_else(|| {
        eprintln!(
            "athanscribe: ignoring invalid {SIDECAR_TIMEOUT_ENV}=`{value}`; using {} s",
            DEFAULT_SIDECAR_TIMEOUT.as_secs()
        );
        DEFAULT_SIDECAR_TIMEOUT
    })
}

/// Adapter boundary for a future in-process local quantized runner (GGUF/ONNX).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModelRunner {
    /// Path to the downloaded model weights.
    pub model_path: PathBuf,
    /// Which native runtime will execute the weights.
    pub backend: ModelBackend,
    /// Language hint forwarded to the model.
    pub language: String,
}

impl LocalModelRunner {
    /// Create a runner for `model_path` on `backend`.
    pub fn new(model_path: impl Into<PathBuf>, backend: ModelBackend) -> Self {
        Self {
            model_path: model_path.into(),
            backend,
            language: "my".to_string(),
        }
    }

    /// Override the language hint.
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }
}

#[async_trait]
impl Transcriber for LocalModelRunner {
    fn name(&self) -> &str {
        match self.backend {
            ModelBackend::Gguf => "local-gguf-runner",
            ModelBackend::Onnx => "local-onnx-runner",
            ModelBackend::Seamless => "local-seamless-runner",
            ModelBackend::CustomSidecar => "local-custom-sidecar-runner",
            ModelBackend::Qwen3Asr => "local-qwen3-asr-runner",
            ModelBackend::TinyAsr => "local-tinyasr-runner",
        }
    }

    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }
        if !self.model_path.exists() {
            return Err(CoreError::Model(format!(
                "model file not found at `{}`; download the model again from the Models tab",
                self.model_path.display()
            )));
        }
        Err(CoreError::Asr(format!(
            "{}: in-process GGUF/ONNX inference is not implemented yet; \
             select an installed model through the Python sidecar adapter instead \
             (chunk {} at {}..{} ms)",
            self.name(),
            request.chunk_index,
            request.start_ms,
            request.end_ms
        )))
    }
}

/// Real external-process adapter that runs the AthanScribe Python sidecar
/// (or any script speaking the same JSON protocol).
///
/// In worker mode (default) one long-lived `--worker` process is started per
/// job in [`Transcriber::begin_job`] and reused for every chunk, so the model
/// is loaded once. With [`PythonSidecarTranscriber::with_per_chunk`] (used
/// for legacy custom scripts) each chunk gets its own one-shot process.
///
/// The worker session is stored on this instance, so one instance serves one
/// job at a time; run concurrent jobs with separate instances.
pub struct PythonSidecarTranscriber {
    /// Interpreter or runner executable (for example `python3`).
    pub program: String,
    /// Script implementing the sidecar protocol.
    pub script_path: PathBuf,
    /// Installed local model file/directory (or Hugging Face repo id) passed
    /// via `--model`.
    pub model_path: Option<PathBuf>,
    /// Whether `model_path` must exist on the local filesystem.
    pub require_local_model: bool,
    /// Optional vocabulary/tokenizer file passed via `--vocab`.
    pub vocab_path: Option<PathBuf>,
    /// Extra arguments appended to every invocation (e.g. `--backend onnx`).
    pub args: Vec<String>,
    /// Per-chunk timeout; defaults to [`DEFAULT_SIDECAR_TIMEOUT`] (or
    /// `ATHANSCRIBE_SIDECAR_TIMEOUT_SECS` when set).
    pub timeout: Option<Duration>,
    /// Use one long-lived `--worker` process per job (model loaded once)
    /// instead of one process per chunk.
    pub worker: bool,
    /// Running job-scoped worker, if any (only in worker mode).
    session: Mutex<Option<SidecarWorker>>,
}

impl std::fmt::Debug for PythonSidecarTranscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PythonSidecarTranscriber")
            .field("program", &self.program)
            .field("script_path", &self.script_path)
            .field("model_path", &self.model_path)
            .field("require_local_model", &self.require_local_model)
            .field("vocab_path", &self.vocab_path)
            .field("args", &self.args)
            .field("timeout", &self.timeout)
            .field("worker", &self.worker)
            .finish_non_exhaustive()
    }
}

impl Clone for PythonSidecarTranscriber {
    fn clone(&self) -> Self {
        Self {
            program: self.program.clone(),
            script_path: self.script_path.clone(),
            model_path: self.model_path.clone(),
            require_local_model: self.require_local_model,
            vocab_path: self.vocab_path.clone(),
            args: self.args.clone(),
            timeout: self.timeout,
            worker: self.worker,
            session: Mutex::new(None),
        }
    }
}

impl PartialEq for PythonSidecarTranscriber {
    fn eq(&self, other: &Self) -> bool {
        self.program == other.program
            && self.script_path == other.script_path
            && self.model_path == other.model_path
            && self.require_local_model == other.require_local_model
            && self.vocab_path == other.vocab_path
            && self.args == other.args
            && self.timeout == other.timeout
            && self.worker == other.worker
    }
}

impl Eq for PythonSidecarTranscriber {}

impl PythonSidecarTranscriber {
    /// Build a sidecar adapter for `program script_path`.
    pub fn new(program: impl Into<String>, script_path: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            script_path: script_path.into(),
            model_path: None,
            require_local_model: true,
            vocab_path: None,
            args: Vec::new(),
            timeout: Some(default_sidecar_timeout()),
            worker: true,
            session: Mutex::new(None),
        }
    }

    /// Use one long-lived `--worker` process per job (the default).
    pub fn with_worker(mut self) -> Self {
        self.worker = true;
        self
    }

    /// Run one sidecar process per chunk instead of a long-lived worker;
    /// required for legacy scripts that do not implement `--worker`.
    pub fn with_per_chunk(mut self) -> Self {
        self.worker = false;
        self
    }

    /// Pass a local model file/directory via `--model`; it must exist on disk.
    pub fn with_model_path(mut self, model_path: impl Into<PathBuf>) -> Self {
        self.model_path = Some(model_path.into());
        self.require_local_model = true;
        self
    }

    /// Pass a model reference that the runtime resolves itself (for example a
    /// Hugging Face `owner/repo` id) via `--model`.
    pub fn with_model_reference(mut self, reference: impl Into<PathBuf>) -> Self {
        self.model_path = Some(reference.into());
        self.require_local_model = false;
        self
    }

    /// Pass an optional vocabulary/tokenizer file via `--vocab`.
    pub fn with_vocab_path(mut self, vocab_path: impl Into<PathBuf>) -> Self {
        self.vocab_path = Some(vocab_path.into());
        self
    }

    /// Append an extra argument for the sidecar process.
    pub fn with_arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Abort a chunk if the sidecar exceeds `timeout`.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Check that the interpreter, script and model file are present.
    ///
    /// Returns [`CoreError::ToolMissing`] when the interpreter is not on
    /// `PATH`, and [`CoreError::Model`] with an actionable message when the
    /// script or model file is missing.
    pub async fn check_available(&self) -> Result<()> {
        let status = tokio::process::Command::new(&self.program)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => CoreError::ToolMissing(self.program.clone()),
                _ => CoreError::Io(err),
            })?;
        if !status.success() {
            return Err(CoreError::Asr(format!(
                "sidecar interpreter `{}` failed to start; install it or set ATHANSCRIBE_PYTHON",
                self.program
            )));
        }

        if !self.script_path.is_file() {
            return Err(CoreError::Model(format!(
                "sidecar script not found at `{}`; reinstall the app or set ATHANSCRIBE_SIDECAR_SCRIPT",
                self.script_path.display()
            )));
        }

        if self.require_local_model
            && let Some(model_path) = &self.model_path
            && !model_path.exists()
        {
            return Err(CoreError::Model(format!(
                "model file not found at `{}`; download the model again from the Models tab",
                model_path.display()
            )));
        }

        if let Some(vocab_path) = &self.vocab_path
            && !vocab_path.is_file()
        {
            return Err(CoreError::Model(format!(
                "vocabulary file not found at `{}`; download or re-register the model",
                vocab_path.display()
            )));
        }

        Ok(())
    }

    fn build_command(&self, request: &TranscriptionRequest) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .arg(&self.script_path)
            .arg("--audio")
            .arg(&request.audio_path)
            .arg("--start-ms")
            .arg(request.start_ms.to_string())
            .arg("--end-ms")
            .arg(request.end_ms.to_string())
            .arg("--language")
            .arg(&request.language);
        if let Some(model_path) = &self.model_path {
            command.arg("--model").arg(model_path);
        }
        if let Some(vocab_path) = &self.vocab_path {
            command.arg("--vocab").arg(vocab_path);
        }
        command.args(&self.args);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }
}

/// How awaiting the sidecar child ended before its exit status was known.
enum WaitOutcome {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
    TimedOut,
}

/// Read a child pipe to EOF; returns empty bytes for a missing pipe or a
/// cancelled/aborted reader.
async fn read_pipe<R: tokio::io::AsyncRead + Unpin>(pipe: Option<R>) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut buffer = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_end(&mut buffer).await;
    }
    buffer
}

fn spawn_error(program: &str, err: std::io::Error) -> CoreError {
    match err.kind() {
        std::io::ErrorKind::NotFound => CoreError::ToolMissing(program.to_string()),
        _ => CoreError::Io(err),
    }
}

/// Request line written to a `--worker` sidecar process on stdin.
#[derive(Debug, Serialize)]
struct WorkerRequest<'a> {
    chunk_index: u32,
    audio: String,
    start_ms: i64,
    end_ms: i64,
    language: &'a str,
}

/// One protocol line read from a `--worker` sidecar process on stdout.
#[derive(Debug, Default, Deserialize)]
struct WorkerMessage {
    #[serde(default)]
    ready: Option<bool>,
    #[serde(default)]
    chunk_index: Option<u32>,
    #[serde(default)]
    segments: Option<Vec<TranscribedSegment>>,
    #[serde(default)]
    error: Option<String>,
}

/// A running `--worker` sidecar process: one per job, model loaded once.
struct SidecarWorker {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::sync::mpsc::UnboundedReceiver<String>,
    stderr: Arc<Mutex<Vec<u8>>>,
    /// Responses that arrived ahead of the chunk they belong to, keyed by
    /// `chunk_index`, so out-of-order worker output still lines up.
    pending: HashMap<u32, ChunkTranscription>,
}

impl PythonSidecarTranscriber {
    /// Actionable error for a chunk that exceeded the configured timeout.
    fn timeout_error(&self, chunk_index: u32) -> CoreError {
        let timeout = self.timeout.unwrap_or_default();
        CoreError::Asr(format!(
            "sidecar timed out after {} ms on chunk {}; raise {} to allow longer chunks",
            timeout.as_millis(),
            chunk_index,
            SIDECAR_TIMEOUT_ENV
        ))
    }

    /// Spawn the sidecar for one chunk and wait for it to finish.
    ///
    /// The wait ends early on cancellation (the child is killed and reaped,
    /// then [`CoreError::Cancelled`] is returned) or after the configured
    /// timeout (killed, reaped, then an actionable [`CoreError::Asr`]).
    async fn run_sidecar(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<std::process::Output> {
        let mut child = self
            .build_command(request)
            .spawn()
            .map_err(|err| spawn_error(&self.program, err))?;

        // Drain both pipes in background tasks so a chatty child cannot block
        // on a full pipe while we wait for it to exit.
        let stdout_reader = tokio::spawn(read_pipe(child.stdout.take()));
        let stderr_reader = tokio::spawn(read_pipe(child.stderr.take()));

        let outcome = {
            let wait = child.wait();
            tokio::pin!(wait);
            tokio::select! {
                biased;
                _ = wait_for_cancel(cancel) => WaitOutcome::Cancelled,
                _ = wait_for_timeout(self.timeout) => WaitOutcome::TimedOut,
                status = &mut wait => WaitOutcome::Exited(status),
            }
        };

        let status = match outcome {
            WaitOutcome::Cancelled => {
                terminate_child(&mut child).await;
                stdout_reader.abort();
                stderr_reader.abort();
                return Err(CoreError::Cancelled);
            }
            WaitOutcome::TimedOut => {
                terminate_child(&mut child).await;
                stdout_reader.abort();
                stderr_reader.abort();
                return Err(self.timeout_error(request.chunk_index));
            }
            WaitOutcome::Exited(status) => {
                status.map_err(|err| spawn_error(&self.program, err))?
            }
        };

        let stdout = stdout_reader.await.unwrap_or_default();
        let stderr = stderr_reader.await.unwrap_or_default();
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    }

    /// Command for the long-lived `--worker` process (model loaded once).
    fn build_worker_command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.program);
        command.arg(&self.script_path).arg("--worker");
        if let Some(model_path) = &self.model_path {
            command.arg("--model").arg(model_path);
        }
        if let Some(vocab_path) = &self.vocab_path {
            command.arg("--vocab").arg(vocab_path);
        }
        command.args(&self.args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    fn lock_session(&self) -> std::sync::MutexGuard<'_, Option<SidecarWorker>> {
        match self.session.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Start a `--worker` process and wait for its `{"ready": true}` line.
    ///
    /// The model is loaded once during startup; a startup failure (non-zero
    /// exit, invalid ready line, timeout or cancellation) kills and reaps the
    /// child before returning.
    async fn start_worker(&self, cancel: Option<&CancelToken>) -> Result<SidecarWorker> {
        let mut child = self
            .build_worker_command()
            .spawn()
            .map_err(|err| spawn_error(&self.program, err))?;

        let Some(stdin) = child.stdin.take() else {
            terminate_child(&mut child).await;
            return Err(CoreError::Asr(
                "sidecar worker has no stdin pipe".to_string(),
            ));
        };

        let stderr: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut pipe) = child.stderr.take() {
            let buffer = Arc::clone(&stderr);
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut chunk = [0u8; 2048];
                loop {
                    match pipe.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if let Ok(mut guard) = buffer.lock() {
                                guard.extend_from_slice(&chunk[..read]);
                                if guard.len() > 8192 {
                                    let cut = guard.len() - 8192;
                                    guard.drain(..cut);
                                }
                            }
                        }
                    }
                }
            });
        }

        let (line_tx, lines) = tokio::sync::mpsc::unbounded_channel();
        if let Some(pipe) = child.stdout.take() {
            tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let mut reader = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    if line_tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }

        let mut worker = SidecarWorker {
            child,
            stdin,
            lines,
            stderr,
            pending: HashMap::new(),
        };

        let ready_line = match run_interruptible(worker.lines.recv(), cancel, self.timeout).await {
            Interruptible::Cancelled => {
                terminate_child(&mut worker.child).await;
                return Err(CoreError::Cancelled);
            }
            Interruptible::TimedOut => {
                let timeout = self.timeout.unwrap_or_default();
                terminate_child(&mut worker.child).await;
                return Err(CoreError::Asr(format!(
                    "sidecar worker did not become ready within {} ms; raise {} to allow a slower model load",
                    timeout.as_millis(),
                    SIDECAR_TIMEOUT_ENV
                )));
            }
            Interruptible::Done(None) => {
                terminate_child(&mut worker.child).await;
                return Err(CoreError::Asr(format!(
                    "sidecar worker exited during startup: {}",
                    stderr_detail(&worker.stderr)
                )));
            }
            Interruptible::Done(Some(line)) => line,
        };

        let trimmed = ready_line.trim();
        let parsed = serde_json::from_str::<WorkerMessage>(trimmed);
        match parsed {
            Ok(message) if message.ready == Some(true) => Ok(worker),
            Ok(_) => {
                let preview: String = trimmed.chars().take(200).collect();
                terminate_child(&mut worker.child).await;
                Err(CoreError::Asr(format!(
                    "sidecar worker did not report ready (expected {{\"ready\": true}}; got: {preview})"
                )))
            }
            Err(err) => {
                let preview: String = trimmed.chars().take(200).collect();
                terminate_child(&mut worker.child).await;
                Err(CoreError::Asr(format!(
                    "invalid sidecar worker ready line: {err} (line started with: {preview})"
                )))
            }
        }
    }

    /// Send one chunk request to the running worker and read responses until
    /// the one tagged with this chunk's `chunk_index` arrives.
    ///
    /// Returns the result and whether the worker is still healthy and should
    /// be kept for the next chunk.
    async fn transcribe_with_worker(
        &self,
        worker: &mut SidecarWorker,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> (Result<ChunkTranscription>, bool) {
        if let Some(transcription) = worker.pending.remove(&request.chunk_index) {
            return (Ok(transcription), true);
        }

        let line = match serde_json::to_string(&WorkerRequest {
            chunk_index: request.chunk_index,
            audio: request.audio_path.to_string_lossy().to_string(),
            start_ms: request.start_ms,
            end_ms: request.end_ms,
            language: &request.language,
        }) {
            Ok(line) => line,
            Err(err) => {
                return (
                    Err(CoreError::Asr(format!(
                        "could not encode worker request for chunk {}: {err}",
                        request.chunk_index
                    ))),
                    true,
                );
            }
        };

        let wrote = {
            use tokio::io::AsyncWriteExt;
            let write = async {
                worker.stdin.write_all(line.as_bytes()).await?;
                worker.stdin.write_all(b"\n").await?;
                worker.stdin.flush().await
            };
            run_interruptible(write, cancel, self.timeout).await
        };
        match wrote {
            Interruptible::Cancelled => {
                terminate_child(&mut worker.child).await;
                return (Err(CoreError::Cancelled), false);
            }
            Interruptible::TimedOut => {
                terminate_child(&mut worker.child).await;
                return (Err(self.timeout_error(request.chunk_index)), false);
            }
            Interruptible::Done(Err(err)) => {
                terminate_child(&mut worker.child).await;
                return (
                    Err(CoreError::Asr(format!(
                        "failed to send chunk {} to sidecar worker: {err}",
                        request.chunk_index
                    ))),
                    false,
                );
            }
            Interruptible::Done(Ok(())) => {}
        }

        let deadline = self
            .timeout
            .map(|timeout| tokio::time::Instant::now() + timeout);
        loop {
            let remaining = deadline.map(|deadline| {
                deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .max(Duration::from_millis(1))
            });
            let waited = run_interruptible(worker.lines.recv(), cancel, remaining).await;
            let line = match waited {
                Interruptible::Cancelled => {
                    terminate_child(&mut worker.child).await;
                    return (Err(CoreError::Cancelled), false);
                }
                Interruptible::TimedOut => {
                    terminate_child(&mut worker.child).await;
                    return (Err(self.timeout_error(request.chunk_index)), false);
                }
                Interruptible::Done(None) => {
                    terminate_child(&mut worker.child).await;
                    return (
                        Err(CoreError::Asr(format!(
                            "sidecar worker exited while transcribing chunk {}: {}",
                            request.chunk_index,
                            stderr_detail(&worker.stderr)
                        ))),
                        false,
                    );
                }
                Interruptible::Done(Some(line)) => line,
            };

            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message = match serde_json::from_str::<WorkerMessage>(trimmed) {
                Ok(message) => message,
                Err(err) => {
                    let preview: String = trimmed.chars().take(200).collect();
                    terminate_child(&mut worker.child).await;
                    return (
                        Err(CoreError::Asr(format!(
                            "invalid sidecar worker output on chunk {}: {err} (line started with: {preview})",
                            request.chunk_index
                        ))),
                        false,
                    );
                }
            };
            if message.ready == Some(true) && message.chunk_index.is_none() {
                continue;
            }
            let Some(chunk_index) = message.chunk_index else {
                terminate_child(&mut worker.child).await;
                return (
                    Err(CoreError::Asr(format!(
                        "sidecar worker sent a message without chunk_index while transcribing chunk {}",
                        request.chunk_index
                    ))),
                    false,
                );
            };
            if let Some(error) = message.error {
                return (
                    Err(CoreError::Asr(format!(
                        "sidecar worker failed on chunk {chunk_index}: {error}"
                    ))),
                    true,
                );
            }
            let transcription = ChunkTranscription::new(message.segments.unwrap_or_default());
            if chunk_index == request.chunk_index {
                return (Ok(transcription), true);
            }
            // A response for another chunk: keep it keyed by chunk_index so a
            // worker that answers out of order still lines up.
            worker.pending.insert(chunk_index, transcription);
        }
    }

    /// One-shot transcription with a dedicated sidecar process for this chunk.
    async fn transcribe_one_shot(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        self.check_available().await?;
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }

        let output = self.run_sidecar(request, cancel).await?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(CoreError::Asr(format!(
                "sidecar exited with status {:?} on chunk {}: {}",
                output.status.code(),
                request.chunk_index,
                if stderr.is_empty() {
                    "no error output"
                } else {
                    stderr.as_str()
                }
            )));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Asr(format!(
                "sidecar produced no output on chunk {}; expected JSON {{\"segments\": [...]}}",
                request.chunk_index
            )));
        }

        serde_json::from_str::<ChunkTranscription>(trimmed).map_err(|err| {
            let preview: String = trimmed.chars().take(200).collect();
            CoreError::Asr(format!(
                "invalid sidecar JSON output on chunk {}: {err} (stdout started with: {preview})",
                request.chunk_index
            ))
        })
    }
}

#[async_trait]
impl Transcriber for PythonSidecarTranscriber {
    fn name(&self) -> &str {
        "python-sidecar-transcriber"
    }

    async fn begin_job(&self, cancel: Option<&CancelToken>) -> Result<()> {
        if !self.worker {
            return Ok(());
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }
        self.check_available().await?;
        let worker = self.start_worker(cancel).await?;
        let stale = self.lock_session().take();
        if let Some(mut stale) = stale {
            terminate_child(&mut stale.child).await;
        }
        *self.lock_session() = Some(worker);
        Ok(())
    }

    async fn end_job(&self) {
        let worker = self.lock_session().take();
        if let Some(mut worker) = worker {
            terminate_child(&mut worker.child).await;
        }
    }

    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }
        if !request.audio_path.is_file() {
            return Err(CoreError::Asr(format!(
                "audio chunk not found at `{}` (chunk {})",
                request.audio_path.display(),
                request.chunk_index
            )));
        }

        let session = self.lock_session().take();
        match session {
            Some(mut worker) => {
                let (result, healthy) =
                    self.transcribe_with_worker(&mut worker, request, cancel).await;
                if healthy {
                    *self.lock_session() = Some(worker);
                }
                result
            }
            None => self.transcribe_one_shot(request, cancel).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use std::fs;
    use std::path::Path;

    fn request(audio: &Path, chunk_index: u32) -> TranscriptionRequest {
        TranscriptionRequest {
            chunk_index,
            audio_path: audio.to_path_buf(),
            start_ms: 58_000,
            end_ms: 118_000,
            language: "my".to_string(),
        }
    }

    #[tokio::test]
    async fn local_runner_stub_reports_missing_and_unimplemented() {
        let missing = LocalModelRunner::new("/nonexistent/model.gguf", ModelBackend::Gguf);
        assert_eq!(missing.name(), "local-gguf-runner");
        let err = missing
            .transcribe(&request(Path::new("/tmp/chunk_0000.wav"), 0), None)
            .await
            .expect_err("stub");
        assert!(matches!(err, CoreError::Model(m) if m.contains("model file not found")));

        let existing = std::env::temp_dir();
        let runner = LocalModelRunner::new(&existing, ModelBackend::Onnx);
        assert_eq!(runner.name(), "local-onnx-runner");
        let err = runner
            .transcribe(&request(Path::new("/tmp/chunk_0000.wav"), 0), None)
            .await
            .expect_err("stub");
        assert!(matches!(err, CoreError::Asr(m) if m.contains("not implemented yet")));
    }

    #[test]
    fn bundled_sidecar_script_is_available() {
        assert!(SIDECAR_SCRIPT.contains("def main"));
        assert!(SIDECAR_SCRIPT.contains("--start-ms"));
        assert!(SIDECAR_SCRIPT.contains("--worker"));
        assert!(SIDECAR_SCRIPT.contains("\"ready\""));
        assert!(SIDECAR_SCRIPT.contains("sys.stdin.reconfigure"));
        assert!(SIDECAR_SCRIPT.contains("looks_like_hf_repo"));
        assert!(SIDECAR_SCRIPT.contains("hf_hub_download"));
        assert!(SIDECAR_SCRIPT.contains("seamless"));
        assert!(SIDECAR_SCRIPT.contains("gguf"));
        assert!(SIDECAR_SCRIPT.contains("custom_sidecar"));
        assert!(SIDECAR_SCRIPT.contains("load_custom_sidecar"));
        assert!(SIDECAR_SCRIPT.contains("transcribe.py"));
    }

    #[tokio::test]
    async fn sidecar_reports_missing_interpreter_script_and_model() {
        let work = TempWorkDir::new("athanscribe-sidecar-check").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");

        // Missing interpreter.
        let transcriber = PythonSidecarTranscriber::new("definitely-not-a-python-xyz", &audio);
        let err = transcriber
            .transcribe(&request(&audio, 0), None)
            .await
            .expect_err("missing interpreter");
        assert!(
            matches!(err, CoreError::ToolMissing(tool) if tool == "definitely-not-a-python-xyz")
        );

        crate::skip_test_if_missing_tool!(
            sidecar_reports_missing_interpreter_script_and_model,
            "python3",
            "python3 not installed"
        );

        // Missing script.
        let transcriber = PythonSidecarTranscriber::new("python3", work.path().join("missing.py"));
        let err = transcriber
            .transcribe(&request(&audio, 0), None)
            .await
            .expect_err("missing script");
        assert!(matches!(err, CoreError::Model(m) if m.contains("sidecar script not found")));

        // Missing model file.
        let script = work.path().join("sidecar.py");
        fs::write(&script, "print('{}')").expect("script");
        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_model_path(work.path().join("missing-model.bin"));
        let err = transcriber
            .transcribe(&request(&audio, 0), None)
            .await
            .expect_err("missing model");
        assert!(matches!(err, CoreError::Model(m) if m.contains("model file not found")));
    }

    const STUB_SCRIPT: &str = r#"
import argparse, json, sys
if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8")
parser = argparse.ArgumentParser()
parser.add_argument("--audio")
parser.add_argument("--model", default=None)
parser.add_argument("--start-ms", type=int, default=0)
parser.add_argument("--end-ms", type=int, default=0)
parser.add_argument("--language", default="my")
parser.add_argument("--backend", default=None)
parser.add_argument("--vocab", default=None)
parser.add_argument("--mode", default="ok")
args, extras = parser.parse_known_args()
if args.mode == "fail":
    sys.stderr.write("faster-whisper is not installed")
    sys.exit(3)
if args.mode == "garbage":
    print("not json at all")
    sys.exit(0)
segments = [{
    "start_ms": args.start_ms + 500,
    "end_ms": args.start_ms + 2500,
    "text": "မင်္ဂလာပါ chunk " + str(args.start_ms) + " vocab=" + str(args.vocab) + " extras=" + ",".join(extras),
    "speaker": None,
}]
json.dump({"segments": segments}, sys.stdout, ensure_ascii=False)
sys.stdout.write("\n")
"#;

    #[tokio::test]
    async fn sidecar_executes_process_and_parses_json_protocol() {
        crate::skip_test_if_missing_tool!(
            sidecar_executes_process_and_parses_json_protocol,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-run").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let model = work.path().join("model.bin");
        fs::write(&model, b"weights").expect("model");
        let script = work.path().join("stub_sidecar.py");
        fs::write(&script, STUB_SCRIPT).expect("script");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_model_path(&model)
            .with_arg("--backend")
            .with_arg("seamless")
            .with_timeout(Duration::from_secs(20));
        transcriber.check_available().await.expect("available");

        let result = transcriber
            .transcribe(&request(&audio, 4), None)
            .await
            .expect("sidecar output");
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.segments[0].start_ms, 58_500);
        assert_eq!(result.segments[0].end_ms, 60_500);
        assert!(result.segments[0].text.starts_with("မင်္ဂလာပါ chunk 58000"));
        assert!(result.segments[0].speaker.is_none());

        // Script-side failure surfaces stderr in the error message.
        let failing = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--mode")
            .with_arg("fail");
        let err = failing
            .transcribe(&request(&audio, 1), None)
            .await
            .expect_err("must fail");
        match &err {
            CoreError::Asr(message) => {
                assert!(message.contains("status Some(3)"), "{message}");
                assert!(message.contains("faster-whisper is not installed"), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // Invalid JSON surfaces a clear parse error.
        let garbage = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--mode")
            .with_arg("garbage");
        let err = garbage
            .transcribe(&request(&audio, 1), None)
            .await
            .expect_err("must fail");
        assert!(matches!(err, CoreError::Asr(m) if m.contains("invalid sidecar JSON")));

        // Missing audio chunk is reported before spawning.
        let missing_audio = request(&work.path().join("nope.wav"), 0);
        let err = transcriber
            .transcribe(&missing_audio, None)
            .await
            .expect_err("missing audio");
        assert!(matches!(err, CoreError::Asr(m) if m.contains("audio chunk not found")));
    }

    #[tokio::test]
    async fn sidecar_forwards_vocab_extra_args_and_allows_model_references() {
        crate::skip_test_if_missing_tool!(
            sidecar_forwards_vocab_extra_args_and_allows_model_references,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-vocab").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let script = work.path().join("stub_sidecar.py");
        fs::write(&script, STUB_SCRIPT).expect("script");
        let vocab = work.path().join("vocab.json");
        fs::write(&vocab, b"{}").expect("vocab");

        // Hub-style model reference need not exist locally; vocab and extra
        // args must reach the script.
        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_model_reference("freococo/myanmar_asr")
            .with_vocab_path(&vocab)
            .with_arg("--backend")
            .with_arg("onnx")
            .with_arg("--custom-flag")
            .with_arg("value");
        transcriber.check_available().await.expect("available");
        let result = transcriber
            .transcribe(&request(&audio, 0), None)
            .await
            .expect("output");
        let text = &result.segments[0].text;
        assert!(text.contains(&format!("vocab={}", vocab.display())), "{text}");
        assert!(text.contains("extras=--custom-flag,value"), "{text}");

        // Missing vocabulary file is reported clearly.
        let missing_vocab = PythonSidecarTranscriber::new("python3", &script)
            .with_vocab_path(work.path().join("missing-vocab.json"));
        let err = missing_vocab
            .transcribe(&request(&audio, 0), None)
            .await
            .expect_err("missing vocab");
        assert!(matches!(err, CoreError::Model(m) if m.contains("vocabulary file not found")));
    }

    #[tokio::test]
    async fn sidecar_times_out_and_reports_it() {
        crate::skip_test_if_missing_tool!(
            sidecar_times_out_and_reports_it,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-timeout").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let script = work.path().join("slow.py");
        fs::write(&script, "import time\ntime.sleep(30)\n").expect("script");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_timeout(Duration::from_millis(150));
        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&request(&audio, 0), None)
            .await
            .expect_err("timeout");
        assert!(matches!(err, CoreError::Asr(m) if m.contains("timed out")));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Writes its PID to `--pid-file`, then sleeps far longer than any test
    /// timeout so the child can only finish by being killed.
    const PID_SLEEP_SCRIPT: &str = r#"
import argparse, os, time
parser = argparse.ArgumentParser()
parser.add_argument("--pid-file", default=None)
args, _ = parser.parse_known_args()
if args.pid_file:
    with open(args.pid_file, "w") as fh:
        fh.write(str(os.getpid()))
time.sleep(30)
"#;

    fn read_pid(path: &Path) -> Option<u32> {
        fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    /// Whether `pid` is still a live process (reaped children stop existing).
    #[cfg(unix)]
    fn process_alive(pid: u32) -> bool {
        std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    fn process_alive(_pid: u32) -> bool {
        false
    }

    #[tokio::test]
    async fn sidecar_cancellation_kills_child_and_returns_cancelled_promptly() {
        crate::skip_test_if_missing_tool!(
            sidecar_cancellation_kills_child_and_returns_cancelled_promptly,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-cancel").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let script = work.path().join("pid_sleep.py");
        fs::write(&script, PID_SLEEP_SCRIPT).expect("script");
        let pid_file = work.path().join("pid.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy());
        let token = CancelToken::new();
        let canceller = token.clone();
        let probe = pid_file.clone();
        let cancel_task = tokio::spawn(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline && read_pid(&probe).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            canceller.cancel();
        });

        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&request(&audio, 0), Some(&token))
            .await
            .expect_err("cancelled");
        let elapsed = started.elapsed();
        cancel_task.await.expect("cancel task");

        assert!(matches!(err, CoreError::Cancelled), "unexpected error: {err:?}");
        assert!(
            elapsed < Duration::from_secs(5),
            "sidecar cancel was not prompt: {elapsed:?}"
        );
        let pid = read_pid(&pid_file).expect("stub wrote its pid");
        assert!(!process_alive(pid), "sidecar child {pid} still running");
    }

    #[tokio::test]
    async fn sidecar_timeout_reaps_child_and_reports_actionable_error() {
        crate::skip_test_if_missing_tool!(
            sidecar_timeout_reaps_child_and_reports_actionable_error,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-timeout-child").expect("temp dir");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let script = work.path().join("pid_sleep.py");
        fs::write(&script, PID_SLEEP_SCRIPT).expect("script");
        let pid_file = work.path().join("pid.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_timeout(Duration::from_secs(2));
        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&request(&audio, 3), None)
            .await
            .expect_err("timeout");
        let elapsed = started.elapsed();

        match &err {
            CoreError::Asr(message) => {
                assert!(message.contains("timed out after 2000 ms on chunk 3"), "{message}");
                assert!(message.contains(SIDECAR_TIMEOUT_ENV), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(elapsed < Duration::from_secs(10), "timeout took {elapsed:?}");
        if let Some(pid) = read_pid(&pid_file) {
            assert!(!process_alive(pid), "timed-out sidecar child {pid} still running");
        }
    }

    #[test]
    fn sidecar_applies_a_default_timeout_and_parses_overrides() {
        let transcriber = PythonSidecarTranscriber::new("python3", "/tmp/sidecar.py");
        let timeout = transcriber.timeout.expect("default timeout configured");
        assert!(timeout >= Duration::from_secs(60), "default too short: {timeout:?}");

        assert_eq!(
            parse_timeout_override(Some("900")),
            Some(Duration::from_secs(900))
        );
        assert_eq!(
            parse_timeout_override(Some(" 45 ")),
            Some(Duration::from_secs(45))
        );
        assert_eq!(parse_timeout_override(Some("0")), None);
        assert_eq!(parse_timeout_override(Some("abc")), None);
        assert_eq!(parse_timeout_override(None), None);
    }

    /// Stub worker speaking the `--worker` line protocol. It records every
    /// process start and every model load so tests can count them.
    const WORKER_STUB_SCRIPT: &str = r#"
import argparse, json, os, sys, time

parser = argparse.ArgumentParser()
parser.add_argument("--worker", action="store_true")
parser.add_argument("--model", default=None)
parser.add_argument("--vocab", default=None)
parser.add_argument("--starts-file", default=None)
parser.add_argument("--loads-file", default=None)
parser.add_argument("--pid-file", default=None)
parser.add_argument("--request-file", default=None)
parser.add_argument("--delay", type=float, default=0.0)
parser.add_argument("--fail-on", type=int, default=None)
parser.add_argument("--shuffle", action="store_true")
args, _ = parser.parse_known_args()

def record(path, line):
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            fh.write(line + "\n")

record(args.starts_file, "start")
if args.pid_file:
    with open(args.pid_file, "w", encoding="utf-8") as fh:
        fh.write(str(os.getpid()))
record(args.loads_file, "load")

if not args.worker:
    print(json.dumps({"segments": []}))
    sys.exit(0)

print(json.dumps({"ready": True}), flush=True)
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    request = json.loads(raw)
    idx = request.get("chunk_index")
    record(args.request_file, "request %s" % idx)
    if args.delay:
        time.sleep(args.delay)
    if args.fail_on is not None and idx == args.fail_on:
        print(json.dumps({"chunk_index": idx, "error": "stub failure on chunk %s" % idx}), flush=True)
        continue
    if args.shuffle and idx == 0:
        print(json.dumps({"chunk_index": 1, "segments": [{
            "start_ms": 1000, "end_ms": 2000,
            "text": "worker chunk 1", "speaker": None}]}), flush=True)
    print(json.dumps({"chunk_index": idx, "segments": [{
        "start_ms": request["start_ms"], "end_ms": request["end_ms"],
        "text": "worker chunk %s" % idx, "speaker": None}]}), flush=True)
"#;

    fn span_request(
        audio: &Path,
        chunk_index: u32,
        start_ms: i64,
        end_ms: i64,
    ) -> TranscriptionRequest {
        TranscriptionRequest {
            chunk_index,
            audio_path: audio.to_path_buf(),
            start_ms,
            end_ms,
            language: "my".to_string(),
        }
    }

    fn record_count(path: &Path) -> usize {
        fs::read_to_string(path)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    /// Write the worker stub and a dummy chunk file; returns their paths.
    fn worker_fixture(work: &TempWorkDir) -> (PathBuf, PathBuf) {
        let script = work.path().join("worker_stub.py");
        fs::write(&script, WORKER_STUB_SCRIPT).expect("script");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        (script, audio)
    }

    #[tokio::test]
    async fn sidecar_worker_loads_model_once_and_transcribes_every_chunk() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_loads_model_once_and_transcribes_every_chunk,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-multi").expect("temp dir");
        let (script, audio) = worker_fixture(&work);
        let starts = work.path().join("starts.txt");
        let loads = work.path().join("loads.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--starts-file")
            .with_arg(starts.to_string_lossy())
            .with_arg("--loads-file")
            .with_arg(loads.to_string_lossy());
        transcriber.begin_job(None).await.expect("begin job");

        for (index, start_ms, end_ms) in [(0, 0, 1_000), (1, 1_000, 2_000), (2, 2_000, 3_000)] {
            let result = transcriber
                .transcribe(&span_request(&audio, index, start_ms, end_ms), None)
                .await
                .expect("chunk result");
            assert_eq!(result.segments.len(), 1);
            assert_eq!(result.segments[0].text, format!("worker chunk {index}"));
            assert_eq!(result.segments[0].start_ms, start_ms);
            assert_eq!(result.segments[0].end_ms, end_ms);
        }
        transcriber.end_job().await;

        assert_eq!(record_count(&starts), 1, "one worker process per job");
        assert_eq!(record_count(&loads), 1, "model loaded once per job");
    }

    #[tokio::test]
    async fn sidecar_worker_correlates_out_of_order_responses_by_chunk_index() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_correlates_out_of_order_responses_by_chunk_index,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-shuffle").expect("temp dir");
        let (script, audio) = worker_fixture(&work);
        let starts = work.path().join("starts.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--shuffle")
            .with_arg("--starts-file")
            .with_arg(starts.to_string_lossy());
        transcriber.begin_job(None).await.expect("begin job");

        let first = transcriber
            .transcribe(&span_request(&audio, 0, 0, 1_000), None)
            .await
            .expect("chunk 0");
        assert_eq!(first.segments[0].text, "worker chunk 0");
        assert_eq!(first.segments[0].start_ms, 0);
        assert_eq!(first.segments[0].end_ms, 1_000);

        // The worker answered chunk 1 before chunk 0; the parent stashed that
        // response and returns it for chunk 1 now, without confusing the two.
        let second = transcriber
            .transcribe(&span_request(&audio, 1, 1_000, 2_000), None)
            .await
            .expect("chunk 1");
        assert_eq!(second.segments[0].text, "worker chunk 1");
        assert_eq!(second.segments[0].start_ms, 1_000);
        assert_eq!(second.segments[0].end_ms, 2_000);

        transcriber.end_job().await;
        assert_eq!(record_count(&starts), 1);
    }

    #[tokio::test]
    async fn sidecar_worker_error_names_failing_chunk_and_keeps_worker() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_error_names_failing_chunk_and_keeps_worker,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-fail").expect("temp dir");
        let (script, audio) = worker_fixture(&work);
        let starts = work.path().join("starts.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--fail-on")
            .with_arg("1")
            .with_arg("--starts-file")
            .with_arg(starts.to_string_lossy());
        transcriber.begin_job(None).await.expect("begin job");

        transcriber
            .transcribe(&span_request(&audio, 0, 0, 1_000), None)
            .await
            .expect("chunk 0");
        let err = transcriber
            .transcribe(&span_request(&audio, 1, 1_000, 2_000), None)
            .await
            .expect_err("chunk 1 fails");
        match &err {
            CoreError::Asr(message) => {
                assert!(message.contains("chunk 1"), "{message}");
                assert!(message.contains("stub failure on chunk 1"), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        // The worker stays alive after a per-chunk error.
        let third = transcriber
            .transcribe(&span_request(&audio, 2, 2_000, 3_000), None)
            .await
            .expect("chunk 2");
        assert_eq!(third.segments[0].text, "worker chunk 2");

        transcriber.end_job().await;
        assert_eq!(record_count(&starts), 1);
    }

    #[tokio::test]
    async fn sidecar_worker_cancellation_kills_process_promptly() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_cancellation_kills_process_promptly,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-cancel").expect("temp dir");
        let (script, audio) = worker_fixture(&work);
        let pid_file = work.path().join("pid.txt");
        let request_file = work.path().join("requests.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--delay")
            .with_arg("30")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_arg("--request-file")
            .with_arg(request_file.to_string_lossy());
        transcriber.begin_job(None).await.expect("begin job");

        let token = CancelToken::new();
        let canceller = token.clone();
        let probe = request_file.clone();
        // Cancel only once the stub has actually received the chunk request,
        // so the test exercises cancellation mid-chunk.
        tokio::spawn(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline && record_count(&probe) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            canceller.cancel();
        });
        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&span_request(&audio, 0, 0, 1_000), Some(&token))
            .await
            .expect_err("cancelled");
        let elapsed = started.elapsed();

        assert!(matches!(err, CoreError::Cancelled), "unexpected error: {err:?}");
        assert_eq!(
            record_count(&request_file),
            1,
            "stub never received the chunk request before cancel"
        );
        assert!(elapsed < Duration::from_secs(5), "cancel took {elapsed:?}");
        let pid = read_pid(&pid_file).expect("worker wrote its pid");
        assert!(!process_alive(pid), "worker process {pid} still running");
        transcriber.end_job().await;
    }

    #[tokio::test]
    async fn sidecar_worker_timeout_names_chunk_and_reaps_process() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_timeout_names_chunk_and_reaps_process,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-timeout").expect("temp dir");
        let (script, audio) = worker_fixture(&work);
        let pid_file = work.path().join("pid.txt");

        let transcriber = PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--delay")
            .with_arg("30")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_timeout(Duration::from_secs(2));
        transcriber.begin_job(None).await.expect("begin job");

        let started = std::time::Instant::now();
        let err = transcriber
            .transcribe(&span_request(&audio, 4, 0, 1_000), None)
            .await
            .expect_err("timeout");
        let elapsed = started.elapsed();
        match &err {
            CoreError::Asr(message) => {
                assert!(message.contains("timed out after 2000 ms on chunk 4"), "{message}");
                assert!(message.contains(SIDECAR_TIMEOUT_ENV), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(elapsed < Duration::from_secs(10), "timeout took {elapsed:?}");
        if let Some(pid) = read_pid(&pid_file) {
            assert!(!process_alive(pid), "worker process {pid} still running");
        }
        transcriber.end_job().await;
    }

    #[tokio::test]
    async fn bundled_custom_sidecar_isolates_model_output_and_registers_module() {
        crate::skip_test_if_missing_tool!(
            bundled_custom_sidecar_isolates_model_output_and_registers_module,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-custom-sidecar-stdout").expect("temp dir");
        let model_dir = work.path().join("model");
        fs::create_dir_all(&model_dir).expect("model dir");
        let script = work.path().join("sidecar.py");
        fs::write(&script, SIDECAR_SCRIPT).expect("script");
        fs::write(model_dir.join("model.py"), "VALUE = 1\n").expect("model.py");
        fs::write(
            model_dir.join("transcribe.py"),
            r#"from __future__ import annotations

from dataclasses import dataclass

print("import diagnostic", flush=True)


@dataclass
class BurmeseASR:
    model_dir: str
    device: str = "cpu"

    def __post_init__(self):
        print("init diagnostic", flush=True)

    def transcribe(self, audio):
        print("transcribe diagnostic", flush=True)
        return "မင်္ဂလာပါ"
"#,
        )
        .expect("transcribe.py");
        let audio = work.path().join("chunk.wav");
        fs::write(&audio, b"RIFF").expect("audio");
        let request_line = format!(
            "{{\"chunk_index\":0,\"audio\":\"{}\",\"start_ms\":0,\"end_ms\":1000,\"language\":\"my\"}}\n",
            audio.to_string_lossy().replace('\\', "\\\\")
        );
        let mut child = std::process::Command::new("python3")
            .arg(&script)
            .args(["--worker", "--backend", "custom_sidecar", "--model"])
            .arg(&model_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn python");
        {
            use std::io::Write as _;
            let mut stdin = child.stdin.take().expect("stdin");
            stdin
                .write_all(request_line.as_bytes())
                .expect("write request");
        }
        let output = child.wait_with_output().expect("wait sidecar");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "sidecar failed: {stderr}");
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines.len(),
            2,
            "expected ready and response lines, got: {stdout}"
        );
        assert_eq!(lines[0], "{\"ready\": true}");
        let parsed: serde_json::Value = serde_json::from_str(lines[1]).expect("response JSON");
        assert_eq!(parsed["chunk_index"], 0);
        assert_eq!(parsed["segments"][0]["text"], "မင်္ဂလာပါ");
        for diagnostic in [
            "import diagnostic",
            "init diagnostic",
            "transcribe diagnostic",
        ] {
            assert!(
                stderr.contains(diagnostic),
                "missing {diagnostic} in stderr: {stderr}"
            );
            assert!(
                !stdout.contains(diagnostic),
                "diagnostic leaked into stdout: {stdout}"
            );
        }
    }

    #[tokio::test]
    async fn bundled_sidecar_resolves_hf_repo_references_or_reports_missing_paths() {
        crate::skip_test_if_missing_tool!(
            bundled_sidecar_resolves_hf_repo_references_or_reports_missing_paths,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-sidecar-hf").expect("temp dir");
        let script = work.path().join("sidecar.py");
        fs::write(&script, SIDECAR_SCRIPT).expect("script");

        // The hub-reference heuristic must not swallow local path shapes.
        let helper_check = std::process::Command::new("python3")
            .arg("-c")
            .arg(
                "import importlib.util, sys\n\
                 spec = importlib.util.spec_from_file_location('s', sys.argv[1])\n\
                 m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)\n\
                 assert m.looks_like_hf_repo('mradermacher/Raj-0.6B-v2-GGUF')\n\
                 assert m.looks_like_hf_repo('owner/repo/model.gguf')\n\
                 assert not m.looks_like_hf_repo('/tmp/model.gguf')\n\
                 assert not m.looks_like_hf_repo('missing.gguf')\n\
                 assert not m.looks_like_hf_repo('C:\\\\models\\\\x.gguf')\n\
                 assert m.hub_repo_and_file('owner/repo/x/y.gguf') == ('owner/repo', 'x/y.gguf')\n\
                 assert m.hub_repo_and_file('owner/repo') == ('owner/repo', None)\n\
                 print('ok')",
            )
            .arg(&script)
            .output()
            .expect("run python helper check");
        assert!(
            helper_check.status.success(),
            "helper check failed: {}",
            String::from_utf8_lossy(&helper_check.stderr)
        );

        // A missing local path still reports the path error clearly.
        let missing = std::process::Command::new("python3")
            .arg(&script)
            .args([
                "--worker",
                "--backend",
                "gguf",
                "--model",
                "/no/such/model.gguf",
            ])
            .output()
            .expect("run sidecar");
        assert!(!missing.status.success());
        let stderr = String::from_utf8_lossy(&missing.stderr);
        assert!(stderr.contains("Model path not found: /no/such/model.gguf"), "{stderr}");

        // A Hugging Face repo id gets past the path check and fails with hub
        // guidance (either install huggingface_hub or a download failure).
        let hub = std::process::Command::new("python3")
            .arg(&script)
            .args([
                "--worker",
                "--backend",
                "gguf",
                "--model",
                "mradermacher/Raj-0.6B-v2-GGUF",
            ])
            .env("ATHANSCRIBE_WHISPER_CLI", "whisper-cli-stub")
            .env("HF_HUB_OFFLINE", "1")
            .output()
            .expect("run sidecar");
        assert!(!hub.status.success());
        let stderr = String::from_utf8_lossy(&hub.stderr);
        assert!(
            !stderr.contains("Model path not found"),
            "repo id must not be treated as a missing path: {stderr}"
        );
        assert!(stderr.contains("Hugging Face"), "{stderr}");
    }

    #[tokio::test]
    async fn sidecar_worker_startup_failure_reports_stderr() {
        crate::skip_test_if_missing_tool!(
            sidecar_worker_startup_failure_reports_stderr,
            "python3",
            "python3 not installed"
        );
        let work = TempWorkDir::new("athanscribe-worker-startup").expect("temp dir");
        let script = work.path().join("broken_worker.py");
        fs::write(
            &script,
            "import sys\nsys.stderr.write('model load exploded\\n')\nsys.exit(3)\n",
        )
        .expect("script");

        let transcriber = PythonSidecarTranscriber::new("python3", &script);
        let err = transcriber.begin_job(None).await.expect_err("startup fails");
        match &err {
            CoreError::Asr(message) => {
                assert!(message.contains("exited during startup"), "{message}");
                assert!(message.contains("model load exploded"), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
