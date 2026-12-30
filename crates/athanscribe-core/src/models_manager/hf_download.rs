//! Hugging Face repository model registration, downloads, updates and re-picks.

use super::*;
use super::reconcile::remove_stale_model_generations;

/// User-supplied description of a model added from a Hugging Face repository.
///
/// The record is created as not installed; its selected files are pinned to
/// `revision` and downloaded later into the app-owned model folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfDownloadModelSpec {
    /// Hugging Face repository id (`owner/repo`).
    pub repo_id: String,
    /// Pinned commit sha of the repository at add time.
    pub revision: String,
    /// Display name shown in the engine picker.
    pub name: String,
    /// Execution backend (`gguf`, `onnx` or `qwen3_asr` in this version).
    pub backend: ModelBackend,
    /// Selected files with their repository paths, sizes, checksums and roles.
    pub files: Vec<HfModelFile>,
    /// Optional extra CLI arguments forwarded to the runtime.
    #[serde(default)]
    pub extra_args: Option<String>,
    /// Optional language code (defaults to `my`).
    #[serde(default)]
    pub language: Option<String>,
}

/// Update state of one `hf_download` model compared with its repository HEAD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfModelUpdateState {
    pub model_id: String,
    pub pinned_revision: String,
    pub latest_sha: String,
    pub update_available: bool,
}

/// Result of updating an `hf_download` model to the latest revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfModelUpdateOutcome {
    /// True when the user must re-pick files (a recorded file vanished or no
    /// longer matches the model's backend upstream).
    pub needs_repick: bool,
    pub model_id: String,
    pub repo_id: String,
    pub latest_sha: String,
    /// Recorded files that vanished or changed classification (only when `needs_repick`).
    pub missing_files: Vec<String>,
    /// Updated model metadata when the update completed.
    pub model: Option<ModelMetadata>,
}

/// Download the pinned files of an `hf_download` model into its app-owned
/// folder and mark it installed.
///
/// Files are fetched from the stored repository at the pinned revision (with
/// `HF_TOKEN` as a bearer token when set), verified against any recorded
/// LFS checksums, and their actual sizes and SHA-256 digests are recorded in
/// `hf_files`. The main file, vocabulary and projector paths are stored in
/// `model_path`, `vocab_path` and `projector_path`, and the total downloaded
/// size in `size_bytes`.
pub async fn download_hf_download_model(
    db: &Database,
    model_id: &str,
    models_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<ModelMetadata> {
    let token = crate::hf_repo::hf_token_from_env();
    download_hf_download_model_at(
        db,
        model_id,
        models_dir,
        crate::hf_repo::HF_HUB_BASE_URL,
        token.as_deref(),
        cancel,
        on_progress,
    )
    .await
}

/// Download an `hf_download` model's pinned files from an explicit Hugging
/// Face API base URL and bearer token (for mirrors and tests).
pub async fn download_hf_download_model_at(
    db: &Database,
    model_id: &str,
    models_dir: &Path,
    base_url: &str,
    token: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<ModelMetadata> {
    let mut model = db.get_model(model_id)?;
    if model.source_kind != ModelSourceKind::HfDownload {
        return Err(CoreError::Model(format!(
            "`{model_id}` is not a Hugging Face download model"
        )));
    }
    let repo_id = model
        .hf_repo
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no Hugging Face repository recorded; re-add it from the Models tab",
                model.name
            ))
        })?;
    crate::hf_repo::validate_hf_repo_id(repo_id)?;
    let revision = model
        .hf_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no pinned revision recorded; re-add it from the Models tab",
                model.name
            ))
        })?;
    if model.hf_files.is_empty() {
        return Err(CoreError::Model(format!(
            "model `{}` has no files recorded; re-add it from the Models tab",
            model.name
        )));
    }
    let pinned: Vec<PinnedFile> = model
        .hf_files
        .iter()
        .map(|file| PinnedFile {
            path: file.path.clone(),
            url: crate::hf_repo::resolve_file_url(base_url, repo_id, revision, &file.path),
            size_bytes: file.size_bytes,
            sha256: file.sha256.clone(),
        })
        .collect();
    let model_dir = model_install_dir(models_dir, model_id);
    let downloaded =
        match download_pinned_files_with_token(&pinned, &model_dir, token, cancel, on_progress)
            .await
        {
            Ok(files) => files,
            Err(err) => {
                // Remove every recorded file (including files left from an
                // earlier install) so the record and disk stay consistent.
                for file in &model.hf_files {
                    if validate_relative_path(&file.path).is_err() {
                        continue;
                    }
                    let local = model_dir.join(&file.path);
                    let _ = tokio::fs::remove_file(&local).await;
                    let _ = tokio::fs::remove_file(part_path_for(&local)).await;
                    remove_empty_parents(&local, &model_dir).await;
                }
                let _ = tokio::fs::remove_dir(&model_dir).await;
                let changed = model.installed
                    || model.model_path.is_some()
                    || model.vocab_path.is_some()
                    || model.projector_path.is_some()
                    || model.sha256.is_some();
                if changed {
                    model.installed = false;
                    model.model_path = None;
                    model.vocab_path = None;
                    model.projector_path = None;
                    model.sha256 = None;
                    let _ = db.save_model(&model);
                }
                return Err(err);
            }
        };

    let mut updated_files = model.hf_files.clone();
    for recorded in &mut updated_files {
        let downloaded_file = downloaded
            .iter()
            .find(|file| file.path == recorded.path)
            .ok_or_else(|| {
                CoreError::Model(format!(
                    "download of `{}` did not return `{}`",
                    model.name, recorded.path
                ))
            })?;
        recorded.size_bytes = downloaded_file.size_bytes;
        recorded.sha256 = Some(downloaded_file.sha256.clone());
    }
    let main_relative = model
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Main)
        .map(|file| file.path.clone())
        .ok_or_else(|| {
            CoreError::Model(format!("model `{}` has no main file recorded", model.name))
        })?;
    let main_downloaded = downloaded
        .iter()
        .find(|file| file.path == main_relative)
        .ok_or_else(|| {
            CoreError::Model(format!(
                "download of `{}` did not return its main file `{main_relative}`",
                model.name
            ))
        })?;
    let model_path = main_downloaded.local_path.to_string_lossy().to_string();
    let primary_sha = main_downloaded.sha256.clone();
    let total_size: u64 = updated_files.iter().map(|file| file.size_bytes).sum();

    model.hf_files = updated_files;
    model.model_path = Some(model_path);
    model.vocab_path = recorded_file_path(&model_dir, &model.hf_files, HfFileRole::Vocab);
    model.projector_path = recorded_file_path(&model_dir, &model.hf_files, HfFileRole::Mmproj);
    model.size_bytes = Some(total_size);
    model.sha256 = Some(primary_sha);
    model.installed = true;
    db.save_model(&model)?;
    Ok(model)
}

/// Compare every `hf_download` model's pinned revision with its repository
/// HEAD. Best-effort: models whose repository cannot be checked (offline,
/// gated without token, missing, rate limited) are skipped.
pub async fn check_hf_model_updates(db: &Database) -> Result<Vec<HfModelUpdateState>> {
    let token = crate::hf_repo::hf_token_from_env();
    check_hf_model_updates_at(db, crate::hf_repo::HF_HUB_BASE_URL, token.as_deref()).await
}

pub(crate) async fn check_hf_model_updates_at(
    db: &Database,
    base_url: &str,
    token: Option<&str>,
) -> Result<Vec<HfModelUpdateState>> {
    let mut states = Vec::new();
    for model in db.list_models()? {
        if model.source_kind != ModelSourceKind::HfDownload {
            continue;
        }
        let Some(repo_id) = model
            .hf_repo
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let Some(pinned) = model
            .hf_revision
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let Ok(latest_sha) = crate::hf_repo::fetch_repo_head_sha(base_url, repo_id, token).await
        else {
            continue;
        };
        states.push(HfModelUpdateState {
            model_id: model.id.clone(),
            pinned_revision: pinned.to_string(),
            update_available: !pinned.eq_ignore_ascii_case(&latest_sha),
            latest_sha,
        });
    }
    Ok(states)
}

/// Re-download an `hf_download` model at its repository's latest revision.
///
/// The latest revision's file list is checked first; if any recorded filename
/// is gone, `needs_repick` is returned with `missing_files` and the working
/// files and pinned record stay untouched. Otherwise the same recorded
/// filenames are downloaded at the latest revision into a staging folder,
/// then swapped into place so stale files are removed and any failure leaves
/// the old files intact. The pinned revision, checksums and paths are updated
/// on success.
pub async fn update_hf_download_model(
    db: &Database,
    model_id: &str,
    models_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<HfModelUpdateOutcome> {
    let token = crate::hf_repo::hf_token_from_env();
    update_hf_download_model_at(
        db,
        model_id,
        models_dir,
        crate::hf_repo::HF_HUB_BASE_URL,
        token.as_deref(),
        cancel,
        on_progress,
    )
    .await
}

/// Re-pick files for an existing `hf_download` model after a vanished-file
/// update and download the new selection at the latest revision.
///
/// The existing model row is kept (same id) and only updated when the new
/// selection downloads and swaps successfully; a failure or another vanished
/// file leaves the old record and working files intact.
pub async fn repick_hf_download_model(
    db: &Database,
    model_id: &str,
    spec: &HfDownloadModelSpec,
    models_dir: &Path,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<HfModelUpdateOutcome> {
    let token = crate::hf_repo::hf_token_from_env();
    repick_hf_download_model_at(
        db,
        model_id,
        spec,
        models_dir,
        crate::hf_repo::HF_HUB_BASE_URL,
        token.as_deref(),
        cancel,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn repick_hf_download_model_at(
    db: &Database,
    model_id: &str,
    spec: &HfDownloadModelSpec,
    models_dir: &Path,
    base_url: &str,
    token: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<HfModelUpdateOutcome> {
    let existing = db.get_model(model_id)?;
    if existing.source_kind != ModelSourceKind::HfDownload {
        return Err(CoreError::Model(format!(
            "`{model_id}` is not a Hugging Face download model"
        )));
    }
    let validated = validate_hf_download_spec(spec)?;
    let existing_repo = existing
        .hf_repo
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    if !existing_repo.eq_ignore_ascii_case(&validated.repo_id) {
        return Err(CoreError::InvalidConfig(format!(
            "re-picked files must come from the same repository `{existing_repo}`"
        )));
    }
    let repick_revision = validated.revision.clone();
    let model_dir = model_install_dir(models_dir, model_id);
    let model_path = model_dir.join(&validated.main_path);
    let vocab_path = recorded_file_path(&model_dir, &validated.files, HfFileRole::Vocab);
    let projector_path = recorded_file_path(&model_dir, &validated.files, HfFileRole::Mmproj);
    let mut candidate = existing;
    candidate.name = validated.name;
    candidate.language = validated.language;
    candidate.backend = Some(spec.backend);
    candidate.model_path = Some(model_path.to_string_lossy().to_string());
    candidate.vocab_path = vocab_path;
    candidate.projector_path = projector_path;
    candidate.extra_args = validated.extra_args;
    candidate.description = Some(format!(
        "Hugging Face repository `{}` pinned at revision {}.",
        validated.repo_id, validated.revision
    ));
    candidate.size_bytes = Some(validated.total_size);
    candidate.sha256 = validated.main_sha;
    candidate.hf_repo = Some(validated.repo_id);
    candidate.hf_revision = Some(validated.revision);
    candidate.hf_files = validated.files;
    update_hf_model_with_selection(
        db,
        &candidate,
        models_dir,
        base_url,
        token,
        Some(&repick_revision),
        cancel,
        on_progress,
    )
    .await
}

pub(crate) async fn update_hf_download_model_at(
    db: &Database,
    model_id: &str,
    models_dir: &Path,
    base_url: &str,
    token: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<HfModelUpdateOutcome> {
    let model = db.get_model(model_id)?;
    update_hf_model_with_selection(
        db,
        &model,
        models_dir,
        base_url,
        token,
        None,
        cancel,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn update_hf_model_with_selection(
    db: &Database,
    model: &ModelMetadata,
    models_dir: &Path,
    base_url: &str,
    token: Option<&str>,
    target_revision: Option<&str>,
    cancel: Option<&CancelToken>,
    on_progress: Option<DownloadProgressCallback<'_>>,
) -> Result<HfModelUpdateOutcome> {
    let mut model = model.clone();
    if model.source_kind != ModelSourceKind::HfDownload {
        return Err(CoreError::Model(format!(
            "`{}` is not a Hugging Face download model",
            model.id
        )));
    }
    let repo_id = model
        .hf_repo
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no Hugging Face repository recorded; re-add it from the Models tab",
                model.name
            ))
        })?;
    crate::hf_repo::validate_hf_repo_id(&repo_id)?;
    if model
        .hf_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        return Err(CoreError::Model(format!(
            "model `{}` has no pinned revision recorded; re-add it from the Models tab",
            model.name
        )));
    }
    if model.hf_files.is_empty() {
        return Err(CoreError::Model(format!(
            "model `{}` has no files recorded; re-add it from the Models tab",
            model.name
        )));
    }

    let latest_sha = match target_revision
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(revision) => revision.to_string(),
        None => crate::hf_repo::fetch_repo_head_sha(base_url, &repo_id, token).await?,
    };
    let latest_files =
        crate::hf_repo::fetch_repo_revision_files(base_url, &repo_id, &latest_sha, token).await?;
    let missing_files: Vec<String> = model
        .hf_files
        .iter()
        .filter(|recorded| {
            !latest_files
                .iter()
                .any(|fresh| fresh.path == recorded.path)
        })
        .map(|recorded| recorded.path.clone())
        .collect();
    if !missing_files.is_empty() {
        return Ok(HfModelUpdateOutcome {
            needs_repick: true,
            model_id: model.id.clone(),
            repo_id,
            latest_sha,
            missing_files,
            model: None,
        });
    }
    // A normal update must keep the same GGUF architecture, otherwise the
    // recorded backend/roles no longer describe the new bytes; require a
    // fresh inspection/re-pick instead of installing an unrunnable file.
    if target_revision.is_none()
        && matches!(
            model.backend,
            Some(ModelBackend::Gguf) | Some(ModelBackend::Qwen3Asr)
        )
        && let Some(main) = model
            .hf_files
            .iter()
            .find(|file| file.role == HfFileRole::Main)
        && main.path.to_ascii_lowercase().ends_with(".gguf")
    {
        let architecture = crate::hf_repo::probe_gguf_architecture_at(
            base_url, &repo_id, &latest_sha, &main.path, token,
        )
        .await?;
        let actual_backend = architecture
            .as_deref()
            .and_then(crate::hf_repo::gguf_backend_for_architecture);
        if actual_backend != model.backend {
            return Ok(HfModelUpdateOutcome {
                needs_repick: true,
                model_id: model.id.clone(),
                repo_id,
                latest_sha,
                missing_files: vec![main.path.clone()],
                model: None,
            });
        }
    }

    let mut expected_files: Vec<HfModelFile> = Vec::with_capacity(model.hf_files.len());
    let mut pinned: Vec<PinnedFile> = Vec::with_capacity(model.hf_files.len());
    for recorded in &model.hf_files {
        let fresh = latest_files
            .iter()
            .find(|fresh| fresh.path == recorded.path)
            .ok_or_else(|| {
                CoreError::Model(format!(
                    "file `{}` is missing at revision {latest_sha}",
                    recorded.path
                ))
            })?;
        expected_files.push(HfModelFile {
            path: recorded.path.clone(),
            size_bytes: fresh.size_bytes,
            sha256: fresh.sha256.clone(),
            role: recorded.role,
            backend: recorded.backend,
        });
        pinned.push(PinnedFile {
            path: recorded.path.clone(),
            url: crate::hf_repo::resolve_file_url(
                base_url, &repo_id, &latest_sha, &recorded.path,
            ),
            size_bytes: fresh.size_bytes,
            sha256: fresh.sha256.clone(),
        });
    }

    let (model_dir, _) = checked_app_owned_dir(&model, models_dir, "update")?;
    let slug = model_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "model".to_string());
    let staging_dir = models_dir.join(format!(".{slug}-update-{}", new_id()));
    let downloaded =
        match download_pinned_files_with_token(&pinned, &staging_dir, token, cancel, on_progress)
            .await
        {
            Ok(files) => files,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
        };
    let new_files = match merge_downloaded_hf_files(&expected_files, &downloaded) {
        Ok(files) => files,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };
    let Some(main_file) = new_files.iter().find(|file| file.role == HfFileRole::Main) else {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(CoreError::Model(format!(
            "model `{}` has no main file recorded",
            model.name
        )));
    };
    let main_local = model_dir.join(&main_file.path);
    let primary_sha = main_file.sha256.clone().unwrap_or_default();
    let total_size: u64 = new_files.iter().map(|file| file.size_bytes).sum();
    let vocab_path = recorded_file_path(&model_dir, &new_files, HfFileRole::Vocab);
    let projector_path = recorded_file_path(&model_dir, &new_files, HfFileRole::Mmproj);

    if cancel.is_some_and(CancelToken::is_cancelled) {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(CoreError::Cancelled);
    }

    let backup_dir = models_dir.join(format!(".{slug}-old-{}", new_id()));
    let had_existing = model_dir.exists();
    if had_existing
        && let Err(err) = std::fs::rename(&model_dir, &backup_dir)
    {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(CoreError::Model(format!(
            "failed to replace model folder `{}`: {err}",
            model_dir.display()
        )));
    }
    if let Err(err) = std::fs::rename(&staging_dir, &model_dir) {
        if had_existing {
            let _ = std::fs::rename(&backup_dir, &model_dir);
        }
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(CoreError::Model(format!(
            "failed to install updated model folder `{}`: {err}",
            model_dir.display()
        )));
    }

    model.hf_files = new_files;
    model.hf_revision = Some(latest_sha.clone());
    model.model_path = Some(main_local.to_string_lossy().to_string());
    model.vocab_path = vocab_path;
    model.projector_path = projector_path;
    model.size_bytes = Some(total_size);
    model.sha256 = Some(primary_sha);
    model.installed = true;
    model.description = Some(format!(
        "Hugging Face repository `{repo_id}` pinned at revision {latest_sha}."
    ));
    if let Err(err) = db.save_model(&model) {
        let _ = std::fs::remove_dir_all(&model_dir);
        if had_existing {
            let _ = std::fs::rename(&backup_dir, &model_dir);
        }
        return Err(err);
    }
    if had_existing {
        let _ = std::fs::remove_dir_all(&backup_dir);
    }

    Ok(HfModelUpdateOutcome {
        needs_repick: false,
        model_id: model.id.clone(),
        repo_id,
        latest_sha,
        missing_files: Vec::new(),
        model: Some(model),
    })
}

fn merge_downloaded_hf_files(
    recorded: &[HfModelFile],
    downloaded: &[DownloadedFile],
) -> Result<Vec<HfModelFile>> {
    let mut updated = Vec::with_capacity(recorded.len());
    for file in recorded {
        let result = downloaded
            .iter()
            .find(|candidate| candidate.path == file.path)
            .ok_or_else(|| {
                CoreError::Model(format!("download did not return `{}`", file.path))
            })?;
        let mut next = file.clone();
        next.size_bytes = result.size_bytes;
        next.sha256 = Some(result.sha256.clone());
        updated.push(next);
    }
    Ok(updated)
}

/// Local path expected for the selected file with `role` under `model_dir`.
fn recorded_file_path(
    model_dir: &Path,
    files: &[HfModelFile],
    role: HfFileRole,
) -> Option<String> {
    files
        .iter()
        .find(|file| file.role == role)
        .map(|file| model_dir.join(&file.path).to_string_lossy().to_string())
}

/// Check every recorded file of an `hf_download` model: existence, size and
/// (when recorded) SHA-256 digest.
pub(super) async fn verify_hf_download_files(metadata: &ModelMetadata, model_path: &str) -> Result<()> {
    let main = metadata
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Main)
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no pinned files recorded; download it again from the Models tab",
                metadata.name
            ))
        })?;
    let recorded = Path::new(model_path);
    let recorded_components: Vec<_> = recorded.components().collect();
    let suffix_components: Vec<_> = Path::new(&main.path).components().collect();
    if suffix_components.is_empty() || recorded_components.len() <= suffix_components.len() {
        return Err(CoreError::Model(format!(
            "model `{}` has an invalid recorded model path `{model_path}`; download it again from the Models tab",
            metadata.name
        )));
    }
    let root_start = recorded_components.len() - suffix_components.len();
    for (recorded_part, suffix_part) in recorded_components[root_start..]
        .iter()
        .zip(suffix_components.iter())
    {
        if recorded_part.as_os_str() != suffix_part.as_os_str() {
            return Err(CoreError::Model(format!(
                "model `{}` has an invalid recorded model path `{model_path}`; download it again from the Models tab",
                metadata.name
            )));
        }
    }
    let mut root = PathBuf::new();
    for component in &recorded_components[..root_start] {
        root.push(component.as_os_str());
    }

    for file in &metadata.hf_files {
        let local = root.join(&file.path);
        let info = tokio::fs::metadata(&local).await.map_err(|err| {
            CoreError::Model(format!(
                "model file `{}` for `{}` is missing at `{}`: {err}; download it again from the Models tab",
                file.path,
                metadata.name,
                local.display()
            ))
        })?;
        if !info.is_file() {
            return Err(CoreError::Model(format!(
                "model file `{}` for `{}` is missing at `{}`; download it again from the Models tab",
                file.path,
                metadata.name,
                local.display()
            )));
        }
        let actual_size = info.len();
        if actual_size != file.size_bytes {
            return Err(CoreError::Model(format!(
                "model file `{}` for `{}` has {actual_size} bytes but expected {}; download it again from the Models tab",
                file.path, metadata.name, file.size_bytes
            )));
        }
        if let Some(expected) = file.sha256.as_deref().filter(|sha| !sha.is_empty()) {
            let actual = file_sha256(&local).await?;
            if !expected.eq_ignore_ascii_case(&actual) {
                return Err(CoreError::Model(format!(
                    "model file `{}` for `{}` failed checksum verification (expected {expected}, found {actual}); download it again from the Models tab",
                    file.path, metadata.name
                )));
            }
        }
    }
    Ok(())
}

/// Validated selection fields shared by adding and re-picking HF repo models.
struct ValidatedHfSelection {
    repo_id: String,
    revision: String,
    name: String,
    extra_args: Option<String>,
    language: String,
    files: Vec<HfModelFile>,
    main_path: String,
    main_sha: Option<String>,
    total_size: u64,
}

/// The Add custom model form mirrors these selection rules in
/// `src/hfRepoForm.ts` (`hfSelectionReason`); keep both in sync.
fn validate_hf_download_spec(spec: &HfDownloadModelSpec) -> Result<ValidatedHfSelection> {
    let repo_id = spec.repo_id.trim();
    crate::hf_repo::validate_hf_repo_id(repo_id)?;
    let revision = spec.revision.trim();
    if revision.is_empty() {
        return Err(CoreError::InvalidConfig(
            "Hugging Face revision must not be empty".to_string(),
        ));
    }
    let name = spec.name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidConfig(
            "custom model name must not be empty".to_string(),
        ));
    }
    if spec.files.is_empty() {
        return Err(CoreError::InvalidConfig(
            "select at least one file from the repository".to_string(),
        ));
    }
    for (index, file) in spec.files.iter().enumerate() {
        validate_relative_path(&file.path)?;
        if spec.files[..index]
            .iter()
            .any(|previous| previous.path == file.path)
        {
            return Err(CoreError::InvalidConfig(format!(
                "duplicate selected file `{}`",
                file.path
            )));
        }
    }
    if spec.files.iter().any(|file| file.role == HfFileRole::Other) {
        return Err(CoreError::InvalidConfig(
            "only main, projector and vocabulary files can be selected".to_string(),
        ));
    }
    for file in &spec.files {
        if let Some(file_backend) = file.backend
            && file_backend != spec.backend
        {
            return Err(CoreError::InvalidConfig(format!(
                "selected file `{}` is compatible with the `{}` backend, not `{}`",
                file.path,
                file_backend.as_str(),
                spec.backend.as_str()
            )));
        }
    }
    let mains: Vec<&HfModelFile> = spec
        .files
        .iter()
        .filter(|file| file.role == HfFileRole::Main)
        .collect();
    let vocab_files: Vec<&HfModelFile> = spec
        .files
        .iter()
        .filter(|file| file.role == HfFileRole::Vocab)
        .collect();
    let mmproj_files: Vec<&HfModelFile> = spec
        .files
        .iter()
        .filter(|file| file.role == HfFileRole::Mmproj)
        .collect();
    if mains.len() != 1 {
        return Err(CoreError::InvalidConfig(
            "select exactly one main weights file".to_string(),
        ));
    }
    let main = mains[0];
    match spec.backend {
        ModelBackend::Gguf => {
            if !main.path.to_ascii_lowercase().ends_with(".gguf") {
                return Err(CoreError::InvalidConfig(
                    "a gguf model needs a .gguf main file".to_string(),
                ));
            }
            if !mmproj_files.is_empty() || !vocab_files.is_empty() {
                return Err(CoreError::InvalidConfig(
                    "a gguf (whisper.cpp) model uses a single .gguf file in this version"
                        .to_string(),
                ));
            }
        }
        ModelBackend::Onnx => {
            if !main.path.to_ascii_lowercase().ends_with(".onnx") {
                return Err(CoreError::InvalidConfig(
                    "an onnx model needs a .onnx main file".to_string(),
                ));
            }
            if vocab_files.len() != 1 {
                return Err(CoreError::InvalidConfig(
                    "an onnx model needs exactly one paired vocab.json file".to_string(),
                ));
            }
            if !mmproj_files.is_empty() {
                return Err(CoreError::InvalidConfig(
                    "an onnx model does not use a projector file".to_string(),
                ));
            }
        }
        ModelBackend::Qwen3Asr => {
            if !main.path.to_ascii_lowercase().ends_with(".gguf") {
                return Err(CoreError::InvalidConfig(
                    "a Qwen3-ASR model needs a .gguf main file".to_string(),
                ));
            }
            if mmproj_files.len() != 1 {
                return Err(CoreError::InvalidConfig(
                    "a Qwen3-ASR model needs exactly one projector (mmproj) .gguf file"
                        .to_string(),
                ));
            }
            if !mmproj_files[0].path.to_ascii_lowercase().ends_with(".gguf") {
                return Err(CoreError::InvalidConfig(
                    "a Qwen3-ASR projector must be a .gguf file".to_string(),
                ));
            }
            if !vocab_files.is_empty() {
                return Err(CoreError::InvalidConfig(
                    "a Qwen3-ASR model does not use a vocab.json file".to_string(),
                ));
            }
        }
        ModelBackend::TinyAsr => {
            return Err(CoreError::InvalidConfig(
                "Hugging Face downloads do not support the tiny_asr backend in this version; TinyASR catalog entries pair a .tzf.gz model with a sibling silero_vad.onnx.gz"
                    .to_string(),
            ));
        }
        ModelBackend::Seamless | ModelBackend::CustomSidecar => {
            return Err(CoreError::InvalidConfig(
                "Hugging Face downloads support the gguf, onnx and qwen3_asr backends in this version"
                    .to_string(),
            ));
        }
    }

    let extra_args = spec
        .extra_args
        .as_deref()
        .map(str::trim)
        .filter(|args| !args.is_empty())
        .map(str::to_string);
    let language = spec
        .language
        .as_deref()
        .map(str::trim)
        .filter(|lang| !lang.is_empty())
        .unwrap_or("my")
        .to_string();
    let total_size: u64 = spec.files.iter().map(|file| file.size_bytes).sum();
    Ok(ValidatedHfSelection {
        repo_id: repo_id.to_string(),
        revision: revision.to_string(),
        name: name.to_string(),
        extra_args,
        language,
        files: spec.files.clone(),
        main_path: main.path.clone(),
        main_sha: main.sha256.clone(),
        total_size,
    })
}

/// Register a model added from a Hugging Face repository as not installed.
///
/// The selected files are pinned to `spec.revision` in `hf_files`, the main
/// file's expected local path is recorded in `model_path`, the vocabulary
/// file's path (ONNX) in `vocab_path` and the projector file's path
/// (Qwen3-ASR) in `projector_path`. No download happens here; removing the
/// registration does not touch any files.
///
/// The Add custom model form mirrors these selection rules in
/// `src/hfRepoForm.ts` (`hfSelectionReason`); keep both in sync.
pub fn register_hf_download_model(
    db: &Database,
    spec: &HfDownloadModelSpec,
    models_dir: &Path,
) -> Result<ModelMetadata> {
    let validated = validate_hf_download_spec(spec)?;
    let id = format!("hf-{}", new_id());
    let model_dir = model_install_dir(models_dir, &id);
    let model_path = model_dir.join(&validated.main_path);
    let vocab_path = recorded_file_path(&model_dir, &validated.files, HfFileRole::Vocab);
    let projector_path = recorded_file_path(&model_dir, &validated.files, HfFileRole::Mmproj);

    let metadata = ModelMetadata {
        id,
        name: validated.name,
        language: validated.language,
        version: None,
        source_kind: ModelSourceKind::HfDownload,
        model_path: Some(model_path.to_string_lossy().to_string()),
        vocab_path,
        projector_path,
        extra_args: validated.extra_args,
        description: Some(format!(
            "Hugging Face repository `{}` pinned at revision {}.",
            validated.repo_id, validated.revision
        )),
        backend: Some(spec.backend),
        license: Some("User-provided (check upstream license)".to_string()),
        size_bytes: Some(validated.total_size),
        sha256: validated.main_sha,
        installed: false,
        created_at: now_ms(),
        hf_repo: Some(validated.repo_id),
        hf_revision: Some(validated.revision),
        hf_files: validated.files,
    };
    db.save_model(&metadata)?;
    Ok(metadata)
}

/// Remove an `hf_download` model registration and delete its app-owned folder.
///
/// Only `hf_download` models are accepted; local/user registrations use
/// [`remove_custom_model`] and never have their files deleted. The app-owned
/// folder must resolve inside `models_dir` and any existing recorded
/// `model_path` must live inside it; otherwise the row is kept.
pub fn remove_hf_download_model(db: &Database, model_id: &str, models_dir: &Path) -> Result<bool> {
    db.with_transaction(|conn| {
        let model = get_model_on(conn, model_id)?;
        if model.source_kind == ModelSourceKind::Catalog {
            return Err(CoreError::Model(format!(
                "`{model_id}` is a catalog model; only custom models can be removed"
            )));
        }
        if model.source_kind != ModelSourceKind::HfDownload {
            return Err(CoreError::Model(format!(
                "`{model_id}` is not a Hugging Face download model; use custom-model removal for local models"
            )));
        }
        let (target_dir, target_exists) = checked_app_owned_dir(&model, models_dir, "remove")?;
        remove_stale_model_generations(models_dir, &model_dir_name(model_id))?;
        if target_exists {
            std::fs::remove_dir_all(&target_dir).map_err(|err| {
                CoreError::Model(format!(
                    "failed to delete model files at `{}`: {err}",
                    target_dir.display()
                ))
            })?;
        }
        delete_model_on(conn, model_id)
    })
}
