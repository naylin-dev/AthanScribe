//! Core library for AthanScribe: domain models, SQLite persistence, audio
//! preprocessing, Myanmar text handling, chunk merging, pluggable ASR,
//! model management, exporters and the end-to-end pipeline.

pub mod asr;
pub mod audio;
pub mod backend_tools;
pub mod db;
pub mod error;
pub mod export;
pub mod hf_repo;
pub mod merge;
pub mod models;
pub mod models_manager;
pub mod myanmar;
pub mod pipeline;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(feature = "onnx")]
pub use asr::{OnnxCtcTranscriber, decode_ctc_ids, decode_ctc_logits, load_ctc_vocab};
pub use asr::{
    ChunkTranscription, DEFAULT_QWEN3_TIMEOUT, LLAMA_SERVER_ENV, LocalModelRunner,
    MOCK_SAMPLE_TEXTS, MockTranscriber, PythonSidecarTranscriber, QWEN3_TIMEOUT_ENV,
    Qwen3AsrTranscriber, SIDECAR_SCRIPT, TINYASR_VAD_FILENAME, TinyAsrTranscriber,
    TranscribedSegment, Transcriber, TranscriptionRequest,
};
pub use audio::{
    AudioProbe, CancelToken, ChunkConfig, ChunkWindow, PreparedAudio, PreparedChunk,
    REQUIRED_TOOLS, TempWorkDir, ToolPreflight, chunk_windows, install_guidance, preflight_tools,
    preflight_tools_in, preprocess_audio, probe_audio, read_normalized_wav_samples,
    split_wav_into_chunks, transcode_to_normalized_wav,
};
pub use backend_tools::{
    BackendTools, WHISPER_CLI_ENV, detect_backend_tools, detect_backend_tools_in,
};
pub use db::{BUSY_TIMEOUT, ChunkSpan, Database, INTERRUPTED_JOB_MESSAGE, NewSegment};
pub use error::{CoreError, Result};
pub use export::{
    DEFAULT_DOCX_FONT, ExportFormat, ExportMetadata, ExportOptions, JsonSegment, JsonTranscript,
    export_to_bytes, export_to_file, format_srt_timestamp, to_docx_bytes, to_json, to_srt, to_txt,
    wrap_text, write_docx, write_json, write_srt, write_txt,
};
pub use merge::{
    ChunkSegments, ChunkTranscript, MergedSegment, MergedTranscript, join_text_fragments,
    merge_chunk_segments, merge_chunk_transcripts, merge_segments,
};
pub use models::{
    AudioChunk, HfFileRole, HfModelFile, JobStatus, ModelBackend, ModelMetadata, ModelSourceKind,
    RunStatus, TranscriptSegment, TranscriptionJob, TranscriptionRun, new_id, now_ms,
};
pub use models_manager::{
    CatalogFile, CatalogFileRole, CustomModelSpec, DownloadProgress, DownloadProgressCallback,
    DownloadedFile, HfDownloadModelSpec, HfModelUpdateOutcome, HfModelUpdateState, InstalledModel,
    ModelCatalogEntry, ModelReconciliation, PinnedFile, UninstallOutcome,
    catalog, check_hf_model_updates, directory_size_bytes, download_and_install,
    download_hf_download_model, download_hf_download_model_at, download_model,
    download_pinned_files, download_pinned_files_with_token, file_sha256, find_model,
    install_model_from_reader, mark_model_installed, model_install_dir, parse_extra_args,
    reconcile_model_generations, register_catalog, register_custom_model,
    register_hf_download_model, remove_custom_model, remove_hf_download_model,
    repick_hf_download_model, sha256_hex, uninstall_catalog_model, update_hf_download_model,
    verify_installed_model,
};
pub use hf_repo::{
    HfRepoFile, HfRepoInspection, HfRepoSuggestions, inspect_hf_repo,
};
pub use myanmar::{
    CleanupOptions, Encoding, clean_text, convert_text, convert_texts, detect_encoding, is_zawgyi,
    unicode_to_zawgyi, zawgyi_to_unicode,
};
pub use pipeline::{
    PipelineConfig, PipelineOutcome, PipelineStage, ProgressEvent, ProgressSink,
    cleanup_job_work_dir, cleanup_orphaned_job_dirs, remove_work_dir, run_pipeline,
};

/// Returns the version of the `athanscribe-core` crate.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_0_1_3() {
        assert_eq!(version(), "0.1.3");
    }
}
