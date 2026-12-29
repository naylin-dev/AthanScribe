use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use athanscribe_core::{
    CancelToken, CoreError, Database, INTERRUPTED_JOB_MESSAGE, SIDECAR_SCRIPT,
    cleanup_orphaned_job_dirs, reconcile_model_generations, register_catalog,
};

type CancelMap = Arc<Mutex<HashMap<String, CancelToken>>>;

#[derive(Debug, Default)]
struct ModelLockState {
    jobs: usize,
    download: bool,
    uninstall: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReservationKind {
    Job,
    Download,
    Uninstall,
}

/// Per-model operation reservations shared by job start, download start and
/// uninstall/removal. Jobs take a shared (ref-counted) lock; downloads and
/// uninstalls need exclusive access.
#[derive(Debug, Default)]
pub struct ModelOps {
    ops: Mutex<HashMap<String, ModelLockState>>,
}

impl ModelOps {
    fn busy_reason_for(entry: &ModelLockState) -> Option<String> {
        if entry.uninstall {
            Some("it is being uninstalled".to_string())
        } else if entry.download {
            Some("a download is in progress".to_string())
        } else if entry.jobs > 0 {
            Some("a transcription job is using this model".to_string())
        } else {
            None
        }
    }

    /// Human-readable reason the model cannot be exclusively operated on, if any.
    pub fn busy_reason(&self, model_id: &str) -> Option<String> {
        let map = self.ops.lock().ok()?;
        map.get(model_id).and_then(Self::busy_reason_for)
    }

    /// Take a shared lock for a transcription job using `model_id`.
    pub fn acquire_job(self: &Arc<Self>, model_id: &str) -> Result<ModelReservation, String> {
        let mut map = self
            .ops
            .lock()
            .map_err(|_| "model operation lock poisoned".to_string())?;
        let entry = map.entry(model_id.to_string()).or_default();
        if entry.download || entry.uninstall {
            let reason = Self::busy_reason_for(entry)
                .unwrap_or_else(|| "it is busy".to_string());
            return Err(format!("model is busy: {reason}"));
        }
        entry.jobs += 1;
        Ok(ModelReservation {
            ops: Arc::clone(self),
            model_id: model_id.to_string(),
            kind: ReservationKind::Job,
        })
    }

    /// Take an exclusive lock for downloading `model_id`.
    pub fn acquire_download(self: &Arc<Self>, model_id: &str) -> Result<ModelReservation, String> {
        let mut map = self
            .ops
            .lock()
            .map_err(|_| "model operation lock poisoned".to_string())?;
        let entry = map.entry(model_id.to_string()).or_default();
        if let Some(reason) = Self::busy_reason_for(entry) {
            return Err(format!("model is busy: {reason}"));
        }
        entry.download = true;
        Ok(ModelReservation {
            ops: Arc::clone(self),
            model_id: model_id.to_string(),
            kind: ReservationKind::Download,
        })
    }

    /// Take an exclusive lock for uninstalling/removing `model_id`.
    pub fn acquire_uninstall(self: &Arc<Self>, model_id: &str) -> Result<ModelReservation, String> {
        let mut map = self
            .ops
            .lock()
            .map_err(|_| "model operation lock poisoned".to_string())?;
        let entry = map.entry(model_id.to_string()).or_default();
        if let Some(reason) = Self::busy_reason_for(entry) {
            return Err(format!("model is busy: {reason}"));
        }
        entry.uninstall = true;
        Ok(ModelReservation {
            ops: Arc::clone(self),
            model_id: model_id.to_string(),
            kind: ReservationKind::Uninstall,
        })
    }

    fn release(&self, model_id: &str, kind: ReservationKind) {
        let Ok(mut map) = self.ops.lock() else {
            return;
        };
        let Some(entry) = map.get_mut(model_id) else {
            return;
        };
        match kind {
            ReservationKind::Job => entry.jobs = entry.jobs.saturating_sub(1),
            ReservationKind::Download => entry.download = false,
            ReservationKind::Uninstall => entry.uninstall = false,
        }
        if entry.jobs == 0 && !entry.download && !entry.uninstall {
            map.remove(model_id);
        }
    }
}

/// RAII guard releasing a per-model reservation when dropped.
#[derive(Debug)]
pub struct ModelReservation {
    ops: Arc<ModelOps>,
    model_id: String,
    kind: ReservationKind,
}

impl Drop for ModelReservation {
    fn drop(&mut self) {
        self.ops.release(&self.model_id, self.kind);
    }
}

/// Shared application state managed by Tauri.
pub struct AppState {
    /// Primary database connection used by synchronous IPC commands.
    pub db: Mutex<Database>,
    /// Path of the SQLite file, reopened by background pipeline/download tasks.
    pub db_path: PathBuf,
    /// Directory where downloaded model files are stored.
    pub models_dir: PathBuf,
    /// Directory for per-job preprocessing work (normalized WAV + chunks).
    pub jobs_dir: PathBuf,
    /// Bundled Python sidecar script written into app data on startup.
    pub sidecar_script: PathBuf,
    /// Cancel tokens for running pipeline jobs, keyed by job id.
    pub job_cancels: CancelMap,
    /// Cancel tokens for running model downloads, keyed by model id.
    pub download_cancels: CancelMap,
    /// Per-model operation reservations (shared job locks vs exclusive ops).
    pub model_ops: Arc<ModelOps>,
    /// Exclusive process-lifetime lock file preventing two app instances from
    /// sharing the same data directory.
    _instance_lock: std::fs::File,
}

impl AppState {
    /// Open the SQLite database (creating it if needed), register the curated
    /// model catalog and prepare the data directories.
    pub fn initialize(app_data_dir: PathBuf) -> Result<Self, CoreError> {
        std::fs::create_dir_all(&app_data_dir)?;
        let lock_path = app_data_dir.join("athanscribe.lock");
        let instance_lock = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        instance_lock.try_lock().map_err(|_| {
            CoreError::InvalidConfig(
                "AthanScribe is already running with this data directory; close the other window and try again"
                    .to_string(),
            )
        })?;
        let db_path = app_data_dir.join("athanscribe.db");
        let db = Database::open(&db_path)?;
        register_catalog(&db)?;
        // Jobs left mid-flight by a previous process can never finish now:
        // mark them (and their runs) failed so history stops showing them as
        // in progress. No job of this process exists yet.
        let reconciled = db.reconcile_interrupted_jobs(INTERRUPTED_JOB_MESSAGE, &[])?;
        if reconciled > 0 {
            eprintln!("athanscribe: marked {reconciled} interrupted job(s) as failed");
        }

        let models_dir = app_data_dir.join("models");
        let jobs_dir = app_data_dir.join("jobs");
        std::fs::create_dir_all(&models_dir)?;
        std::fs::create_dir_all(&jobs_dir)?;
        // No job is live yet, so any per-job work directory left in `jobs/`
        // belongs to an earlier run and can be removed.
        let stale = cleanup_orphaned_job_dirs(&jobs_dir);
        if stale > 0 {
            eprintln!("athanscribe: removed {stale} stale job work dir(s)");
        }
        // Recover app-owned Hugging Face model folders left by an interrupted
        // update or re-pick before any model can be selected.
        match reconcile_model_generations(&db, &models_dir) {
            Ok(report) if report.changed() > 0 => {
                eprintln!(
                    "athanscribe: reconciled {} interrupted model generation(s)",
                    report.changed()
                );
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("athanscribe: model generation reconciliation failed: {err}");
            }
        }

        // Ship the reference sidecar script with the app data directory so
        // installed models can run through python3 without extra setup.
        let sidecar_dir = app_data_dir.join("sidecar");
        std::fs::create_dir_all(&sidecar_dir)?;
        let sidecar_script = sidecar_dir.join("athanscribe_sidecar.py");
        std::fs::write(&sidecar_script, SIDECAR_SCRIPT)?;

        Ok(Self {
            db: Mutex::new(db),
            db_path,
            models_dir,
            jobs_dir,
            sidecar_script,
            job_cancels: Arc::new(Mutex::new(HashMap::new())),
            download_cancels: Arc::new(Mutex::new(HashMap::new())),
            model_ops: Arc::new(ModelOps::default()),
            _instance_lock: instance_lock,
        })
    }

    /// Run a synchronous database operation, mapping lock and core errors to
    /// IPC-friendly strings.
    pub fn db_op<T>(
        &self,
        op: impl FnOnce(&Database) -> Result<T, CoreError>,
    ) -> Result<T, String> {
        let guard = self
            .db
            .lock()
            .map_err(|_| "database lock poisoned".to_string())?;
        op(&guard).map_err(|err| err.to_string())
    }

    /// Register a cancel token for a running job.
    pub fn register_job_cancel(&self, job_id: &str) -> CancelToken {
        let token = CancelToken::new();
        if let Ok(mut map) = self.job_cancels.lock() {
            map.insert(job_id.to_string(), token.clone());
        }
        token
    }

    /// Cancel a running job by id; returns whether a job was active.
    pub fn cancel_job(&self, job_id: &str) -> Result<bool, String> {
        let map = self
            .job_cancels
            .lock()
            .map_err(|_| "cancel map lock poisoned".to_string())?;
        Ok(match map.get(job_id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        })
    }

    /// Register a cancel token for a running model download.
    pub fn register_download_cancel(&self, model_id: &str) -> CancelToken {
        let token = CancelToken::new();
        if let Ok(mut map) = self.download_cancels.lock() {
            map.insert(model_id.to_string(), token.clone());
        }
        token
    }

    /// Cancel a running model download by id; returns whether one was active.
    pub fn cancel_download(&self, model_id: &str) -> Result<bool, String> {
        let map = self
            .download_cancels
            .lock()
            .map_err(|_| "download cancel map lock poisoned".to_string())?;
        Ok(match map.get(model_id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        })
    }

    /// Remove the cancel token registered for a finished download/update.
    pub fn clear_download_cancel(&self, model_id: &str) {
        if let Ok(mut map) = self.download_cancels.lock() {
            map.remove(model_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_share_a_model_while_downloads_and_uninstall_are_exclusive() {
        let ops = Arc::new(ModelOps::default());

        // Two concurrent jobs on the same model are allowed.
        let job1 = ops.acquire_job("model-a").expect("job1");
        let job2 = ops.acquire_job("model-a").expect("job2");
        assert_eq!(
            ops.busy_reason("model-a").as_deref(),
            Some("a transcription job is using this model")
        );

        // Downloads and uninstalls are blocked while jobs run.
        let err = ops.acquire_download("model-a").expect_err("blocked");
        assert!(err.contains("model is busy"), "{err}");
        let err = ops.acquire_uninstall("model-a").expect_err("blocked");
        assert!(err.contains("model is busy"), "{err}");

        // Other models are unaffected.
        let download_b = ops.acquire_download("model-b").expect("model-b");
        assert_eq!(
            ops.busy_reason("model-b").as_deref(),
            Some("a download is in progress")
        );

        // Releasing one job keeps the model busy until the last job ends.
        drop(job1);
        assert!(ops.busy_reason("model-a").is_some());
        drop(job2);
        assert!(ops.busy_reason("model-a").is_none());

        // Download takes exclusive access; a second download and jobs are rejected.
        let download = ops.acquire_download("model-a").expect("download");
        assert_eq!(
            ops.busy_reason("model-a").as_deref(),
            Some("a download is in progress")
        );
        let err = ops.acquire_download("model-a").expect_err("second download busy");
        assert!(err.contains("model is busy"), "{err}");
        assert!(ops.acquire_job("model-a").is_err());
        assert!(ops.acquire_uninstall("model-a").is_err());
        drop(download);

        // Uninstall is exclusive too.
        let uninstall = ops.acquire_uninstall("model-a").expect("uninstall");
        assert_eq!(
            ops.busy_reason("model-a").as_deref(),
            Some("it is being uninstalled")
        );
        assert!(ops.acquire_uninstall("model-a").is_err());
        assert!(ops.acquire_download("model-a").is_err());
        assert!(ops.acquire_job("model-a").is_err());
        drop(uninstall);
        drop(download_b);
        assert!(ops.busy_reason("model-a").is_none());
        assert!(ops.busy_reason("model-b").is_none());

        // After release, jobs can start again.
        let _job_again = ops.acquire_job("model-a").expect("job after release");
    }

    #[test]
    fn initialize_reconciles_jobs_left_running_by_a_previous_process() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-state-reconcile")
            .expect("temp dir");
        let app_data = work.path().to_path_buf();

        // Simulate a previous process that died mid-transcription, alongside
        // a job that had already finished cleanly.
        let (job_id, run_id, done_job_id) = {
            let db = Database::open(app_data.join("athanscribe.db")).expect("seed db");
            let job = db.create_job("/audio/interrupted.wav").expect("job");
            let run = db.create_run(&job.id, None).expect("run");
            db.start_job_and_run(&job.id, &run.id).expect("start");
            db.update_job_status(&job.id, athanscribe_core::JobStatus::Transcribing, None)
                .expect("transcribing");
            let done = db.create_job("/audio/done.wav").expect("done job");
            let done_run = db.create_run(&done.id, None).expect("done run");
            db.update_job_status(&done.id, athanscribe_core::JobStatus::Completed, None)
                .expect("complete job");
            db.update_run_status(&done_run.id, athanscribe_core::RunStatus::Completed, None)
                .expect("complete run");
            (job.id, run.id, done.id)
        };

        let state = AppState::initialize(app_data).expect("initialize");

        let done = state.db_op(|db| db.get_job(&done_job_id)).expect("done job");
        assert_eq!(done.status, athanscribe_core::JobStatus::Completed);
        assert!(done.error.is_none());

        let job = state.db_op(|db| db.get_job(&job_id)).expect("job");
        assert_eq!(job.status, athanscribe_core::JobStatus::Failed);
        assert_eq!(
            job.error.as_deref(),
            Some(athanscribe_core::INTERRUPTED_JOB_MESSAGE)
        );
        let run = state.db_op(|db| db.get_run(&run_id)).expect("run");
        assert_eq!(run.status, athanscribe_core::RunStatus::Failed);
        assert_eq!(
            run.error.as_deref(),
            Some(athanscribe_core::INTERRUPTED_JOB_MESSAGE)
        );

        // A second startup is idempotent and keeps the reconciled rows.
        drop(state);
        let again = AppState::initialize(work.path().to_path_buf()).expect("re-initialize");
        let job = again.db_op(|db| db.get_job(&job_id)).expect("job");
        assert_eq!(job.status, athanscribe_core::JobStatus::Failed);
        assert_eq!(
            job.error.as_deref(),
            Some(athanscribe_core::INTERRUPTED_JOB_MESSAGE)
        );
    }

    #[test]
    fn initialize_removes_stale_job_work_dirs() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-state-init").expect("temp dir");
        let app_data = work.path().to_path_buf();
        let stale = app_data.join("jobs").join("stale-job");
        std::fs::create_dir_all(&stale).expect("stale job dir");
        std::fs::write(stale.join("normalized.wav"), b"x").expect("write");

        let state = AppState::initialize(app_data).expect("initialize");

        assert!(!state.jobs_dir.join("stale-job").exists());
        assert!(state.jobs_dir.is_dir());
        assert!(state.db_path.is_file());
    }

    #[test]
    fn initialize_prunes_stale_catalog_rows_and_keeps_user_models() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-state-prune").expect("temp dir");
        let app_data = work.path().to_path_buf();
        {
            let db = Database::open(app_data.join("athanscribe.db")).expect("seed db");
            db.with_transaction(|conn| {
                conn.execute(
                    "INSERT INTO models
                        (id, name, language, version, path, description, backend, license, size_bytes, sha256,
                         installed, created_at, source_kind)
                     VALUES ('omniasr-burmese-gguf', 'OmniASR', 'my', NULL, NULL, 'placeholder', 'gguf',
                             'CC BY-NC 4.0', 1100000000, NULL, 0, 1, 'catalog')",
                    [],
                )?;
                Ok(())
            })
            .expect("seed stale catalog row");

            let mut hf = athanscribe_core::ModelMetadata::new("HF user model", "my");
            hf.id = "hf-user-row".to_string();
            hf.source_kind = athanscribe_core::ModelSourceKind::HfDownload;
            hf.backend = Some(athanscribe_core::ModelBackend::Qwen3Asr);
            db.save_model(&hf).expect("save hf row");

            let mut custom = athanscribe_core::ModelMetadata::new("Custom user model", "my");
            custom.id = "custom-user-row".to_string();
            custom.source_kind = athanscribe_core::ModelSourceKind::LocalFile;
            custom.backend = Some(athanscribe_core::ModelBackend::Onnx);
            custom.installed = true;
            db.save_model(&custom).expect("save custom row");

            let mut installed =
                athanscribe_core::ModelMetadata::new("Installed catalog model", "my");
            installed.id = "installed-user-row".to_string();
            installed.source_kind = athanscribe_core::ModelSourceKind::Catalog;
            installed.backend = Some(athanscribe_core::ModelBackend::Onnx);
            installed.installed = true;
            db.save_model(&installed).expect("save installed row");
        }

        let state = AppState::initialize(app_data).expect("initialize");
        assert!(
            state
                .db_op(|db| Ok(db.get_model("omniasr-burmese-gguf").is_err()))
                .expect("query stale row"),
            "stale placeholder catalog row is pruned on startup"
        );
        let hf = state
            .db_op(|db| db.get_model("hf-user-row"))
            .expect("hf_download row kept");
        assert_eq!(
            hf.source_kind,
            athanscribe_core::ModelSourceKind::HfDownload
        );
        assert!(
            state.db_op(|db| db.get_model("custom-user-row")).is_ok(),
            "custom row kept"
        );
        let installed = state
            .db_op(|db| db.get_model("installed-user-row"))
            .expect("installed catalog row kept");
        assert!(installed.installed);
    }

    #[test]
    fn initialize_refuses_a_second_instance_sharing_app_data() {
        let work = athanscribe_core::TempWorkDir::new("athanscribe-state-lock").expect("temp dir");
        let app_data = work.path().to_path_buf();
        let state = AppState::initialize(app_data.clone()).expect("first initialize");
        let err = match AppState::initialize(app_data.clone()) {
            Ok(_) => panic!("second instance should fail to acquire the lock"),
            Err(err) => err,
        };
        assert!(
            matches!(err, CoreError::InvalidConfig(ref message) if message.contains("already running")),
            "got {err:?}"
        );
        drop(state);
        let _again = AppState::initialize(app_data).expect("lock released after close");
    }
}
