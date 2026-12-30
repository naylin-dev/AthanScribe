//! Curated open-source Burmese ASR model catalog, multi-file streaming
//! downloader and bring-your-own (custom) model registration.
//!
//! # Catalog hygiene
//!
//! - Only entries verified against an upstream release are listed in the
//!   active catalog; unverified placeholder tiers are not shipped and never
//!   produce dead download links.
//! - `thura2/freococo-myanmar-asr-onnx` lists every file with exact size and
//!   SHA-256 (`freococo.onnx` 78,115,082 bytes, sha256 `07f445eb…a3c`;
//!   `vocab.json` 60,989 bytes, sha256 `5154e188…e8e`). It is the ONNX export
//!   of `freococo/myanmar_asr` (same weights) and runs natively without
//!   Python. The multi-file PyTorch reference is not catalogued because it
//!   needs Python sidecar packages.
//!
//! # License notes
//!
//! - `thura2/freococo-myanmar-asr-onnx` (ONNX export of `freococo/myanmar_asr`): Apache-2.0 (verified)
//! - `telegrammessenger/tinyasr-my` (TinyASR Burmese INT4 model with Silero VAD): Apache-2.0 (verified),
//!   trained primarily on YODAS v3 (CC BY 3.0); Silero VAD is MIT
//!
//! Licenses are recorded verbatim from upstream and surfaced in the Models
//! tab; re-verify them before redistribution or commercial use.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::asr::TINYASR_VAD_FILENAME;
use crate::audio::CancelToken;
use crate::db::{Database, delete_model_on, get_model_on, save_model_on};
use crate::error::{CoreError, Result};

use crate::models::{
    HfFileRole, HfModelFile, ModelBackend, ModelMetadata, ModelSourceKind, new_id, now_ms,
};

mod catalog;
mod custom;
mod download;
mod hf_download;
mod reconcile;
#[cfg(test)]
mod tests;

pub use catalog::{
    CatalogFile, CatalogFileRole, ModelCatalogEntry, catalog, find_model, register_catalog,
};
pub use custom::{CustomModelSpec, register_custom_model, remove_custom_model};
pub use download::{
    DownloadProgress, DownloadProgressCallback, DownloadedFile, InstalledModel, PinnedFile,
    UninstallOutcome, download_and_install, download_model, download_pinned_files,
    download_pinned_files_with_token, file_sha256, install_model_from_reader,
    mark_model_installed, uninstall_catalog_model,
};
pub use hf_download::{
    HfDownloadModelSpec, HfModelUpdateOutcome, HfModelUpdateState, check_hf_model_updates,
    download_hf_download_model, download_hf_download_model_at, register_hf_download_model,
    remove_hf_download_model, repick_hf_download_model, update_hf_download_model,
};
pub use reconcile::{ModelReconciliation, reconcile_model_generations};

use hf_download::verify_hf_download_files;

/// Compute the lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    digest_hex(hasher.finalize())
}

fn digest_hex(digest: impl AsRef<[u8]>) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn check_cancelled(cancel: Option<&CancelToken>) -> Result<()> {
    match cancel {
        Some(token) if token.is_cancelled() => Err(CoreError::Cancelled),
        _ => Ok(()),
    }
}

/// Directory name for an installed model under the models directory.
fn model_dir_name(model_id: &str) -> String {
    let slug: String = model_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "model".to_string()
    } else {
        trimmed.to_string()
    }
}

fn part_path_for(final_path: &Path) -> PathBuf {
    let mut part = final_path.as_os_str().to_os_string();
    part.push(".part");
    PathBuf::from(part)
}

/// Builds the final path plus a sibling `.part` path used during download.
fn validate_filename(filename: &str) -> Result<()> {
    if filename.is_empty() || filename.contains("..") || Path::new(filename).is_absolute() {
        return Err(CoreError::InvalidConfig(format!(
            "unsafe catalog file name `{filename}`"
        )));
    }
    Ok(())
}

/// Validate a file path relative to a model directory.
///
/// Rejects empty paths, absolute paths, empty or `.`/`..` segments and
/// backslashes so a downloaded file can never escape the target directory.
fn validate_relative_path(path: &str) -> Result<()> {
    let safe = !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && Path::new(path)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)));
    if !safe {
        return Err(CoreError::InvalidConfig(format!(
            "unsafe relative file path `{path}`"
        )));
    }
    Ok(())
}

/// Remove empty parent directories of `path` below `root`, deepest first.
async fn remove_empty_parents(path: &Path, root: &Path) {
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir == root || !dir.starts_with(root) {
            break;
        }
        if tokio::fs::remove_dir(dir).await.is_err() {
            break;
        }
        current = dir.parent();
    }
}

/// Validate that a model record is installed, its files exist, and (when a
/// digest is recorded) its SHA-256 still matches.
///
/// `HfRepo` models are resolved by the sidecar runtime from the Hugging Face
/// Hub/cache, so their `model_path` is an `owner/repo` id rather than a local
/// path and is not checked on disk. `HfDownload` models verify every recorded
/// file (existence, size and checksum).
pub async fn verify_installed_model(metadata: &ModelMetadata) -> Result<()> {
    if !metadata.installed {
        return Err(CoreError::Model(format!(
            "model `{}` is not installed yet; download or register it from the Models tab",
            metadata.name
        )));
    }
    let model_path = metadata
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| {
            CoreError::Model(format!(
                "model `{}` has no model path recorded; download or re-register it from the Models tab",
                metadata.name
            ))
        })?;

    if metadata.backend == Some(ModelBackend::Qwen3Asr) {
        let projector = metadata
            .projector_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .ok_or_else(|| {
                CoreError::Model(format!(
                    "model `{}` has no projector file recorded; register a projector (mmproj GGUF) for Qwen3-ASR",
                    metadata.name
                ))
            })?;
        if !Path::new(projector).is_file() {
            return Err(CoreError::Model(format!(
                "projector file for `{}` is missing at `{}`; re-register or restore the file",
                metadata.name, projector
            )));
        }
    }

    if metadata.backend == Some(ModelBackend::TinyAsr) {
        let vad_path = Path::new(model_path)
            .parent()
            .map(|dir| dir.join(TINYASR_VAD_FILENAME))
            .unwrap_or_else(|| PathBuf::from(TINYASR_VAD_FILENAME));
        if !vad_path.is_file() {
            return Err(CoreError::Model(format!(
                "Silero VAD file for `{}` is missing at `{}`; download or restore the file",
                metadata.name,
                vad_path.display()
            )));
        }
    }

    match metadata.source_kind {
        ModelSourceKind::HfRepo => {
            // Resolved by the runtime (Hugging Face Hub or local cache).
            return Ok(());
        }
        ModelSourceKind::LocalFile => {
            let path = Path::new(model_path);
            if !path.is_file() {
                return Err(CoreError::Model(format!(
                    "local model file for `{}` is missing at `{}`; re-register or restore the file",
                    metadata.name,
                    path.display()
                )));
            }
        }
        ModelSourceKind::LocalDir => {
            let path = Path::new(model_path);
            if !path.is_dir() {
                return Err(CoreError::Model(format!(
                    "local model directory for `{}` is missing at `{}`; re-register or restore the folder",
                    metadata.name,
                    path.display()
                )));
            }
        }
        ModelSourceKind::HfDownload => {
            verify_hf_download_files(metadata, model_path).await?;
            return Ok(());
        }
        ModelSourceKind::Catalog => {
            let path = Path::new(model_path);
            if !path.exists() {
                return Err(CoreError::Model(format!(
                    "model file for `{}` is missing at `{}`; download it again from the Models tab",
                    metadata.name,
                    path.display()
                )));
            }
        }
    }

    if let Some(vocab_path) = metadata
        .vocab_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        && !Path::new(vocab_path).is_file()
    {
        return Err(CoreError::Model(format!(
            "vocabulary file for `{}` is missing at `{}`; download or re-register the model",
            metadata.name, vocab_path
        )));
    }

    if let Some(expected) = metadata.sha256.as_deref().filter(|sha| !sha.is_empty()) {
        let path = Path::new(model_path);
        if path.is_file() {
            let actual = file_sha256(path).await?;
            if !expected.eq_ignore_ascii_case(&actual) {
                return Err(CoreError::ChecksumMismatch {
                    expected: expected.to_string(),
                    actual,
                });
            }
        }
    }
    Ok(())
}

/// Install directory of a catalog model under `models_dir`.
pub fn model_install_dir(models_dir: &Path, model_id: &str) -> PathBuf {
    models_dir.join(model_dir_name(model_id))
}

/// Best-effort recursive size of regular files under `path`, in bytes.
///
/// Symlinks are not followed and unreadable entries are skipped.
pub fn directory_size_bytes(path: &Path) -> u64 {
    fn walk(path: &Path, total: &mut u64) {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return;
        };
        if metadata.file_type().is_symlink() {
            return;
        }
        if metadata.is_file() {
            *total = total.saturating_add(metadata.len());
            return;
        }
        if metadata.is_dir() {
            let Ok(entries) = std::fs::read_dir(path) else {
                return;
            };
            for entry in entries.flatten() {
                walk(&entry.path(), total);
            }
        }
    }
    let mut total = 0u64;
    walk(path, &mut total);
    total
}

/// Resolve and validate the app-owned install folder of a model under
/// `models_dir`: it must be a real directory inside `models_dir` (not a
/// symlink) and any existing recorded `model_path` must live inside it.
fn checked_app_owned_dir(
    model: &ModelMetadata,
    models_dir: &Path,
    action: &str,
) -> Result<(PathBuf, bool)> {
    let target_dir = model_install_dir(models_dir, &model.id);
    let target_meta = std::fs::symlink_metadata(&target_dir).ok();

    if let Some(meta) = &target_meta {
        if meta.file_type().is_symlink() {
            return Err(CoreError::Model(format!(
                "refusing to {action} `{}` because it is a symbolic link",
                target_dir.display()
            )));
        }
        let canonical_models = std::fs::canonicalize(models_dir).map_err(|err| {
            CoreError::Model(format!(
                "could not resolve models directory `{}`: {err}",
                models_dir.display()
            ))
        })?;
        let canonical_target = std::fs::canonicalize(&target_dir).map_err(|err| {
            CoreError::Model(format!(
                "could not resolve model directory `{}`: {err}",
                target_dir.display()
            ))
        })?;
        if canonical_target == canonical_models
            || !canonical_target.starts_with(&canonical_models)
        {
            return Err(CoreError::Model(format!(
                "refusing to {action} `{}` because it resolves outside the models directory `{}`",
                canonical_target.display(),
                canonical_models.display()
            )));
        }
    }

    if let Some(recorded) = model
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        let recorded_path = Path::new(recorded);
        if recorded_path.exists() {
            let canonical_recorded = std::fs::canonicalize(recorded_path).map_err(|err| {
                CoreError::Model(format!(
                    "could not resolve recorded model path `{}`: {err}",
                    recorded_path.display()
                ))
            })?;
            let canonical_target = match std::fs::canonicalize(&target_dir) {
                Ok(target) => target,
                Err(_) => {
                    return Err(CoreError::Model(format!(
                        "refusing to {action} `{}`: recorded model path `{}` exists but the expected install folder `{}` is missing",
                        model.name,
                        recorded_path.display(),
                        target_dir.display()
                    )));
                }
            };
            if !canonical_recorded.starts_with(&canonical_target) {
                return Err(CoreError::Model(format!(
                    "refusing to {action} `{}`: recorded model path `{}` is outside the expected install folder `{}`",
                    model.name,
                    recorded_path.display(),
                    target_dir.display()
                )));
            }
        }
    }

    Ok((target_dir, target_meta.is_some()))
}

/// Split an `extra_args` string into arguments, honouring single/double quotes
/// and backslash escapes (for example `--beam 5 --hotwords 'my words'`).
pub fn parse_extra_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_token = false;
    let mut chars = input.chars();

    while let Some(c) = chars.next() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
                has_token = true;
            }
            '"' if !in_single => {
                in_double = !in_double;
                has_token = true;
            }
            '\\' if !in_single => {
                if let Some(next) = chars.next() {
                    current.push(next);
                    has_token = true;
                }
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(current);
    }
    args
}
