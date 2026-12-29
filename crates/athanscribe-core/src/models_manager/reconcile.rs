//! Startup reconciliation of interrupted model generations and temp files.

use super::*;

/// Summary of model directories recovered or cleaned at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelReconciliation {
    pub staging_removed: usize,
    pub backups_removed: usize,
    pub backups_restored: usize,
    pub partial_removed: usize,
}

impl ModelReconciliation {
    /// Total directories cleaned or restored.
    pub fn changed(&self) -> usize {
        self.staging_removed
            + self.backups_removed
            + self.backups_restored
            + self.partial_removed
    }
}

/// Reconcile app-owned Hugging Face model folders left by an interrupted
/// update, re-pick or first download.
///
/// `.{slug}-update-*` staging folders are removed, and `.{slug}-old-*` backup
/// folders are compared against the database record's recorded files: a backup
/// is restored when the active folder no longer matches the recorded revision,
/// otherwise it is deleted. Active folders of models still marked not
/// installed are removed as uncommitted downloads. Nothing is executed; files
/// that fail verification are left untouched for a later re-download or
/// re-pick.
pub fn reconcile_model_generations(
    db: &Database,
    models_dir: &Path,
) -> Result<ModelReconciliation> {
    let mut report = ModelReconciliation::default();
    let entries = match std::fs::read_dir(models_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(err) => {
            return Err(CoreError::Model(format!(
                "failed to read models directory `{}`: {err}",
                models_dir.display()
            )));
        }
    };
    let entries: Vec<(String, PathBuf, bool)> = entries
        .map(|entry| -> Result<(String, PathBuf, bool)> {
            let entry = entry.map_err(|err| {
                CoreError::Model(format!(
                    "failed to read a models directory entry in `{}`: {err}",
                    models_dir.display()
                ))
            })?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).map_err(|err| {
                CoreError::Model(format!(
                    "failed to inspect model folder `{}`: {err}",
                    path.display()
                ))
            })?;
            let is_dir = metadata.is_dir() && !metadata.file_type().is_symlink();
            Ok((entry.file_name().to_string_lossy().to_string(), path, is_dir))
        })
        .collect::<Result<_>>()?;

    for model in db
        .list_models()?
        .into_iter()
        .filter(|model| model.source_kind == ModelSourceKind::HfDownload)
    {
        let slug = model_dir_name(&model.id);
        let update_prefix = format!(".{slug}-update-");
        let old_prefix = format!(".{slug}-old-");
        let mut backups = Vec::new();
        for (name, path, is_dir) in &entries {
            if !is_dir {
                continue;
            }
            if name.starts_with(&update_prefix) {
                std::fs::remove_dir_all(path).map_err(|err| {
                    CoreError::Model(format!(
                        "failed to remove stale model staging folder `{}`: {err}",
                        path.display()
                    ))
                })?;
                report.staging_removed += 1;
            } else if name.starts_with(&old_prefix) {
                backups.push(path.clone());
            }
        }
        let active_dir = model_install_dir(models_dir, &model.id);
        if !model.installed {
            match std::fs::symlink_metadata(&active_dir) {
                Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    std::fs::remove_dir_all(&active_dir).map_err(|err| {
                        CoreError::Model(format!(
                            "failed to remove partial model folder `{}`: {err}",
                            active_dir.display()
                        ))
                    })?;
                    report.partial_removed += 1;
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(CoreError::Model(format!(
                        "failed to inspect partial model folder `{}`: {err}",
                        active_dir.display()
                    )));
                }
            }
            for backup in &backups {
                std::fs::remove_dir_all(backup).map_err(|err| {
                    CoreError::Model(format!(
                        "failed to remove stale model backup folder `{}`: {err}",
                        backup.display()
                    ))
                })?;
                report.backups_removed += 1;
            }
            continue;
        }
        if backups.is_empty() {
            continue;
        }
        if generation_matches(&model, &active_dir, true) {
            for backup in &backups {
                std::fs::remove_dir_all(backup).map_err(|err| {
                    CoreError::Model(format!(
                        "failed to remove stale model backup folder `{}`: {err}",
                        backup.display()
                    ))
                })?;
                report.backups_removed += 1;
            }
            continue;
        }
        let mut restored = None;
        for backup in &backups {
            if generation_matches(&model, backup, true) {
                restored = Some(backup.clone());
                break;
            }
        }
        let Some(backup) = restored else {
            // Neither the active folder nor a backup matches the record; keep
            // the folders so the user can re-download or re-pick explicitly.
            continue;
        };
        if active_dir.exists() {
            std::fs::remove_dir_all(&active_dir).map_err(|err| {
                CoreError::Model(format!(
                    "failed to remove mismatched model folder `{}`: {err}",
                    active_dir.display()
                ))
            })?;
        }
        std::fs::rename(&backup, &active_dir).map_err(|err| {
            CoreError::Model(format!(
                "failed to restore model backup `{}`: {err}",
                backup.display()
            ))
        })?;
        report.backups_restored += 1;
        for other in &backups {
            if other == &backup || !other.exists() {
                continue;
            }
            std::fs::remove_dir_all(other).map_err(|err| {
                CoreError::Model(format!(
                    "failed to remove stale model backup folder `{}`: {err}",
                    other.display()
                ))
            })?;
            report.backups_removed += 1;
        }
    }
    Ok(report)
}

/// Whether every recorded file exists in `dir` with the recorded size and
/// (when `verify_sha` is set and a digest was recorded) SHA-256 digest.
fn generation_matches(metadata: &ModelMetadata, dir: &Path, verify_sha: bool) -> bool {
    if metadata.hf_files.is_empty() || !dir.is_dir() {
        return false;
    }
    for file in &metadata.hf_files {
        if validate_relative_path(&file.path).is_err() {
            return false;
        }
        let path = dir.join(&file.path);
        let Ok(info) = std::fs::metadata(&path) else {
            return false;
        };
        if !info.is_file() || info.len() != file.size_bytes {
            return false;
        }
        if verify_sha && let Some(expected) = file.sha256.as_deref().filter(|sha| !sha.is_empty()) {
            let Ok(actual) = sync_file_sha256(&path) else {
                return false;
            };
            if !expected.eq_ignore_ascii_case(&actual) {
                return false;
            }
        }
    }
    true
}

fn sync_file_sha256(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(digest_hex(hasher.finalize()))
}

/// Remove hidden staging/backup directories left by an interrupted update or
/// re-pick for the model folder `slug`.
pub(super) fn remove_stale_model_generations(models_dir: &Path, slug: &str) -> Result<()> {
    let entries = match std::fs::read_dir(models_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(CoreError::Model(format!(
                "failed to read models directory `{}`: {err}",
                models_dir.display()
            )));
        }
    };
    let update_prefix = format!(".{slug}-update-");
    let old_prefix = format!(".{slug}-old-");
    for entry in entries {
        let entry = entry.map_err(|err| {
            CoreError::Model(format!(
                "failed to read a models directory entry in `{}`: {err}",
                models_dir.display()
            ))
        })?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with(&update_prefix) || name.starts_with(&old_prefix)) {
            continue;
        }
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|err| {
            CoreError::Model(format!(
                "failed to inspect stale model folder `{}`: {err}",
                path.display()
            ))
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        std::fs::remove_dir_all(&path).map_err(|err| {
            CoreError::Model(format!(
                "failed to delete stale model folder `{}`: {err}",
                path.display()
            ))
        })?;
    }
    Ok(())
}
