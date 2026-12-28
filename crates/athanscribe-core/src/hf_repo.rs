//! Hugging Face repository inspection for the Add custom model flow.
//!
//! Reads the public Hugging Face API to list a repository's files at its
//! current default-branch revision, probes GGUF headers for
//! `general.architecture` and classifies every file into what this version can
//! run (whisper.cpp GGUF single files, Qwen3-ASR GGUF plus mmproj pairs, and
//! ONNX plus vocab pairs) or a clear disabled reason. `HF_TOKEN`, when set, is
//! sent as a bearer token for API and file requests; it is never logged or
//! included in errors.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::models::{HfFileRole, ModelBackend};

/// Public Hugging Face endpoint base used for API and file requests.
pub const HF_HUB_BASE_URL: &str = "https://huggingface.co";
/// Maximum bytes read by a GGUF architecture range probe.
const GGUF_HEADER_PROBE_BYTES: usize = 64 * 1024;
/// Inclusive range end for the GGUF architecture probe.
const GGUF_PROBE_RANGE_END: usize = GGUF_HEADER_PROBE_BYTES - 1;
/// Connection timeout for Hugging Face metadata requests.
const HF_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Total request timeout for Hugging Face metadata requests.
const HF_METADATA_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum tree pages followed for one revision.
const HF_TREE_MAX_PAGES: usize = 100;
/// Disabled reason for Qwen3-ASR main files when no projector is in the repo.
const QWEN3_NO_PROJECTOR_REASON: &str =
    "Qwen3-ASR needs an mmproj projector GGUF file in the repository";

/// One file in an inspected Hugging Face repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfRepoFile {
    /// Repository-relative path.
    pub path: String,
    /// File size in bytes as reported by the repository API.
    pub size_bytes: u64,
    /// LFS SHA-256 digest when upstream publishes one.
    pub sha256: Option<String>,
    /// Role guessed for this file.
    pub role: HfFileRole,
    /// Backend this file is compatible with, when known.
    pub backend: Option<ModelBackend>,
    /// Whether this version can download and run the file.
    pub enabled: bool,
    /// Short reason the file is disabled; `None` when enabled.
    pub disabled_reason: Option<String>,
}

/// Suggested model details derived from an inspected repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfRepoSuggestions {
    /// Suggested display name (the repository name part).
    pub name: String,
    /// Suggested target language code.
    pub language: String,
    /// Suggested backend, when the repository has a usable file.
    pub backend: Option<ModelBackend>,
    /// Suggested main weights file.
    pub main_file: Option<String>,
    /// Suggested multimodal projector file (Qwen3-ASR, when present).
    pub mmproj_file: Option<String>,
    /// Suggested vocabulary file (single `vocab*.json` pair).
    pub vocab_file: Option<String>,
    /// Short explanation when no file can run yet.
    pub reason: Option<String>,
}

/// Result of inspecting one Hugging Face repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HfRepoInspection {
    pub repo_id: String,
    /// Default-branch commit sha pinned at inspection time.
    pub revision_sha: String,
    /// Every file in the repository with its role and enabled/disabled state.
    pub files: Vec<HfRepoFile>,
    pub suggestions: HfRepoSuggestions,
}

#[derive(Debug, Deserialize)]
struct HfModelInfo {
    sha: Option<String>,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    gated: Option<serde_json::Value>,
    #[serde(default)]
    siblings: Vec<HfSibling>,
}

#[derive(Debug, Deserialize)]
struct HfSibling {
    rfilename: String,
}

#[derive(Debug, Deserialize)]
struct HfTreeEntry {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    path: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    lfs: Option<HfLfsInfo>,
}

#[derive(Debug, Deserialize)]
struct HfLfsInfo {
    #[serde(default)]
    oid: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

/// One file at a specific repository revision, from the public tree API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HfRevisionFile {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

/// Validate a Hugging Face repository id (`owner/repo`).
pub(crate) fn validate_hf_repo_id(repo_id: &str) -> Result<()> {
    let parts: Vec<&str> = repo_id.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| part.is_empty())
        || repo_id.contains(char::is_whitespace)
    {
        return Err(CoreError::InvalidConfig(format!(
            "Hugging Face repo id must look like `owner/repo`, got `{repo_id}`"
        )));
    }
    Ok(())
}

fn clean_token(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn hf_token_from_env() -> Option<String> {
    std::env::var("HF_TOKEN").ok().and_then(clean_token)
}

/// Inspect a Hugging Face repository using the public API.
///
/// `HF_TOKEN` is sent as a bearer token when set.
pub async fn inspect_hf_repo(repo_id: &str) -> Result<HfRepoInspection> {
    inspect_hf_repo_with_base(repo_id, HF_HUB_BASE_URL).await
}

async fn inspect_hf_repo_with_base(repo_id: &str, base_url: &str) -> Result<HfRepoInspection> {
    let token = hf_token_from_env();
    inspect_hf_repo_at(repo_id, base_url, token.as_deref()).await
}

fn is_gated_flag(value: Option<&serde_json::Value>) -> bool {
    match value {
        Some(serde_json::Value::Bool(flag)) => *flag,
        Some(serde_json::Value::String(text)) => {
            let text = text.trim();
            !text.is_empty() && !text.eq_ignore_ascii_case("false")
        }
        Some(serde_json::Value::Null) | None => false,
        Some(_) => true,
    }
}

fn build_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(HF_CONNECT_TIMEOUT)
        .timeout(HF_METADATA_TIMEOUT)
        .build()
        .map_err(|err| CoreError::Network(format!("could not create HTTP client: {err}")))
}

async fn fetch_model_info(
    client: &reqwest::Client,
    base: &str,
    repo_id: &str,
    token: Option<&str>,
) -> Result<HfModelInfo> {
    let info_url = format!("{base}/api/models/{}", encode_path(repo_id));
    get_hf_json::<HfModelInfo>(client, &info_url, repo_id, token).await
}

fn check_model_access(repo_id: &str, info: &HfModelInfo, token: Option<&str>) -> Result<()> {
    if token.is_none() && (info.private || is_gated_flag(info.gated.as_ref())) {
        return Err(CoreError::Network(format!(
            "Hugging Face repository `{repo_id}` is gated or private; set HF_TOKEN to a Hugging Face access token with access"
        )));
    }
    Ok(())
}

fn revision_sha_from_info(repo_id: &str, info: &HfModelInfo) -> Result<String> {
    info.sha
        .as_deref()
        .map(str::trim)
        .filter(|sha| !sha.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            CoreError::Network(format!(
                "Hugging Face did not report a revision for `{repo_id}`"
            ))
        })
}

async fn fetch_repo_tree_files(
    client: &reqwest::Client,
    base: &str,
    repo_id: &str,
    revision: &str,
    token: Option<&str>,
) -> Result<Vec<HfRevisionFile>> {
    let mut url = format!(
        "{base}/api/models/{}/tree/{}?recursive=true",
        encode_path(repo_id),
        encode_path(revision)
    );
    let mut visited = HashSet::new();
    let mut tree: Vec<HfTreeEntry> = Vec::new();
    loop {
        if visited.len() >= HF_TREE_MAX_PAGES || !visited.insert(url.clone()) {
            return Err(CoreError::Network(format!(
                "Hugging Face tree pagination for `{repo_id}` did not end within {HF_TREE_MAX_PAGES} pages"
            )));
        }
        let (page, link) =
            get_hf_json_with_link::<Vec<HfTreeEntry>>(client, &url, repo_id, token).await?;
        tree.extend(page);
        let Some(next) = link.as_deref().and_then(parse_next_link) else {
            break;
        };
        let current = reqwest::Url::parse(&url).map_err(|err| {
            CoreError::Network(format!("invalid Hugging Face tree URL `{url}`: {err}"))
        })?;
        let next_url = current.join(&next).map_err(|err| {
            CoreError::Network(format!(
                "invalid Hugging Face tree next-page URL `{next}`: {err}"
            ))
        })?;
        url = next_url.to_string();
    }
    let mut files: Vec<HfRevisionFile> = Vec::new();
    for entry in tree {
        if let Some(kind) = entry.kind.as_deref()
            && kind != "file"
        {
            continue;
        }
        let sha256 = entry
            .lfs
            .as_ref()
            .and_then(|lfs| lfs.oid.as_deref())
            .filter(|oid| is_sha256_hex(oid))
            .map(str::to_ascii_lowercase);
        let size_bytes = entry
            .lfs
            .as_ref()
            .and_then(|lfs| lfs.size)
            .or(entry.size)
            .unwrap_or(0);
        files.push(HfRevisionFile {
            path: entry.path,
            size_bytes,
            sha256,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// Extract the `rel="next"` target from a Hugging Face `Link` header.
fn parse_next_link(header: &str) -> Option<String> {
    for segment in header.split(',') {
        let lower = segment.to_ascii_lowercase();
        if !(lower.contains("rel=\"next\"") || lower.contains("rel=next")) {
            continue;
        }
        let start = segment.find('<')?;
        let rest = &segment[start + 1..];
        let end = rest.find('>')?;
        return Some(rest[..end].trim().to_string());
    }
    None
}

/// Fetch the current default-branch HEAD commit sha of a repository.
pub(crate) async fn fetch_repo_head_sha(
    base_url: &str,
    repo_id: &str,
    token: Option<&str>,
) -> Result<String> {
    let repo_id = repo_id.trim();
    validate_hf_repo_id(repo_id)?;
    let client = build_http_client()?;
    let base = base_url.trim_end_matches('/');
    let info = fetch_model_info(&client, base, repo_id, token).await?;
    check_model_access(repo_id, &info, token)?;
    revision_sha_from_info(repo_id, &info)
}

/// Fetch every file of a repository at an explicit revision.
pub(crate) async fn fetch_repo_revision_files(
    base_url: &str,
    repo_id: &str,
    revision: &str,
    token: Option<&str>,
) -> Result<Vec<HfRevisionFile>> {
    let repo_id = repo_id.trim();
    validate_hf_repo_id(repo_id)?;
    let revision = revision.trim();
    if revision.is_empty() {
        return Err(CoreError::InvalidConfig(
            "Hugging Face revision must not be empty".to_string(),
        ));
    }
    let client = build_http_client()?;
    let base = base_url.trim_end_matches('/');
    fetch_repo_tree_files(&client, base, repo_id, revision, token).await
}

async fn inspect_hf_repo_at(
    repo_id: &str,
    base_url: &str,
    token: Option<&str>,
) -> Result<HfRepoInspection> {
    let repo_id = repo_id.trim();
    validate_hf_repo_id(repo_id)?;
    let client = build_http_client()?;
    let base = base_url.trim_end_matches('/');

    let info = fetch_model_info(&client, base, repo_id, token).await?;
    check_model_access(repo_id, &info, token)?;
    let revision_sha = revision_sha_from_info(repo_id, &info)?;

    let mut raw_files = fetch_repo_tree_files(&client, base, repo_id, &revision_sha, token).await?;
    for sibling in info.siblings {
        if !raw_files.iter().any(|file| file.path == sibling.rfilename) {
            raw_files.push(HfRevisionFile {
                path: sibling.rfilename,
                size_bytes: 0,
                sha256: None,
            });
        }
    }
    raw_files.sort_by(|left, right| left.path.cmp(&right.path));

    let mut architectures: HashMap<String, Option<String>> = HashMap::new();
    for file in &raw_files {
        if is_gguf(&file.path) && !is_mmproj(&file.path) && !is_split_gguf_shard(&file.path) {
            let architecture =
                probe_gguf_architecture(&client, base, repo_id, &revision_sha, &file.path, token)
                    .await?;
            architectures.insert(file.path.clone(), architecture);
        }
    }

    let has_qwen3_main = architectures
        .values()
        .flatten()
        .any(|architecture| is_qwen3_architecture(architecture));
    let has_whisper_main = architectures
        .values()
        .flatten()
        .any(|architecture| is_whisper_architecture(architecture));
    let has_mmproj = raw_files
        .iter()
        .any(|file| is_mmproj(&file.path) && !is_split_gguf_shard(&file.path));
    let has_split_shards = raw_files.iter().any(|file| is_split_gguf_shard(&file.path));

    let onnx_paths: Vec<&str> = raw_files
        .iter()
        .filter(|file| is_onnx(&file.path))
        .map(|file| file.path.as_str())
        .collect();
    let vocab_paths: Vec<&str> = raw_files
        .iter()
        .filter(|file| is_vocab_file(&file.path))
        .map(|file| file.path.as_str())
        .collect();
    let onnx_count = onnx_paths.len();
    let vocab_count = vocab_paths.len();
    let whisper_onnx_folder = onnx_paths
        .iter()
        .any(|path| is_whisper_onnx_export_file(path));
    let single_onnx_candidate = onnx_count == 1 && !whisper_onnx_folder;

    let mut files: Vec<HfRepoFile> = Vec::with_capacity(raw_files.len());
    for raw in raw_files {
        let (role, enabled, disabled_reason) = classify_file(
            &raw.path,
            &architectures,
            &ClassifyRules {
                has_qwen3_main,
                has_whisper_main,
                has_mmproj,
                has_split_shards,
                onnx_count,
                whisper_onnx_folder,
                single_onnx_candidate,
                vocab_count,
            },
        );
        files.push(HfRepoFile {
            path: raw.path.clone(),
            size_bytes: raw.size_bytes,
            sha256: raw.sha256,
            role,
            backend: compatible_backend(&raw.path, role, &architectures),
            enabled,
            disabled_reason,
        });
    }

    let enabled_qwen_ggufs = enabled_gguf_mains(&files, &architectures, is_qwen3_architecture);
    let enabled_whisper_ggufs = enabled_gguf_mains(&files, &architectures, is_whisper_architecture);
    let enabled_onnx: Vec<&HfRepoFile> = files
        .iter()
        .filter(|file| file.enabled && file.role == HfFileRole::Main && is_onnx(&file.path))
        .collect();
    let enabled_vocabs: Vec<&HfRepoFile> = files
        .iter()
        .filter(|file| file.enabled && file.role == HfFileRole::Vocab)
        .collect();
    let enabled_mmprojs: Vec<&HfRepoFile> = files
        .iter()
        .filter(|file| file.enabled && file.role == HfFileRole::Mmproj)
        .collect();

    let name = repo_id
        .split_once('/')
        .map(|(_, name)| name)
        .unwrap_or(repo_id)
        .to_string();
    let (backend, main_file, vocab_file, reason) = if !enabled_qwen_ggufs.is_empty() {
        (
            Some(ModelBackend::Qwen3Asr),
            preferred_gguf(&enabled_qwen_ggufs),
            None,
            Some("Qwen3-ASR GGUF model with projector (llama.cpp)".to_string()),
        )
    } else if !enabled_whisper_ggufs.is_empty() {
        (
            Some(ModelBackend::Gguf),
            preferred_gguf(&enabled_whisper_ggufs),
            None,
            Some("whisper.cpp GGUF model".to_string()),
        )
    } else if let Some(onnx) = enabled_onnx.first() {
        let vocab_file = if vocab_count == 1 {
            enabled_vocabs.first().map(|file| file.path.clone())
        } else {
            None
        };
        (
            Some(ModelBackend::Onnx),
            Some(onnx.path.clone()),
            vocab_file,
            Some("ONNX CTC model with vocab.json".to_string()),
        )
    } else if has_qwen3_main {
        (
            None,
            None,
            None,
            Some(QWEN3_NO_PROJECTOR_REASON.to_string()),
        )
    } else if has_split_shards {
        (
            None,
            None,
            None,
            Some(
                "Split GGUF shards are not supported yet; this repository only has split shards"
                    .to_string(),
            ),
        )
    } else {
        (
            None,
            None,
            None,
            Some("No files in this repository can run with this version yet".to_string()),
        )
    };
    let mmproj_file = if !enabled_qwen_ggufs.is_empty() {
        preferred_mmproj(&enabled_mmprojs)
    } else {
        None
    };

    Ok(HfRepoInspection {
        repo_id: repo_id.to_string(),
        revision_sha,
        files,
        suggestions: HfRepoSuggestions {
            name,
            language: "my".to_string(),
            backend,
            main_file,
            mmproj_file,
            vocab_file,
            reason,
        },
    })
}

async fn get_hf_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    repo_id: &str,
    token: Option<&str>,
) -> Result<T> {
    get_hf_json_with_link(client, url, repo_id, token)
        .await
        .map(|(value, _link)| value)
}

async fn get_hf_json_with_link<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    repo_id: &str,
    token: Option<&str>,
) -> Result<(T, Option<String>)> {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(|err| {
        CoreError::Network(format!(
            "could not reach Hugging Face while inspecting `{repo_id}`: {err}"
        ))
    })?;
    if !response.status().is_success() {
        return Err(hf_status_error(response.status(), repo_id, token.is_some()));
    }
    let link = response
        .headers()
        .get(reqwest::header::LINK)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.bytes().await.map_err(|err| {
        CoreError::Network(format!(
            "could not read the Hugging Face response for `{repo_id}`: {err}"
        ))
    })?;
    let parsed = serde_json::from_slice(&bytes).map_err(|err| {
        CoreError::Network(format!(
            "could not parse the Hugging Face response for `{repo_id}`: {err}"
        ))
    })?;
    Ok((parsed, link))
}

fn hf_status_error(status: reqwest::StatusCode, repo_id: &str, has_token: bool) -> CoreError {
    match status.as_u16() {
        404 => CoreError::Network(format!(
            "Hugging Face repository `{repo_id}` was not found; check the owner/repo id"
        )),
        401 | 403 => {
            if has_token {
                CoreError::Network(format!(
                    "Hugging Face denied access to `{repo_id}`; check that HF_TOKEN has access to this repository"
                ))
            } else {
                CoreError::Network(format!(
                    "Hugging Face repository `{repo_id}` is gated or private; set HF_TOKEN to a Hugging Face access token with access"
                ))
            }
        }
        429 => CoreError::Network(format!(
            "Hugging Face rate limit reached while inspecting `{repo_id}`; try again later"
        )),
        code => CoreError::Network(format!(
            "Hugging Face request for `{repo_id}` failed with HTTP {code}"
        )),
    }
}

async fn probe_gguf_architecture(
    client: &reqwest::Client,
    base_url: &str,
    repo_id: &str,
    revision: &str,
    path: &str,
    token: Option<&str>,
) -> Result<Option<String>> {
    let url = resolve_file_url(base_url, repo_id, revision, path);
    let mut request = client.get(&url).header(
        reqwest::header::RANGE,
        format!("bytes=0-{GGUF_PROBE_RANGE_END}"),
    );
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let mut response = request.send().await.map_err(|err| {
        CoreError::Network(format!(
            "could not reach Hugging Face while reading `{path}` from `{repo_id}`: {err}"
        ))
    })?;
    if !response.status().is_success() {
        return Err(hf_status_error(response.status(), repo_id, token.is_some()));
    }
    let mut header = Vec::new();
    while header.len() < GGUF_HEADER_PROBE_BYTES {
        let next = response.chunk().await.map_err(|err| {
            CoreError::Network(format!(
                "could not read the GGUF header of `{path}` from `{repo_id}`: {err}"
            ))
        })?;
        let Some(chunk) = next else {
            break;
        };
        let remaining = GGUF_HEADER_PROBE_BYTES - header.len();
        if chunk.len() >= remaining {
            header.extend_from_slice(&chunk[..remaining]);
            break;
        }
        header.extend_from_slice(&chunk);
    }
    Ok(parse_gguf_architecture(&header))
}

/// Pinned download URL for one repository file at `revision`.
pub(crate) fn resolve_file_url(
    base_url: &str,
    repo_id: &str,
    revision: &str,
    path: &str,
) -> String {
    format!(
        "{}/{}/resolve/{}/{}",
        base_url.trim_end_matches('/'),
        encode_path(repo_id),
        encode_path(revision),
        encode_path(path)
    )
}

fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_gguf(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".gguf")
}

fn is_onnx(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".onnx")
}

fn is_mmproj(path: &str) -> bool {
    let base = basename(path).to_ascii_lowercase();
    base.ends_with(".gguf") && base.contains("mmproj")
}

fn is_whisper_onnx_export_file(path: &str) -> bool {
    let base = basename(path).to_ascii_lowercase();
    if !base.ends_with(".onnx") {
        return false;
    }
    let stem = &base[..base.len() - ".onnx".len()];
    matches!(
        stem,
        "encoder_model" | "decoder_model" | "decoder_with_past_model" | "encoder" | "decoder"
    )
}

fn is_split_gguf_shard(path: &str) -> bool {
    let base = basename(path).to_ascii_lowercase();
    if !base.ends_with(".gguf") {
        return false;
    }
    let stem = &base[..base.len() - ".gguf".len()];
    let Some((left, right)) = stem.rsplit_once("-of-") else {
        return false;
    };
    let left_digits = left.rsplit('-').next().unwrap_or("");
    !left_digits.is_empty()
        && left_digits.bytes().all(|byte| byte.is_ascii_digit())
        && !right.is_empty()
        && right.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_vocab_file(path: &str) -> bool {
    let base = basename(path).to_ascii_lowercase();
    base == "vocab.json" || (base.starts_with("vocab") && base.ends_with(".json"))
}

fn is_qwen3_architecture(architecture: &str) -> bool {
    matches!(
        architecture.trim().to_ascii_lowercase().as_str(),
        "qwen3vl" | "qwen3-asr" | "qwen3_asr"
    )
}

fn is_whisper_architecture(architecture: &str) -> bool {
    architecture.trim().eq_ignore_ascii_case("whisper")
}

/// Backend that runs a GGUF model with the probed `general.architecture`.
pub(crate) fn gguf_backend_for_architecture(architecture: &str) -> Option<ModelBackend> {
    if is_whisper_architecture(architecture) {
        Some(ModelBackend::Gguf)
    } else if is_qwen3_architecture(architecture) {
        Some(ModelBackend::Qwen3Asr)
    } else {
        None
    }
}

/// Probe the GGUF architecture of one repository file at an explicit revision.
pub(crate) async fn probe_gguf_architecture_at(
    base_url: &str,
    repo_id: &str,
    revision: &str,
    path: &str,
    token: Option<&str>,
) -> Result<Option<String>> {
    let client = build_http_client()?;
    let base = base_url.trim_end_matches('/');
    probe_gguf_architecture(&client, base, repo_id, revision, path, token).await
}

/// Backend that can run `path` given its role and probed GGUF architecture.
fn compatible_backend(
    path: &str,
    role: HfFileRole,
    architectures: &HashMap<String, Option<String>>,
) -> Option<ModelBackend> {
    match role {
        HfFileRole::Main if is_gguf(path) => architectures
            .get(path)
            .and_then(|architecture| architecture.as_deref())
            .and_then(gguf_backend_for_architecture),
        HfFileRole::Main if is_onnx(path) => Some(ModelBackend::Onnx),
        HfFileRole::Mmproj => Some(ModelBackend::Qwen3Asr),
        HfFileRole::Vocab => Some(ModelBackend::Onnx),
        _ => None,
    }
}

/// Enabled GGUF main files whose probed architecture matches a backend.
fn enabled_gguf_mains<'a>(
    files: &'a [HfRepoFile],
    architectures: &HashMap<String, Option<String>>,
    matches_architecture: impl Fn(&str) -> bool,
) -> Vec<&'a HfRepoFile> {
    files
        .iter()
        .filter(|file| {
            file.enabled
                && file.role == HfFileRole::Main
                && is_gguf(&file.path)
                && architectures
                    .get(&file.path)
                    .and_then(|architecture| architecture.as_deref())
                    .is_some_and(&matches_architecture)
        })
        .collect()
}

/// Repository-wide facts that decide whether a file can be run.
struct ClassifyRules {
    has_qwen3_main: bool,
    has_whisper_main: bool,
    has_mmproj: bool,
    has_split_shards: bool,
    onnx_count: usize,
    whisper_onnx_folder: bool,
    single_onnx_candidate: bool,
    vocab_count: usize,
}

fn classify_file(
    path: &str,
    architectures: &HashMap<String, Option<String>>,
    rules: &ClassifyRules,
) -> (HfFileRole, bool, Option<String>) {
    let lower = path.to_ascii_lowercase();
    if is_gguf(path) {
        if is_mmproj(path) {
            if is_split_gguf_shard(path) {
                return (
                    HfFileRole::Mmproj,
                    false,
                    Some("Split GGUF shards are not supported yet".to_string()),
                );
            }
            if rules.has_qwen3_main {
                return (HfFileRole::Mmproj, true, None);
            }
            let reason = if !rules.has_whisper_main && rules.has_split_shards {
                "Split GGUF shards are not supported yet; this projector needs a single-file Qwen3-ASR main GGUF"
            } else if !rules.has_whisper_main {
                "Standalone mmproj files need a Qwen3-ASR main GGUF in the repository"
            } else {
                "Standalone mmproj files are not supported for whisper.cpp yet"
            };
            return (HfFileRole::Mmproj, false, Some(reason.to_string()));
        }
        if is_split_gguf_shard(path) {
            return (
                HfFileRole::Main,
                false,
                Some("Split GGUF shards are not supported yet".to_string()),
            );
        }
        return match architectures.get(path).and_then(|arch| arch.as_deref()) {
            Some(architecture) if is_whisper_architecture(architecture) => {
                (HfFileRole::Main, true, None)
            }
            Some(architecture) if is_qwen3_architecture(architecture) => {
                if rules.has_mmproj {
                    (HfFileRole::Main, true, None)
                } else {
                    (
                        HfFileRole::Main,
                        false,
                        Some(QWEN3_NO_PROJECTOR_REASON.to_string()),
                    )
                }
            }
            Some(architecture) => (
                HfFileRole::Main,
                false,
                Some(format!("Unsupported GGUF architecture `{architecture}`")),
            ),
            None => (
                HfFileRole::Main,
                false,
                Some("Could not read GGUF architecture from the file header".to_string()),
            ),
        };
    }
    if is_onnx(path) {
        if rules.whisper_onnx_folder {
            return (
                HfFileRole::Main,
                false,
                Some("Whisper-ONNX folder exports are not supported yet".to_string()),
            );
        }
        if rules.onnx_count > 1 {
            return (
                HfFileRole::Main,
                false,
                Some("Multiple ONNX files are not supported yet".to_string()),
            );
        }
        if rules.vocab_count == 0 {
            return (
                HfFileRole::Main,
                false,
                Some("ONNX model needs a vocab.json file in the repository".to_string()),
            );
        }
        return (HfFileRole::Main, true, None);
    }
    if is_vocab_file(path) {
        if rules.single_onnx_candidate {
            return (HfFileRole::Vocab, true, None);
        }
        return (
            HfFileRole::Vocab,
            false,
            Some("No single ONNX model to pair this vocabulary with".to_string()),
        );
    }
    if lower.ends_with(".safetensors") {
        return (
            HfFileRole::Other,
            false,
            Some("Safetensors and Seamless snapshots are not supported yet".to_string()),
        );
    }
    if lower.ends_with(".bin") || lower.ends_with(".pt") || lower.ends_with(".pth") {
        return (
            HfFileRole::Other,
            false,
            Some("PyTorch model files are not supported yet".to_string()),
        );
    }
    (
        HfFileRole::Other,
        false,
        Some("Supporting file (not used by this version)".to_string()),
    )
}

fn preferred_gguf(files: &[&HfRepoFile]) -> Option<String> {
    for marker in ["q4_k_m", "q8_0", "q5_k_m"] {
        if let Some(found) = files
            .iter()
            .find(|file| basename(&file.path).to_ascii_lowercase().contains(marker))
        {
            return Some(found.path.clone());
        }
    }
    files.first().map(|file| file.path.clone())
}

fn preferred_mmproj(files: &[&HfRepoFile]) -> Option<String> {
    for preferred in ["mmproj-f16", "mmproj-q8_0"] {
        if let Some(found) = files.iter().find(|file| {
            basename(&file.path)
                .to_ascii_lowercase()
                .contains(preferred)
        }) {
            return Some(found.path.clone());
        }
    }
    files.first().map(|file| file.path.clone())
}

struct GgufCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> GgufCursor<'a> {
    fn read_bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn skip(&mut self, len: usize) -> Option<()> {
        self.read_bytes(len).map(|_| ())
    }

    fn read_u32(&mut self) -> Option<u32> {
        let bytes = self.read_bytes(4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Option<u64> {
        let bytes = self.read_bytes(8)?;
        let mut arr = [0u8; 8];
        arr.copy_from_slice(bytes);
        Some(u64::from_le_bytes(arr))
    }

    fn read_string(&mut self, len_u32: bool) -> Option<String> {
        let len = if len_u32 {
            self.read_u32()? as u64
        } else {
            self.read_u64()?
        };
        let len = usize::try_from(len).ok()?;
        if len > self.data.len().saturating_sub(self.pos) {
            return None;
        }
        let bytes = self.read_bytes(len)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn skip_value(&mut self, value_type: u32, len_u32: bool) -> Option<()> {
        match value_type {
            0 | 1 | 7 => self.skip(1),
            2 | 3 => self.skip(2),
            4..=6 => self.skip(4),
            8 => self.read_string(len_u32).map(|_| ()),
            9 => {
                let element_type = self.read_u32()?;
                let count = if len_u32 {
                    self.read_u32()? as u64
                } else {
                    self.read_u64()?
                };
                let count = usize::try_from(count).ok()?;
                if count > self.data.len().saturating_sub(self.pos) {
                    return None;
                }
                for _ in 0..count {
                    self.skip_value(element_type, len_u32)?;
                }
                Some(())
            }
            10..=12 => self.skip(8),
            _ => None,
        }
    }
}

fn parse_gguf_architecture(data: &[u8]) -> Option<String> {
    let mut cursor = GgufCursor { data, pos: 0 };
    if cursor.read_bytes(4)? != b"GGUF" {
        return None;
    }
    let version = cursor.read_u32()?;
    let (kv_count, len_u32) = match version {
        1 => {
            let _tensor_count = cursor.read_u32()?;
            (cursor.read_u32()? as u64, true)
        }
        2 | 3 => {
            let _tensor_count = cursor.read_u64()?;
            (cursor.read_u64()?, false)
        }
        _ => return None,
    };
    for _ in 0..kv_count {
        let key = cursor.read_string(len_u32)?;
        let value_type = cursor.read_u32()?;
        if key == "general.architecture" {
            if value_type == 8 {
                return cursor
                    .read_string(len_u32)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty());
            }
            cursor.skip_value(value_type, len_u32)?;
            continue;
        }
        cursor.skip_value(value_type, len_u32)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Debug, Clone)]
    struct RecordedRequest {
        path: String,
        authorization: Option<String>,
        range: Option<String>,
    }

    struct FakeHf {
        addr: SocketAddr,
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Drop for FakeHf {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    impl FakeHf {
        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}", self.addr.port())
        }

        fn requests(&self) -> Vec<RecordedRequest> {
            self.requests.lock().expect("lock").clone()
        }
    }

    struct FakeHfConfig {
        repo_id: String,
        sha: String,
        model_info: Value,
        tree: Value,
        tree_next: Option<Value>,
        files: HashMap<String, Vec<u8>>,
        require_token: Option<String>,
        forced_api_status: Option<u16>,
    }

    impl FakeHfConfig {
        fn new(repo_id: &str, sha: &str, files: Vec<(&str, Vec<u8>)>) -> Self {
            Self {
                repo_id: repo_id.to_string(),
                sha: sha.to_string(),
                model_info: json!({"sha": sha}),
                tree: Value::Array(Vec::new()),
                tree_next: None,
                files: files
                    .into_iter()
                    .map(|(path, bytes)| (path.to_string(), bytes))
                    .collect(),
                require_token: None,
                forced_api_status: None,
            }
        }

        fn tree(mut self, files: Vec<(&str, u64, Option<&str>)>) -> Self {
            let entries: Vec<Value> = files
                .into_iter()
                .map(|(path, size, lfs_oid)| {
                    let mut entry = json!({"type": "file", "path": path, "size": size});
                    if let Some(oid) = lfs_oid {
                        entry["lfs"] = json!({"oid": oid, "size": size});
                    }
                    entry
                })
                .collect();
            self.tree = Value::Array(entries);
            self
        }
    }

    async fn start_fake_hf(config: FakeHfConfig) -> FakeHf {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_for_task = Arc::clone(&requests);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&buffer).to_string();
                let mut lines = text.lines();
                let target = lines
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let mut authorization = None;
                let mut range = None;
                for line in lines {
                    if let Some((name, value)) = line.split_once(':') {
                        match name.trim().to_ascii_lowercase().as_str() {
                            "authorization" => {
                                authorization = Some(value.trim().to_string());
                            }
                            "range" => {
                                range = Some(value.trim().to_string());
                            }
                            _ => {}
                        }
                    }
                }
                requests_for_task
                    .lock()
                    .expect("lock")
                    .push(RecordedRequest {
                        path: target.clone(),
                        authorization: authorization.clone(),
                        range: range.clone(),
                    });
                let path_only = target.split('?').next().unwrap_or("/").to_string();
                let authorized = match config.require_token.as_deref() {
                    Some(token) => {
                        authorization.as_deref() == Some(format!("Bearer {token}").as_str())
                    }
                    None => true,
                };
                let model_info_path = format!("/api/models/{}", config.repo_id);
                let tree_prefix = format!("/api/models/{}/tree/", config.repo_id);
                let resolve_prefix = format!("/{}/resolve/{}/", config.repo_id, config.sha);
                let (status, content_type, body, link) = if let Some(status) =
                    config.forced_api_status
                    && path_only == model_info_path
                {
                    (status, "application/json", b"{}".to_vec(), None)
                } else if !authorized {
                    (
                        401,
                        "application/json",
                        b"{\"error\":\"unauthorized\"}".to_vec(),
                        None,
                    )
                } else if path_only == model_info_path {
                    (
                        200,
                        "application/json",
                        serde_json::to_vec(&config.model_info).expect("json"),
                        None,
                    )
                } else if path_only.starts_with(&tree_prefix) {
                    let next_page = target.contains("cursor=next");
                    let tree = if next_page {
                        config
                            .tree_next
                            .as_ref()
                            .cloned()
                            .unwrap_or_else(|| Value::Array(Vec::new()))
                    } else {
                        config.tree.clone()
                    };
                    let link = if !next_page && config.tree_next.is_some() {
                        Some(format!(
                            "<http://127.0.0.1:{}/api/models/{}/tree/{}?recursive=true&cursor=next>; rel=\"next\"",
                            addr.port(),
                            config.repo_id,
                            config.sha
                        ))
                    } else {
                        None
                    };
                    (
                        200,
                        "application/json",
                        serde_json::to_vec(&tree).expect("json"),
                        link,
                    )
                } else if let Some(path) = path_only.strip_prefix(&resolve_prefix) {
                    match config.files.get(path) {
                        Some(bytes) => (206, "application/octet-stream", bytes.clone(), None),
                        None => (404, "application/octet-stream", Vec::new(), None),
                    }
                } else {
                    (404, "application/json", b"{}".to_vec(), None)
                };
                let reason = match status {
                    200 => "OK",
                    206 => "Partial Content",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    404 => "Not Found",
                    429 => "Too Many Requests",
                    _ => "Error",
                };
                let link_header = link
                    .map(|value| format!("Link: {value}\r\n"))
                    .unwrap_or_default();
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{link_header}Connection: close\r\n\r\n",
                    body.len()
                );
                let mut response = header.into_bytes();
                response.extend_from_slice(&body);
                let _ = socket.write_all(&response).await;
                let _ = socket.flush().await;
            }
        });
        FakeHf {
            addr,
            requests,
            handle,
        }
    }

    fn push_string(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn gguf_header(architecture: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GGUF");
        bytes.extend_from_slice(&3u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&3u64.to_le_bytes());
        push_string(&mut bytes, "general.name");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        push_string(&mut bytes, "synthetic");
        push_string(&mut bytes, "context_length");
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&4096u32.to_le_bytes());
        push_string(&mut bytes, "general.architecture");
        bytes.extend_from_slice(&8u32.to_le_bytes());
        push_string(&mut bytes, architecture);
        bytes
    }

    #[tokio::test]
    async fn fetch_repo_revision_files_follows_tree_pagination() {
        let mut config = FakeHfConfig::new("owner/paged", "sha-paged", Vec::new()).tree(vec![(
            "page1.gguf",
            10,
            None,
        )]);
        config.tree_next = Some(json!([
            {"type": "file", "path": "page2.gguf", "size": 20}
        ]));
        let server = start_fake_hf(config).await;

        let files = fetch_repo_revision_files(&server.base_url(), "owner/paged", "sha-paged", None)
            .await
            .expect("fetch pages");
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, vec!["page1.gguf", "page2.gguf"]);
        let tree_requests: Vec<RecordedRequest> = server
            .requests()
            .into_iter()
            .filter(|request| request.path.contains("/tree/"))
            .collect();
        assert_eq!(tree_requests.len(), 2);
        assert!(tree_requests[1].path.contains("cursor=next"));
    }

    #[test]
    fn gguf_parser_reads_general_architecture_and_skips_other_values() {
        assert_eq!(
            parse_gguf_architecture(&gguf_header("whisper")),
            Some("whisper".to_string())
        );
        assert_eq!(
            parse_gguf_architecture(&gguf_header("qwen3vl")),
            Some("qwen3vl".to_string())
        );
        assert_eq!(parse_gguf_architecture(b"not a gguf"), None);
        assert_eq!(parse_gguf_architecture(b"GGUF"), None);
        let mut unsupported = gguf_header("whisper");
        unsupported[4] = 99;
        assert_eq!(parse_gguf_architecture(&unsupported), None);
    }

    #[test]
    fn clean_token_trims_and_ignores_blank_values() {
        assert_eq!(clean_token("  ".to_string()), None);
        assert_eq!(
            clean_token("  token ".to_string()),
            Some("token".to_string())
        );
    }

    #[test]
    fn validate_hf_repo_id_accepts_owner_repo_and_rejects_other_shapes() {
        validate_hf_repo_id("owner/repo").expect("valid");
        for bad in ["", "noslash", "a/b/c", "owner/", "/repo", "owner /repo"] {
            assert!(
                matches!(validate_hf_repo_id(bad), Err(CoreError::InvalidConfig(_))),
                "expected invalid repo id `{bad}`"
            );
        }
    }

    #[tokio::test]
    async fn inspect_whisper_gguf_repo_lists_rules_and_suggestions() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let lfs_oid = "a".repeat(64);
        let mut config = FakeHfConfig::new(
            "owner/whisper-model",
            sha,
            vec![
                ("whisper-q4_k_m.gguf", gguf_header("whisper")),
                ("whisper-q8_0.gguf", gguf_header("whisper")),
                ("qwen-Q4_K_M.gguf", gguf_header("qwen3vl")),
                ("split-00001-of-00002.gguf", gguf_header("whisper")),
            ],
        );
        config.tree = Value::Array(vec![
            json!({"type": "file", "path": "whisper-q4_k_m.gguf", "size": 2200, "lfs": {"oid": lfs_oid, "size": 2200}}),
            json!({"type": "file", "path": "whisper-q8_0.gguf", "size": 2000}),
            json!({"type": "file", "path": "qwen-Q4_K_M.gguf", "size": 3000}),
            json!({"type": "file", "path": "mmproj-f16.gguf", "size": 500}),
            json!({"type": "file", "path": "split-00001-of-00002.gguf", "size": 1000}),
            json!({"type": "file", "path": "model.safetensors", "size": 5000}),
            json!({"type": "file", "path": "config.json", "size": 100}),
            json!({"type": "directory", "path": "subdir"}),
        ]);
        let server = start_fake_hf(config).await;

        let inspection = inspect_hf_repo_at(" owner/whisper-model ", &server.base_url(), None)
            .await
            .expect("inspect");

        assert_eq!(inspection.repo_id, "owner/whisper-model");
        assert_eq!(inspection.revision_sha, sha);
        assert_eq!(inspection.suggestions.name, "whisper-model");
        assert_eq!(inspection.suggestions.language, "my");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("qwen-Q4_K_M.gguf")
        );
        assert_eq!(
            inspection.suggestions.mmproj_file.as_deref(),
            Some("mmproj-f16.gguf")
        );
        assert!(
            inspection
                .suggestions
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("Qwen3-ASR")
        );
        assert!(!inspection.files.iter().any(|file| file.path == "subdir"));

        let file = |path: &str| {
            inspection
                .files
                .iter()
                .find(|file| file.path == path)
                .expect("file present")
        };
        let whisper_q4 = file("whisper-q4_k_m.gguf");
        assert!(whisper_q4.enabled);
        assert_eq!(whisper_q4.role, HfFileRole::Main);
        assert_eq!(whisper_q4.backend, Some(ModelBackend::Gguf));
        assert_eq!(whisper_q4.disabled_reason, None);
        assert_eq!(whisper_q4.size_bytes, 2200);
        assert_eq!(whisper_q4.sha256.as_deref(), Some(lfs_oid.as_str()));
        assert!(file("whisper-q8_0.gguf").enabled);

        let qwen = file("qwen-Q4_K_M.gguf");
        assert!(qwen.enabled);
        assert_eq!(qwen.role, HfFileRole::Main);
        assert_eq!(qwen.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(qwen.disabled_reason, None);

        let mmproj = file("mmproj-f16.gguf");
        assert!(mmproj.enabled);
        assert_eq!(mmproj.role, HfFileRole::Mmproj);
        assert_eq!(mmproj.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(mmproj.disabled_reason, None);

        let split = file("split-00001-of-00002.gguf");
        assert!(!split.enabled);
        assert!(
            split
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Split GGUF")
        );

        let safetensors = file("model.safetensors");
        assert!(!safetensors.enabled);
        assert_eq!(safetensors.role, HfFileRole::Other);
        assert!(
            safetensors
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Safetensors")
        );
        assert!(!file("config.json").enabled);

        let requests = server.requests();
        let info_request = requests
            .iter()
            .find(|request| request.path == "/api/models/owner/whisper-model")
            .expect("model info request");
        assert!(info_request.authorization.is_none());
        let tree_request = requests
            .iter()
            .find(|request| {
                request
                    .path
                    .starts_with("/api/models/owner/whisper-model/tree/")
            })
            .expect("tree request");
        assert!(tree_request.path.contains("recursive=true"));
        let range_requests: Vec<&RecordedRequest> = requests
            .iter()
            .filter(|request| {
                request
                    .path
                    .starts_with(&format!("/owner/whisper-model/resolve/{sha}/"))
            })
            .collect();
        assert_eq!(range_requests.len(), 3);
        for request in &range_requests {
            assert_eq!(request.range.as_deref(), Some("bytes=0-65535"));
        }
        assert!(
            range_requests
                .iter()
                .any(|request| request.path.ends_with("/qwen-Q4_K_M.gguf"))
        );
        assert!(
            !range_requests
                .iter()
                .any(|request| request.path.ends_with("mmproj-f16.gguf")),
            "mmproj files are not probed"
        );
        assert!(
            !range_requests
                .iter()
                .any(|request| request.path.contains("split-00001")),
            "split shards are not probed"
        );
    }

    #[tokio::test]
    async fn inspect_onnx_repo_pairs_single_vocab_and_disables_missing_or_extra_vocab() {
        let sha = "rev-1";

        let config = FakeHfConfig::new("owner/onnx-model", sha, Vec::new()).tree(vec![
            ("freococo.onnx", 78_000, Some("b".repeat(64).as_str())),
            ("vocab.json", 60_000, None),
            ("config.json", 100, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/onnx-model", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Onnx));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("freococo.onnx")
        );
        assert_eq!(
            inspection.suggestions.vocab_file.as_deref(),
            Some("vocab.json")
        );
        let onnx = inspection
            .files
            .iter()
            .find(|file| file.path == "freococo.onnx")
            .expect("onnx");
        assert!(onnx.enabled);
        assert_eq!(onnx.backend, Some(ModelBackend::Onnx));
        let vocab = inspection
            .files
            .iter()
            .find(|file| file.path == "vocab.json")
            .expect("vocab");
        assert!(vocab.enabled);
        assert_eq!(vocab.role, HfFileRole::Vocab);
        assert_eq!(vocab.backend, Some(ModelBackend::Onnx));
        assert!(
            server
                .requests()
                .iter()
                .all(|request| !request.path.contains("/resolve/")),
            "ONNX inspection does not need GGUF probes"
        );

        let config = FakeHfConfig::new("owner/no-vocab", sha, Vec::new())
            .tree(vec![("model.onnx", 1000, None), ("config.json", 10, None)]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/no-vocab", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, None);
        assert_eq!(inspection.suggestions.main_file, None);
        let onnx = inspection
            .files
            .iter()
            .find(|file| file.path == "model.onnx")
            .expect("onnx");
        assert!(!onnx.enabled);
        assert!(
            onnx.disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("vocab")
        );
        assert!(
            inspection
                .suggestions
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("No files")
        );

        let config = FakeHfConfig::new("owner/two-vocab", sha, Vec::new()).tree(vec![
            ("model.onnx", 1000, None),
            ("vocab.json", 10, None),
            ("vocab_burmese.json", 20, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/two-vocab", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Onnx));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("model.onnx")
        );
        assert_eq!(
            inspection.suggestions.vocab_file, None,
            "multiple vocab files stay editable without auto-pairing"
        );
        let enabled_vocabs: Vec<&str> = inspection
            .files
            .iter()
            .filter(|file| file.role == HfFileRole::Vocab && file.enabled)
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(enabled_vocabs, vec!["vocab.json", "vocab_burmese.json"]);
    }

    #[tokio::test]
    async fn inspect_disables_whisper_onnx_folders_with_reason() {
        let config = FakeHfConfig::new("owner/whisper-onnx", "rev", Vec::new()).tree(vec![
            ("onnx/encoder_model.onnx", 10_000, None),
            ("onnx/decoder_model.onnx", 20_000, None),
            ("onnx/encoder.onnx", 10_000, None),
            ("onnx/decoder.onnx", 20_000, None),
            ("vocab.json", 100, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/whisper-onnx", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, None);
        for path in [
            "onnx/encoder_model.onnx",
            "onnx/decoder_model.onnx",
            "onnx/encoder.onnx",
            "onnx/decoder.onnx",
        ] {
            let file = inspection
                .files
                .iter()
                .find(|file| file.path == path)
                .expect("onnx file");
            assert!(!file.enabled);
            assert!(
                file.disabled_reason
                    .as_deref()
                    .unwrap_or("")
                    .contains("Whisper-ONNX")
            );
        }
        let vocab = inspection
            .files
            .iter()
            .find(|file| file.path == "vocab.json")
            .expect("vocab");
        assert!(!vocab.enabled);
    }

    #[tokio::test]
    async fn inspect_qwen3_repo_enables_pair_and_prefers_defaults() {
        let config = FakeHfConfig::new(
            "owner/Raj-0.6B-v2-GGUF",
            "rev-qwen",
            vec![
                ("Raj-0.6B-v2-Q4_K_M.gguf", gguf_header("qwen3vl")),
                ("Raj-0.6B-v2-Q8_0.gguf", gguf_header("qwen3vl")),
                ("Raj-0.6B-v2-Q5_K_M.gguf", gguf_header("qwen3-asr")),
            ],
        )
        .tree(vec![
            ("Raj-0.6B-v2-Q4_K_M.gguf", 3000, None),
            ("Raj-0.6B-v2-Q5_K_M.gguf", 3500, None),
            ("Raj-0.6B-v2-Q8_0.gguf", 4000, None),
            ("mmproj-f16.gguf", 500, None),
            ("mmproj-Q8_0.gguf", 400, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/Raj-0.6B-v2-GGUF", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("Raj-0.6B-v2-Q4_K_M.gguf")
        );
        assert_eq!(
            inspection.suggestions.mmproj_file.as_deref(),
            Some("mmproj-f16.gguf")
        );
        assert_eq!(inspection.suggestions.vocab_file, None);
        assert!(
            inspection
                .suggestions
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("Qwen3-ASR")
        );
        for file in &inspection.files {
            assert!(file.enabled, "{} must be enabled", file.path);
            assert_eq!(file.disabled_reason, None, "{}", file.path);
        }
        let mmproj_q8 = inspection
            .files
            .iter()
            .find(|file| file.path == "mmproj-Q8_0.gguf")
            .expect("mmproj q8");
        assert_eq!(mmproj_q8.role, HfFileRole::Mmproj);

        // Without Q4_K_M and mmproj-f16, fall back to Q8_0/Q5_K_M and
        // mmproj-Q8_0 respectively; `qwen3-asr` maps to the same backend.
        let config = FakeHfConfig::new(
            "owner/fallback-qwen",
            "rev-fallback",
            vec![
                ("model-Q5_K_M.gguf", gguf_header("qwen3-asr")),
                ("model-Q8_0.gguf", gguf_header("qwen3vl")),
            ],
        )
        .tree(vec![
            ("model-Q5_K_M.gguf", 3000, None),
            ("model-Q8_0.gguf", 4000, None),
            ("mmproj-Q8_0.gguf", 400, None),
            ("mmproj-Q4_K_M.gguf", 300, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/fallback-qwen", &server.base_url(), None)
            .await
            .expect("inspect fallback");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("model-Q8_0.gguf")
        );
        assert_eq!(
            inspection.suggestions.mmproj_file.as_deref(),
            Some("mmproj-Q8_0.gguf")
        );
    }

    #[tokio::test]
    async fn inspect_qwen3_repo_recognises_model_prefixed_mmproj_projectors() {
        let config = FakeHfConfig::new(
            "mradermacher/Raj-0.6B-v2-GGUF",
            "rev-raj",
            vec![
                ("Raj-0.6B-v2.Q3_K_S.gguf", gguf_header("qwen3vl")),
                ("Raj-0.6B-v2.Q4_K_M.gguf", gguf_header("qwen3vl")),
            ],
        )
        .tree(vec![
            ("README.md", 100, None),
            ("Raj-0.6B-v2.Q3_K_S.gguf", 3000, None),
            ("Raj-0.6B-v2.Q4_K_M.gguf", 4000, None),
            ("Raj-0.6B-v2.mmproj-Q8_0.gguf", 500, None),
            ("Raj-0.6B-v2.mmproj-f16.gguf", 600, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection =
            inspect_hf_repo_at("mradermacher/Raj-0.6B-v2-GGUF", &server.base_url(), None)
                .await
                .expect("inspect");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Qwen3Asr));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("Raj-0.6B-v2.Q4_K_M.gguf")
        );
        assert_eq!(
            inspection.suggestions.mmproj_file.as_deref(),
            Some("Raj-0.6B-v2.mmproj-f16.gguf")
        );
        let main = inspection
            .files
            .iter()
            .find(|file| file.path == "Raj-0.6B-v2.Q3_K_S.gguf")
            .expect("main quant");
        assert!(main.enabled, "{:?}", main.disabled_reason);
        assert_eq!(main.role, HfFileRole::Main);
        for path in [
            "Raj-0.6B-v2.mmproj-Q8_0.gguf",
            "Raj-0.6B-v2.mmproj-f16.gguf",
        ] {
            let mmproj = inspection
                .files
                .iter()
                .find(|file| file.path == path)
                .expect("projector");
            assert!(mmproj.enabled, "{path}");
            assert_eq!(mmproj.role, HfFileRole::Mmproj);
        }
    }

    #[tokio::test]
    async fn inspect_qwen3_repo_without_projector_explains_why_it_cannot_run() {
        let config = FakeHfConfig::new(
            "owner/no-projector-qwen",
            "rev-no-mmproj",
            vec![("model-Q4_K_M.gguf", gguf_header("qwen3vl"))],
        )
        .tree(vec![("model-Q4_K_M.gguf", 3000, None)]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/no-projector-qwen", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, None);
        assert_eq!(inspection.suggestions.main_file, None);
        assert_eq!(inspection.suggestions.mmproj_file, None);
        assert!(
            inspection
                .suggestions
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("mmproj")
        );
        let main = inspection
            .files
            .iter()
            .find(|file| file.path == "model-Q4_K_M.gguf")
            .expect("main");
        assert_eq!(main.role, HfFileRole::Main);
        assert!(!main.enabled);
        assert!(
            main.disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("mmproj")
        );
    }

    #[tokio::test]
    async fn inspect_split_only_repo_explains_split_shards_are_unsupported() {
        let config = FakeHfConfig::new(
            "owner/split-only",
            "rev-split",
            vec![("model-Q4_K_M-00001-of-00002.gguf", gguf_header("qwen3vl"))],
        )
        .tree(vec![
            ("model-Q4_K_M-00001-of-00002.gguf", 3000, None),
            ("model-Q4_K_M-00002-of-00002.gguf", 3000, None),
            ("mmproj-f16.gguf", 500, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/split-only", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, None);
        assert_eq!(inspection.suggestions.main_file, None);
        assert_eq!(inspection.suggestions.mmproj_file, None);
        assert!(
            inspection
                .suggestions
                .reason
                .as_deref()
                .unwrap_or("")
                .contains("Split GGUF")
        );
        let split = inspection
            .files
            .iter()
            .find(|file| file.path == "model-Q4_K_M-00001-of-00002.gguf")
            .expect("split");
        assert!(!split.enabled);
        assert!(
            split
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Split GGUF")
        );
        let mmproj = inspection
            .files
            .iter()
            .find(|file| file.path == "mmproj-f16.gguf")
            .expect("mmproj");
        assert!(!mmproj.enabled);
        assert!(
            mmproj
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Split GGUF"),
            "{:?}",
            mmproj.disabled_reason
        );
    }

    #[tokio::test]
    async fn inspect_explains_unknown_gguf_architectures_and_whisper_mmproj() {
        let config = FakeHfConfig::new(
            "owner/mixed-gguf",
            "rev",
            vec![
                ("whisper.gguf", gguf_header("whisper")),
                ("llama.gguf", gguf_header("llama")),
            ],
        )
        .tree(vec![
            ("whisper.gguf", 1000, None),
            ("llama.gguf", 2000, None),
            ("mmproj-f16.gguf", 500, None),
        ]);
        let server = start_fake_hf(config).await;
        let inspection = inspect_hf_repo_at("owner/mixed-gguf", &server.base_url(), None)
            .await
            .expect("inspect");
        assert_eq!(inspection.suggestions.backend, Some(ModelBackend::Gguf));
        assert_eq!(
            inspection.suggestions.main_file.as_deref(),
            Some("whisper.gguf")
        );
        let file = |path: &str| {
            inspection
                .files
                .iter()
                .find(|file| file.path == path)
                .expect("file")
        };
        let unknown = file("llama.gguf");
        assert!(!unknown.enabled);
        assert!(
            unknown
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Unsupported GGUF architecture `llama`")
        );
        let mmproj = file("mmproj-f16.gguf");
        assert!(!mmproj.enabled);
        assert_eq!(mmproj.role, HfFileRole::Mmproj);
        assert!(
            mmproj
                .disabled_reason
                .as_deref()
                .unwrap_or("")
                .contains("Standalone mmproj")
        );
        assert_eq!(inspection.suggestions.mmproj_file, None);
    }

    #[tokio::test]
    async fn inspect_requires_token_for_gated_and_private_metadata() {
        let mut config = FakeHfConfig::new("owner/gated-meta", "rev", Vec::new());
        config.model_info["gated"] = json!("manual");
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/gated-meta", &server.base_url(), None)
            .await
            .expect_err("gated without token");
        let message = err.to_string();
        assert!(message.contains("gated or private"), "{message}");
        assert!(message.contains("HF_TOKEN"), "{message}");
        let inspection =
            inspect_hf_repo_at("owner/gated-meta", &server.base_url(), Some("hf_token"))
                .await
                .expect("gated with token");
        assert_eq!(inspection.repo_id, "owner/gated-meta");

        let mut config = FakeHfConfig::new("owner/private-meta", "rev", Vec::new());
        config.model_info["private"] = json!(true);
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/private-meta", &server.base_url(), None)
            .await
            .expect_err("private without token");
        assert!(err.to_string().contains("HF_TOKEN"), "{err}");
    }

    #[tokio::test]
    async fn inspect_reads_hf_token_from_environment() {
        const BASE_URL_ENV: &str = "ATHANSCRIBE_TEST_HF_BASE_URL";
        if let Ok(base_url) = std::env::var(BASE_URL_ENV) {
            let inspection = inspect_hf_repo_with_base("owner/env-gated", &base_url)
                .await
                .expect("inspect with HF_TOKEN");
            assert_eq!(inspection.repo_id, "owner/env-gated");
            return;
        }
        let mut config = FakeHfConfig::new("owner/env-gated", "rev", Vec::new());
        config.require_token = Some("hf_env_token".to_string());
        let server = start_fake_hf(config).await;
        let exe = std::env::current_exe().expect("test binary");
        let output = tokio::process::Command::new(exe)
            .arg("--exact")
            .arg("hf_repo::tests::inspect_reads_hf_token_from_environment")
            .arg("--nocapture")
            .env(BASE_URL_ENV, server.base_url())
            .env("HF_TOKEN", "hf_env_token")
            .output()
            .await
            .expect("run child test");
        assert!(
            output.status.success(),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let requests = server.requests();
        assert!(!requests.is_empty());
        for request in requests {
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer hf_env_token"),
                "{}",
                request.path
            );
        }
    }

    #[tokio::test]
    async fn inspect_sends_hf_token_as_bearer_on_api_and_range_requests() {
        let mut config = FakeHfConfig::new(
            "owner/gated",
            "rev",
            vec![("model-Q4_K_M.gguf", gguf_header("whisper"))],
        )
        .tree(vec![("model-Q4_K_M.gguf", 1000, None)]);
        config.require_token = Some("hf_secret_token".to_string());
        let server = start_fake_hf(config).await;

        inspect_hf_repo_at("owner/gated", &server.base_url(), Some("hf_secret_token"))
            .await
            .expect("inspect with token");
        let requests = server.requests();
        assert!(!requests.is_empty());
        for request in requests {
            assert_eq!(
                request.authorization.as_deref(),
                Some("Bearer hf_secret_token"),
                "{}",
                request.path
            );
        }

        let mut config = FakeHfConfig::new("owner/gated", "rev", Vec::new());
        config.require_token = Some("hf_secret_token".to_string());
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/gated", &server.base_url(), None)
            .await
            .expect_err("gated without token");
        let message = err.to_string();
        assert!(message.contains("gated or private"), "{message}");
        assert!(message.contains("HF_TOKEN"), "{message}");
        assert!(!message.contains("hf_secret_token"), "{message}");
    }

    #[tokio::test]
    async fn inspect_reports_actionable_http_network_and_id_errors() {
        let mut config = FakeHfConfig::new("owner/missing", "rev", Vec::new());
        config.forced_api_status = Some(404);
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/missing", &server.base_url(), None)
            .await
            .expect_err("not found");
        let message = err.to_string();
        assert!(message.contains("was not found"), "{message}");
        assert!(message.contains("owner/missing"), "{message}");

        let mut config = FakeHfConfig::new("owner/limited", "rev", Vec::new());
        config.forced_api_status = Some(429);
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/limited", &server.base_url(), None)
            .await
            .expect_err("rate limited");
        assert!(err.to_string().contains("rate limit"), "{err}");

        let mut config = FakeHfConfig::new("owner/private", "rev", Vec::new());
        config.forced_api_status = Some(403);
        let server = start_fake_hf(config).await;
        let err = inspect_hf_repo_at("owner/private", &server.base_url(), Some("token"))
            .await
            .expect_err("denied with token");
        let message = err.to_string();
        assert!(message.contains("denied access"), "{message}");
        assert!(message.contains("HF_TOKEN"), "{message}");

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);
        let err = inspect_hf_repo_at(
            "owner/offline",
            &format!("http://127.0.0.1:{}", addr.port()),
            None,
        )
        .await
        .expect_err("network failure");
        let message = err.to_string();
        assert!(
            message.contains("could not reach Hugging Face"),
            "{message}"
        );
        assert!(message.contains("owner/offline"), "{message}");

        let err = inspect_hf_repo_at("not-a-repo", HF_HUB_BASE_URL, None)
            .await
            .expect_err("malformed id");
        assert!(
            matches!(err, CoreError::InvalidConfig(ref message) if message.contains("owner/repo")),
            "got {err:?}"
        );
    }
}
