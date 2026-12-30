//! Tauri IPC commands mirroring `athanscribe-core` operations.

use std::path::{Path, PathBuf};

use athanscribe_core::{
    AudioProbe, BackendTools, CoreError, CustomModelSpec, Database, DownloadProgress, Encoding,
    ExportFormat, ExportMetadata, ExportOptions, HfDownloadModelSpec, HfModelUpdateOutcome,
    HfModelUpdateState, HfRepoInspection, JobStatus, MockTranscriber, ModelBackend, ModelMetadata,
    ModelSourceKind, OnnxCtcTranscriber, PipelineConfig, PipelineStage, ProgressEvent,
    ProgressSink, PythonSidecarTranscriber, Qwen3AsrTranscriber, RunStatus,
    TINYASR_VAD_FILENAME, TinyAsrTranscriber, Transcriber, TranscriptSegment, TranscriptionJob,
    ToolPreflight, TranscriptionRun,
    check_hf_model_updates as check_hf_model_updates_core, cleanup_job_work_dir, convert_text,
    convert_texts, detect_backend_tools, detect_encoding, directory_size_bytes,
    download_and_install, download_hf_download_model, export_to_file, find_model,
    inspect_hf_repo as inspect_hf_repo_core, model_install_dir, now_ms, parse_extra_args,
    preflight_tools, probe_audio, register_custom_model as register_custom_model_core,
    register_hf_download_model as register_hf_download_model_core,
    remove_custom_model as remove_custom_model_core, remove_hf_download_model, remove_work_dir,
    repick_hf_download_model as repick_hf_download_model_core, run_pipeline,
    uninstall_catalog_model, update_hf_download_model as update_hf_download_model_core,
    verify_installed_model,
};
use serde::Serialize;

use crate::state::{AppState, ModelOps, ModelReservation};

/// Event name for pipeline progress payloads.
pub const EVENT_JOB_PROGRESS: &str = "job-progress";
/// Event name for model download progress payloads.
pub const EVENT_MODEL_DOWNLOAD_PROGRESS: &str = "model-download-progress";
/// Event name emitted once a model download finishes (success or failure).
pub const EVENT_MODEL_DOWNLOAD_FINISHED: &str = "model-download-finished";

/// Run a non-`Send` async task on its own current-thread Tokio runtime.
///
/// `athanscribe-core`'s `Database` wraps `rusqlite::Connection`, which is not
/// `Sync`, so futures holding `&Database` cannot be spawned on the shared
/// multi-threaded runtime. A dedicated thread with its own runtime keeps those
/// futures local while the rest of the app stays async.
fn spawn_task<F, Fut>(task: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()>,
{
    std::thread::spawn(move || {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(task()),
            Err(err) => eprintln!("athanscribe: failed to start task runtime: {err}"),
        }
    });
}

/// Open the database and run an async core task on a current-thread runtime
/// inside a blocking worker, returning its result to an async Tauri command.
fn run_db_async<T, F, Fut>(db_path: PathBuf, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Database) -> Fut,
    Fut: std::future::Future<Output = Result<T, CoreError>>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("failed to start task runtime: {err}"))?;
    runtime.block_on(async move {
        let db = Database::open(&db_path).map_err(|err| err.to_string())?;
        task(db).await.map_err(|err| err.to_string())
    })
}

/// Basic application identity.
#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
}

/// Progress payload for a job pipeline run.
#[derive(Debug, Clone, Serialize)]
pub struct JobProgressPayload {
    pub job_id: String,
    pub run_id: String,
    pub event: ProgressEvent,
}

/// Progress payload for a model download.
#[derive(Debug, Clone, Serialize)]
pub struct ModelDownloadProgressPayload {
    pub model_id: String,
    pub progress: DownloadProgress,
}

/// Terminal payload for a model download.
#[derive(Debug, Clone, Serialize)]
pub struct ModelDownloadFinishedPayload {
    pub model_id: String,
    pub success: bool,
    pub model: Option<ModelMetadata>,
    pub error: Option<String>,
}

/// Job plus its runs and the ordered segments of the selected run.
#[derive(Debug, Clone, Serialize)]
pub struct JobTranscript {
    pub job: TranscriptionJob,
    pub run_id: Option<String>,
    pub runs: Vec<TranscriptionRun>,
    pub segments: Vec<TranscriptSegment>,
}

/// Install state shown by the Models tab confirmation dialogs.
#[derive(Debug, Clone, Serialize)]
pub struct ModelInstallInfo {
    pub installed: bool,
    /// True when uninstalling removes app-owned files (catalog and `hf_download`).
    pub deletable: bool,
    /// App-owned install directory (catalog / `hf_download`) or informational model path (local).
    pub directory: Option<String>,
    /// Actual bytes on disk for app-owned installs; 0 when nothing is deleted.
    pub disk_bytes: u64,
    pub in_use: bool,
    pub busy_reason: Option<String>,
}

/// Result of uninstalling an app-owned model's downloaded files.
#[derive(Debug, Clone, Serialize)]
pub struct UninstallResult {
    pub model: ModelMetadata,
    pub freed_bytes: u64,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    AppInfo {
        name: "AthanScribe".to_string(),
        version: athanscribe_core::version().to_string(),
    }
}

// ----------------------------------------------------------------------
// Jobs & pipeline
// ----------------------------------------------------------------------

#[tauri::command]
pub fn list_jobs(state: tauri::State<'_, AppState>) -> Result<Vec<TranscriptionJob>, String> {
    state.db_op(|db| db.list_jobs())
}

#[tauri::command]
pub fn create_and_start_job(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    source_path: String,
    model_id: Option<String>,
) -> Result<TranscriptionJob, String> {
    // Shared per-model reservation; rejects starting while the model is being
    // downloaded or uninstalled, before any job/run rows are created.
    let model_reservation = match model_id.as_deref() {
        Some(id) => Some(state.model_ops.acquire_job(id)?),
        None => None,
    };

    let (job, run) =
        state.db_op(|db| db.create_job_with_run(&source_path, model_id.as_deref()))?;

    let work_dir = state.jobs_dir.join(&job.id);
    std::fs::create_dir_all(&work_dir).map_err(|err| err.to_string())?;

    let token = state.register_job_cancel(&job.id);
    let db_path = state.db_path.clone();
    let cancels = std::sync::Arc::clone(&state.job_cancels);
    let sidecar_script = state.sidecar_script.clone();
    let job_id = job.id.clone();
    let run_id = run.id.clone();

    spawn_task(move || async move {
        let reservation = model_reservation;
        run_job_task(
            app,
            db_path,
            job_id.clone(),
            run_id,
            source_path,
            model_id,
            work_dir,
            sidecar_script,
            token,
        )
        .await;
        if let Ok(mut map) = cancels.lock() {
            map.remove(&job_id);
        }
        drop(reservation);
    });

    Ok(job)
}

/// Vocabulary path (trimmed) when `build_transcriber` will run `model` natively
/// through the in-process ONNX CTC runner; `None` means it is not a native
/// ONNX CTC model (it routes through llama.cpp or the Python sidecar).
///
/// The frontend mirrors this rule in `src/modelRuntime.ts`; the unit test at
/// the bottom of this file pins the same shapes as `tests/modelRuntime.test.mjs`.
fn native_onnx_vocab(model: &ModelMetadata) -> Option<&str> {
    let backend = model.backend.unwrap_or(ModelBackend::Seamless);
    if backend != ModelBackend::Onnx || model.source_kind == ModelSourceKind::HfRepo {
        return None;
    }
    model
        .vocab_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

/// Whether the sidecar receives `model_path` as a repository reference
/// (`owner/repo`, legacy `hf_repo`) instead of a local file path.
fn model_uses_repo_reference(source_kind: ModelSourceKind) -> bool {
    source_kind == ModelSourceKind::HfRepo
}

/// Whether a `custom_sidecar` model needs a user-supplied `ATHANSCRIBE_SIDECAR_SCRIPT`.
///
/// The bundled reference sidecar runs a catalog model folder's own
/// `transcribe.py`/`model.py`; other custom models have no such folder and
/// need a script override. The frontend mirrors this in `src/modelRuntime.ts`.
fn custom_sidecar_needs_script(model: &ModelMetadata, has_script_override: bool) -> bool {
    let backend = model.backend.unwrap_or(ModelBackend::Seamless);
    backend == ModelBackend::CustomSidecar
        && !has_script_override
        && model.source_kind != ModelSourceKind::Catalog
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelRuntimeKind {
    NativeOnnxCtc,
    NativeTinyAsr,
    LlamaCpp,
    Sidecar,
}

/// Which local execution path `model` uses; mirrored by `modelRuntime` in
/// `src/modelRuntime.ts` (see `tests/modelRuntime.test.mjs`).
fn model_runtime_kind(model: &ModelMetadata) -> ModelRuntimeKind {
    if model.backend == Some(ModelBackend::Qwen3Asr) {
        ModelRuntimeKind::LlamaCpp
    } else if model.backend == Some(ModelBackend::TinyAsr) {
        ModelRuntimeKind::NativeTinyAsr
    } else if native_onnx_vocab(model).is_some() {
        ModelRuntimeKind::NativeOnnxCtc
    } else {
        ModelRuntimeKind::Sidecar
    }
}

/// Pick the transcriber for a job: `None` uses the offline `MockTranscriber`,
/// a known model routes to the runtime `model_runtime_kind` selects (native
/// ONNX CTC, llama.cpp for `qwen3_asr`, or the Python sidecar), with
/// availability, presence and checksum checks checked by `verify_installed_model`.
async fn build_transcriber(
    db: &Database,
    model_id: Option<&str>,
    sidecar_script: &Path,
) -> Result<Box<dyn Transcriber>, CoreError> {
    let script_override = std::env::var("ATHANSCRIBE_SIDECAR_SCRIPT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    build_transcriber_with_script_override(db, model_id, sidecar_script, script_override).await
}

async fn build_transcriber_with_script_override(
    db: &Database,
    model_id: Option<&str>,
    sidecar_script: &Path,
    script_override: Option<PathBuf>,
) -> Result<Box<dyn Transcriber>, CoreError> {
    let Some(model_id) = model_id else {
        return Ok(Box::new(MockTranscriber::new()));
    };

    let model = db.get_model(model_id).map_err(|_| {
        CoreError::Model(format!(
            "unknown model `{model_id}`; refresh the Models tab to re-register the catalog"
        ))
    })?;
    verify_installed_model(&model).await?;
    let model_path = model
        .model_path
        .clone()
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no model path recorded; download or re-register it from the Models tab",
                model.name
            ))
        })?;

    let backend = model.backend.unwrap_or(ModelBackend::Seamless);

    if custom_sidecar_needs_script(&model, script_override.is_some()) {
        return Err(CoreError::Model(format!(
            "model `{}` uses the custom_sidecar backend but no sidecar script is configured; \
             set ATHANSCRIBE_SIDECAR_SCRIPT to a script that implements the AthanScribe JSON protocol",
            model.name
        )));
    }

    // Native local runtimes (no Python) vs the Python sidecar path.
    match model_runtime_kind(&model) {
        ModelRuntimeKind::NativeOnnxCtc => {
            let vocab_path = native_onnx_vocab(&model).ok_or_else(|| {
                CoreError::Model(format!(
                    "model `{}` has no vocabulary file recorded; re-register it from the Models tab",
                    model.name
                ))
            })?;
            let transcriber =
                OnnxCtcTranscriber::new(PathBuf::from(&model_path), PathBuf::from(vocab_path))?;
            return Ok(Box::new(transcriber));
        }
        ModelRuntimeKind::NativeTinyAsr => {
            let vad_path = Path::new(&model_path)
                .parent()
                .map(|dir| dir.join(TINYASR_VAD_FILENAME))
                .unwrap_or_else(|| PathBuf::from(TINYASR_VAD_FILENAME));
            let transcriber = TinyAsrTranscriber::new(PathBuf::from(&model_path), vad_path)?;
            return Ok(Box::new(transcriber));
        }
        ModelRuntimeKind::LlamaCpp => {
            let projector = model
                .projector_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| {
                    CoreError::Model(format!(
                        "model `{}` has no projector GGUF file recorded; re-register it with a projector for Qwen3-ASR",
                        model.name
                    ))
                })?;
            let mut transcriber =
                Qwen3AsrTranscriber::new(PathBuf::from(&model_path), PathBuf::from(projector));
            if let Some(extra_args) = model.extra_args.as_deref() {
                for arg in parse_extra_args(extra_args) {
                    transcriber = transcriber.with_arg(arg);
                }
            }
            return Ok(Box::new(transcriber));
        }
        ModelRuntimeKind::Sidecar => {}
    }

    let program = std::env::var("ATHANSCRIBE_PYTHON")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "python3".to_string());
    // A custom script via ATHANSCRIBE_SIDECAR_SCRIPT speaks the legacy
    // one-process-per-chunk protocol unless it opts in; only the bundled
    // reference script implements `--worker` (one process per job).
    let uses_bundled_script = script_override.is_none();
    let script = script_override.unwrap_or_else(|| sidecar_script.to_path_buf());

    let mut transcriber = PythonSidecarTranscriber::new(program, script)
        .with_arg("--backend")
        .with_arg(backend.as_str());
    if !uses_bundled_script {
        transcriber = transcriber.with_per_chunk();
    }
    transcriber = if model_uses_repo_reference(model.source_kind) {
        transcriber.with_model_reference(model_path)
    } else {
        transcriber.with_model_path(PathBuf::from(model_path))
    };
    if let Some(vocab_path) = model
        .vocab_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        transcriber = transcriber.with_vocab_path(vocab_path);
    }
    if let Some(extra_args) = model.extra_args.as_deref() {
        for arg in parse_extra_args(extra_args) {
            transcriber = transcriber.with_arg(arg);
        }
    }

    transcriber.check_available().await?;
    Ok(Box::new(transcriber))
}

#[allow(clippy::too_many_arguments)]
async fn run_job_task(
    app: tauri::AppHandle,
    db_path: PathBuf,
    job_id: String,
    run_id: String,
    source_path: String,
    model_id: Option<String>,
    work_dir: PathBuf,
    sidecar_script: PathBuf,
    token: athanscribe_core::CancelToken,
) {
    use tauri::Emitter;

    let emit_failed = |job_id: &str, run_id: &str, message: String| {
        let _ = app.emit(
            EVENT_JOB_PROGRESS,
            JobProgressPayload {
                job_id: job_id.to_string(),
                run_id: run_id.to_string(),
                event: ProgressEvent {
                    stage: PipelineStage::Failed,
                    current_chunk: 0,
                    total_chunks: 0,
                    percent: 0,
                    message: Some(message),
                },
            },
        );
    };

    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(err) => {
            emit_failed(&job_id, &run_id, err.to_string());
            remove_work_dir(&work_dir);
            return;
        }
    };

    // Install/checksum/runtime checks happen before any audio is touched so
    // the user gets an actionable message immediately.
    let transcriber = match build_transcriber(&db, model_id.as_deref(), &sidecar_script).await {
        Ok(transcriber) => transcriber,
        Err(err) => {
            let message = err.to_string();
            let _ = db.update_run_status(&run_id, RunStatus::Failed, Some(&message));
            let _ = db.update_job_status(&job_id, JobStatus::Failed, Some(&message));
            cleanup_job_work_dir(&db, &job_id, &work_dir);
            emit_failed(&job_id, &run_id, message);
            return;
        }
    };

    let config = PipelineConfig::new("my");

    let app_for_sink = app.clone();
    let job_for_sink = job_id.clone();
    let run_for_sink = run_id.clone();
    let sink = ProgressSink::callback(move |event: ProgressEvent| {
        let payload = JobProgressPayload {
            job_id: job_for_sink.clone(),
            run_id: run_for_sink.clone(),
            event,
        };
        let _ = app_for_sink.emit(EVENT_JOB_PROGRESS, payload);
    });

    // Status transitions (Completed / Failed / Cancelled) are persisted by
    // `run_pipeline` itself and surfaced through the progress sink; it also
    // removes the work directory. Cleaning up again here covers an early
    // error before `run_pipeline` reaches a status transition, and is a no-op
    // once the directory is gone.
    let _ = run_pipeline(
        &db,
        &job_id,
        &run_id,
        Path::new(&source_path),
        transcriber.as_ref(),
        &config,
        &work_dir,
        Some(&token),
        &sink,
    )
    .await;
    cleanup_job_work_dir(&db, &job_id, &work_dir);
}

#[tauri::command]
pub fn cancel_job(state: tauri::State<'_, AppState>, job_id: String) -> Result<bool, String> {
    state.cancel_job(&job_id)
}

#[tauri::command]
pub fn get_job_transcript(
    state: tauri::State<'_, AppState>,
    job_id: String,
    run_id: Option<String>,
) -> Result<JobTranscript, String> {
    state.db_op(|db| {
        let job = db.get_job(&job_id)?;
        let runs = db.list_runs(&job_id)?;
        let selected = match run_id {
            Some(requested) => {
                if !runs.iter().any(|run| run.id == requested) {
                    return Err(CoreError::NotFound(format!("run `{requested}`")));
                }
                Some(requested)
            }
            None => runs.last().map(|run| run.id.clone()),
        };
        let segments = match &selected {
            Some(id) => db.list_segments(id)?,
            None => Vec::new(),
        };
        Ok(JobTranscript {
            job,
            run_id: selected,
            runs,
            segments,
        })
    })
}

// ----------------------------------------------------------------------
// Transcript editing
// ----------------------------------------------------------------------

#[tauri::command]
pub fn update_segment_text(
    state: tauri::State<'_, AppState>,
    segment_id: i64,
    edited_text: Option<String>,
) -> Result<TranscriptSegment, String> {
    state.db_op(|db| db.update_segment_edited_text(segment_id, edited_text.as_deref()))
}

#[tauri::command]
pub fn update_segment_speaker(
    state: tauri::State<'_, AppState>,
    segment_id: i64,
    speaker: Option<String>,
) -> Result<TranscriptSegment, String> {
    state.db_op(|db| db.update_segment_speaker(segment_id, speaker.as_deref()))
}

// ----------------------------------------------------------------------
// Myanmar encoding helpers
// ----------------------------------------------------------------------

#[tauri::command]
pub fn convert_myanmar_text(text: String, encoding: String) -> Result<String, String> {
    let encoding: Encoding = encoding.parse().map_err(|err: CoreError| err.to_string())?;
    Ok(convert_text(&text, encoding))
}

/// Convert an ordered list of texts in one IPC call (for the transcript
/// preview toggle); results come back in the same order.
#[tauri::command]
pub fn convert_myanmar_texts(texts: Vec<String>, encoding: String) -> Result<Vec<String>, String> {
    let encoding: Encoding = encoding.parse().map_err(|err: CoreError| err.to_string())?;
    Ok(convert_texts(&texts, encoding))
}

#[tauri::command]
pub fn detect_myanmar_encoding(text: String) -> String {
    detect_encoding(&text).as_str().to_string()
}

// ----------------------------------------------------------------------
// Startup preflight
// ----------------------------------------------------------------------

/// Check for the external tools every job needs (`ffprobe`, `ffmpeg`) and
/// report the exact missing executable with platform-specific install
/// guidance. Never blocks Jobs/Models and never executes the binaries.
#[tauri::command]
pub fn check_audio_tools() -> ToolPreflight {
    preflight_tools()
}

/// Check whether the optional backend tools (`whisper-cli`, `llama-server`)
/// are available on `PATH` or via their env overrides. Never executes them.
#[tauri::command]
pub fn check_backend_tools() -> BackendTools {
    detect_backend_tools()
}

// ----------------------------------------------------------------------
// Models
// ----------------------------------------------------------------------

#[tauri::command]
pub fn list_models(state: tauri::State<'_, AppState>) -> Result<Vec<ModelMetadata>, String> {
    state.db_op(|db| db.list_models())
}

#[tauri::command]
pub async fn inspect_hf_repo(repo_id: String) -> Result<HfRepoInspection, String> {
    inspect_hf_repo_core(&repo_id)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub fn register_hf_download_model(
    state: tauri::State<'_, AppState>,
    spec: HfDownloadModelSpec,
) -> Result<ModelMetadata, String> {
    let models_dir = state.models_dir.clone();
    state.db_op(|db| register_hf_download_model_core(db, &spec, &models_dir))
}

#[tauri::command]
pub async fn check_model_updates(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<HfModelUpdateState>, String> {
    let db_path = state.db_path.clone();
    tokio::task::spawn_blocking(move || {
        run_db_async(db_path, |db| async move {
            check_hf_model_updates_core(&db).await
        })
    })
    .await
    .map_err(|err| format!("update check task failed: {err}"))?
}

fn reserve_update(
    model_ops: &std::sync::Arc<ModelOps>,
    model_id: &str,
) -> Result<ModelReservation, String> {
    model_ops.acquire_download(model_id)
}

#[tauri::command]
pub async fn update_hf_download_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<HfModelUpdateOutcome, String> {
    let _reservation = reserve_update(&state.model_ops, &model_id)?;
    let token = state.register_download_cancel(&model_id);
    let db_path = state.db_path.clone();
    let models_dir = state.models_dir.clone();
    let id = model_id.clone();
    let joined = tokio::task::spawn_blocking(move || {
        run_db_async(db_path, |db| async move {
            update_hf_download_model_core(&db, &id, &models_dir, Some(&token), None).await
        })
    })
    .await;
    state.clear_download_cancel(&model_id);
    joined.map_err(|err| format!("model update task failed: {err}"))?
}

#[tauri::command]
pub async fn repick_hf_download_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
    spec: HfDownloadModelSpec,
) -> Result<HfModelUpdateOutcome, String> {
    let _reservation = reserve_update(&state.model_ops, &model_id)?;
    let token = state.register_download_cancel(&model_id);
    let db_path = state.db_path.clone();
    let models_dir = state.models_dir.clone();
    let id = model_id.clone();
    let joined = tokio::task::spawn_blocking(move || {
        run_db_async(db_path, |db| async move {
            repick_hf_download_model_core(&db, &id, &spec, &models_dir, Some(&token), None).await
        })
    })
    .await;
    state.clear_download_cancel(&model_id);
    joined.map_err(|err| format!("model re-pick task failed: {err}"))?
}

#[tauri::command]
pub fn register_custom_model(
    state: tauri::State<'_, AppState>,
    spec: CustomModelSpec,
) -> Result<ModelMetadata, String> {
    state.db_op(|db| register_custom_model_core(db, &spec))
}

#[tauri::command]
pub fn remove_custom_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<bool, String> {
    let _reservation = state.model_ops.acquire_uninstall(&model_id)?;
    let models_dir = state.models_dir.clone();
    state.db_op(|db| {
        let model = db.get_model(&model_id)?;
        if model.source_kind == ModelSourceKind::HfDownload {
            remove_hf_download_model(db, &model_id, &models_dir)
        } else {
            remove_custom_model_core(db, &model_id)
        }
    })
}

#[tauri::command]
pub async fn get_model_install_info(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<ModelInstallInfo, String> {
    let model = state.db_op(|db| db.get_model(&model_id))?;
    let busy_reason = state.model_ops.busy_reason(&model_id);
    let in_use = busy_reason.is_some();

    let info = match model.source_kind {
        ModelSourceKind::Catalog => {
            if !model.installed {
                ModelInstallInfo {
                    installed: false,
                    deletable: false,
                    directory: None,
                    disk_bytes: 0,
                    in_use,
                    busy_reason,
                }
            } else {
                let directory = model_install_dir(&state.models_dir, &model_id);
                let directory_for_size = directory.clone();
                let disk_bytes = tokio::task::spawn_blocking(move || {
                    directory_size_bytes(&directory_for_size)
                })
                .await
                .map_err(|err| format!("failed to measure model directory: {err}"))?;
                ModelInstallInfo {
                    installed: true,
                    deletable: true,
                    directory: Some(directory.to_string_lossy().to_string()),
                    disk_bytes,
                    in_use,
                    busy_reason,
                }
            }
        }
        ModelSourceKind::HfDownload => {
            let directory = model_install_dir(&state.models_dir, &model_id);
            let directory_for_size = directory.clone();
            let disk_bytes = tokio::task::spawn_blocking(move || {
                directory_size_bytes(&directory_for_size)
            })
            .await
            .map_err(|err| format!("failed to measure model directory: {err}"))?;
            ModelInstallInfo {
                installed: model.installed,
                deletable: true,
                directory: Some(directory.to_string_lossy().to_string()),
                disk_bytes,
                in_use,
                busy_reason,
            }
        }
        _ => ModelInstallInfo {
            installed: model.installed,
            deletable: false,
            directory: model.model_path.clone(),
            disk_bytes: 0,
            in_use,
            busy_reason,
        },
    };
    Ok(info)
}

#[tauri::command]
pub async fn uninstall_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<UninstallResult, String> {
    let reservation = state.model_ops.acquire_uninstall(&model_id)?;
    let db_path = state.db_path.clone();
    let models_dir = state.models_dir.clone();
    let id = model_id.clone();

    let outcome = tokio::task::spawn_blocking(move || -> Result<athanscribe_core::UninstallOutcome, String> {
        let db = Database::open(&db_path).map_err(|err| err.to_string())?;
        uninstall_catalog_model(&db, &id, &models_dir).map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| format!("uninstall task failed: {err}"))??;

    drop(reservation);
    Ok(UninstallResult {
        model: outcome.model,
        freed_bytes: outcome.freed_bytes,
    })
}

#[tauri::command]
pub fn download_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<(), String> {
    use tauri::Emitter;

    let model = state.db_op(|db| db.get_model(&model_id))?;
    let entry = match model.source_kind {
        ModelSourceKind::Catalog => Some(
            find_model(&model_id)
                .cloned()
                .ok_or_else(|| format!("unknown model `{model_id}`"))?,
        ),
        ModelSourceKind::HfDownload => None,
        _ => {
            return Err(format!(
                "model `{model_id}` cannot be downloaded; only catalog and Hugging Face download models support downloads"
            ));
        }
    };

    // Single-flight: rejects while a download/uninstall runs or a job uses it.
    let reservation = state.model_ops.acquire_download(&model_id)?;
    let token = state.register_download_cancel(&model_id);
    let db_path = state.db_path.clone();
    let models_dir = state.models_dir.clone();
    let cancels = std::sync::Arc::clone(&state.download_cancels);
    let id = model_id.clone();

    spawn_task(move || async move {
        let reservation = reservation;
        let result: Result<ModelMetadata, String> = async {
            let db = Database::open(&db_path).map_err(|err| err.to_string())?;
            let app_for_progress = app.clone();
            let id_for_progress = id.clone();
            let callback = move |progress: DownloadProgress| {
                let _ = app_for_progress.emit(
                    EVENT_MODEL_DOWNLOAD_PROGRESS,
                    ModelDownloadProgressPayload {
                        model_id: id_for_progress.clone(),
                        progress,
                    },
                );
            };
            match entry {
                Some(entry) => {
                    let installed = download_and_install(
                        &db,
                        &entry,
                        &models_dir,
                        Some(&token),
                        Some(&callback),
                    )
                    .await
                    .map_err(|err| err.to_string())?;
                    Ok(installed.metadata)
                }
                None => download_hf_download_model(
                    &db,
                    &id,
                    &models_dir,
                    Some(&token),
                    Some(&callback),
                )
                .await
                .map_err(|err| err.to_string()),
            }
        }
        .await;

        let payload = match &result {
            Ok(model) => ModelDownloadFinishedPayload {
                model_id: id.clone(),
                success: true,
                model: Some(model.clone()),
                error: None,
            },
            Err(error) => ModelDownloadFinishedPayload {
                model_id: id.clone(),
                success: false,
                model: None,
                error: Some(error.clone()),
            },
        };
        let _ = app.emit(EVENT_MODEL_DOWNLOAD_FINISHED, payload);

        if let Ok(mut map) = cancels.lock() {
            map.remove(&id);
        }
        drop(reservation);
    });

    Ok(())
}

#[tauri::command]
pub fn cancel_model_download(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<bool, String> {
    state.cancel_download(&model_id)
}

// ----------------------------------------------------------------------
// Audio probe & export
// ----------------------------------------------------------------------

#[tauri::command]
pub async fn probe_audio_file(path: String) -> Result<AudioProbe, String> {
    probe_audio(Path::new(&path), None)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub fn export_transcript(
    state: tauri::State<'_, AppState>,
    job_id: String,
    run_id: String,
    format: String,
    options: ExportOptions,
    output_path: String,
) -> Result<String, String> {
    let format = ExportFormat::from_extension(&format)
        .ok_or_else(|| format!("unsupported export format `{format}`"))?;

    state.db_op(|db| {
        let job = db.get_job(&job_id)?;
        let run = db.get_run(&run_id)?;
        if run.job_id != job_id {
            return Err(CoreError::InvalidConfig(format!(
                "run `{run_id}` does not belong to job `{job_id}`"
            )));
        }
        let segments = db.list_segments(&run_id)?;
        let mut metadata = ExportMetadata::new(
            job.id.clone(),
            run.id.clone(),
            run.model_id.as_deref(),
            job.duration_ms,
        );
        metadata.source_path = Some(job.source_path.clone());
        metadata.generated_at = Some(now_ms());

        export_to_file(format, &output_path, &segments, &metadata, &options)?;
        Ok(output_path.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(
        backend: Option<ModelBackend>,
        source_kind: ModelSourceKind,
        vocab: Option<&str>,
    ) -> ModelMetadata {
        let mut model = ModelMetadata::new("test-model", "my");
        model.backend = backend;
        model.source_kind = source_kind;
        model.vocab_path = vocab.map(str::to_string);
        model
    }

    #[test]
    fn native_onnx_routing_matches_the_frontend_rule() {
        // Keep in sync with tests/modelRuntime.test.mjs.
        assert_eq!(
            native_onnx_vocab(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::LocalFile,
                Some("/v.json")
            )),
            Some("/v.json")
        );
        assert_eq!(
            native_onnx_vocab(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::LocalDir,
                Some(" /v.json ")
            )),
            Some("/v.json")
        );
        assert_eq!(
            native_onnx_vocab(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::Catalog,
                Some("/v.json")
            )),
            Some("/v.json")
        );
        assert_eq!(
            native_onnx_vocab(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::HfDownload,
                Some("/v.json")
            )),
            Some("/v.json")
        );
        for (backend, kind, vocab) in [
            (Some(ModelBackend::Onnx), ModelSourceKind::LocalFile, None),
            (
                Some(ModelBackend::Onnx),
                ModelSourceKind::LocalFile,
                Some("   "),
            ),
            (
                Some(ModelBackend::Onnx),
                ModelSourceKind::HfRepo,
                Some("/v.json"),
            ),
            (Some(ModelBackend::Onnx), ModelSourceKind::HfRepo, None),
            (Some(ModelBackend::Onnx), ModelSourceKind::HfDownload, None),
            (Some(ModelBackend::Onnx), ModelSourceKind::HfDownload, Some("  ")),
            (
                Some(ModelBackend::Gguf),
                ModelSourceKind::HfDownload,
                Some("/v.json"),
            ),
            (
                Some(ModelBackend::Gguf),
                ModelSourceKind::LocalFile,
                Some("/v.json"),
            ),
            (
                Some(ModelBackend::Seamless),
                ModelSourceKind::LocalFile,
                Some("/v.json"),
            ),
            (
                Some(ModelBackend::CustomSidecar),
                ModelSourceKind::LocalFile,
                Some("/v.json"),
            ),
            (
                Some(ModelBackend::TinyAsr),
                ModelSourceKind::Catalog,
                Some("/v.json"),
            ),
            (None, ModelSourceKind::LocalFile, Some("/v.json")),
        ] {
            assert_eq!(
                native_onnx_vocab(&model(backend, kind, vocab)),
                None,
                "expected sidecar routing for {backend:?}/{kind:?}/{vocab:?}"
            );
        }
    }

    #[test]
    fn custom_sidecar_routing_needs_a_script_only_for_non_catalog_models() {
        // Keep in sync with tests/modelRuntime.test.mjs.
        let custom = |kind: ModelSourceKind| {
            model(
                Some(ModelBackend::CustomSidecar),
                kind,
                Some("/models/vocab.json"),
            )
        };
        assert!(custom_sidecar_needs_script(
            &custom(ModelSourceKind::LocalFile),
            false
        ));
        assert!(custom_sidecar_needs_script(
            &custom(ModelSourceKind::LocalDir),
            false
        ));
        assert!(custom_sidecar_needs_script(
            &custom(ModelSourceKind::HfRepo),
            false
        ));
        assert!(custom_sidecar_needs_script(
            &custom(ModelSourceKind::HfDownload),
            false
        ));
        assert!(!custom_sidecar_needs_script(
            &custom(ModelSourceKind::Catalog),
            false
        ));
        for kind in [ModelSourceKind::LocalFile, ModelSourceKind::Catalog] {
            assert!(!custom_sidecar_needs_script(&custom(kind), true));
        }
        assert!(!custom_sidecar_needs_script(
            &model(
                Some(ModelBackend::Gguf),
                ModelSourceKind::LocalFile,
                None
            ),
            false
        ));
    }

    #[test]
    fn downloaded_models_use_local_paths_while_legacy_repos_use_references() {
        assert!(model_uses_repo_reference(ModelSourceKind::HfRepo));
        for kind in [
            ModelSourceKind::Catalog,
            ModelSourceKind::LocalFile,
            ModelSourceKind::LocalDir,
            ModelSourceKind::HfDownload,
        ] {
            assert!(
                !model_uses_repo_reference(kind),
                "{kind:?} must pass a local model path to the sidecar"
            );
        }
    }

    #[test]
    fn update_respects_the_model_busy_guard() {
        let ops = std::sync::Arc::new(ModelOps::default());
        let job = ops.acquire_job("hf-model").expect("job");
        let err = reserve_update(&ops, "hf-model").expect_err("busy while job uses model");
        assert!(err.contains("model is busy"), "{err}");
        drop(job);
        let _reservation = reserve_update(&ops, "hf-model").expect("free after job");
    }

    #[test]
    fn local_runtime_routing_matches_the_frontend_rule() {
        // Keep in sync with tests/modelRuntime.test.mjs.
        let mut qwen3 = model(
            Some(ModelBackend::Qwen3Asr),
            ModelSourceKind::LocalFile,
            None,
        );
        qwen3.projector_path = Some("/models/mmproj.gguf".to_string());
        assert_eq!(model_runtime_kind(&qwen3), ModelRuntimeKind::LlamaCpp);

        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::HfDownload,
                Some("/v.json")
            )),
            ModelRuntimeKind::NativeOnnxCtc
        );
        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::LocalFile,
                Some("/v.json")
            )),
            ModelRuntimeKind::NativeOnnxCtc
        );
        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::Onnx),
                ModelSourceKind::HfRepo,
                Some("/v.json")
            )),
            ModelRuntimeKind::Sidecar
        );
        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::Gguf),
                ModelSourceKind::HfDownload,
                None
            )),
            ModelRuntimeKind::Sidecar
        );
        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::Seamless),
                ModelSourceKind::LocalFile,
                None
            )),
            ModelRuntimeKind::Sidecar
        );
        assert_eq!(
            model_runtime_kind(&model(
                Some(ModelBackend::TinyAsr),
                ModelSourceKind::Catalog,
                None
            )),
            ModelRuntimeKind::NativeTinyAsr
        );
    }

    #[test]
    fn qwen3_asr_model_builds_the_llama_cpp_transcriber_without_python() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-cmd-qwen3").expect("temp dir");
        let db = Database::open(work.path().join("athanscribe.db")).expect("db");
        let main = work.path().join("model-Q4_K_M.gguf");
        let projector = work.path().join("mmproj-f16.gguf");
        std::fs::write(&main, b"main").expect("main");
        std::fs::write(&projector, b"projector").expect("projector");
        let model = register_custom_model_core(
            &db,
            &CustomModelSpec {
                name: "Qwen3 Local".to_string(),
                backend: ModelBackend::Qwen3Asr,
                source_kind: ModelSourceKind::LocalFile,
                model_path: main.to_string_lossy().to_string(),
                vocab_path: None,
                projector_path: Some(projector.to_string_lossy().to_string()),
                extra_args: Some("--ctx-size 4096".to_string()),
                language: None,
            },
        )
        .expect("register");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let transcriber = runtime
            .block_on(build_transcriber(
                &db,
                Some(&model.id),
                Path::new("/unused/sidecar.py"),
            ))
            .expect("build qwen3 transcriber");
        assert_eq!(transcriber.name(), "qwen3-asr-llama-server");

        std::fs::remove_file(&projector).expect("remove projector");
        let err = runtime
            .block_on(build_transcriber(
                &db,
                Some(&model.id),
                Path::new("/unused/sidecar.py"),
            ))
            .err()
            .expect("missing projector fails verification");
        assert!(
            matches!(err, CoreError::Model(ref message) if message.contains("projector file")),
            "got {err:?}"
        );
    }

    #[test]
    fn custom_sidecar_without_script_reports_actionable_error() {
        let work =
            athanscribe_core::TempWorkDir::new("athanscribe-cmd-custom-sidecar").expect("temp dir");
        let db = Database::open(work.path().join("athanscribe.db")).expect("db");
        let weights = work.path().join("model.bin");
        std::fs::write(&weights, b"weights").expect("model file");
        let model = register_custom_model_core(
            &db,
            &CustomModelSpec {
                name: "My Custom Sidecar".to_string(),
                backend: ModelBackend::CustomSidecar,
                source_kind: ModelSourceKind::LocalFile,
                model_path: weights.to_string_lossy().to_string(),
                vocab_path: None,
                projector_path: None,
                extra_args: None,
                language: None,
            },
        )
        .expect("register custom sidecar model");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let result = runtime.block_on(build_transcriber_with_script_override(
            &db,
            Some(&model.id),
            Path::new("/unused/sidecar.py"),
            None,
        ));
        let err = result.err().expect("custom_sidecar without script fails");
        let message = err.to_string();
        assert!(message.contains("custom_sidecar"), "{message}");
        assert!(message.contains("ATHANSCRIBE_SIDECAR_SCRIPT"), "{message}");
        assert!(message.contains("configured; set"), "{message}");
    }

    #[test]
    fn downloaded_qwen3_pair_routes_to_the_llama_cpp_backend_with_local_paths() {
        use std::io::{Read, Write};

        let work =
            athanscribe_core::TempWorkDir::new("athanscribe-cmd-hf-qwen3").expect("temp dir");
        let db = Database::open(work.path().join("athanscribe.db")).expect("db");
        let models_dir = work.path().join("models");
        let main_bytes = b"downloaded qwen3 weights".to_vec();
        let projector_bytes = b"downloaded mmproj".to_vec();
        let model = athanscribe_core::register_hf_download_model(
            &db,
            &athanscribe_core::HfDownloadModelSpec {
                repo_id: "owner/qwen3-asr-gguf".to_string(),
                revision: "rev-qwen".to_string(),
                name: "Repo Qwen3".to_string(),
                backend: ModelBackend::Qwen3Asr,
                files: vec![
                    athanscribe_core::HfModelFile {
                        path: "qwen3-Q4_K_M.gguf".to_string(),
                        size_bytes: main_bytes.len() as u64,
                        sha256: None,
                        role: athanscribe_core::HfFileRole::Main,
                        backend: None,
                    },
                    athanscribe_core::HfModelFile {
                        path: "mmproj-f16.gguf".to_string(),
                        size_bytes: projector_bytes.len() as u64,
                        sha256: None,
                        role: athanscribe_core::HfFileRole::Mmproj,
                        backend: None,
                    },
                ],
                extra_args: None,
                language: None,
            },
            &models_dir,
        )
        .expect("register");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake HF");
        let addr = listener.local_addr().expect("addr");
        let served = [
            (
                "/owner/qwen3-asr-gguf/resolve/rev-qwen/qwen3-Q4_K_M.gguf".to_string(),
                main_bytes.clone(),
            ),
            (
                "/owner/qwen3-asr-gguf/resolve/rev-qwen/mmproj-f16.gguf".to_string(),
                projector_bytes.clone(),
            ),
        ];
        let server = std::thread::spawn(move || {
            for _ in 0..served.len() {
                let Ok((mut socket, _)) = listener.accept() else {
                    break;
                };
                let mut request = [0u8; 4096];
                let read = socket.read(&mut request).unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..read]).to_string();
                let path = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let response = match served.iter().find(|(name, _)| *name == path) {
                    Some((_, bytes)) => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            bytes.len()
                        );
                        let mut response = header.into_bytes();
                        response.extend_from_slice(bytes);
                        response
                    }
                    None => {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                };
                let _ = socket.write_all(&response);
                let _ = socket.flush();
            }
        });
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let stored = runtime
            .block_on(athanscribe_core::download_hf_download_model_at(
                &db,
                &model.id,
                &models_dir,
                &base_url,
                None,
                None,
                None,
            ))
            .expect("download qwen3 pair");
        server.join().expect("fake HF server");

        let model_dir = athanscribe_core::model_install_dir(&models_dir, &model.id);
        let main_path = model_dir.join("qwen3-Q4_K_M.gguf");
        let projector_path = model_dir.join("mmproj-f16.gguf");
        assert!(stored.installed);
        assert_eq!(
            stored.model_path.as_deref(),
            Some(main_path.to_string_lossy().as_ref())
        );
        assert_eq!(
            stored.projector_path.as_deref(),
            Some(projector_path.to_string_lossy().as_ref())
        );
        assert_eq!(std::fs::read(&main_path).expect("main"), main_bytes);
        assert_eq!(
            std::fs::read(&projector_path).expect("projector"),
            projector_bytes
        );

        assert_eq!(model_runtime_kind(&stored), ModelRuntimeKind::LlamaCpp);
        let transcriber = runtime
            .block_on(build_transcriber(
                &db,
                Some(&stored.id),
                Path::new("/unused/sidecar.py"),
            ))
            .expect("build downloaded qwen3 transcriber");
        assert_eq!(transcriber.name(), "qwen3-asr-llama-server");
    }

    #[test]
    fn not_installed_hf_download_model_fails_with_not_installed_yet() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-cmd-hf-not-installed")
            .expect("temp dir");
        let db = Database::open(work.path().join("athanscribe.db")).expect("db");
        let models_dir = work.path().join("models");
        let model = athanscribe_core::register_hf_download_model(
            &db,
            &athanscribe_core::HfDownloadModelSpec {
                repo_id: "owner/repo".to_string(),
                revision: "rev".to_string(),
                name: "Repo model".to_string(),
                backend: ModelBackend::Gguf,
                files: vec![athanscribe_core::HfModelFile {
                    path: "model-Q4_K_M.gguf".to_string(),
                    size_bytes: 100,
                    sha256: None,
                    role: athanscribe_core::HfFileRole::Main,
                    backend: None,
                }],
                extra_args: None,
                language: None,
            },
            &models_dir,
        )
        .expect("register");
        assert!(!model.installed);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let err = runtime
            .block_on(build_transcriber(
                &db,
                Some(&model.id),
                Path::new("/unused/sidecar.py"),
            ))
            .err()
            .expect("not installed");
        assert!(
            matches!(err, CoreError::Model(ref message) if message.contains("not installed yet")),
            "got {err:?}"
        );
    }
}
