//! Streaming multi-file downloads, checksum verification and atomic installs.

use super::*;
use super::reconcile::remove_stale_model_generations;

/// Read/write buffer size for streaming downloads (64 KiB).
const TRANSFER_BUFFER: usize = 64 * 1024;
/// Minimum byte delta between progress callbacks.
const PROGRESS_STEP_BYTES: u64 = 64 * 1024;

/// Progress event emitted while downloading a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

/// Callback type receiving download progress updates.
pub type DownloadProgressCallback<'a> = &'a (dyn Fn(DownloadProgress) + Send + Sync);

/// One file pinned to an exact URL for [`download_pinned_files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedFile {
    /// Relative path inside the target model directory (for example
    /// `model.onnx` or `subdir/vocab.json`).
    pub path: String,
    /// Exact URL to fetch the file from.
    pub url: String,
    /// Expected size in bytes, used for aggregate progress totals.
    pub size_bytes: u64,
    /// Expected SHA-256 hex digest; verified after download when present.
    #[serde(default)]
    pub sha256: Option<String>,
}

/// One file written by [`download_pinned_files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadedFile {
    /// Relative path as requested in the [`PinnedFile`].
    pub path: String,
    /// Final location of the file under the target model directory.
    pub local_path: PathBuf,
    /// Number of bytes written.
    pub size_bytes: u64,
    /// Actual lowercase SHA-256 hex digest of the file contents.
    pub sha256: String,
}

/// Result of a completed, checksum-verified model install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModel {
    /// Metadata ready to be persisted with [`mark_model_installed`].
    pub metadata: ModelMetadata,
    /// Final path of the primary model file on disk.
    pub path: PathBuf,
    /// Number of bytes written across all files.
    pub downloaded_bytes: u64,
    /// SHA-256 hex digest of the primary model file.
    pub sha256: String,
}

/// Result of uninstalling a catalog model's downloaded files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallOutcome {
    /// Updated catalog metadata (now `installed = false`).
    pub model: ModelMetadata,
    /// Bytes freed by deleting the installed model directory.
    pub freed_bytes: u64,
}

/// Build a download failure naming the optional model label and file path.
fn download_error(label: Option<&str>, path: &str, detail: impl std::fmt::Display) -> CoreError {
    let target = match label {
        Some(label) => format!("`{label}` ({path})"),
        None => format!("`{path}`"),
    };
    CoreError::Network(format!("download of {target} {detail}"))
}

/// Compute the lowercase hex SHA-256 of a file on disk (streamed).
pub async fn file_sha256(path: &Path) -> Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; TRANSFER_BUFFER];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(digest_hex(hasher.finalize()))
}

struct ProgressTracker {
    downloaded: u64,
    total: Option<u64>,
    last_emit: u64,
    emitted: bool,
}

impl ProgressTracker {
    fn new(total: Option<u64>) -> Self {
        Self {
            downloaded: 0,
            total,
            last_emit: 0,
            emitted: false,
        }
    }

    fn emit(&mut self, on_progress: Option<DownloadProgressCallback<'_>>, force: bool) {
        let Some(callback) = on_progress else {
            return;
        };
        let should_emit = !self.emitted
            || force
            || self.downloaded.saturating_sub(self.last_emit) >= PROGRESS_STEP_BYTES;
        if should_emit {
            self.emitted = true;
            self.last_emit = self.downloaded;
            callback(DownloadProgress {
                downloaded_bytes: self.downloaded,
                total_bytes: self.total,
            });
        }
    }

    fn advance(
        &mut self,
        bytes: u64,
        on_progress: Option<DownloadProgressCallback<'_>>,
        force: bool,
    ) {
        self.downloaded += bytes;
        self.emit(on_progress, force);
    }
}

struct PartWriter {
    file: tokio::fs::File,
    part_path: PathBuf,
    final_path: PathBuf,
    hasher: Sha256,
    downloaded: u64,
}

impl PartWriter {
    async fn create(final_path: PathBuf) -> Result<Self> {
        if let Some(parent) = final_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part_path = part_path_for(&final_path);
        let file = tokio::fs::File::create(&part_path).await?;
        Ok(Self {
            file,
            part_path,
            final_path,
            hasher: Sha256::new(),
            downloaded: 0,
        })
    }

    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<()> {
        self.file.write_all(chunk).await?;
        self.hasher.update(chunk);
        self.downloaded += chunk.len() as u64;
        Ok(())
    }

    async fn abort(self) {
        let PartWriter {
            file, part_path, ..
        } = self;
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
    }

    async fn finish(self, expected_sha: Option<&str>) -> Result<(PathBuf, String, u64)> {
        let PartWriter {
            mut file,
            part_path,
            final_path,
            hasher,
            downloaded,
        } = self;

        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        let actual = digest_hex(hasher.finalize());

        if let Some(expected) = expected_sha
            && !expected.eq_ignore_ascii_case(&actual)
        {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(CoreError::ChecksumMismatch {
                expected: expected.to_string(),
                actual,
            });
        }

        tokio::fs::rename(&part_path, &final_path).await?;
        Ok((final_path, actual, downloaded))
    }
}

pub(super) fn installed_metadata(
    entry: &ModelCatalogEntry,
    primary_path: &Path,
    vocab_path: Option<&Path>,
    sha256: String,
) -> ModelMetadata {
    ModelMetadata {
        id: entry.model_id.clone(),
        name: entry.display_name.clone(),
        language: entry.language.clone(),
        version: None,
        source_kind: ModelSourceKind::Catalog,
        model_path: Some(primary_path.to_string_lossy().to_string()),
        vocab_path: vocab_path.map(|path| path.to_string_lossy().to_string()),
        projector_path: None,
        extra_args: None,
        description: Some(entry.description.clone()),
        backend: Some(entry.backend),
        license: Some(entry.license.clone()),
        size_bytes: Some(entry.size_bytes),
        sha256: Some(sha256),
        installed: true,
        created_at: now_ms(),
        hf_repo: None,
        hf_revision: None,
        hf_files: Vec::new(),
    }
}

/// Stream `reader` into a catalog entry's primary file under
/// `<dest_dir>/<model>/<filename>.part`, verify the checksum and atomically
/// rename to the final name.
///
/// Only single-file catalog entries are supported here (tests and simple
/// readers); use [`download_model`] for multi-file entries. On checksum
/// mismatch or cancellation the `.part` file is removed.
pub async fn install_model_from_reader<R>(
    entry: &ModelCatalogEntry,
    dest_dir: &Path,
    mut reader: R,
    total_bytes: Option<u64>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<InstalledModel>
where
    R: AsyncRead + Unpin,
{
    if entry.files.len() != 1 {
        return Err(CoreError::Model(format!(
            "`{}` has {} files; use download_model for multi-file entries",
            entry.model_id,
            entry.files.len()
        )));
    }
    let primary = entry.primary_file().ok_or_else(|| {
        CoreError::Model(format!("`{}` has no weights file", entry.model_id))
    })?;
    validate_filename(&primary.filename)?;

    check_cancelled(cancel)?;

    let final_path = dest_dir
        .join(model_dir_name(&entry.model_id))
        .join(&primary.filename);
    let mut writer = PartWriter::create(final_path).await?;
    let mut tracker = ProgressTracker::new(total_bytes);
    tracker.emit(on_progress, true);
    let mut buffer = vec![0u8; TRANSFER_BUFFER];

    loop {
        if let Some(token) = cancel
            && token.is_cancelled()
        {
            writer.abort().await;
            return Err(CoreError::Cancelled);
        }

        let read = match cancel {
            Some(token) => tokio::select! {
                result = reader.read(&mut buffer) => result,
                _ = token.cancelled() => {
                    writer.abort().await;
                    return Err(CoreError::Cancelled);
                }
            },
            None => reader.read(&mut buffer).await,
        };

        let bytes_read = match read {
            Ok(n) => n,
            Err(err) => {
                writer.abort().await;
                return Err(CoreError::Io(err));
            }
        };
        if bytes_read == 0 {
            break;
        }
        if let Err(err) = writer.write_chunk(&buffer[..bytes_read]).await {
            writer.abort().await;
            return Err(err);
        }
        tracker.advance(bytes_read as u64, on_progress, false);
    }

    let (path, actual_sha, downloaded) = match writer.finish(primary.sha256.as_deref()).await {
        Ok(result) => result,
        Err(err) => return Err(err),
    };
    tracker.emit(on_progress, true);
    let metadata = installed_metadata(entry, &path, None, actual_sha.clone());
    Ok(InstalledModel {
        metadata,
        path,
        downloaded_bytes: downloaded,
        sha256: actual_sha,
    })
}

/// Download a pinned list of files into `target_dir`, in order.
///
/// Each entry's `path` is relative to `target_dir`; parent directories are
/// created as needed and unsafe relative paths (absolute paths, `.`/`..`
/// segments, empty segments or backslashes) are rejected before any request
/// is made. Every file streams to a sibling `.part` file, is checksum-verified
/// when `sha256` is set, and is renamed into place atomically. On cancellation
/// or failure the files already installed by this call, the `.part` files it
/// created and the empty parent directories under `target_dir` are removed,
/// leaving no half-installed files.
pub async fn download_pinned_files(
    files: &[PinnedFile],
    target_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<Vec<DownloadedFile>> {
    download_pinned_files_with_token(files, target_dir, None, cancel, on_progress).await
}

/// Download a pinned list of files into `target_dir`, sending `token` as a
/// bearer token with every file request when set (for example `HF_TOKEN` for
/// gated Hugging Face repositories).
pub async fn download_pinned_files_with_token(
    files: &[PinnedFile],
    target_dir: &Path,
    token: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<Vec<DownloadedFile>> {
    check_cancelled(cancel)?;
    for file in files {
        validate_relative_path(&file.path)?;
    }
    download_pinned_files_labelled(files, target_dir, None, token, cancel, on_progress).await
}

/// Shared implementation for pinned downloads; callers validate file paths.
async fn download_pinned_files_labelled(
    files: &[PinnedFile],
    target_dir: &Path,
    label: Option<&str>,
    token: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<Vec<DownloadedFile>> {
    check_cancelled(cancel)?;
    if files.is_empty() {
        return Ok(Vec::new());
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| CoreError::Network(err.to_string()))?;

    let declared_total: u64 = files.iter().map(|file| file.size_bytes).sum();
    let total = if declared_total > 0 {
        Some(declared_total)
    } else {
        None
    };
    let mut tracker = ProgressTracker::new(total);
    tracker.emit(on_progress, true);

    let mut installed_paths: Vec<PathBuf> = Vec::new();
    let mut attempted_paths: Vec<PathBuf> = Vec::new();
    let mut downloaded_files: Vec<DownloadedFile> = Vec::new();

    for file in files {
        let final_path = target_dir.join(&file.path);
        attempted_paths.push(final_path.clone());

        let download_result: Result<(PathBuf, String, u64)> = async {
            check_cancelled(cancel)?;
            let mut request = client.get(&file.url);
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            let send = request.send();
            let send_result = match cancel {
                Some(token) => tokio::select! {
                    result = send => result,
                    _ = token.cancelled() => return Err(CoreError::Cancelled),
                },
                None => send.await,
            };
            let mut response = send_result
                .map_err(|err| download_error(label, &file.path, format!("failed: {err}")))?;
            if !response.status().is_success() {
                let status = response.status();
                return Err(download_error(
                    label,
                    &file.path,
                    format!("failed with HTTP {status}"),
                ));
            }

            let mut writer = PartWriter::create(final_path.clone()).await?;
            loop {
                if let Some(token) = cancel
                    && token.is_cancelled()
                {
                    writer.abort().await;
                    return Err(CoreError::Cancelled);
                }
                let next = match cancel {
                    Some(token) => tokio::select! {
                        result = response.chunk() => result,
                        _ = token.cancelled() => {
                            writer.abort().await;
                            return Err(CoreError::Cancelled);
                        }
                    },
                    None => response.chunk().await,
                };
                let chunk = match next {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(err) => {
                        writer.abort().await;
                        return Err(download_error(label, &file.path, format!("failed: {err}")));
                    }
                };
                if let Err(err) = writer.write_chunk(&chunk).await {
                    writer.abort().await;
                    return Err(err);
                }
                tracker.advance(chunk.len() as u64, on_progress, false);
            }

            writer.finish(file.sha256.as_deref()).await
        }
        .await;

        match download_result {
            Ok((path, sha, bytes)) => {
                installed_paths.push(path.clone());
                downloaded_files.push(DownloadedFile {
                    path: file.path.clone(),
                    local_path: path,
                    size_bytes: bytes,
                    sha256: sha,
                });
            }
            Err(err) => {
                for path in &installed_paths {
                    let _ = tokio::fs::remove_file(path).await;
                }
                for path in &attempted_paths {
                    let _ = tokio::fs::remove_file(part_path_for(path)).await;
                }
                for path in attempted_paths.iter().chain(installed_paths.iter()) {
                    remove_empty_parents(path, target_dir).await;
                }
                return Err(err);
            }
        }
    }

    tracker.emit(on_progress, true);
    Ok(downloaded_files)
}

/// Download every file of `entry` over HTTP(S), streaming each to a `.part`
/// file, verifying per-file checksums and renaming atomically.
///
/// Files are installed under `<dest_dir>/<model>/`. On any failure the files
/// already installed for this entry and the `.part` temp files created during
/// the download are removed.
pub async fn download_model(
    entry: &ModelCatalogEntry,
    dest_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<InstalledModel> {
    check_cancelled(cancel)?;

    entry
        .primary_file()
        .ok_or_else(|| CoreError::Model(format!("`{}` has no weights file", entry.model_id)))?;
    if entry.files.is_empty() {
        return Err(CoreError::Model(format!(
            "`{}` lists no downloadable files",
            entry.model_id
        )));
    }
    for file in &entry.files {
        validate_filename(&file.filename)?;
    }

    let model_dir = dest_dir.join(model_dir_name(&entry.model_id));
    let pinned: Vec<PinnedFile> = entry
        .files
        .iter()
        .map(|file| PinnedFile {
            path: file.filename.clone(),
            url: file.download_url.clone(),
            size_bytes: file.size_bytes,
            sha256: file.sha256.clone(),
        })
        .collect();
    let downloaded = download_pinned_files_labelled(
        &pinned,
        &model_dir,
        Some(&entry.model_id),
        None,
        cancel,
        on_progress,
    )
    .await?;

    let downloaded_bytes: u64 = downloaded.iter().map(|file| file.size_bytes).sum();
    let mut primary_path: Option<PathBuf> = None;
    let mut primary_sha: Option<String> = None;
    let mut vocab_path: Option<PathBuf> = None;
    for (file, result) in entry.files.iter().zip(downloaded) {
        if file.role == CatalogFileRole::Weights {
            primary_path = Some(result.local_path.clone());
            primary_sha = Some(result.sha256);
        } else if file.role == CatalogFileRole::Vocab {
            vocab_path = Some(result.local_path);
        }
    }

    let primary_path = primary_path.ok_or_else(|| {
        CoreError::Model(format!(
            "`{}` has no weights file to install",
            entry.model_id
        ))
    })?;
    let primary_sha = primary_sha.unwrap_or_default();

    let metadata = installed_metadata(entry, &primary_path, vocab_path.as_deref(), primary_sha.clone());
    Ok(InstalledModel {
        metadata,
        path: primary_path,
        downloaded_bytes,
        sha256: primary_sha,
    })
}

/// Sync an installed model's status, local path and SHA-256 into the database.
pub fn mark_model_installed(db: &Database, installed: &InstalledModel) -> Result<ModelMetadata> {
    db.with_transaction(|conn| {
        save_model_on(conn, &installed.metadata)?;
        get_model_on(conn, &installed.metadata.id)
    })
}

/// Download `entry` and record it as installed in the database.
pub async fn download_and_install(
    db: &Database,
    entry: &ModelCatalogEntry,
    dest_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<InstalledModel> {
    let installed = download_model(entry, dest_dir, cancel, on_progress).await?;
    mark_model_installed(db, &installed)?;
    Ok(installed)
}

/// Delete the downloaded files of an installed app-owned model (`catalog` or
/// `hf_download`) and reset its database row to the uninstalled state.
///
/// Safety rules:
/// - only `catalog` and `hf_download` rows can be uninstalled (local/user
///   custom models are removed with [`remove_custom_model`] and never delete
///   user files; `hf_download` models are removed with
///   [`remove_hf_download_model`]);
/// - the target is always `<models_dir>/<slug derived from model_id>`; it must
///   resolve inside `models_dir`, be a real directory (not a symlink), and any
///   existing recorded `model_path` must live inside that target directory;
/// - a missing install directory counts as success (`freed_bytes = 0`);
/// - deletion failures name the path and leave `installed = true`;
/// - on success the row is saved with `installed = false` and `model_path`,
///   `vocab_path`, `sha256` cleared. Runs, segments and transcripts are kept.
pub fn uninstall_catalog_model(
    db: &Database,
    model_id: &str,
    models_dir: &Path,
) -> Result<UninstallOutcome> {
    let mut model = db.get_model(model_id)?;
    if !matches!(
        model.source_kind,
        ModelSourceKind::Catalog | ModelSourceKind::HfDownload
    ) {
        return Err(CoreError::Model(format!(
            "`{model_id}` is a custom model; use custom-model removal instead of uninstall"
        )));
    }
    if !model.installed {
        return Ok(UninstallOutcome {
            model,
            freed_bytes: 0,
        });
    }

    let (target_dir, target_exists) = checked_app_owned_dir(&model, models_dir, "uninstall")?;
    if model.source_kind == ModelSourceKind::HfDownload {
        remove_stale_model_generations(models_dir, &model_dir_name(model_id))?;
    }

    let mut freed_bytes = 0u64;
    if target_exists {
        freed_bytes = directory_size_bytes(&target_dir);
        std::fs::remove_dir_all(&target_dir).map_err(|err| {
            CoreError::Model(format!(
                "failed to delete model files at `{}`: {err}",
                target_dir.display()
            ))
        })?;
    }

    model.installed = false;
    model.model_path = None;
    model.vocab_path = None;
    model.projector_path = None;
    model.sha256 = None;
    db.save_model(&model)?;

    Ok(UninstallOutcome {
        model,
        freed_bytes,
    })
}
