//! SQLite persistence for jobs, chunks, models, runs and transcript segments.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use rusqlite::types::Type;
use rusqlite::{
    Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};

use crate::error::{CoreError, Result};
use crate::models::{
    AudioChunk, JobStatus, ModelBackend, ModelMetadata, ModelSourceKind, RunStatus,
    TranscriptSegment, TranscriptionJob, TranscriptionRun, now_ms,
};

/// How long a connection waits for a competing writer before SQLite returns
/// `SQLITE_BUSY`. Background jobs, downloads and uninstalls each open their
/// own connection, so writers can briefly overlap.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Embedded schema. Idempotent so it can run on every database open.
const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS jobs (
    id           TEXT PRIMARY KEY,
    source_path  TEXT NOT NULL,
    status       TEXT NOT NULL CHECK (status IN
        ('queued', 'preprocessing', 'transcribing', 'merging', 'completed', 'failed', 'cancelled')),
    duration_ms  INTEGER,
    error        TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS chunks (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id      TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    chunk_index INTEGER NOT NULL,
    start_ms    INTEGER NOT NULL,
    end_ms      INTEGER NOT NULL,
    audio_path  TEXT,
    UNIQUE (job_id, chunk_index),
    CHECK (start_ms >= 0 AND end_ms > start_ms)
);

CREATE TABLE IF NOT EXISTS models (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    language    TEXT NOT NULL,
    version     TEXT,
    path        TEXT,
    description TEXT,
    backend     TEXT,
    license     TEXT,
    size_bytes  INTEGER,
    sha256      TEXT,
    installed   INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    source_kind TEXT NOT NULL DEFAULT 'catalog',
    model_path  TEXT,
    vocab_path  TEXT,
    extra_args  TEXT,
    hf_repo     TEXT,
    hf_revision TEXT,
    hf_files    TEXT,
    projector_path TEXT
);

CREATE TABLE IF NOT EXISTS runs (
    id          TEXT PRIMARY KEY,
    job_id      TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    model_id    TEXT REFERENCES models(id) ON DELETE SET NULL,
    status      TEXT NOT NULL CHECK (status IN
        ('pending', 'running', 'completed', 'failed', 'cancelled')),
    error       TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS segments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id      TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    chunk_id    INTEGER REFERENCES chunks(id) ON DELETE SET NULL,
    chunk_index INTEGER NOT NULL,
    start_ms    INTEGER NOT NULL,
    end_ms      INTEGER NOT NULL,
    raw_text    TEXT NOT NULL,
    edited_text TEXT,
    speaker     TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    CHECK (start_ms >= 0 AND end_ms >= start_ms)
);

CREATE INDEX IF NOT EXISTS idx_chunks_job ON chunks(job_id, chunk_index);
CREATE INDEX IF NOT EXISTS idx_runs_job ON runs(job_id);
CREATE INDEX IF NOT EXISTS idx_segments_run ON segments(run_id, chunk_index, start_ms);
"#;

/// Offsets of one audio chunk relative to the start of its job's audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkSpan {
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// Message recorded on jobs and runs reconciled at startup after the app was
/// closed or crashed while they were still in progress.
pub const INTERRUPTED_JOB_MESSAGE: &str = "App closed while this job was running";

/// One transcript segment to persist, optionally with a speaker label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSegment<'a> {
    pub chunk_id: Option<i64>,
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Untouched model output.
    pub raw_text: &'a str,
    pub speaker: Option<&'a str>,
}

/// Handle to the AthanScribe SQLite database.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open (creating if needed) a database file and apply the schema.
    ///
    /// Every file-backed connection waits up to [`BUSY_TIMEOUT`] for a
    /// competing writer instead of failing immediately with `database is
    /// locked`, and keeps foreign keys and WAL enabled.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.conn.busy_timeout(BUSY_TIMEOUT)?;
        db.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        db.conn.pragma_update(None, "journal_mode", "WAL")?;
        db.initialize()?;
        Ok(db)
    }

    /// Open an in-memory database with the schema applied; useful for tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.conn.busy_timeout(BUSY_TIMEOUT)?;
        db.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        db.initialize()?;
        Ok(db)
    }

    /// Run `op` inside one SQLite transaction on this connection.
    ///
    /// Commits when `op` returns `Ok`; rolls back when it returns `Err`,
    /// surfacing the original error unchanged so no partial rows remain. Do
    /// not call this inside another transaction on the same connection.
    pub fn with_transaction<T>(&self, op: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        // IMMEDIATE takes the write lock up front (waiting up to
        // BUSY_TIMEOUT), so a read-then-write transaction cannot fail with
        // SQLITE_BUSY_SNAPSHOT if another writer commits mid-transaction.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let value = op(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Apply the embedded schema (idempotent) and any column migrations.
    pub fn initialize(&self) -> Result<()> {
        self.conn.execute_batch(SCHEMA_SQL)?;
        // Older database files predate these columns.
        self.ensure_column("segments", "speaker", "TEXT")?;
        self.ensure_column("models", "backend", "TEXT")?;
        self.ensure_column("models", "license", "TEXT")?;
        self.ensure_column("models", "size_bytes", "INTEGER")?;
        self.ensure_column("models", "sha256", "TEXT")?;
        self.ensure_column("models", "installed", "INTEGER NOT NULL DEFAULT 0")?;
        self.ensure_column("models", "source_kind", "TEXT NOT NULL DEFAULT 'catalog'")?;
        self.ensure_column("models", "model_path", "TEXT")?;
        self.ensure_column("models", "vocab_path", "TEXT")?;
        self.ensure_column("models", "extra_args", "TEXT")?;
        self.ensure_column("models", "hf_repo", "TEXT")?;
        self.ensure_column("models", "hf_revision", "TEXT")?;
        self.ensure_column("models", "hf_files", "TEXT")?;
        self.ensure_column("models", "projector_path", "TEXT")?;
        // Migrate legacy rows created before BYO-model support landed.
        self.conn.execute_batch(
            "UPDATE models SET model_path = path
                WHERE model_path IS NULL AND path IS NOT NULL;
             UPDATE models SET backend = 'seamless' WHERE backend = 'python_sidecar';
             UPDATE models SET source_kind = 'catalog'
                WHERE source_kind IS NULL OR source_kind = '';",
        )?;
        Ok(())
    }

    /// Add `column` to `table` when it is missing.
    fn ensure_column(&self, table: &str, column: &str, definition: &str) -> Result<()> {
        let mut has_column = false;
        {
            let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
            for name in rows {
                if name? == column {
                    has_column = true;
                    break;
                }
            }
        }
        if !has_column {
            // Table and column names are compile-time constants from `initialize`.
            self.conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition};"
            ))?;
        }
        Ok(())
    }

    /// Access the underlying connection (for advanced queries and tests).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    // ------------------------------------------------------------------
    // Jobs
    // ------------------------------------------------------------------

    /// Insert a job as-is.
    pub fn insert_job(&self, job: &TranscriptionJob) -> Result<()> {
        insert_job_on(&self.conn, job)
    }

    /// Create and persist a new queued job for `source_path`.
    pub fn create_job(&self, source_path: &str) -> Result<TranscriptionJob> {
        let job = TranscriptionJob::new(source_path);
        self.insert_job(&job)?;
        Ok(job)
    }

    /// Fetch a job by id.
    pub fn get_job(&self, id: &str) -> Result<TranscriptionJob> {
        get_job_on(&self.conn, id)
    }

    /// List all jobs, newest first.
    pub fn list_jobs(&self) -> Result<Vec<TranscriptionJob>> {
        list_jobs_on(&self.conn)
    }

    /// Update a job's status (and optional error message); returns the updated job.
    pub fn update_job_status(
        &self,
        id: &str,
        status: JobStatus,
        error: Option<&str>,
    ) -> Result<TranscriptionJob> {
        update_job_status_on(&self.conn, id, status, error)
    }

    /// Record the probed duration of a job's source audio.
    pub fn set_job_duration(&self, id: &str, duration_ms: i64) -> Result<TranscriptionJob> {
        let updated = self.conn.execute(
            "UPDATE jobs SET duration_ms = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, duration_ms, now_ms()],
        )?;
        if updated == 0 {
            return Err(CoreError::NotFound(format!("job `{id}`")));
        }
        self.get_job(id)
    }

    /// Delete a job and (by cascade) its chunks, runs and segments.
    pub fn delete_job(&self, id: &str) -> Result<bool> {
        let deleted = self
            .conn
            .execute("DELETE FROM jobs WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }

    // ------------------------------------------------------------------
    // Chunks
    // ------------------------------------------------------------------

    /// Store one chunk offset pair for a job.
    pub fn insert_chunk(
        &self,
        job_id: &str,
        span: &ChunkSpan,
        audio_path: Option<&str>,
    ) -> Result<AudioChunk> {
        self.conn.execute(
            "INSERT INTO chunks (job_id, chunk_index, start_ms, end_ms, audio_path)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                job_id,
                span.chunk_index,
                span.start_ms,
                span.end_ms,
                audio_path
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(AudioChunk {
            id,
            job_id: job_id.to_string(),
            chunk_index: span.chunk_index,
            start_ms: span.start_ms,
            end_ms: span.end_ms,
            audio_path: audio_path.map(str::to_string),
        })
    }

    /// Delete all chunk rows of a job (used when re-running preprocessing).
    pub fn clear_chunks(&self, job_id: &str) -> Result<u32> {
        let deleted = self
            .conn
            .execute("DELETE FROM chunks WHERE job_id = ?1", params![job_id])?;
        Ok(deleted as u32)
    }

    /// Clear `audio_path` for chunks of `job_id` whose stored path points into
    /// `dir`, leaving spans and rows intact (used once a job work directory has
    /// been removed).
    pub fn clear_chunk_audio_paths_in(&self, job_id: &str, dir: &Path) -> Result<u32> {
        let mut cleared = 0u32;
        for chunk in self.list_chunks(job_id)? {
            let Some(path) = chunk.audio_path.as_deref() else {
                continue;
            };
            if !Path::new(path).starts_with(dir) {
                continue;
            }
            let updated = self.conn.execute(
                "UPDATE chunks SET audio_path = NULL WHERE id = ?1",
                params![chunk.id],
            )?;
            cleared += updated as u32;
        }
        Ok(cleared)
    }

    /// List a job's chunks ordered by chunk index.
    pub fn list_chunks(&self, job_id: &str) -> Result<Vec<AudioChunk>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, job_id, chunk_index, start_ms, end_ms, audio_path
             FROM chunks WHERE job_id = ?1 ORDER BY chunk_index",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            Ok(AudioChunk {
                id: row.get(0)?,
                job_id: row.get(1)?,
                chunk_index: row.get(2)?,
                start_ms: row.get(3)?,
                end_ms: row.get(4)?,
                audio_path: row.get(5)?,
            })
        })?;
        let mut chunks = Vec::new();
        for row in rows {
            chunks.push(row?);
        }
        Ok(chunks)
    }

    // ------------------------------------------------------------------
    // Models
    // ------------------------------------------------------------------

    /// Insert or replace a model record.
    pub fn save_model(&self, model: &ModelMetadata) -> Result<()> {
        save_model_on(&self.conn, model)
    }

    /// Fetch a model by id.
    pub fn get_model(&self, id: &str) -> Result<ModelMetadata> {
        get_model_on(&self.conn, id)
    }

    /// List all registered models, oldest first.
    pub fn list_models(&self) -> Result<Vec<ModelMetadata>> {
        list_models_on(&self.conn)
    }

    /// Delete a model record.
    pub fn delete_model(&self, id: &str) -> Result<bool> {
        delete_model_on(&self.conn, id)
    }

    // ------------------------------------------------------------------
    // Runs
    // ------------------------------------------------------------------

    /// Insert a run as-is.
    pub fn insert_run(&self, run: &TranscriptionRun) -> Result<()> {
        insert_run_on(&self.conn, run)
    }

    /// Create a queued job and its pending run in one transaction, so a job
    /// never exists without the run the pipeline updates.
    pub fn create_job_with_run(
        &self,
        source_path: &str,
        model_id: Option<&str>,
    ) -> Result<(TranscriptionJob, TranscriptionRun)> {
        self.with_transaction(|conn| {
            let job = TranscriptionJob::new(source_path);
            insert_job_on(conn, &job)?;
            let run = TranscriptionRun::new(&job.id, model_id.map(str::to_string));
            insert_run_on(conn, &run)?;
            Ok((job, run))
        })
    }

    /// Create a pending run for `job_id`, optionally tied to `model_id`.
    pub fn create_run(&self, job_id: &str, model_id: Option<&str>) -> Result<TranscriptionRun> {
        let run = TranscriptionRun::new(job_id, model_id.map(str::to_string));
        self.insert_run(&run)?;
        Ok(run)
    }

    /// Fetch a run by id.
    pub fn get_run(&self, id: &str) -> Result<TranscriptionRun> {
        get_run_on(&self.conn, id)
    }

    /// List a job's runs, oldest first (one per model when comparing models).
    pub fn list_runs(&self, job_id: &str) -> Result<Vec<TranscriptionRun>> {
        list_runs_on(&self.conn, job_id)
    }

    /// Update a run's status (and optional error message); returns the updated run.
    pub fn update_run_status(
        &self,
        id: &str,
        status: RunStatus,
        error: Option<&str>,
    ) -> Result<TranscriptionRun> {
        update_run_status_on(&self.conn, id, status, error)
    }

    /// Delete a run and (by cascade) its segments.
    pub fn delete_run(&self, id: &str) -> Result<bool> {
        let deleted = self
            .conn
            .execute("DELETE FROM runs WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }

    // ------------------------------------------------------------------
    // Segments
    // ------------------------------------------------------------------

    /// Insert a transcript segment with its untouched model output.
    pub fn insert_segment(
        &self,
        run_id: &str,
        chunk_id: Option<i64>,
        chunk_index: u32,
        start_ms: i64,
        end_ms: i64,
        raw_text: &str,
    ) -> Result<TranscriptSegment> {
        insert_segment_on(
            &self.conn,
            run_id,
            chunk_id,
            chunk_index,
            start_ms,
            end_ms,
            raw_text,
            None,
        )
    }

    /// Fetch a segment by id.
    pub fn get_segment(&self, id: i64) -> Result<TranscriptSegment> {
        let segment = self
            .conn
            .query_row(
                "SELECT id, run_id, chunk_id, chunk_index, start_ms, end_ms,
                        raw_text, edited_text, speaker, created_at, updated_at
                 FROM segments WHERE id = ?1",
                params![id],
                row_to_segment,
            )
            .optional()?;
        segment.ok_or_else(|| CoreError::NotFound(format!("segment `{id}`")))
    }

    /// Set or clear a segment's edited text, leaving `raw_text` untouched.
    pub fn update_segment_edited_text(
        &self,
        segment_id: i64,
        edited_text: Option<&str>,
    ) -> Result<TranscriptSegment> {
        let updated = self.conn.execute(
            "UPDATE segments SET edited_text = ?2, updated_at = ?3 WHERE id = ?1",
            params![segment_id, edited_text, now_ms()],
        )?;
        if updated == 0 {
            return Err(CoreError::NotFound(format!("segment `{segment_id}`")));
        }
        self.get_segment(segment_id)
    }

    /// Set or clear a segment's speaker label.
    pub fn update_segment_speaker(
        &self,
        segment_id: i64,
        speaker: Option<&str>,
    ) -> Result<TranscriptSegment> {
        let updated = self.conn.execute(
            "UPDATE segments SET speaker = ?2, updated_at = ?3 WHERE id = ?1",
            params![segment_id, speaker, now_ms()],
        )?;
        if updated == 0 {
            return Err(CoreError::NotFound(format!("segment `{segment_id}`")));
        }
        self.get_segment(segment_id)
    }

    /// List a run's segments in transcript order (chunk index, then start time).
    pub fn list_segments(&self, run_id: &str) -> Result<Vec<TranscriptSegment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, run_id, chunk_id, chunk_index, start_ms, end_ms,
                    raw_text, edited_text, speaker, created_at, updated_at
             FROM segments WHERE run_id = ?1 ORDER BY chunk_index, start_ms, id",
        )?;
        let rows = stmt.query_map(params![run_id], row_to_segment)?;
        let mut segments = Vec::new();
        for row in rows {
            segments.push(row?);
        }
        Ok(segments)
    }

    /// Delete all segments of a run (used when re-running transcription).
    pub fn clear_segments(&self, run_id: &str) -> Result<u32> {
        clear_segments_on(&self.conn, run_id)
    }

    /// Delete a segment.
    pub fn delete_segment(&self, id: i64) -> Result<bool> {
        let deleted = self
            .conn
            .execute("DELETE FROM segments WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }

    // ------------------------------------------------------------------
    // Transactional updates
    // ------------------------------------------------------------------

    /// Atomically mark the job `preprocessing` and its run `running`.
    pub fn start_job_and_run(&self, job_id: &str, run_id: &str) -> Result<()> {
        self.with_transaction(|conn| {
            update_job_status_on(conn, job_id, JobStatus::Preprocessing, None)?;
            update_run_status_on(conn, run_id, RunStatus::Running, None)?;
            Ok(())
        })
    }

    /// Atomically move the run and its job to terminal statuses with the
    /// same error message (used for `failed` and `cancelled`).
    pub fn finish_job_and_run(
        &self,
        job_id: &str,
        run_id: &str,
        job_status: JobStatus,
        run_status: RunStatus,
        error: Option<&str>,
    ) -> Result<()> {
        self.with_transaction(|conn| {
            update_run_status_on(conn, run_id, run_status, error)?;
            update_job_status_on(conn, job_id, job_status, error)?;
            Ok(())
        })
    }

    /// Reconcile jobs and runs left non-terminal by a previous process.
    ///
    /// Every non-terminal job whose id is not in `keep_job_ids` is marked
    /// `failed` with `message`, and its non-terminal runs are marked `failed`
    /// with the same message. Terminal rows are untouched and a second call
    /// is a no-op. Returns how many jobs were reconciled.
    pub fn reconcile_interrupted_jobs(
        &self,
        message: &str,
        keep_job_ids: &[&str],
    ) -> Result<u32> {
        self.with_transaction(|conn| {
            let mut reconciled = 0u32;
            for job in list_jobs_on(conn)? {
                if job.status.is_terminal() || keep_job_ids.contains(&job.id.as_str()) {
                    continue;
                }
                update_job_status_on(conn, &job.id, JobStatus::Failed, Some(message))?;
                for run in list_runs_on(conn, &job.id)? {
                    if run.status.is_terminal() {
                        continue;
                    }
                    update_run_status_on(conn, &run.id, RunStatus::Failed, Some(message))?;
                }
                reconciled += 1;
            }
            Ok(reconciled)
        })
    }

    /// Replace a run's segments with `segments` and mark the run and job
    /// `completed` in one transaction.
    ///
    /// A failure rolls back, leaving the previous segments and statuses
    /// intact, and surfaces the original error.
    pub fn complete_job_with_segments(
        &self,
        job_id: &str,
        run_id: &str,
        segments: &[NewSegment<'_>],
    ) -> Result<Vec<TranscriptSegment>> {
        self.with_transaction(|conn| {
            clear_segments_on(conn, run_id)?;
            let mut stored = Vec::with_capacity(segments.len());
            for segment in segments {
                stored.push(insert_segment_on(
                    conn,
                    run_id,
                    segment.chunk_id,
                    segment.chunk_index,
                    segment.start_ms,
                    segment.end_ms,
                    segment.raw_text,
                    segment.speaker,
                )?);
            }
            update_run_status_on(conn, run_id, RunStatus::Completed, None)?;
            update_job_status_on(conn, job_id, JobStatus::Completed, None)?;
            Ok(stored)
        })
    }
}

fn insert_job_on(conn: &Connection, job: &TranscriptionJob) -> Result<()> {
    conn.execute(
        "INSERT INTO jobs (id, source_path, status, duration_ms, error, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            job.id,
            job.source_path,
            job.status.as_str(),
            job.duration_ms,
            job.error,
            job.created_at,
            job.updated_at,
        ],
    )?;
    Ok(())
}

fn insert_run_on(conn: &Connection, run: &TranscriptionRun) -> Result<()> {
    conn.execute(
        "INSERT INTO runs (id, job_id, model_id, status, error, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            run.id,
            run.job_id,
            run.model_id,
            run.status.as_str(),
            run.error,
            run.created_at,
            run.updated_at,
        ],
    )?;
    Ok(())
}

fn get_job_on(conn: &Connection, id: &str) -> Result<TranscriptionJob> {
    let job = conn
        .query_row(
            "SELECT id, source_path, status, duration_ms, error, created_at, updated_at
             FROM jobs WHERE id = ?1",
            params![id],
            row_to_job,
        )
        .optional()?;
    job.ok_or_else(|| CoreError::NotFound(format!("job `{id}`")))
}

fn update_job_status_on(
    conn: &Connection,
    id: &str,
    status: JobStatus,
    error: Option<&str>,
) -> Result<TranscriptionJob> {
    let updated = conn.execute(
        "UPDATE jobs SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, status.as_str(), error, now_ms()],
    )?;
    if updated == 0 {
        return Err(CoreError::NotFound(format!("job `{id}`")));
    }
    get_job_on(conn, id)
}

fn list_jobs_on(conn: &Connection) -> Result<Vec<TranscriptionJob>> {
    let mut stmt = conn.prepare(
        "SELECT id, source_path, status, duration_ms, error, created_at, updated_at
         FROM jobs ORDER BY created_at DESC, id",
    )?;
    let rows = stmt.query_map([], row_to_job)?;
    let mut jobs = Vec::new();
    for row in rows {
        jobs.push(row?);
    }
    Ok(jobs)
}

fn list_runs_on(conn: &Connection, job_id: &str) -> Result<Vec<TranscriptionRun>> {
    let mut stmt = conn.prepare(
        "SELECT id, job_id, model_id, status, error, created_at, updated_at
         FROM runs WHERE job_id = ?1 ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map(params![job_id], row_to_run)?;
    let mut runs = Vec::new();
    for row in rows {
        runs.push(row?);
    }
    Ok(runs)
}

fn get_run_on(conn: &Connection, id: &str) -> Result<TranscriptionRun> {
    let run = conn
        .query_row(
            "SELECT id, job_id, model_id, status, error, created_at, updated_at
             FROM runs WHERE id = ?1",
            params![id],
            row_to_run,
        )
        .optional()?;
    run.ok_or_else(|| CoreError::NotFound(format!("run `{id}`")))
}

fn update_run_status_on(
    conn: &Connection,
    id: &str,
    status: RunStatus,
    error: Option<&str>,
) -> Result<TranscriptionRun> {
    let updated = conn.execute(
        "UPDATE runs SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, status.as_str(), error, now_ms()],
    )?;
    if updated == 0 {
        return Err(CoreError::NotFound(format!("run `{id}`")));
    }
    get_run_on(conn, id)
}

fn clear_segments_on(conn: &Connection, run_id: &str) -> Result<u32> {
    let deleted = conn.execute(
        "DELETE FROM segments WHERE run_id = ?1",
        params![run_id],
    )?;
    Ok(deleted as u32)
}

#[allow(clippy::too_many_arguments)]
fn insert_segment_on(
    conn: &Connection,
    run_id: &str,
    chunk_id: Option<i64>,
    chunk_index: u32,
    start_ms: i64,
    end_ms: i64,
    raw_text: &str,
    speaker: Option<&str>,
) -> Result<TranscriptSegment> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO segments
            (run_id, chunk_id, chunk_index, start_ms, end_ms, raw_text, edited_text, speaker, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, ?9)",
        params![
            run_id,
            chunk_id,
            chunk_index,
            start_ms,
            end_ms,
            raw_text,
            speaker,
            now,
            now
        ],
    )?;
    let id = conn.last_insert_rowid();
    Ok(TranscriptSegment {
        id,
        run_id: run_id.to_string(),
        chunk_id,
        chunk_index,
        start_ms,
        end_ms,
        raw_text: raw_text.to_string(),
        edited_text: None,
        speaker: speaker.map(str::to_string),
        created_at: now,
        updated_at: now,
    })
}

pub(crate) fn save_model_on(conn: &Connection, model: &ModelMetadata) -> Result<()> {
    let hf_files_json = if model.hf_files.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&model.hf_files)?)
    };
    conn.execute(
        "INSERT INTO models
            (id, name, language, version, path, description, backend, license, size_bytes, sha256,
             installed, created_at, source_kind, model_path, vocab_path, extra_args,
             hf_repo, hf_revision, hf_files, projector_path)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                 ?17, ?18, ?19, ?20)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            language = excluded.language,
            version = excluded.version,
            path = excluded.path,
            description = excluded.description,
            backend = excluded.backend,
            license = excluded.license,
            size_bytes = excluded.size_bytes,
            sha256 = excluded.sha256,
            installed = excluded.installed,
            source_kind = excluded.source_kind,
            model_path = excluded.model_path,
            vocab_path = excluded.vocab_path,
            extra_args = excluded.extra_args,
            hf_repo = excluded.hf_repo,
            hf_revision = excluded.hf_revision,
            hf_files = excluded.hf_files,
            projector_path = excluded.projector_path",
        params![
            model.id,
            model.name,
            model.language,
            model.version,
            model.model_path,
            model.description,
            model.backend.map(|b| b.as_str()),
            model.license,
            model.size_bytes.map(|bytes| bytes as i64),
            model.sha256,
            installed_to_sql(model.installed),
            model.created_at,
            model.source_kind.as_str(),
            model.model_path,
            model.vocab_path,
            model.extra_args,
            model.hf_repo,
            model.hf_revision,
            hf_files_json,
            model.projector_path,
        ],
    )?;
    Ok(())
}

pub(crate) fn get_model_on(conn: &Connection, id: &str) -> Result<ModelMetadata> {
    let model = conn
        .query_row(
            "SELECT id, name, language, version, COALESCE(model_path, path),
                    source_kind, vocab_path, extra_args, description,
                    backend, license, size_bytes, sha256, installed, created_at,
                    hf_repo, hf_revision, hf_files, projector_path
             FROM models WHERE id = ?1",
            params![id],
            row_to_model,
        )
        .optional()?;
    model.ok_or_else(|| CoreError::NotFound(format!("model `{id}`")))
}

fn list_models_on(conn: &Connection) -> Result<Vec<ModelMetadata>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, language, version, COALESCE(model_path, path),
                source_kind, vocab_path, extra_args, description,
                backend, license, size_bytes, sha256, installed, created_at,
                hf_repo, hf_revision, hf_files, projector_path
         FROM models ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], row_to_model)?;
    let mut models = Vec::new();
    for row in rows {
        match row {
            Ok(model) => models.push(model),
            Err(rusqlite::Error::FromSqlConversionFailure(column, _, source)) => {
                eprintln!(
                    "athanscribe: skipping model row with unsupported data in column {column}: {source}"
                );
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(models)
}

pub(crate) fn delete_model_on(conn: &Connection, id: &str) -> Result<bool> {
    let deleted = conn.execute("DELETE FROM models WHERE id = ?1", params![id])?;
    Ok(deleted > 0)
}

fn status_error(column: usize, message: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        Type::Text,
        Box::new(CoreError::InvalidConfig(message)),
    )
}

fn installed_to_sql(installed: bool) -> i64 {
    if installed { 1 } else { 0 }
}

fn row_to_model(row: &Row<'_>) -> rusqlite::Result<ModelMetadata> {
    let backend: Option<String> = row.get(9)?;
    let backend = match backend {
        Some(value) => Some(
            ModelBackend::from_str(&value)
                .map_err(|e| status_error(9, format!("invalid model backend: {e}")))?,
        ),
        None => None,
    };
    let source_kind: String = row.get(5)?;
    let source_kind = ModelSourceKind::from_str(&source_kind)
        .map_err(|e| status_error(5, format!("invalid model source kind: {e}")))?;
    let installed: i64 = row.get(13)?;
    let hf_files_json: Option<String> = row.get(17)?;
    let hf_files = match hf_files_json {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .map_err(|e| status_error(17, format!("invalid model hf_files: {e}")))?,
        _ => Vec::new(),
    };
    Ok(ModelMetadata {
        id: row.get(0)?,
        name: row.get(1)?,
        language: row.get(2)?,
        version: row.get(3)?,
        model_path: row.get(4)?,
        source_kind,
        vocab_path: row.get(6)?,
        extra_args: row.get(7)?,
        description: row.get(8)?,
        backend,
        license: row.get(10)?,
        size_bytes: row.get::<_, Option<i64>>(11)?.map(|bytes| bytes.max(0) as u64),
        sha256: row.get(12)?,
        installed: installed != 0,
        created_at: row.get(14)?,
        hf_repo: row.get(15)?,
        hf_revision: row.get(16)?,
        hf_files,
        projector_path: row.get(18)?,
    })
}

fn row_to_job(row: &Row<'_>) -> rusqlite::Result<TranscriptionJob> {
    let status: String = row.get(2)?;
    let status = JobStatus::from_str(&status)
        .map_err(|e| status_error(2, format!("invalid job status: {e}")))?;
    Ok(TranscriptionJob {
        id: row.get(0)?,
        source_path: row.get(1)?,
        status,
        duration_ms: row.get(3)?,
        error: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn row_to_run(row: &Row<'_>) -> rusqlite::Result<TranscriptionRun> {
    let status: String = row.get(3)?;
    let status = RunStatus::from_str(&status)
        .map_err(|e| status_error(3, format!("invalid run status: {e}")))?;
    Ok(TranscriptionRun {
        id: row.get(0)?,
        job_id: row.get(1)?,
        model_id: row.get(2)?,
        status,
        error: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn row_to_segment(row: &Row<'_>) -> rusqlite::Result<TranscriptSegment> {
    Ok(TranscriptSegment {
        id: row.get(0)?,
        run_id: row.get(1)?,
        chunk_id: row.get(2)?,
        chunk_index: row.get(3)?,
        start_ms: row.get(4)?,
        end_ms: row.get(5)?,
        raw_text: row.get(6)?,
        edited_text: row.get(7)?,
        speaker: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use std::time::Instant;

    fn table_names(db: &Database) -> Vec<String> {
        let mut stmt = db
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .expect("prepare");
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).expect("query");
        rows.map(|r| r.expect("row")).collect()
    }

    #[test]
    fn schema_initializes_all_tables() {
        let db = Database::open_in_memory().expect("open");
        let tables = table_names(&db);
        for expected in ["jobs", "chunks", "models", "runs", "segments"] {
            assert!(
                tables.iter().any(|t| t == expected),
                "missing table {expected} in {tables:?}"
            );
        }
        // initialize() is idempotent
        db.initialize().expect("re-initialize");
    }

    #[test]
    fn job_crud_lifecycle() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/khutba.mp3").expect("create");
        assert_eq!(job.status, JobStatus::Queued);
        assert!(job.duration_ms.is_none());

        let fetched = db.get_job(&job.id).expect("get");
        assert_eq!(fetched, job);

        let job = db
            .update_job_status(&job.id, JobStatus::Preprocessing, None)
            .expect("update");
        assert_eq!(job.status, JobStatus::Preprocessing);

        let job = db.set_job_duration(&job.id, 5_400_000).expect("duration");
        assert_eq!(job.duration_ms, Some(5_400_000));

        let job = db
            .update_job_status(&job.id, JobStatus::Failed, Some("ffmpeg missing"))
            .expect("fail");
        assert_eq!(job.status, JobStatus::Failed);
        assert_eq!(job.error.as_deref(), Some("ffmpeg missing"));
        assert!(job.status.is_terminal());

        assert_eq!(db.list_jobs().expect("list").len(), 1);
        assert!(db.delete_job(&job.id).expect("delete"));
        assert!(matches!(
            db.get_job(&job.id),
            Err(CoreError::NotFound(_))
        ));
        assert!(matches!(
            db.update_job_status("missing", JobStatus::Cancelled, None),
            Err(CoreError::NotFound(_))
        ));
    }

    #[test]
    fn chunks_store_offsets_in_order() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/long.wav").expect("create job");
        let spans = [
            ChunkSpan {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
            },
            ChunkSpan {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
            },
            ChunkSpan {
                chunk_index: 2,
                start_ms: 116_000,
                end_ms: 150_000,
            },
        ];
        for (i, span) in spans.iter().enumerate() {
            db.insert_chunk(&job.id, span, Some(&format!("chunk_{i:04}.wav")))
                .expect("insert chunk");
        }

        let chunks = db.list_chunks(&job.id).expect("list chunks");
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].start_ms, 0);
        assert_eq!(chunks[0].end_ms, 60_000);
        assert_eq!(chunks[1].start_ms, 58_000);
        assert_eq!(chunks[2].end_ms, 150_000);
        assert_eq!(
            chunks[2].audio_path.as_deref(),
            Some("chunk_0002.wav")
        );
        assert_eq!(chunks[0].duration_ms(), 60_000);

        // Deleting the job removes its chunks.
        db.delete_job(&job.id).expect("delete job");
        assert!(db.list_chunks(&job.id).expect("list").is_empty());
    }

    #[test]
    fn multiple_runs_per_job_keep_transcripts_separate() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/khutba.mp3").expect("create job");

        let mut model_a = ModelMetadata::new("whisper-small-mm", "my");
        model_a.version = Some("1.0".to_string());
        let model_b = ModelMetadata::new("wav2vec2-burmese", "my");
        db.save_model(&model_a).expect("save model a");
        db.save_model(&model_b).expect("save model b");

        let run_a = db
            .create_run(&job.id, Some(&model_a.id))
            .expect("run a");
        let run_b = db
            .create_run(&job.id, Some(&model_b.id))
            .expect("run b");
        db.update_run_status(&run_a.id, RunStatus::Running, None)
            .expect("update run");

        let chunk = db
            .insert_chunk(
                &job.id,
                &ChunkSpan {
                    chunk_index: 0,
                    start_ms: 0,
                    end_ms: 60_000,
                },
                None,
            )
            .expect("chunk");

        db.insert_segment(&run_a.id, Some(chunk.id), 0, 0, 60_000, "model a text")
            .expect("segment a");
        db.insert_segment(&run_b.id, Some(chunk.id), 0, 0, 60_000, "model b text")
            .expect("segment b");

        let runs = db.list_runs(&job.id).expect("list runs");
        assert_eq!(runs.len(), 2);
        // Runs created in the same millisecond tie-break on their random ids,
        // so assert membership rather than a fixed order.
        let model_ids: Vec<&str> = runs.iter().filter_map(|r| r.model_id.as_deref()).collect();
        assert!(model_ids.contains(&model_a.id.as_str()));
        assert!(model_ids.contains(&model_b.id.as_str()));
        assert_eq!(
            db.get_run(&run_a.id).expect("get run").status,
            RunStatus::Running
        );
        assert_eq!(db.list_segments(&run_a.id).unwrap().len(), 1);
        assert_eq!(db.list_segments(&run_b.id).unwrap().len(), 1);

        let models = db.list_models().expect("list models");
        assert_eq!(models.len(), 2);

        // Upsert updates model metadata without adding a row.
        let mut updated = model_a.clone();
        updated.description = Some("updated".to_string());
        db.save_model(&updated).expect("upsert");
        assert_eq!(db.list_models().unwrap().len(), 2);
        assert_eq!(
            db.get_model(&model_a.id).unwrap().description.as_deref(),
            Some("updated")
        );

        // Removing the model clears the run's model reference instead of deleting the run.
        db.delete_model(&model_b.id).expect("delete model");
        assert!(db.get_run(&run_b.id).expect("run b").model_id.is_none());
    }

    #[test]
    fn updating_edited_text_preserves_raw_text() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/khutba.mp3").expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let segment = db
            .insert_segment(&run.id, None, 0, 0, 60_000, "မင်္ဂလာပါ")
            .expect("segment");
        assert!(segment.edited_text.is_none());

        let updated = db
            .update_segment_edited_text(segment.id, Some("မင်္ဂလာပါခင်ဗျာ"))
            .expect("edit");
        assert_eq!(updated.raw_text, "မင်္ဂလာပါ");
        assert_eq!(updated.edited_text.as_deref(), Some("မင်္ဂလာပါခင်ဗျာ"));
        assert_eq!(updated.display_text(), "မင်္ဂလာပါခင်ဗျာ");

        // Clearing the edit falls back to the untouched raw text.
        let cleared = db
            .update_segment_edited_text(segment.id, None)
            .expect("clear");
        assert_eq!(cleared.raw_text, "မင်္ဂလာပါ");
        assert!(cleared.edited_text.is_none());
        assert_eq!(cleared.display_text(), "မင်္ဂလာပါ");

        // Raw text survives a reload from the database.
        let reloaded = db.get_segment(segment.id).expect("reload");
        assert_eq!(reloaded.raw_text, "မင်္ဂလာပါ");

        assert!(matches!(
            db.update_segment_edited_text(9_999, Some("x")),
            Err(CoreError::NotFound(_))
        ));
    }

    #[test]
    fn speaker_label_can_be_set_and_preserves_raw_text() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/khutba.mp3").expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        let segment = db
            .insert_segment(&run.id, None, 0, 0, 60_000, "မင်္ဂလာပါ")
            .expect("segment");
        assert!(segment.speaker.is_none());

        let updated = db
            .update_segment_speaker(segment.id, Some("Speaker 1"))
            .expect("speaker");
        assert_eq!(updated.speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(updated.raw_text, "မင်္ဂလာပါ");
        assert_eq!(
            db.list_segments(&run.id).expect("list")[0]
                .speaker
                .as_deref(),
            Some("Speaker 1")
        );

        let cleared = db
            .update_segment_speaker(segment.id, None)
            .expect("clear speaker");
        assert!(cleared.speaker.is_none());
        assert!(matches!(
            db.update_segment_speaker(9_999, Some("x")),
            Err(CoreError::NotFound(_))
        ));
    }

    #[test]
    fn segments_are_returned_in_transcript_order() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/long.wav").expect("job");
        let run = db.create_run(&job.id, None).expect("run");

        // Insert out of order to prove the query sorts.
        db.insert_segment(&run.id, None, 1, 58_000, 118_000, "second")
            .expect("insert");
        db.insert_segment(&run.id, None, 2, 116_000, 150_000, "third")
            .expect("insert");
        db.insert_segment(&run.id, None, 0, 0, 60_000, "first")
            .expect("insert");

        let segments = db.list_segments(&run.id).expect("list");
        let texts: Vec<&str> = segments.iter().map(|s| s.raw_text.as_str()).collect();
        assert_eq!(texts, vec!["first", "second", "third"]);
        assert!(segments.windows(2).all(|w| w[0].chunk_index < w[1].chunk_index));

        // Deleting a run removes its segments.
        db.delete_run(&run.id).expect("delete run");
        assert!(db.list_segments(&run.id).expect("list").is_empty());
    }

    #[test]
    fn reconcile_interrupted_jobs_only_touches_non_terminal_rows() {
        let db = Database::open_in_memory().expect("open");

        // A previous process left one running job and one queued job behind.
        let running_job = db.create_job("/audio/running.wav").expect("job");
        let running_run = db.create_run(&running_job.id, None).expect("run");
        db.start_job_and_run(&running_job.id, &running_run.id)
            .expect("start");
        db.update_job_status(&running_job.id, JobStatus::Transcribing, None)
            .expect("transcribing");
        let queued_job = db.create_job("/audio/queued.wav").expect("job");
        let queued_run = db.create_run(&queued_job.id, None).expect("run");

        // Terminal jobs stay exactly as they were.
        let done_job = db.create_job("/audio/done.wav").expect("job");
        let done_run = db.create_run(&done_job.id, None).expect("run");
        db.update_job_status(&done_job.id, JobStatus::Completed, None)
            .expect("complete job");
        db.update_run_status(&done_run.id, RunStatus::Completed, None)
            .expect("complete run");
        // The other non-terminal statuses are reconciled too.
        let preprocessing_job = db.create_job("/audio/preprocessing.wav").expect("job");
        let preprocessing_run = db.create_run(&preprocessing_job.id, None).expect("run");
        db.start_job_and_run(&preprocessing_job.id, &preprocessing_run.id)
            .expect("preprocessing");
        let merging_job = db.create_job("/audio/merging.wav").expect("job");
        let merging_run = db.create_run(&merging_job.id, None).expect("run");
        db.start_job_and_run(&merging_job.id, &merging_run.id)
            .expect("merging start");
        db.update_job_status(&merging_job.id, JobStatus::Merging, None)
            .expect("merging");

        let cancelled_job = db.create_job("/audio/cancelled.wav").expect("job");
        let cancelled_run = db.create_run(&cancelled_job.id, None).expect("run");
        db.finish_job_and_run(
            &cancelled_job.id,
            &cancelled_run.id,
            JobStatus::Cancelled,
            RunStatus::Cancelled,
            Some("operation cancelled"),
        )
        .expect("cancel");

        // A job belonging to the current process is explicitly kept.
        let live_job = db.create_job("/audio/live.wav").expect("job");
        let live_run = db.create_run(&live_job.id, None).expect("run");
        db.start_job_and_run(&live_job.id, &live_run.id)
            .expect("start live");

        let reconciled = db
            .reconcile_interrupted_jobs(INTERRUPTED_JOB_MESSAGE, &[live_job.id.as_str()])
            .expect("reconcile");
        assert_eq!(reconciled, 4);

        for (job_id, run_id) in [
            (&running_job.id, &running_run.id),
            (&queued_job.id, &queued_run.id),
            (&preprocessing_job.id, &preprocessing_run.id),
            (&merging_job.id, &merging_run.id),
        ] {
            let job = db.get_job(job_id).expect("job");
            assert_eq!(job.status, JobStatus::Failed);
            assert_eq!(job.error.as_deref(), Some(INTERRUPTED_JOB_MESSAGE));
            let run = db.get_run(run_id).expect("run");
            assert_eq!(run.status, RunStatus::Failed);
            assert_eq!(run.error.as_deref(), Some(INTERRUPTED_JOB_MESSAGE));
        }

        let done = db.get_job(&done_job.id).expect("done job");
        assert_eq!(done.status, JobStatus::Completed);
        assert!(done.error.is_none());
        assert_eq!(
            db.get_run(&done_run.id).expect("done run").status,
            RunStatus::Completed
        );
        let cancelled = db.get_job(&cancelled_job.id).expect("cancelled job");
        assert_eq!(cancelled.status, JobStatus::Cancelled);
        assert_eq!(cancelled.error.as_deref(), Some("operation cancelled"));

        let live = db.get_job(&live_job.id).expect("live job");
        assert_eq!(live.status, JobStatus::Preprocessing);
        assert_eq!(
            db.get_run(&live_run.id).expect("live run").status,
            RunStatus::Running
        );

        // Idempotent: with the live job still kept there is nothing left.
        assert_eq!(
            db.reconcile_interrupted_jobs(INTERRUPTED_JOB_MESSAGE, &[live_job.id.as_str()])
                .expect("second reconcile"),
            0
        );
        assert_eq!(
            db.get_job(&running_job.id).expect("job").status,
            JobStatus::Failed
        );
    }

    #[test]
    fn create_job_with_run_persists_both_rows_linked() {
        let db = Database::open_in_memory().expect("open");
        let model = ModelMetadata::new("model-a", "my");
        db.save_model(&model).expect("save model");
        let (job, run) = db
            .create_job_with_run("/audio/atomic.wav", Some(&model.id))
            .expect("create job and run");

        assert_eq!(job.status, JobStatus::Queued);
        assert_eq!(run.job_id, job.id);
        assert_eq!(run.model_id.as_deref(), Some(model.id.as_str()));
        assert_eq!(run.status, RunStatus::Pending);
        assert_eq!(db.get_job(&job.id).expect("job").id, job.id);
        assert_eq!(db.get_run(&run.id).expect("run").job_id, job.id);
        assert_eq!(db.list_runs(&job.id).expect("runs").len(), 1);
    }

    #[test]
    fn busy_timeout_is_configured_with_wal_and_foreign_keys() {
        let timeout_ms = BUSY_TIMEOUT.as_millis() as i64;

        let memory = Database::open_in_memory().expect("open memory");
        let memory_timeout: i64 = memory
            .connection()
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("busy_timeout");
        assert_eq!(memory_timeout, timeout_ms);
        let fk: i64 = memory
            .connection()
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("foreign_keys");
        assert_eq!(fk, 1);

        let work = TempWorkDir::new("athanscribe-db-pragmas").expect("temp dir");
        let file = Database::open(work.path().join("pragmas.sqlite3")).expect("open file");
        let file_timeout: i64 = file
            .connection()
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("busy_timeout");
        assert_eq!(file_timeout, timeout_ms);
        let journal: String = file
            .connection()
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal_mode");
        assert_eq!(journal.to_lowercase(), "wal");
        let file_fk: i64 = file
            .connection()
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("foreign_keys");
        assert_eq!(file_fk, 1);
    }

    #[test]
    fn second_writer_waits_for_the_lock_instead_of_failing_busy() {
        let work = TempWorkDir::new("athanscribe-db-busy").expect("temp dir");
        let path = work.path().join("busy.sqlite3");
        let db_a = Database::open(&path).expect("open a");
        let db_b = Database::open(&path).expect("open b");
        let job = db_a.create_job("/audio/busy.wav").expect("create job");

        // Second connection signals when the first writer holds the lock.
        let (locked_tx, locked_rx) = std::sync::mpsc::channel::<()>();
        let job_id = job.id.clone();
        let writer = std::thread::spawn(move || {
            locked_rx.recv().expect("lock signal");
            let started = Instant::now();
            let result = db_b.update_job_status(&job_id, JobStatus::Transcribing, None);
            (result, started.elapsed())
        });

        db_a.with_transaction(|conn| {
            conn.execute(
                "UPDATE jobs SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![job.id, JobStatus::Preprocessing.as_str(), now_ms()],
            )?;
            locked_tx.send(()).expect("signal lock held");
            std::thread::sleep(Duration::from_millis(250));
            Ok(())
        })
        .expect("first writer commits");

        let (result, waited) = writer.join().expect("writer thread");
        let updated = result.expect("second writer must wait, not fail with SQLITE_BUSY");
        assert_eq!(updated.status, JobStatus::Transcribing);
        assert!(
            waited >= Duration::from_millis(100),
            "second writer did not wait for the first: {waited:?}"
        );
        assert_eq!(
            db_a.get_job(&job.id).expect("job").status,
            JobStatus::Transcribing
        );
    }

    #[test]
    fn complete_job_with_segments_rolls_back_and_surfaces_original_error() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/rollback.wav").expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        db.start_job_and_run(&job.id, &run.id).expect("start");
        db.update_job_status(&job.id, JobStatus::Merging, None)
            .expect("merging");
        let previous = db
            .insert_segment(&run.id, None, 0, 0, 1_000, "previous text")
            .expect("previous");

        // The second segment violates CHECK (end_ms >= start_ms), so the
        // transaction must roll back the delete and the first insert.
        let bad = [
            NewSegment {
                chunk_id: None,
                chunk_index: 0,
                start_ms: 0,
                end_ms: 1_000,
                raw_text: "new first",
                speaker: Some("SPEAKER_1"),
            },
            NewSegment {
                chunk_id: None,
                chunk_index: 1,
                start_ms: 2_000,
                end_ms: 1_500,
                raw_text: "bad span",
                speaker: None,
            },
        ];
        let err = db
            .complete_job_with_segments(&job.id, &run.id, &bad)
            .expect_err("constraint failure");
        assert!(matches!(err, CoreError::Database(_)), "unexpected: {err:?}");

        let segments = db.list_segments(&run.id).expect("segments");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].id, previous.id);
        assert_eq!(segments[0].raw_text, "previous text");
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Running);
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Merging);

        // The committed path replaces segments, stores speakers and marks
        // both the run and its job completed.
        let good = [
            NewSegment {
                chunk_id: None,
                chunk_index: 0,
                start_ms: 0,
                end_ms: 1_000,
                raw_text: "new first",
                speaker: Some("SPEAKER_1"),
            },
            NewSegment {
                chunk_id: None,
                chunk_index: 1,
                start_ms: 1_000,
                end_ms: 2_000,
                raw_text: "new second",
                speaker: None,
            },
        ];
        let stored = db
            .complete_job_with_segments(&job.id, &run.id, &good)
            .expect("commit");
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].speaker.as_deref(), Some("SPEAKER_1"));
        assert_eq!(stored[1].speaker, None);
        assert_eq!(
            db.get_job(&job.id).expect("job").status,
            JobStatus::Completed
        );
        assert_eq!(
            db.get_run(&run.id).expect("run").status,
            RunStatus::Completed
        );
        let segments = db.list_segments(&run.id).expect("segments");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].raw_text, "new first");
        assert_eq!(segments[1].raw_text, "new second");
    }

    #[test]
    fn finish_job_and_run_rolls_back_when_the_job_update_fails() {
        let db = Database::open_in_memory().expect("open");
        let job = db.create_job("/audio/finish.wav").expect("job");
        let run = db.create_run(&job.id, None).expect("run");
        db.start_job_and_run(&job.id, &run.id).expect("start");

        // The run update runs first, then the unknown job fails: the run
        // must roll back to `running` with no error recorded.
        let err = db
            .finish_job_and_run(
                "missing-job",
                &run.id,
                JobStatus::Failed,
                RunStatus::Failed,
                Some("boom"),
            )
            .expect_err("missing job");
        assert!(matches!(err, CoreError::NotFound(_)));
        let run_after = db.get_run(&run.id).expect("run");
        assert_eq!(run_after.status, RunStatus::Running);
        assert!(run_after.error.is_none());

        db.finish_job_and_run(
            &job.id,
            &run.id,
            JobStatus::Failed,
            RunStatus::Failed,
            Some("boom"),
        )
        .expect("finish");
        assert_eq!(db.get_job(&job.id).expect("job").status, JobStatus::Failed);
        assert_eq!(db.get_run(&run.id).expect("run").status, RunStatus::Failed);
        assert_eq!(
            db.get_run(&run.id).expect("run").error.as_deref(),
            Some("boom")
        );
    }

    #[test]
    fn additive_hf_columns_migrate_existing_database_without_touching_rows() {
        let work = TempWorkDir::new("athanscribe-db-hf-migration").expect("temp dir");
        let db_path = work.path().join("legacy.db");
        {
            let conn = Connection::open(&db_path).expect("open legacy");
            conn.execute_batch(
                "CREATE TABLE models (
                    id          TEXT PRIMARY KEY,
                    name        TEXT NOT NULL,
                    language    TEXT NOT NULL,
                    version     TEXT,
                    path        TEXT,
                    description TEXT,
                    backend     TEXT,
                    license     TEXT,
                    size_bytes  INTEGER,
                    sha256      TEXT,
                    installed   INTEGER NOT NULL DEFAULT 0,
                    created_at  INTEGER NOT NULL,
                    source_kind TEXT NOT NULL DEFAULT 'catalog',
                    model_path  TEXT,
                    vocab_path  TEXT,
                    extra_args  TEXT
                );
                CREATE TABLE jobs (
                    id           TEXT PRIMARY KEY,
                    source_path  TEXT NOT NULL,
                    status       TEXT NOT NULL CHECK (status IN
                        ('queued', 'preprocessing', 'transcribing', 'merging', 'completed', 'failed', 'cancelled')),
                    duration_ms  INTEGER,
                    error        TEXT,
                    created_at   INTEGER NOT NULL,
                    updated_at   INTEGER NOT NULL
                );
                INSERT INTO models
                    (id, name, language, version, path, description, backend, license, size_bytes,
                     sha256, installed, created_at, source_kind, model_path, vocab_path, extra_args)
                VALUES
                    ('legacy-hf', 'Legacy HF', 'my', NULL, NULL, 'legacy row', 'gguf', 'Apache-2.0',
                     123, NULL, 1, 10, 'hf_repo', 'owner/legacy', NULL, '--beam 5');
                INSERT INTO jobs (id, source_path, status, duration_ms, error, created_at, updated_at)
                VALUES ('job-1', '/audio/a.wav', 'completed', 1000, NULL, 20, 30);",
            )
            .expect("seed legacy schema");
        }

        let db = Database::open(&db_path).expect("migrate");
        let mut columns = Vec::new();
        {
            let mut stmt = db.connection().prepare("PRAGMA table_info(models)").expect("pragma");
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("query");
            for name in rows {
                columns.push(name.expect("column"));
            }
        }
        for expected in ["hf_repo", "hf_revision", "hf_files", "projector_path"] {
            assert!(columns.iter().any(|name| name == expected), "missing {expected}");
        }

        let legacy = db.get_model("legacy-hf").expect("legacy row");
        assert_eq!(legacy.name, "Legacy HF");
        assert_eq!(legacy.source_kind, ModelSourceKind::HfRepo);
        assert_eq!(legacy.model_path.as_deref(), Some("owner/legacy"));
        assert_eq!(legacy.extra_args.as_deref(), Some("--beam 5"));
        assert!(legacy.installed);
        assert_eq!(legacy.hf_repo, None);
        assert_eq!(legacy.hf_revision, None);
        assert!(legacy.hf_files.is_empty());
        assert_eq!(legacy.projector_path, None);

        let job = db.get_job("job-1").expect("job kept");
        assert_eq!(job.source_path, "/audio/a.wav");
        assert_eq!(job.status, JobStatus::Completed);

        // Re-running initialize is idempotent and keeps the migrated row.
        db.initialize().expect("re-initialize");
        assert_eq!(db.get_model("legacy-hf").expect("row").name, "Legacy HF");
    }

    #[test]
    fn list_models_skips_rows_with_unsupported_future_values() {
        let db = Database::open_in_memory().expect("open");
        let good = ModelMetadata::new("good-model", "my");
        db.save_model(&good).expect("save good");
        let future = ModelMetadata::new("future-model", "my");
        db.save_model(&future).expect("save future");
        db.connection()
            .execute(
                "UPDATE models SET source_kind = 'future_kind', backend = 'future_backend' WHERE id = ?1",
                params![future.id],
            )
            .expect("mark future");

        let listed = db.list_models().expect("list stays usable");
        assert!(listed.iter().any(|model| model.id == good.id));
        assert!(!listed.iter().any(|model| model.id == future.id));
    }
}
