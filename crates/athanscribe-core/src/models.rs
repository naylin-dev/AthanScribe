//! Serializable domain models shared by the transcription pipeline.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{CoreError, Result};

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Generate a new random UUID string used as a record identifier.
pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

/// Lifecycle of a transcription job (probe → transcode → transcribe → merge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Created, nothing has run yet.
    Queued,
    /// Probing and transcoding the source audio.
    Preprocessing,
    /// Transcribing audio chunks.
    Transcribing,
    /// Merging chunk transcripts.
    Merging,
    /// Finished successfully.
    Completed,
    /// Stopped because of an error.
    Failed,
    /// Stopped on request.
    Cancelled,
}

impl JobStatus {
    /// Stable string used in the database and over IPC.
    pub fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Preprocessing => "preprocessing",
            JobStatus::Transcribing => "transcribing",
            JobStatus::Merging => "merging",
            JobStatus::Completed => "completed",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
        }
    }

    /// Whether this is a terminal status.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
        )
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStatus {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "queued" => Ok(JobStatus::Queued),
            "preprocessing" => Ok(JobStatus::Preprocessing),
            "transcribing" => Ok(JobStatus::Transcribing),
            "merging" => Ok(JobStatus::Merging),
            "completed" => Ok(JobStatus::Completed),
            "failed" => Ok(JobStatus::Failed),
            "cancelled" => Ok(JobStatus::Cancelled),
            other => Err(CoreError::InvalidConfig(format!(
                "unknown job status `{other}`"
            ))),
        }
    }
}

/// Lifecycle of one transcription run (one model applied to one job).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Created, not started.
    Pending,
    /// Currently transcribing.
    Running,
    /// Finished successfully.
    Completed,
    /// Stopped because of an error.
    Failed,
    /// Stopped on request.
    Cancelled,
}

impl RunStatus {
    /// Stable string used in the database.
    pub fn as_str(&self) -> &'static str {
        match self {
            RunStatus::Pending => "pending",
            RunStatus::Running => "running",
            RunStatus::Completed => "completed",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
        }
    }

    /// Whether this is a terminal status.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled
        )
    }
}

impl fmt::Display for RunStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RunStatus {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(RunStatus::Pending),
            "running" => Ok(RunStatus::Running),
            "completed" => Ok(RunStatus::Completed),
            "failed" => Ok(RunStatus::Failed),
            "cancelled" => Ok(RunStatus::Cancelled),
            other => Err(CoreError::InvalidConfig(format!(
                "unknown run status `{other}`"
            ))),
        }
    }
}

/// A transcription job: one source audio file and its overall lifecycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionJob {
    pub id: String,
    pub source_path: String,
    pub status: JobStatus,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TranscriptionJob {
    /// Build a fresh queued job for `source_path`.
    pub fn new(source_path: impl Into<String>) -> Self {
        let now = now_ms();
        Self {
            id: new_id(),
            source_path: source_path.into(),
            status: JobStatus::Queued,
            duration_ms: None,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// One transcription run of a job with a specific model.
///
/// A job can have several runs so outputs of different Burmese models can be
/// compared side by side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionRun {
    pub id: String,
    pub job_id: String,
    pub model_id: Option<String>,
    pub status: RunStatus,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TranscriptionRun {
    /// Build a fresh pending run for `job_id`, optionally tied to a model.
    pub fn new(job_id: impl Into<String>, model_id: Option<String>) -> Self {
        let now = now_ms();
        Self {
            id: new_id(),
            job_id: job_id.into(),
            model_id,
            status: RunStatus::Pending,
            error: None,
            created_at: now,
            updated_at: now,
        }
    }
}

/// A slice of the normalized source audio, identified by wall-clock offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChunk {
    pub id: i64,
    pub job_id: String,
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub audio_path: Option<String>,
}

impl AudioChunk {
    /// Duration of this chunk in milliseconds.
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// A transcript segment produced from one audio chunk in one run.
///
/// `raw_text` is the untouched model output; `edited_text` holds user
/// corrections and never overwrites `raw_text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    pub id: i64,
    pub run_id: String,
    pub chunk_id: Option<i64>,
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub raw_text: String,
    pub edited_text: Option<String>,
    pub speaker: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TranscriptSegment {
    /// Text to display: the edited version when present, otherwise the raw one.
    pub fn display_text(&self) -> &str {
        self.edited_text.as_deref().unwrap_or(&self.raw_text)
    }
}

/// Runtime backend used to execute a speech-recognition model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelBackend {
    /// Quantized GGUF model executed by a local runner or whisper.cpp sidecar.
    Gguf,
    /// ONNX model executed by the sidecar's ONNX runtime path.
    Onnx,
    /// SeamlessM4T-style model executed by the Python sidecar.
    Seamless,
    /// User-provided sidecar runtime implemented by a custom script.
    CustomSidecar,
    /// Qwen3-ASR GGUF model with a multimodal projector, run by llama.cpp.
    Qwen3Asr,
    /// TinyASR quantized model with its sibling Silero VAD graph, run natively.
    TinyAsr,
}

impl ModelBackend {
    /// Stable string used in the database and JSON payloads.
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelBackend::Gguf => "gguf",
            ModelBackend::Onnx => "onnx",
            ModelBackend::Seamless => "seamless",
            ModelBackend::CustomSidecar => "custom_sidecar",
            ModelBackend::Qwen3Asr => "qwen3_asr",
            ModelBackend::TinyAsr => "tiny_asr",
        }
    }
}

impl fmt::Display for ModelBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ModelBackend {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gguf" => Ok(ModelBackend::Gguf),
            "onnx" => Ok(ModelBackend::Onnx),
            "seamless" | "python_sidecar" | "python-sidecar" => Ok(ModelBackend::Seamless),
            "custom_sidecar" | "custom-sidecar" => Ok(ModelBackend::CustomSidecar),
            "qwen3_asr" | "qwen3-asr" => Ok(ModelBackend::Qwen3Asr),
            "tiny_asr" | "tinyasr" | "tiny-asr" => Ok(ModelBackend::TinyAsr),
            other => Err(CoreError::InvalidConfig(format!(
                "unknown model backend `{other}`"
            ))),
        }
    }
}

/// Where a model record came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSourceKind {
    /// Entry from the curated static catalog.
    #[default]
    Catalog,
    /// User-registered single model file on disk.
    LocalFile,
    /// User-registered model directory on disk.
    LocalDir,
    /// User-registered Hugging Face repository id (resolved by the runtime).
    HfRepo,
    /// Hugging Face repository files downloaded into app-owned storage.
    HfDownload,
}

impl ModelSourceKind {
    /// Stable string used in the database and IPC payloads.
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelSourceKind::Catalog => "catalog",
            ModelSourceKind::LocalFile => "local_file",
            ModelSourceKind::LocalDir => "local_dir",
            ModelSourceKind::HfRepo => "hf_repo",
            ModelSourceKind::HfDownload => "hf_download",
        }
    }
}

impl fmt::Display for ModelSourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ModelSourceKind {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "catalog" => Ok(ModelSourceKind::Catalog),
            "local_file" | "local-file" => Ok(ModelSourceKind::LocalFile),
            "local_dir" | "local-dir" => Ok(ModelSourceKind::LocalDir),
            "hf_repo" | "hf-repo" => Ok(ModelSourceKind::HfRepo),
            "hf_download" | "hf-download" => Ok(ModelSourceKind::HfDownload),
            other => Err(CoreError::InvalidConfig(format!(
                "unknown model source kind `{other}`"
            ))),
        }
    }
}

/// Role of a file from a Hugging Face repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HfFileRole {
    /// Primary model weights file.
    Main,
    /// Multimodal projector file paired with Qwen3-ASR weights.
    Mmproj,
    /// Vocabulary file paired with an ONNX CTC model.
    Vocab,
    /// Any other repository file shown in the browser list.
    Other,
}

/// One file selected from a Hugging Face repository, pinned to a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfModelFile {
    /// Repository-relative path (also used inside the app-owned model folder).
    pub path: String,
    /// File size in bytes as reported by the repository API.
    pub size_bytes: u64,
    /// LFS SHA-256 digest when upstream publishes one.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Role of this file in the model.
    pub role: HfFileRole,
    /// Backend this file is compatible with, when known from inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<ModelBackend>,
}

/// Metadata describing a local speech-recognition model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMetadata {
    pub id: String,
    pub name: String,
    pub language: String,
    pub version: Option<String>,
    /// Whether this row comes from the curated catalog or was user-registered.
    pub source_kind: ModelSourceKind,
    /// Local file/directory path, or a Hugging Face repo id for `HfRepo` models.
    pub model_path: Option<String>,
    /// Optional vocabulary/tokenizer file (for example `vocab.json`).
    pub vocab_path: Option<String>,
    /// Optional multimodal projector file (mmproj GGUF) for Qwen3-ASR models.
    #[serde(default)]
    pub projector_path: Option<String>,
    /// Optional extra arguments forwarded to the sidecar runtime.
    pub extra_args: Option<String>,
    pub description: Option<String>,
    /// Execution backend (GGUF / ONNX / Seamless / custom sidecar).
    pub backend: Option<ModelBackend>,
    /// License of the model weights.
    pub license: Option<String>,
    /// Approximate download size in bytes.
    pub size_bytes: Option<u64>,
    /// Verified SHA-256 of the primary model file, when known.
    pub sha256: Option<String>,
    /// Whether the model is downloaded/registered and ready to run.
    pub installed: bool,
    pub created_at: i64,
    /// Hugging Face repo id for `HfDownload` models.
    #[serde(default)]
    pub hf_repo: Option<String>,
    /// Pinned revision sha for `HfDownload` models.
    #[serde(default)]
    pub hf_revision: Option<String>,
    /// Files selected for an `HfDownload` model, pinned to `hf_revision`.
    #[serde(default)]
    pub hf_files: Vec<HfModelFile>,
}

impl ModelMetadata {
    /// Build model metadata with a generated id for the given language.
    pub fn new(name: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            language: language.into(),
            version: None,
            source_kind: ModelSourceKind::Catalog,
            model_path: None,
            vocab_path: None,
            projector_path: None,
            extra_args: None,
            description: None,
            backend: None,
            license: None,
            size_bytes: None,
            sha256: None,
            installed: false,
            created_at: now_ms(),
            hf_repo: None,
            hf_revision: None,
            hf_files: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_status_round_trips_through_strings() {
        let statuses = [
            JobStatus::Queued,
            JobStatus::Preprocessing,
            JobStatus::Transcribing,
            JobStatus::Merging,
            JobStatus::Completed,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ];
        for status in statuses {
            assert_eq!(status.as_str().parse::<JobStatus>().ok(), Some(status));
        }
    }

    #[test]
    fn run_status_round_trips_through_strings() {
        let statuses = [
            RunStatus::Pending,
            RunStatus::Running,
            RunStatus::Completed,
            RunStatus::Failed,
            RunStatus::Cancelled,
        ];
        for status in statuses {
            assert_eq!(status.as_str().parse::<RunStatus>().ok(), Some(status));
        }
    }

    #[test]
    fn statuses_serialize_as_snake_case() {
        let json = serde_json::to_string(&JobStatus::Preprocessing).expect("serialize");
        assert_eq!(json, "\"preprocessing\"");
        let parsed: JobStatus = serde_json::from_str("\"preprocessing\"").expect("deserialize");
        assert_eq!(parsed, JobStatus::Preprocessing);
    }

    #[test]
    fn model_backend_round_trips_and_accepts_tinyasr_aliases() {
        let backends = [
            ModelBackend::Gguf,
            ModelBackend::Onnx,
            ModelBackend::Seamless,
            ModelBackend::CustomSidecar,
            ModelBackend::Qwen3Asr,
            ModelBackend::TinyAsr,
        ];
        for backend in backends {
            assert_eq!(backend.as_str().parse::<ModelBackend>().ok(), Some(backend));
        }
        for alias in ["tiny_asr", "tinyasr", "tiny-asr", " TINY_ASR "] {
            assert_eq!(
                alias.parse::<ModelBackend>().ok(),
                Some(ModelBackend::TinyAsr),
                "alias `{alias}`"
            );
        }
        assert_eq!(ModelBackend::TinyAsr.as_str(), "tiny_asr");
        assert!(matches!(
            "unknown".parse::<ModelBackend>(),
            Err(CoreError::InvalidConfig(_))
        ));
    }

    #[test]
    fn display_text_prefers_edited_text() {
        let mut segment = TranscriptSegment {
            id: 1,
            run_id: "run".to_string(),
            chunk_id: None,
            chunk_index: 0,
            start_ms: 0,
            end_ms: 1000,
            raw_text: "raw".to_string(),
            edited_text: None,
            speaker: None,
            created_at: 0,
            updated_at: 0,
        };
        assert_eq!(segment.display_text(), "raw");
        segment.edited_text = Some("fixed".to_string());
        assert_eq!(segment.display_text(), "fixed");
        assert_eq!(segment.raw_text, "raw");
    }
}
