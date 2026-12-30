//! Curated model catalog definitions and startup registration.

use super::*;

/// Role of a file inside a catalog model entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogFileRole {
    /// Primary model weights (for example `.onnx`, `.gguf`, `.safetensors`).
    Weights,
    /// Vocabulary/tokenizer file (for example `vocab.json`).
    Vocab,
    /// Supporting file required by the runtime (configs, scripts).
    Support,
}

/// One downloadable file of a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogFile {
    pub filename: String,
    pub download_url: String,
    pub size_bytes: u64,
    /// Verified SHA-256 when upstream publishes one; `None` otherwise.
    pub sha256: Option<String>,
    pub role: CatalogFileRole,
}

/// One model in the curated catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    /// Stable id stored in the `models` table.
    pub model_id: String,
    /// Human-readable name for the model picker.
    pub display_name: String,
    /// Backend that executes the weights.
    pub backend: ModelBackend,
    /// License of the model weights.
    pub license: String,
    /// Total download size in bytes (sum of `files`).
    pub size_bytes: u64,
    /// Verified SHA-256 of the primary weights file, when upstream publishes it.
    pub sha256: Option<String>,
    /// Upstream repository/page URL for the entry.
    pub download_url: String,
    /// File name of the primary weights file.
    pub filename: String,
    /// File name of the vocabulary file, when the entry ships one.
    pub vocab_filename: Option<String>,
    /// All files fetched for this entry.
    pub files: Vec<CatalogFile>,
    /// Target language code.
    pub language: String,
    /// Short description for the UI.
    pub description: String,
    /// Extra behavior notes (decoding, chunk constraints, runtime setup).
    pub notes: Option<String>,
}

impl ModelCatalogEntry {
    /// The primary weights file, if the entry defines one.
    pub fn primary_file(&self) -> Option<&CatalogFile> {
        self.files
            .iter()
            .find(|file| file.role == CatalogFileRole::Weights)
    }

    /// The vocabulary file, if the entry defines one.
    pub fn vocab_file(&self) -> Option<&CatalogFile> {
        self.files
            .iter()
            .find(|file| file.role == CatalogFileRole::Vocab)
    }
}

static CATALOG: LazyLock<Vec<ModelCatalogEntry>> = LazyLock::new(|| {
    vec![
        ModelCatalogEntry {
            model_id: "thura2/freococo-myanmar-asr-onnx".to_string(),
            display_name: "Freococo Myanmar ASR (ONNX, verified)".to_string(),
            backend: ModelBackend::Onnx,
            license: "Apache-2.0".to_string(),
            size_bytes: 78_176_071,
            sha256: Some("07f445eb6fd7b558e3d59accd8bdbd579f4af13ef15cd2efb8d271eca0209a3c".to_string()),
            download_url: "https://huggingface.co/thura2/freococo-myanmar-asr-onnx".to_string(),
            filename: "freococo.onnx".to_string(),
            vocab_filename: Some("vocab.json".to_string()),
            files: vec![
                CatalogFile {
                    filename: "freococo.onnx".to_string(),
                    download_url: "https://huggingface.co/thura2/freococo-myanmar-asr-onnx/resolve/main/freococo.onnx".to_string(),
                    size_bytes: 78_115_082,
                    sha256: Some("07f445eb6fd7b558e3d59accd8bdbd579f4af13ef15cd2efb8d271eca0209a3c".to_string()),
                    role: CatalogFileRole::Weights,
                },
                CatalogFile {
                    filename: "vocab.json".to_string(),
                    download_url: "https://huggingface.co/thura2/freococo-myanmar-asr-onnx/resolve/main/vocab.json".to_string(),
                    size_bytes: 60_989,
                    sha256: Some("5154e188dec1e665f0d6411f003ba91bbdf62757f45c5188f39d018e058a4e8e".to_string()),
                    role: CatalogFileRole::Vocab,
                },
            ],
            language: "my".to_string(),
            description: "Verified ONNX export of freococo/myanmar_asr: 23.8M-parameter Conformer CTC model with a 2,566-token Burmese syllable vocabulary (Apache-2.0). Runs natively in-process via ONNX Runtime (no Python needed).".to_string(),
            notes: Some("Greedy CTC syllable output: the ONNX graph takes 16 kHz mono float32 samples in -1..1 as [1, samples] (log-mel front end is inside the graph) and emits per-frame syllable ids. Decode by collapsing repeated ids, dropping blank id 0, then looking each id up in vocab.json. Clips shorter than 0.5 s produce an empty transcript, so keep chunk lengths at >= 0.5 s (the default 60 s chunks with 2 s overlap are fine).".to_string()),
        },
        ModelCatalogEntry {
            model_id: "freococo/myanmar_asr".to_string(),
            display_name: "Freococo Myanmar ASR (PyTorch reference, sidecar)".to_string(),
            backend: ModelBackend::CustomSidecar,
            license: "Apache-2.0".to_string(),
            size_bytes: 95_140_016,
            sha256: None,
            download_url: "https://huggingface.co/freococo/myanmar_asr".to_string(),
            filename: "model.safetensors".to_string(),
            vocab_filename: Some("vocab.json".to_string()),
            files: vec![
                CatalogFile {
                    filename: "model.safetensors".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/model.safetensors".to_string(),
                    size_bytes: 95_056_552,
                    sha256: None,
                    role: CatalogFileRole::Weights,
                },
                CatalogFile {
                    filename: "config.json".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/config.json".to_string(),
                    size_bytes: 547,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
                CatalogFile {
                    filename: "preprocessor_config.json".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/preprocessor_config.json".to_string(),
                    size_bytes: 264,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
                CatalogFile {
                    filename: "cmvn.json".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/cmvn.json".to_string(),
                    size_bytes: 3_845,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
                CatalogFile {
                    filename: "vocab.json".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/vocab.json".to_string(),
                    size_bytes: 60_989,
                    sha256: None,
                    role: CatalogFileRole::Vocab,
                },
                CatalogFile {
                    filename: "model.py".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/model.py".to_string(),
                    size_bytes: 12_006,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
                CatalogFile {
                    filename: "transcribe.py".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/transcribe.py".to_string(),
                    size_bytes: 5_741,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
                CatalogFile {
                    filename: "requirements.txt".to_string(),
                    download_url: "https://huggingface.co/freococo/myanmar_asr/resolve/main/requirements.txt".to_string(),
                    size_bytes: 72,
                    sha256: None,
                    role: CatalogFileRole::Support,
                },
            ],
            language: "my".to_string(),
            description: "Multi-file PyTorch reference entry for freococo/myanmar_asr: 23.8M-parameter Conformer CTC trained from scratch on 1.66M Burmese utterances (Apache-2.0, 9.42% held-out SER). Ships weights, configs, vocab and the upstream transcribe.py/model.py; the bundled Python sidecar runs them with PyTorch (torch, torchaudio, numpy, safetensors).".to_string(),
            notes: Some("Reference/sidecar entry: upstream publishes no single-file SHA-256, so per-file checksums are omitted (not fabricated) and verified at install time. The bundled sidecar's custom_sidecar backend loads the model folder's transcribe.py/model.py on CPU, so install its requirements first (pip install -r requirements.txt, or pip install torch torchaudio numpy safetensors). ATHANSCRIBE_SIDECAR_SCRIPT still overrides it with a custom script. A larger training checkpoint (checkpoints/best_ser.pt, 285,607,057 bytes) is not included in this file list.".to_string()),
        },
    ]
});

/// The curated model catalog.
pub fn catalog() -> &'static [ModelCatalogEntry] {
    &CATALOG
}

/// Look up a catalog entry by `model_id`.
pub fn find_model(model_id: &str) -> Option<&'static ModelCatalogEntry> {
    CATALOG.iter().find(|entry| entry.model_id == model_id)
}

/// Insert or refresh all catalog models in the SQLite `models` table.
///
/// Existing install state (`installed`, `model_path`, `vocab_path`) is preserved.
/// Stale uninstalled `catalog` rows that are no longer in [`catalog`] (for
/// example placeholder tiers removed in a later version) are deleted so
/// upgraded databases do not keep dead download rows.
pub fn register_catalog(db: &Database) -> Result<()> {
    // One transaction so the catalog is never half-registered and the write
    // waits for any concurrent background writer instead of failing busy.
    db.with_transaction(|conn| {
        for entry in catalog() {
            let sha256 = entry
                .sha256
                .clone()
                .or_else(|| entry.primary_file().and_then(|file| file.sha256.clone()));
            let description = match &entry.notes {
                Some(notes) => format!("{} {}", entry.description, notes),
                None => entry.description.clone(),
            };
            conn.execute(
                "INSERT INTO models
                    (id, name, language, version, path, description, backend, license, size_bytes, sha256,
                     installed, created_at, source_kind, model_path, vocab_path, extra_args)
                 VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7, ?8, 0, ?9, 'catalog', NULL, NULL, NULL)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    language = excluded.language,
                    description = excluded.description,
                    backend = excluded.backend,
                    license = excluded.license,
                    size_bytes = excluded.size_bytes,
                    sha256 = COALESCE(models.sha256, excluded.sha256)",
                params![
                    entry.model_id,
                    entry.display_name,
                    entry.language,
                    description,
                    entry.backend.as_str(),
                    entry.license,
                    entry.size_bytes as i64,
                    sha256,
                    now_ms(),
                ],
            )?;
        }
        // Remove stale uninstalled catalog rows no longer present in the
        // curated catalog; installed rows and non-catalog models are kept.
        let id_placeholders = vec!["?"; catalog().len()].join(", ");
        conn.execute(
            &format!(
                "DELETE FROM models
                 WHERE source_kind = 'catalog' AND installed = 0 AND id NOT IN ({id_placeholders})"
            ),
            rusqlite::params_from_iter(catalog().iter().map(|entry| entry.model_id.as_str())),
        )?;
        Ok(())
    })
}
