//! End-to-end transcription pipeline orchestrator.
//!
//! One call runs a job from source audio to persisted transcript:
//! preprocess (probe + 16 kHz mono transcode + chunking) → transcribe each
//! chunk through a [`Transcriber`] → merge overlapping chunk text → persist
//! `runs` and `segments` (canonical Myanmar Unicode, `raw_text` untouched).
//!
//! Progress is emitted as structured [`ProgressEvent`]s so the Tauri layer
//! can forward them straight to the UI.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::asr::{Transcriber, TranscriptionRequest};
use crate::audio::{CancelToken, ChunkConfig, PreparedChunk, preprocess_audio};
use crate::db::{ChunkSpan, Database, NewSegment};
use crate::error::{CoreError, Result};
use crate::merge::{ChunkSegments, MergedTranscript, merge_chunk_segments};
use crate::models::{JobStatus, RunStatus, TranscriptSegment};

/// Stage of a pipeline run reported in progress events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineStage {
    Preprocessing,
    Transcribing,
    Merging,
    Persisting,
    Completed,
    Failed,
    Cancelled,
}

impl PipelineStage {
    /// Stable lowercase name for logs and IPC payloads.
    pub fn as_str(&self) -> &'static str {
        match self {
            PipelineStage::Preprocessing => "preprocessing",
            PipelineStage::Transcribing => "transcribing",
            PipelineStage::Merging => "merging",
            PipelineStage::Persisting => "persisting",
            PipelineStage::Completed => "completed",
            PipelineStage::Failed => "failed",
            PipelineStage::Cancelled => "cancelled",
        }
    }
}

/// Structured progress update emitted during a pipeline run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub stage: PipelineStage,
    pub current_chunk: u32,
    pub total_chunks: u32,
    /// Overall progress from 0 to 100.
    pub percent: u8,
    pub message: Option<String>,
}

impl ProgressEvent {
    fn new(stage: PipelineStage, current_chunk: u32, total_chunks: u32, percent: u8) -> Self {
        Self {
            stage,
            current_chunk,
            total_chunks,
            percent,
            message: None,
        }
    }

    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Cloneable progress sink that fans events out to a callback or channel.
#[derive(Clone, Default)]
pub struct ProgressSink {
    callback: Option<Arc<dyn Fn(ProgressEvent) + Send + Sync>>,
}

impl ProgressSink {
    /// A sink that drops all events.
    pub fn new() -> Self {
        Self::default()
    }

    /// A sink that forwards events to `callback`.
    pub fn callback<F>(callback: F) -> Self
    where
        F: Fn(ProgressEvent) + Send + Sync + 'static,
    {
        Self {
            callback: Some(Arc::new(callback)),
        }
    }

    /// Create a sink paired with an unbounded channel receiver, ready to be
    /// bridged into a Tauri event stream.
    pub fn channel() -> (Self, UnboundedReceiver<ProgressEvent>) {
        let (tx, rx) = unbounded_channel();
        let sink = Self::callback(move |event| {
            let _ = tx.send(event);
        });
        (sink, rx)
    }

    /// Emit one event to the configured callback (if any).
    pub fn emit(&self, event: ProgressEvent) {
        if let Some(callback) = &self.callback {
            callback(event);
        }
    }
}

/// Pipeline configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineConfig {
    pub chunk: ChunkConfig,
    /// Language hint passed to the transcriber (`my` for Burmese).
    pub language: String,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            chunk: ChunkConfig::default(),
            language: "my".to_string(),
        }
    }
}

impl PipelineConfig {
    /// Default chunking with a specific language hint.
    pub fn new(language: impl Into<String>) -> Self {
        Self {
            chunk: ChunkConfig::default(),
            language: language.into(),
        }
    }

    /// Override the chunk length/overlap configuration.
    pub fn with_chunk_config(mut self, chunk: ChunkConfig) -> Self {
        self.chunk = chunk;
        self
    }
}

/// Successful result of a pipeline run.
#[derive(Debug, Clone)]
pub struct PipelineOutcome {
    pub job_id: String,
    pub run_id: String,
    pub job_status: JobStatus,
    pub run_status: RunStatus,
    pub duration_ms: i64,
    pub chunk_count: u32,
    /// Persisted, ordered, overlap-deduplicated segments.
    pub segments: Vec<TranscriptSegment>,
    /// In-memory merged timeline (same content as `segments`).
    pub merged: MergedTranscript,
    /// Full merged transcript text.
    pub merged_text: String,
}

#[derive(Debug, Default)]
struct RunContext {
    total_chunks: u32,
    completed_chunks: u32,
    last_percent: u8,
}

fn emit(
    progress: &ProgressSink,
    ctx: &mut RunContext,
    stage: PipelineStage,
    current_chunk: u32,
    total_chunks: u32,
    percent: u8,
) {
    ctx.last_percent = percent;
    progress.emit(ProgressEvent::new(stage, current_chunk, total_chunks, percent));
}

/// Best-effort removal of a job work directory; a missing directory is fine
/// and failures are only logged.
pub fn remove_work_dir(work_dir: &Path) {
    match std::fs::remove_dir_all(work_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => eprintln!(
            "athanscribe: failed to remove job work dir {}: {err}",
            work_dir.display()
        ),
    }
}

/// Best-effort cleanup of a finished job's work directory: clears stored
/// chunk `audio_path` values pointing into `work_dir`, then removes it.
///
/// Errors are logged and never propagated, so cleanup cannot change a job's
/// status or error result.
pub fn cleanup_job_work_dir(db: &Database, job_id: &str, work_dir: &Path) {
    if let Err(err) = db.clear_chunk_audio_paths_in(job_id, work_dir) {
        eprintln!("athanscribe: failed to clear chunk audio paths for job `{job_id}`: {err}");
    }
    remove_work_dir(work_dir);
}

/// Remove stale per-job work directories under `jobs_dir` left behind by
/// earlier runs. Directories that cannot be removed are logged and left in
/// place, non-directory entries are untouched, and a missing `jobs_dir` is
/// harmless. Returns how many directories were removed.
pub fn cleanup_orphaned_job_dirs(jobs_dir: &Path) -> usize {
    let entries = match std::fs::read_dir(jobs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(err) => {
            eprintln!(
                "athanscribe: failed to read jobs dir {}: {err}",
                jobs_dir.display()
            );
            return 0;
        }
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            Err(err) => eprintln!(
                "athanscribe: failed to remove stale job dir {}: {err}",
                path.display()
            ),
        }
    }
    removed
}

/// Run the full pipeline for `job_id`/`run_id` and return the persisted
/// transcript.
///
/// `JobStatus`/`RunStatus` are always updated: on success both end
/// `Completed`; on error both end `Failed` with the error message; on
/// cancellation both end `Cancelled`. Once a terminal state is persisted the
/// job's `work_dir` (normalized WAV and chunk files) is removed best-effort
/// and any chunk `audio_path` inside it is cleared; cleanup failures never
/// change the job status or returned error.
// The entry point takes one value per pipeline input (ids, source audio,
// transcriber, config, work dir, cancel token, progress sink) and callers pass
// them positionally; `run_pipeline_inner` below uses the same documented allow.
#[allow(clippy::too_many_arguments)]
pub async fn run_pipeline(
    db: &Database,
    job_id: &str,
    run_id: &str,
    source_audio: &Path,
    transcriber: &dyn Transcriber,
    config: &PipelineConfig,
    work_dir: &Path,
    cancel: Option<&CancelToken>,
    progress: &ProgressSink,
) -> Result<PipelineOutcome> {
    // Fail fast if the caller passed unknown ids; nothing to transition yet.
    db.get_job(job_id)?;
    db.get_run(run_id)?;

    let mut ctx = RunContext::default();
    let result = run_pipeline_inner(
        db,
        job_id,
        run_id,
        source_audio,
        transcriber,
        config,
        work_dir,
        cancel,
        progress,
        &mut ctx,
    )
    .await;

    match result {
        Ok(mut outcome) => {
            // Run/job completion and segment replacement were already
            // committed atomically by `complete_job_with_segments`; only
            // cleanup and the final progress event remain.
            cleanup_job_work_dir(db, job_id, work_dir);
            progress.emit(ProgressEvent::new(
                PipelineStage::Completed,
                ctx.completed_chunks,
                ctx.total_chunks,
                100,
            ));
            outcome.job_status = JobStatus::Completed;
            outcome.run_status = RunStatus::Completed;
            Ok(outcome)
        }
        Err(error) => {
            let (job_status, run_status, stage) = match &error {
                CoreError::Cancelled => (
                    JobStatus::Cancelled,
                    RunStatus::Cancelled,
                    PipelineStage::Cancelled,
                ),
                _ => (JobStatus::Failed, RunStatus::Failed, PipelineStage::Failed),
            };
            let message = error.to_string();
            let _ = db.finish_job_and_run(job_id, run_id, job_status, run_status, Some(&message));
            cleanup_job_work_dir(db, job_id, work_dir);
            progress.emit(
                ProgressEvent::new(
                    stage,
                    ctx.completed_chunks,
                    ctx.total_chunks,
                    ctx.last_percent,
                )
                .with_message(message),
            );
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_pipeline_inner(
    db: &Database,
    job_id: &str,
    run_id: &str,
    source_audio: &Path,
    transcriber: &dyn Transcriber,
    config: &PipelineConfig,
    work_dir: &Path,
    cancel: Option<&CancelToken>,
    progress: &ProgressSink,
    ctx: &mut RunContext,
) -> Result<PipelineOutcome> {
    // ---- Preprocess -----------------------------------------------------
    db.start_job_and_run(job_id, run_id)?;
    emit(
        progress,
        ctx,
        PipelineStage::Preprocessing,
        0,
        0,
        5,
    );

    let prepared = preprocess_audio(source_audio, work_dir, &config.chunk, cancel).await?;
    let duration_ms = prepared.probe.duration_ms;
    db.set_job_duration(job_id, duration_ms)?;

    let total_chunks = prepared.chunks.len() as u32;
    ctx.total_chunks = total_chunks;

    db.clear_chunks(job_id)?;
    let mut chunk_ids: HashMap<u32, i64> = HashMap::new();
    for chunk in &prepared.chunks {
        let path_string = chunk.path.to_string_lossy().to_string();
        let stored = db.insert_chunk(
            job_id,
            &ChunkSpan {
                chunk_index: chunk.chunk_index,
                start_ms: chunk.start_ms,
                end_ms: chunk.end_ms,
            },
            Some(&path_string),
        )?;
        chunk_ids.insert(chunk.chunk_index, stored.id);
    }

    // ---- Transcribe -----------------------------------------------------
    db.update_job_status(job_id, JobStatus::Transcribing, None)?;
    let mut chunk_transcripts: Vec<ChunkSegments> = Vec::with_capacity(prepared.chunks.len());

    // One job-scoped session: the sidecar worker starts here (model loaded
    // once) and is released after the last chunk, including on error/cancel.
    transcriber.begin_job(cancel).await?;
    let transcribed = transcribe_chunks(
        transcriber,
        &prepared.chunks,
        &config.language,
        cancel,
        progress,
        ctx,
        &mut chunk_transcripts,
    )
    .await;
    transcriber.end_job().await;
    transcribed?;

    // ---- Merge ----------------------------------------------------------
    db.update_job_status(job_id, JobStatus::Merging, None)?;
    emit(
        progress,
        ctx,
        PipelineStage::Merging,
        ctx.completed_chunks,
        total_chunks,
        92,
    );
    let merged = merge_chunk_segments(&chunk_transcripts);
    let merged_text = merged.text();

    // ---- Persist --------------------------------------------------------
    emit(
        progress,
        ctx,
        PipelineStage::Persisting,
        total_chunks,
        total_chunks,
        96,
    );
    let new_segments: Vec<NewSegment<'_>> = merged
        .segments
        .iter()
        .filter(|segment| !segment.text.trim().is_empty())
        .map(|segment| NewSegment {
            chunk_id: chunk_ids.get(&segment.chunk_index).copied(),
            chunk_index: segment.chunk_index,
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            raw_text: segment.text.as_str(),
            speaker: segment.speaker.as_deref(),
        })
        .collect();
    // Replacing segments and marking the run/job completed commit together:
    // a failure leaves the previous segments and statuses untouched.
    let segments = db.complete_job_with_segments(job_id, run_id, &new_segments)?;

    Ok(PipelineOutcome {
        job_id: job_id.to_string(),
        run_id: run_id.to_string(),
        job_status: JobStatus::Completed,
        run_status: RunStatus::Completed,
        duration_ms,
        chunk_count: total_chunks,
        segments,
        merged,
        merged_text,
    })
}

/// Transcribe every prepared chunk in order, recording each chunk's timed
/// sub-segments and progress events.
#[allow(clippy::too_many_arguments)]
async fn transcribe_chunks(
    transcriber: &dyn Transcriber,
    chunks: &[PreparedChunk],
    language: &str,
    cancel: Option<&CancelToken>,
    progress: &ProgressSink,
    ctx: &mut RunContext,
    chunk_transcripts: &mut Vec<ChunkSegments>,
) -> Result<()> {
    let total_chunks = ctx.total_chunks;
    for chunk in chunks {
        if cancel.is_some_and(|token| token.is_cancelled()) {
            return Err(CoreError::Cancelled);
        }

        let request = TranscriptionRequest {
            chunk_index: chunk.chunk_index,
            audio_path: chunk.path.clone(),
            start_ms: chunk.start_ms,
            end_ms: chunk.end_ms,
            language: language.to_string(),
        };
        let transcription = transcriber.transcribe(&request, cancel).await?;
        // Backends that cannot interrupt an in-flight chunk (blocking native
        // ONNX inference) still report cancellation once the chunk returns.
        if cancel.is_some_and(|token| token.is_cancelled()) {
            return Err(CoreError::Cancelled);
        }
        // Keep every timed sub-segment the backend produced; overlapping text
        // across chunk boundaries is removed during merging, not here.
        chunk_transcripts.push(ChunkSegments {
            chunk_index: chunk.chunk_index,
            start_ms: chunk.start_ms,
            end_ms: chunk.end_ms,
            segments: transcription.segments,
        });

        ctx.completed_chunks = ctx.completed_chunks.saturating_add(1);
        let percent = ctx
            .completed_chunks
            .min(total_chunks)
            .checked_mul(80)
            .and_then(|scaled| scaled.checked_div(total_chunks))
            .map_or(90, |scaled| 10 + scaled as u8);
        emit(
            progress,
            ctx,
            PipelineStage::Transcribing,
            ctx.completed_chunks,
            total_chunks,
            percent,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asr::{ChunkTranscription, MockTranscriber, TranscribedSegment};
    use crate::audio::TempWorkDir;
    use crate::merge::{ChunkTranscript, merge_chunk_transcripts};
    use std::io::Write;
    use std::time::Duration;

    /// Test backend that returns preset timed sub-segments per chunk.
    struct MultiSegmentTranscriber {
        responses: HashMap<u32, Vec<TranscribedSegment>>,
    }

    #[async_trait::async_trait]
    impl Transcriber for MultiSegmentTranscriber {
        fn name(&self) -> &str {
            "multi-segment-test"
        }

        async fn transcribe(
            &self,
            request: &TranscriptionRequest,
            _cancel: Option<&CancelToken>,
        ) -> Result<ChunkTranscription> {
            Ok(ChunkTranscription::new(
                self.responses
                    .get(&request.chunk_index)
                    .cloned()
                    .unwrap_or_default(),
            ))
        }
    }

    /// Write a canonical 16 kHz mono 16-bit PCM WAV of `duration_ms` silence.
    fn write_silence_wav(path: &Path, duration_ms: u64) {
        let data_len = (duration_ms * 32) as u32; // 16000 Hz * 2 bytes / 1000 ms
        let riff_size = data_len + 36;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&riff_size.to_le_bytes());
        header.extend_from_slice(b"WAVE");
        header.extend_from_slice(b"fmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&16_000u32.to_le_bytes());
        header.extend_from_slice(&32_000u32.to_le_bytes());
        header.extend_from_slice(&2u16.to_le_bytes());
        header.extend_from_slice(&16u16.to_le_bytes());
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data_len.to_le_bytes());
        let mut file = std::fs::File::create(path).expect("create wav");
        file.write_all(&header).expect("header");
        file.write_all(&vec![0u8; data_len as usize]).expect("data");
        file.flush().expect("flush");
    }

    /// Three-chunk layout with texts that duplicate across overlap boundaries.
    fn pipeline_fixture() -> (TempWorkDir, ChunkConfig) {
        let work = TempWorkDir::new("athanscribe-pipeline").expect("temp dir");
        write_silence_wav(&work.path().join("source.wav"), 3_000);
        let chunk = ChunkConfig {
            chunk_ms: 1_500,
            overlap_ms: 500,
        };
        (work, chunk)
    }

    #[test]
    fn three_chunk_overlap_deduplicates_to_expected_text() {
        let texts = [
            "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆို",
            "AthanScribe မှ ကြိုဆိုပါတယ်",
            "ပါတယ်နောက်ဆုံးအပိုင်း",
        ];
        let chunks: Vec<ChunkTranscript> = texts
            .iter()
            .enumerate()
            .zip([(0, 1500), (1000, 2500), (2000, 3000)])
            .map(|((index, text), (start, end))| ChunkTranscript {
                chunk_index: index as u32,
                start_ms: start,
                end_ms: end,
                text: text.to_string(),
            })
            .collect();
        let merged = merge_chunk_transcripts(&chunks);
        assert_eq!(
            merged.text(),
            "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆိုပါတယ်နောက်ဆုံးအပိုင်း"
        );
        assert_eq!(merged.segments[1].text, "ပါတယ်");
        assert_eq!(merged.segments[2].text, "နောက်ဆုံးအပိုင်း");
    }

    #[tokio::test]
    async fn pipeline_runs_end_to_end_and_persists_deduplicated_transcript() {
        crate::skip_test_if_missing_tools!(
            pipeline_runs_end_to_end_and_persists_deduplicated_transcript,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );

        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        let mock = MockTranscriber::new().with_texts([
            "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆို",
            "AthanScribe မှ ကြိုဆိုပါတယ်",
            "ပါတယ်နောက်ဆုံးအပိုင်း",
        ]);
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);

        let (sink, mut rx) = ProgressSink::channel();
        let outcome = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work.path().join("run-work"),
            None,
            &sink,
        )
        .await
        .expect("pipeline");

        // Statuses transition to Completed.
        assert_eq!(outcome.job_status, JobStatus::Completed);
        assert_eq!(outcome.run_status, RunStatus::Completed);
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Completed);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Completed);
        assert_eq!(db.get_job(&job.id).expect("job").duration_ms, Some(3_000));
        assert_eq!(mock.calls(), 3);
        assert_eq!(outcome.chunk_count, 3);

        // Chunks with exact offsets were stored.
        let stored_chunks = db.list_chunks(&job.id).expect("chunks");
        assert_eq!(stored_chunks.len(), 3);
        assert_eq!(
            stored_chunks
                .iter()
                .map(|c| (c.start_ms, c.end_ms))
                .collect::<Vec<_>>(),
            vec![(0, 1_500), (1_000, 2_500), (2_000, 3_000)]
        );

        // Persisted segments are ordered and overlap-deduplicated.
        let persisted = db.list_segments(&run.id).expect("segments");
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[0].raw_text, "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆို");
        assert_eq!(persisted[1].raw_text, "ပါတယ်");
        assert_eq!(persisted[2].raw_text, "နောက်ဆုံးအပိုင်း");
        assert!(persisted.iter().all(|s| s.edited_text.is_none()));
        assert!(persisted.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
        assert_eq!(persisted[1].start_ms, 1_000);
        assert_eq!(persisted[2].end_ms, 3_000);

        let expected_text = "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆိုပါတယ်နောက်ဆုံးအပိုင်း";
        assert_eq!(outcome.merged_text, expected_text);
        assert_eq!(outcome.segments.len(), 3);
        assert_eq!(
            persisted.iter().map(|s| s.raw_text.as_str()).collect::<String>(),
            expected_text
        );

        // Progress event sequence: preprocessing → transcribing 1..3 → merging
        // → persisting → completed, with non-decreasing percentages.
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let stages: Vec<PipelineStage> = events.iter().map(|e| e.stage).collect();
        assert_eq!(
            stages,
            vec![
                PipelineStage::Preprocessing,
                PipelineStage::Transcribing,
                PipelineStage::Transcribing,
                PipelineStage::Transcribing,
                PipelineStage::Merging,
                PipelineStage::Persisting,
                PipelineStage::Completed,
            ]
        );
        let transcribing: Vec<&ProgressEvent> = events
            .iter()
            .filter(|e| e.stage == PipelineStage::Transcribing)
            .collect();
        assert_eq!(
            transcribing
                .iter()
                .map(|e| (e.current_chunk, e.total_chunks))
                .collect::<Vec<_>>(),
            vec![(1, 3), (2, 3), (3, 3)]
        );
        assert!(events.windows(2).all(|w| w[0].percent <= w[1].percent));
        assert_eq!(events.last().expect("last").percent, 100);
        assert!(events.iter().all(|e| e.stage != PipelineStage::Failed));
    }

    #[tokio::test]
    async fn pipeline_marks_job_and_run_failed_on_transcriber_error() {
        crate::skip_test_if_missing_tools!(
            pipeline_marks_job_and_run_failed_on_transcriber_error,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        let mock = MockTranscriber::new().failing_on_chunk(1);
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let (sink, mut rx) = ProgressSink::channel();

        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work.path().join("run-work"),
            None,
            &sink,
        )
        .await
        .expect_err("must fail");
        assert!(matches!(err, CoreError::Asr(_)));

        let job_after = db.get_job(&job.id).expect("job");
        let run_after = db.get_run(&run.id).expect("run");
        assert_eq!(job_after.status, JobStatus::Failed);
        assert!(job_after.error.is_some());
        assert_eq!(run_after.status, RunStatus::Failed);
        assert!(run_after.error.is_some());
        // Segments are only written after merging, so none are persisted.
        assert!(db.list_segments(&run.id).expect("segments").is_empty());

        let mut last = None;
        while let Ok(event) = rx.try_recv() {
            last = Some(event);
        }
        let last = last.expect("events emitted");
        assert_eq!(last.stage, PipelineStage::Failed);
        assert!(last.message.is_some());
        assert!(last.percent < 100);
    }

    #[tokio::test]
    async fn pipeline_marks_job_and_run_cancelled_on_cancel_token() {
        crate::skip_test_if_missing_tools!(
            pipeline_marks_job_and_run_cancelled_on_cancel_token,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        let token = CancelToken::new();
        let mock = MockTranscriber::new()
            .with_cancel_token(token.clone())
            .cancelling_on_chunk(1);
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let (sink, mut rx) = ProgressSink::channel();

        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work.path().join("run-work"),
            Some(&token),
            &sink,
        )
        .await
        .expect_err("must cancel");
        assert!(matches!(err, CoreError::Cancelled));

        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Cancelled);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Cancelled);
        assert!(db.list_segments(&run.id).expect("segments").is_empty());
        // Only chunk 0 completed before cancellation hit chunk 1.
        assert_eq!(mock.calls(), 2);

        let mut last = None;
        while let Ok(event) = rx.try_recv() {
            last = Some(event);
        }
        assert_eq!(
            last.expect("events").stage,
            PipelineStage::Cancelled
        );
    }

    #[tokio::test]
    async fn pipeline_marks_failed_when_source_audio_is_missing() {
        crate::skip_test_if_missing_tools!(
            pipeline_marks_failed_when_source_audio_is_missing,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let work = TempWorkDir::new("athanscribe-pipeline-missing").expect("temp dir");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job("/nonexistent/source.wav").expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let mock = MockTranscriber::new().with_delay(Duration::from_millis(1));
        let sink = ProgressSink::new();

        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            Path::new("/nonexistent/source.wav"),
            &mock,
            &PipelineConfig::default(),
            &work.path().join("run-work"),
            None,
            &sink,
        )
        .await
        .expect_err("must fail");
        assert!(matches!(err, CoreError::CommandFailed { .. }));

        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Failed);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Failed);
        assert_eq!(mock.calls(), 0);
    }

    #[tokio::test]
    async fn pipeline_removes_work_dir_and_clears_chunk_paths_after_success() {
        crate::skip_test_if_missing_tools!(
            pipeline_removes_work_dir_and_clears_chunk_paths_after_success,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let work_dir = work.path().join("run-work");

        let mock = MockTranscriber::new();
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let outcome = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work_dir,
            None,
            &ProgressSink::new(),
        )
        .await
        .expect("pipeline");

        assert_eq!(outcome.job_status, JobStatus::Completed);
        assert!(!work_dir.exists(), "work dir must be removed after completion");
        // The source audio, job rows and transcript stay usable.
        assert!(source.is_file());
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Completed);
        let chunks = db.list_chunks(&job.id).expect("chunks");
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|chunk| chunk.audio_path.is_none()));
        assert_eq!(db.list_segments(&run.id).expect("segments").len(), 3);
    }

    #[tokio::test]
    async fn pipeline_removes_work_dir_after_failure() {
        crate::skip_test_if_missing_tools!(
            pipeline_removes_work_dir_after_failure,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let work_dir = work.path().join("run-work");

        let mock = MockTranscriber::new().failing_on_chunk(1);
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work_dir,
            None,
            &ProgressSink::new(),
        )
        .await
        .expect_err("must fail");

        assert!(matches!(err, CoreError::Asr(_)));
        assert!(!work_dir.exists(), "work dir must be removed after failure");
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Failed);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Failed);
        assert!(db.get_job(&job.id).expect("job").error.is_some());
    }

    #[tokio::test]
    async fn pipeline_removes_work_dir_after_cancellation() {
        crate::skip_test_if_missing_tools!(
            pipeline_removes_work_dir_after_cancellation,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let work_dir = work.path().join("run-work");

        let token = CancelToken::new();
        let mock = MockTranscriber::new()
            .with_cancel_token(token.clone())
            .cancelling_on_chunk(1);
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work_dir,
            Some(&token),
            &ProgressSink::new(),
        )
        .await
        .expect_err("must cancel");

        assert!(matches!(err, CoreError::Cancelled));
        assert!(
            !work_dir.exists(),
            "work dir must be removed after cancellation"
        );
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Cancelled);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Cancelled);
    }

    #[test]
    fn cleanup_job_work_dir_tolerates_missing_directory() {
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job("/audio/missing.wav").expect("job");
        let work = TempWorkDir::new("athanscribe-cleanup-missing").expect("temp dir");
        let missing = work.path().join("does-not-exist");

        cleanup_job_work_dir(&db, &job.id, &missing);
        assert!(!missing.exists());
    }

    #[test]
    fn cleanup_orphaned_job_dirs_removes_stale_directories() {
        let work = TempWorkDir::new("athanscribe-orphans").expect("temp dir");
        let jobs = work.path().join("jobs");
        std::fs::create_dir_all(jobs.join("old-job")).expect("dir");
        std::fs::write(jobs.join("old-job").join("normalized.wav"), b"x").expect("write");
        std::fs::create_dir_all(jobs.join("another-job")).expect("dir");
        std::fs::write(jobs.join("notes.txt"), b"keep").expect("write");

        let removed = cleanup_orphaned_job_dirs(&jobs);
        assert_eq!(removed, 2);
        assert!(!jobs.join("old-job").exists());
        assert!(!jobs.join("another-job").exists());
        assert!(jobs.join("notes.txt").is_file());
        assert!(jobs.is_dir());

        // Missing jobs directory is harmless.
        assert_eq!(cleanup_orphaned_job_dirs(&jobs.join("absent")), 0);
    }

    #[tokio::test]
    async fn pipeline_external_cancel_interrupts_slow_transcriber_and_marks_cancelled() {
        crate::skip_test_if_missing_tools!(
            pipeline_external_cancel_interrupts_slow_transcriber_and_marks_cancelled,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let work_dir = work.path().join("run-work");

        let token = CancelToken::new();
        // No token attached to the mock: cancellation reaches it only through
        // `Transcriber::transcribe`'s `cancel` parameter.
        let mock = MockTranscriber::new().with_delay(Duration::from_secs(30));
        let probe = mock.clone();
        let canceller = token.clone();
        tokio::spawn(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline && probe.calls() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            canceller.cancel();
        });
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);

        let started = std::time::Instant::now();
        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &mock,
            &config,
            &work_dir,
            Some(&token),
            &ProgressSink::new(),
        )
        .await
        .expect_err("must cancel");
        let elapsed = started.elapsed();

        assert!(matches!(err, CoreError::Cancelled));
        assert!(elapsed < Duration::from_secs(5), "cancel took {elapsed:?}");
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Cancelled);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Cancelled);
        assert_eq!(mock.calls(), 1);
        assert!(!work_dir.exists());
    }

    /// Worker-speaking stub sidecar: records its PID and every process start,
    /// then answers each chunk request with that chunk's span and a text
    /// naming it.
    const PIPELINE_WORKER_STUB: &str = r#"
import argparse, json, os, sys, time

parser = argparse.ArgumentParser()
parser.add_argument("--worker", action="store_true")
parser.add_argument("--starts-file", default=None)
parser.add_argument("--pid-file", default=None)
parser.add_argument("--delay", type=float, default=0)
parser.add_argument("--request-file", default=None)
args, _ = parser.parse_known_args()

if args.starts_file:
    with open(args.starts_file, "a", encoding="utf-8") as fh:
        fh.write("start\n")
if args.pid_file:
    with open(args.pid_file, "w", encoding="utf-8") as fh:
        fh.write(str(os.getpid()))

print(json.dumps({"ready": True}), flush=True)
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    if args.request_file:
        with open(args.request_file, "a", encoding="utf-8") as fh:
            fh.write("request\n")
    if args.delay:
        time.sleep(args.delay)
    idx = req["chunk_index"]
    print(json.dumps({"chunk_index": idx, "segments": [{
        "start_ms": req["start_ms"], "end_ms": req["end_ms"],
        "text": "worker chunk %d" % idx, "speaker": None}]}), flush=True)
"#;

    #[tokio::test]
    async fn pipeline_sidecar_worker_transcribes_all_chunks_with_one_process() {
        crate::skip_test_if_missing_tools!(
            pipeline_sidecar_worker_transcribes_all_chunks_with_one_process,
            ["ffprobe", "ffmpeg", "python3"],
            "ffmpeg/ffprobe or python3 not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let script = work.path().join("pipeline_worker.py");
        std::fs::write(&script, PIPELINE_WORKER_STUB).expect("script");
        let starts = work.path().join("starts.txt");
        let pid_file = work.path().join("pid.txt");

        let transcriber = crate::asr::PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--starts-file")
            .with_arg(starts.to_string_lossy())
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy());
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let outcome = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &transcriber,
            &config,
            &work.path().join("run-work"),
            None,
            &ProgressSink::new(),
        )
        .await
        .expect("pipeline");

        assert_eq!(outcome.chunk_count, 3);
        let texts: Vec<&str> = outcome
            .segments
            .iter()
            .map(|segment| segment.raw_text.as_str())
            .collect();
        assert_eq!(
            texts,
            vec!["worker chunk 0", "worker chunk 1", "worker chunk 2"]
        );
        assert_eq!(
            db.get_job(&job.id).expect("job").status,
            JobStatus::Completed
        );
        assert_eq!(
            std::fs::read_to_string(&starts)
                .expect("starts file")
                .lines()
                .count(),
            1,
            "one worker process for all chunks of the job"
        );

        // The pipeline's end-of-job cleanup terminates the worker process.
        #[cfg(unix)]
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        {
            let alive = std::process::Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false);
            assert!(!alive, "sidecar worker {pid} still running after the job");
        }
    }

    #[tokio::test]
    async fn pipeline_sidecar_worker_cancel_marks_job_cancelled_and_reaps_worker() {
        crate::skip_test_if_missing_tools!(
            pipeline_sidecar_worker_cancel_marks_job_cancelled_and_reaps_worker,
            ["ffprobe", "ffmpeg", "python3"],
            "ffmpeg/ffprobe or python3 not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db
            .create_job(source.to_string_lossy().as_ref())
            .expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let script = work.path().join("pipeline_worker_cancel.py");
        std::fs::write(&script, PIPELINE_WORKER_STUB).expect("script");
        let pid_file = work.path().join("pid.txt");
        let request_file = work.path().join("requests.txt");

        let transcriber = crate::asr::PythonSidecarTranscriber::new("python3", &script)
            .with_arg("--delay")
            .with_arg("30")
            .with_arg("--pid-file")
            .with_arg(pid_file.to_string_lossy())
            .with_arg("--request-file")
            .with_arg(request_file.to_string_lossy());
        let token = CancelToken::new();
        let canceller = token.clone();
        let probe = request_file.clone();
        let (cancel_tx, cancel_rx) = std::sync::mpsc::channel();
        tokio::spawn(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline && !probe.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let _ = cancel_tx.send(std::time::Instant::now());
            canceller.cancel();
        });

        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let (sink, _rx) = ProgressSink::channel();
        let err = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &transcriber,
            &config,
            &work.path().join("run-work"),
            Some(&token),
            &sink,
        )
        .await
        .expect_err("must cancel");
        let cancel_started = cancel_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("cancel timestamp");
        let cancel_elapsed = cancel_started.elapsed();

        assert!(
            matches!(err, CoreError::Cancelled),
            "unexpected error: {err:?}"
        );
        assert!(
            cancel_elapsed < Duration::from_secs(5),
            "cancel took {cancel_elapsed:?}"
        );
        assert!(
            request_file.exists(),
            "worker never received the chunk request before cancel"
        );
        assert_eq!(
            db.get_job(&job.id).expect("job").status,
            JobStatus::Cancelled
        );
        assert_eq!(
            db.get_run(&run.id).expect("run").status,
            RunStatus::Cancelled
        );
        assert!(db.list_segments(&run.id).expect("segments").is_empty());
        #[cfg(unix)]
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        {
            let alive = std::process::Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false);
            assert!(!alive, "sidecar worker {pid} still running after cancel");
        }
    }

    #[tokio::test]
    async fn pipeline_persists_timed_subsegments_with_dedup_and_speakers() {
        crate::skip_test_if_missing_tools!(
            pipeline_persists_timed_subsegments_with_dedup_and_speakers,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        let segment = |start_ms, end_ms, text: &str, speaker: Option<&str>| TranscribedSegment {
            start_ms,
            end_ms,
            text: text.to_string(),
            speaker: speaker.map(str::to_string),
        };
        let responses = HashMap::from([
            (
                0,
                vec![
                    segment(0, 700, "မင်္ဂလာပါ", None),
                    segment(700, 1_500, "ကျွန်တော် AthanScribe", None),
                    segment(1_500, 1_600, "   ", None),
                ],
            ),
            (
                1,
                vec![
                    segment(1_050, 1_800, "AthanScribe မှ ကြိုဆိုပါ", Some("SPEAKER_1")),
                    segment(1_800, 2_500, "ဒုတိယအပိုင်း", Some("SPEAKER_1")),
                ],
            ),
            (
                2,
                vec![segment(2_000, 3_000, "ဒုတိယအပိုင်းနောက်ဆုံး", None)],
            ),
        ]);
        let transcriber = MultiSegmentTranscriber { responses };
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        let outcome = run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &transcriber,
            &config,
            &work.path().join("run-work"),
            None,
            &ProgressSink::new(),
        )
        .await
        .expect("pipeline");

        assert_eq!(outcome.chunk_count, 3);
        let persisted = db.list_segments(&run.id).expect("segments");
        let rows: Vec<(i64, i64, &str, Option<&str>)> = persisted
            .iter()
            .map(|segment| {
                (
                    segment.start_ms,
                    segment.end_ms,
                    segment.raw_text.as_str(),
                    segment.speaker.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (0, 700, "မင်္ဂလာပါ", None),
                (700, 1_500, "ကျွန်တော် AthanScribe", None),
                (1_050, 1_800, "မှ ကြိုဆိုပါ", Some("SPEAKER_1")),
                (1_800, 2_500, "ဒုတိယအပိုင်း", Some("SPEAKER_1")),
                (2_000, 3_000, "နောက်ဆုံး", None),
            ]
        );
        assert_eq!(outcome.segments.len(), 5);
        assert!(persisted.iter().all(|s| !s.raw_text.trim().is_empty()));
        assert!(persisted.iter().all(|s| s.edited_text.is_none()));
        assert_eq!(
            outcome.merged_text,
            "မင်္ဂလာပါကျွန်တော် AthanScribeမှ ကြိုဆိုပါဒုတိယအပိုင်းနောက်ဆုံး"
        );
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Completed);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Completed);
    }

    #[tokio::test]
    async fn pipeline_normalizes_malformed_subsegment_timestamps_before_persisting() {
        crate::skip_test_if_missing_tools!(
            pipeline_normalizes_malformed_subsegment_timestamps_before_persisting,
            ["ffprobe", "ffmpeg"],
            "ffmpeg/ffprobe not installed"
        );
        let (work, chunk_config) = pipeline_fixture();
        let source = work.path().join("source.wav");
        let db = Database::open_in_memory().expect("db");
        let job = db.create_job(source.to_string_lossy().as_ref()).expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        let segment = |start_ms, end_ms, text: &str| TranscribedSegment {
            start_ms,
            end_ms,
            text: text.to_string(),
            speaker: None,
        };
        let responses = HashMap::from([
            (0, vec![segment(-120, 500, "ပထမ")]),
            (1, vec![segment(1_500, 900, "ဒုတိယ")]),
            (2, vec![]),
        ]);
        let transcriber = MultiSegmentTranscriber { responses };
        let config = PipelineConfig::new("my").with_chunk_config(chunk_config);
        run_pipeline(
            &db,
            &job.id,
            &run.id,
            &source,
            &transcriber,
            &config,
            &work.path().join("run-work"),
            None,
            &ProgressSink::new(),
        )
        .await
        .expect("malformed timestamps must not fail persistence");

        let persisted = db.list_segments(&run.id).expect("segments");
        let rows: Vec<(i64, i64, &str)> = persisted
            .iter()
            .map(|segment| (segment.start_ms, segment.end_ms, segment.raw_text.as_str()))
            .collect();
        assert_eq!(rows, vec![(0, 500, "ပထမ"), (1_500, 1_500, "ဒုတိယ")]);
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Completed);
    }

    #[tokio::test]
    async fn progress_sink_callback_and_channel_deliver_events() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let counter = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&counter);
        let sink = ProgressSink::callback(move |event: ProgressEvent| {
            assert_eq!(event.stage, PipelineStage::Merging);
            seen.fetch_add(1, Ordering::SeqCst);
        });
        sink.emit(ProgressEvent::new(PipelineStage::Merging, 0, 0, 92));
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        let events = Arc::new(Mutex::new(Vec::new()));
        let sink2 = ProgressSink::callback({
            let events = Arc::clone(&events);
            move |event: ProgressEvent| events.lock().expect("lock").push(event)
        });
        sink2.emit(ProgressEvent::new(PipelineStage::Persisting, 1, 2, 96));
        assert_eq!(events.lock().expect("lock").len(), 1);
    }
}
