//! Bring-your-own and custom model registration and removal.

use super::*;

/// User-supplied description of a custom (bring-your-own) model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomModelSpec {
    /// Display name shown in the engine picker.
    pub name: String,
    /// Execution backend.
    pub backend: ModelBackend,
    /// Where the weights live (local file, local directory or HF repo id).
    pub source_kind: ModelSourceKind,
    /// Local path or Hugging Face repo id (`owner/repo`).
    pub model_path: String,
    /// Optional vocabulary file (`vocab.json`, …).
    #[serde(default)]
    pub vocab_path: Option<String>,
    /// Optional multimodal projector file (mmproj GGUF) for Qwen3-ASR models.
    #[serde(default)]
    pub projector_path: Option<String>,
    /// Optional extra CLI arguments forwarded to the sidecar runtime.
    #[serde(default)]
    pub extra_args: Option<String>,
    /// Optional language code (defaults to `my`).
    #[serde(default)]
    pub language: Option<String>,
}

/// Register a user-supplied (bring-your-own) model.
///
/// For `LocalFile` and `LocalDir` the path must exist on disk; for `HfRepo`
/// the path is an `owner/repo` id resolved by the sidecar runtime when
/// transcribing. Custom models are marked installed immediately.
pub fn register_custom_model(db: &Database, spec: &CustomModelSpec) -> Result<ModelMetadata> {
    let name = spec.name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidConfig(
            "custom model name must not be empty".to_string(),
        ));
    }
    if spec.source_kind == ModelSourceKind::Catalog {
        return Err(CoreError::InvalidConfig(
            "custom models must use local_file, local_dir or hf_repo as their source kind"
                .to_string(),
        ));
    }
    if spec.source_kind == ModelSourceKind::HfDownload {
        return Err(CoreError::InvalidConfig(
            "hf_download models are added from a Hugging Face repository inspection"
                .to_string(),
        ));
    }

    let model_path = spec.model_path.trim();
    if model_path.is_empty() {
        return Err(CoreError::InvalidConfig(
            "custom model path must not be empty".to_string(),
        ));
    }

    let mut size_bytes = None;
    match spec.source_kind {
        ModelSourceKind::LocalFile => {
            let path = Path::new(model_path);
            if !path.is_file() {
                return Err(CoreError::Model(format!(
                    "local model file not found at `{model_path}`"
                )));
            }
            size_bytes = std::fs::metadata(path).ok().map(|meta| meta.len());
        }
        ModelSourceKind::LocalDir => {
            let path = Path::new(model_path);
            if !path.is_dir() {
                return Err(CoreError::Model(format!(
                    "local model directory not found at `{model_path}`"
                )));
            }
        }
        ModelSourceKind::HfRepo => {
            crate::hf_repo::validate_hf_repo_id(model_path)?;
        }
        ModelSourceKind::Catalog | ModelSourceKind::HfDownload => {}
    }

    let vocab_path = spec
        .vocab_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string);
    if let Some(vocab) = &vocab_path
        && spec.source_kind != ModelSourceKind::HfRepo
        && !Path::new(vocab).is_file()
    {
        return Err(CoreError::Model(format!(
            "vocabulary file not found at `{vocab}`"
        )));
    }
    let projector_path = spec
        .projector_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string);
    if spec.backend == ModelBackend::Qwen3Asr {
        if spec.source_kind != ModelSourceKind::LocalFile {
            return Err(CoreError::InvalidConfig(
                "Qwen3-ASR models need a local main GGUF file and a projector GGUF file"
                    .to_string(),
            ));
        }
        if !model_path.to_ascii_lowercase().ends_with(".gguf") {
            return Err(CoreError::InvalidConfig(
                "a Qwen3-ASR model needs a .gguf main file".to_string(),
            ));
        }
        let projector = projector_path.as_deref().ok_or_else(|| {
            CoreError::InvalidConfig(
                "Qwen3-ASR models need a projector GGUF file (mmproj)".to_string(),
            )
        })?;
        if !projector.to_ascii_lowercase().ends_with(".gguf") {
            return Err(CoreError::InvalidConfig(
                "a Qwen3-ASR projector must be a .gguf file".to_string(),
            ));
        }
        if !Path::new(projector).is_file() {
            return Err(CoreError::Model(format!(
                "projector file not found at `{projector}`"
            )));
        }
    } else if let Some(projector) = projector_path.as_deref()
        && spec.source_kind != ModelSourceKind::HfRepo
        && !Path::new(projector).is_file()
    {
        return Err(CoreError::Model(format!(
            "projector file not found at `{projector}`"
        )));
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

    let metadata = ModelMetadata {
        id: format!("custom-{}", new_id()),
        name: name.to_string(),
        language,
        version: None,
        source_kind: spec.source_kind,
        model_path: Some(model_path.to_string()),
        vocab_path,
        projector_path,
        extra_args,
        description: Some("User-registered local/hub model.".to_string()),
        backend: Some(spec.backend),
        license: Some("User-provided (check upstream license)".to_string()),
        size_bytes,
        sha256: None,
        installed: true,
        created_at: now_ms(),
        hf_repo: None,
        hf_revision: None,
        hf_files: Vec::new(),
    };

    db.save_model(&metadata)?;
    Ok(metadata)
}

/// Remove a user-registered custom model.
///
/// Catalog rows are refused (their upstream definitions are managed by
/// [`register_catalog`] and must never be deleted by custom-model removal).
/// This never deletes files; for `hf_download` models use
/// [`remove_hf_download_model`] so the app-owned folder is deleted too.
pub fn remove_custom_model(db: &Database, model_id: &str) -> Result<bool> {
    db.with_transaction(|conn| {
        let model = get_model_on(conn, model_id)?;
        if model.source_kind == ModelSourceKind::Catalog {
            return Err(CoreError::Model(format!(
                "`{model_id}` is a catalog model; only custom models can be removed"
            )));
        }
        if model.source_kind == ModelSourceKind::HfDownload {
            return Err(CoreError::InvalidConfig(format!(
                "`{model_id}` is a Hugging Face download model; use remove_hf_download_model to delete its app-owned files"
            )));
        }
        delete_model_on(conn, model_id)
    })
}
