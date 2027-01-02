use super::download::installed_metadata;
use super::hf_download::{
    check_hf_model_updates_at, repick_hf_download_model_at, update_hf_download_model_at,
};
use super::*;
use crate::asr::TINYASR_VAD_FILENAME;
use crate::audio::TempWorkDir;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn payload(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| ((i * 31 + 7) % 251) as u8)
        .collect()
}

fn gguf_bytes(architecture: &str, total_len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"GGUF");
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&1u64.to_le_bytes());
    let key = "general.architecture";
    out.extend_from_slice(&(key.len() as u64).to_le_bytes());
    out.extend_from_slice(key.as_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(architecture.len() as u64).to_le_bytes());
    out.extend_from_slice(architecture.as_bytes());
    out.resize(total_len.max(out.len()), 0);
    out
}

/// Create a symlink portably; returns false when the platform refuses.
fn make_symlink(original: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(original, link).is_ok()
    }
    #[cfg(windows)]
    {
        if original.is_dir() {
            std::os::windows::fs::symlink_dir(original, link).is_ok()
        } else {
            std::os::windows::fs::symlink_file(original, link).is_ok()
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (original, link);
        false
    }
}

/// Remove a symlink to a directory portably (Windows needs remove_dir).
fn remove_directory_symlink(link: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::fs::remove_dir(link)
    }
    #[cfg(not(windows))]
    {
        std::fs::remove_file(link)
    }
}

/// Compare a recorded path string against an expected path across separators.
fn assert_same_path(actual: Option<&str>, expected: &Path) {
    let actual = actual.expect("recorded path").replace('\\', "/");
    let expected = expected.to_string_lossy().replace('\\', "/");
    assert_eq!(actual, expected);
}

fn test_entry(bytes: &[u8], sha256: Option<String>, url: &str) -> ModelCatalogEntry {
    ModelCatalogEntry {
        model_id: "test-model".to_string(),
        display_name: "Test Model".to_string(),
        backend: ModelBackend::Gguf,
        license: "MIT".to_string(),
        size_bytes: bytes.len() as u64,
        sha256: sha256.clone(),
        download_url: url.to_string(),
        filename: "test-model.bin".to_string(),
        vocab_filename: None,
        files: vec![CatalogFile {
            filename: "test-model.bin".to_string(),
            download_url: url.to_string(),
            size_bytes: bytes.len() as u64,
            sha256,
            role: CatalogFileRole::Weights,
        }],
        language: "my".to_string(),
        description: "test entry".to_string(),
        notes: None,
    }
}

fn multi_file_entry(
    weights: &[u8],
    vocab: &[u8],
    base_url: &str,
    wrong_vocab_sha: bool,
) -> ModelCatalogEntry {
    ModelCatalogEntry {
        model_id: "test-org/multi-model".to_string(),
        display_name: "Multi Model".to_string(),
        backend: ModelBackend::Onnx,
        license: "Apache-2.0".to_string(),
        size_bytes: (weights.len() + vocab.len()) as u64,
        sha256: Some(sha256_hex(weights)),
        download_url: base_url.to_string(),
        filename: "weights.onnx".to_string(),
        vocab_filename: Some("vocab.json".to_string()),
        files: vec![
            CatalogFile {
                filename: "weights.onnx".to_string(),
                download_url: format!("{base_url}/weights.onnx"),
                size_bytes: weights.len() as u64,
                sha256: Some(sha256_hex(weights)),
                role: CatalogFileRole::Weights,
            },
            CatalogFile {
                filename: "vocab.json".to_string(),
                download_url: format!("{base_url}/vocab.json"),
                size_bytes: vocab.len() as u64,
                sha256: Some(if wrong_vocab_sha {
                    "0".repeat(64)
                } else {
                    sha256_hex(vocab)
                }),
                role: CatalogFileRole::Vocab,
            },
        ],
        language: "my".to_string(),
        description: "multi-file test entry".to_string(),
        notes: None,
    }
}

type ProgressLog = Arc<Mutex<Vec<DownloadProgress>>>;

fn progress_recorder() -> (ProgressLog, impl Fn(DownloadProgress) + Send + Sync) {
    let log: ProgressLog = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&log);
    let callback = move |progress: DownloadProgress| {
        sink.lock().expect("lock").push(progress);
    };
    (log, callback)
}

async fn serve_files(files: Vec<(String, Vec<u8>)>) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let (addr, handle) = serve_files_logged(files).await;
    let handle = tokio::spawn(async move {
        if let Err(err) = handle.await
            && err.is_panic()
        {
            std::panic::resume_unwind(err.into_panic());
        }
    });
    (addr, handle)
}

#[test]
fn catalog_contains_only_verified_entries() {
    let entries = catalog();
    assert_eq!(entries.len(), 2);

    let backends: Vec<ModelBackend> = entries.iter().map(|e| e.backend).collect();
    assert_eq!(backends, [ModelBackend::Onnx, ModelBackend::TinyAsr]);

    let mut ids: Vec<&str> = entries.iter().map(|e| e.model_id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        [
            "telegrammessenger/tinyasr-my",
            "thura2/freococo-myanmar-asr-onnx"
        ]
    );

    for entry in entries {
        assert!(entry.size_bytes > 0, "{} has no size", entry.model_id);
        assert!(!entry.license.is_empty());
        assert!(entry.download_url.starts_with("https://"));
        assert!(
            !entry.download_url.contains("huggingface.co/athanscribe/"),
            "{} still points at an unverified placeholder repo",
            entry.model_id
        );
        assert!(!entry.filename.is_empty());
        assert_eq!(entry.language, "my");
        let description = format!(
            "{} {}",
            entry.description,
            entry.notes.as_deref().unwrap_or("")
        );
        assert!(
            !description.to_lowercase().contains("placeholder"),
            "{} still carries placeholder copy",
            entry.model_id
        );
        assert_eq!(
            entry.files.iter().map(|f| f.size_bytes).sum::<u64>(),
            entry.size_bytes,
            "{} size_bytes must match its file sizes",
            entry.model_id
        );
        assert_eq!(
            entry
                .files
                .iter()
                .filter(|f| f.role == CatalogFileRole::Weights)
                .count(),
            1
        );
        let primary = entry.primary_file().expect("primary file");
        assert_eq!(primary.filename, entry.filename);
        assert_eq!(primary.sha256, entry.sha256);
        assert_eq!(
            entry.vocab_file().map(|f| f.filename.as_str()),
            entry.vocab_filename.as_deref()
        );
        for file in &entry.files {
            assert!(file.download_url.starts_with("https://"));
            if let Some(sha) = &file.sha256 {
                assert_eq!(sha.len(), 64, "{} sha256 length", file.filename);
            }
        }
    }

    // Unverified placeholder tiers are not part of the active catalog.
    for removed in [
        "omniasr-burmese-gguf",
        "whisper-small-myanmar-onnx",
        "seamless-m4t-v2-large",
    ] {
        assert!(
            find_model(removed).is_none(),
            "{removed} must not be listed"
        );
    }

    // Verified thura2 / freococo ONNX entry.
    let onnx = find_model("thura2/freococo-myanmar-asr-onnx").expect("freococo onnx entry");
    assert_eq!(onnx.backend, ModelBackend::Onnx);
    assert_eq!(onnx.license, "Apache-2.0");
    assert_eq!(onnx.size_bytes, 78_176_071);
    let weights = onnx.primary_file().expect("weights");
    assert_eq!(weights.filename, "freococo.onnx");
    assert_eq!(weights.size_bytes, 78_115_082);
    assert_eq!(
        weights.sha256.as_deref(),
        Some("07f445eb6fd7b558e3d59accd8bdbd579f4af13ef15cd2efb8d271eca0209a3c")
    );
    let vocab = onnx.vocab_file().expect("vocab");
    assert_eq!(vocab.filename, "vocab.json");
    assert_eq!(vocab.size_bytes, 60_989);
    assert_eq!(
        vocab.sha256.as_deref(),
        Some("5154e188dec1e665f0d6411f003ba91bbdf62757f45c5188f39d018e058a4e8e")
    );
    let notes = onnx.notes.as_deref().unwrap_or("");
    assert!(notes.contains("Greedy CTC"), "{notes}");
    assert!(notes.contains("0.5 s"), "{notes}");

    // Verified TinyASR Burmese entry with its sibling Silero VAD file.
    let tinyasr = find_model("telegrammessenger/tinyasr-my").expect("tinyasr entry");
    assert_eq!(tinyasr.backend, ModelBackend::TinyAsr);
    assert_eq!(tinyasr.license, "Apache-2.0");
    assert_eq!(tinyasr.size_bytes, 37_775_411);
    assert_eq!(
        tinyasr.sha256.as_deref(),
        Some("d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce")
    );
    let weights = tinyasr.primary_file().expect("tinyasr weights");
    assert_eq!(weights.filename, "my.tzf.gz");
    assert_eq!(weights.size_bytes, 35_838_550);
    assert_eq!(
        weights.sha256.as_deref(),
        Some("d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce")
    );
    assert_eq!(tinyasr.vocab_file(), None);
    let vad = tinyasr
        .files
        .iter()
        .find(|file| file.filename == TINYASR_VAD_FILENAME)
        .expect("silero vad file");
    assert_eq!(vad.role, CatalogFileRole::Support);
    assert_eq!(vad.size_bytes, 1_936_861);
    assert_eq!(
        vad.sha256.as_deref(),
        Some("4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13")
    );
    assert!(
        tinyasr
            .files
            .iter()
            .all(|file| file.download_url.contains("/resolve/main/models/")),
        "TinyASR files live under the repository's models/ directory"
    );
    let tinyasr_notes = tinyasr.notes.as_deref().unwrap_or("");
    assert!(tinyasr_notes.contains("YODAS v3"), "{tinyasr_notes}");
    assert!(tinyasr_notes.contains("CC BY 3.0"), "{tinyasr_notes}");
    assert!(tinyasr_notes.contains("Silero VAD"), "{tinyasr_notes}");
    assert!(tinyasr_notes.contains("MIT"), "{tinyasr_notes}");

    // The PyTorch reference is not catalogued: it needs Python sidecar packages,
    // while the ONNX export above is the same weights and runs natively.
    assert!(
        find_model("freococo/myanmar_asr").is_none(),
        "PyTorch reference must not be listed"
    );

    assert!(find_model("does-not-exist").is_none());
}

#[test]
fn sha256_hex_matches_known_vector() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(sha256_hex(b"").len(), 64);
}

#[test]
fn extra_args_are_split_with_quotes() {
    assert!(parse_extra_args("").is_empty());
    assert!(parse_extra_args("   ").is_empty());
    assert_eq!(
        parse_extra_args("--beam 5 --hotwords 'my words'"),
        vec!["--beam", "5", "--hotwords", "my words"]
    );
    assert_eq!(
        parse_extra_args("--flag \"quoted value\" --x=1"),
        vec!["--flag", "quoted value", "--x=1"]
    );
    assert_eq!(parse_extra_args("--a\\ b"), vec!["--a b"]);
}

#[tokio::test]
async fn install_streams_via_part_file_then_renames_atomically() {
    let work = TempWorkDir::new("athanscribe-install").expect("temp dir");
    let bytes = payload(200_000);
    let entry = test_entry(&bytes, Some(sha256_hex(&bytes)), "http://127.0.0.1:1/unused");
    let (log, callback) = progress_recorder();

    let reader: &[u8] = &bytes;
    let installed = install_model_from_reader(
        &entry,
        work.path(),
        reader,
        Some(bytes.len() as u64),
        None,
        Some(&callback),
    )
    .await
    .expect("install");

    let expected_path = work.path().join("test-model").join("test-model.bin");
    assert_eq!(installed.path, expected_path);
    assert_eq!(installed.downloaded_bytes, bytes.len() as u64);
    assert_eq!(installed.sha256, sha256_hex(&bytes));
    assert_eq!(std::fs::read(&expected_path).expect("read"), bytes);
    assert!(!work.path().join("test-model").join("test-model.bin.part").exists());

    // Database metadata is fully populated.
    let meta = &installed.metadata;
    assert!(meta.installed);
    assert_eq!(meta.source_kind, ModelSourceKind::Catalog);
    assert_eq!(
        meta.model_path.as_deref(),
        Some(expected_path.to_string_lossy().as_ref())
    );
    assert_eq!(meta.vocab_path, None);
    assert_eq!(meta.backend, Some(ModelBackend::Gguf));
    assert_eq!(meta.license.as_deref(), Some("MIT"));
    assert_eq!(meta.size_bytes, Some(bytes.len() as u64));
    assert_eq!(meta.sha256.as_deref(), Some(installed.sha256.as_str()));

    // Progress is monotonic, starts at 0 and ends at the full size.
    let events = log.lock().expect("lock").clone();
    assert!(events.len() >= 2, "expected multiple progress events: {events:?}");
    assert_eq!(events.first().expect("first").downloaded_bytes, 0);
    assert_eq!(
        events.last().expect("last").downloaded_bytes,
        bytes.len() as u64
    );
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].downloaded_bytes <= pair[1].downloaded_bytes)
    );
    assert!(events.iter().all(|e| e.total_bytes == Some(bytes.len() as u64)));
}

#[tokio::test]
async fn checksum_mismatch_deletes_part_file_and_returns_error() {
    let work = TempWorkDir::new("athanscribe-mismatch").expect("temp dir");
    let bytes = payload(10_000);
    let wrong = "0".repeat(64);
    let entry = test_entry(&bytes, Some(wrong.clone()), "http://127.0.0.1:1/unused");

    let reader: &[u8] = &bytes;
    let err = install_model_from_reader(&entry, work.path(), reader, None, None, None)
        .await
        .expect_err("checksum mismatch");

    match err {
        CoreError::ChecksumMismatch { expected, actual } => {
            assert_eq!(expected, wrong);
            assert_eq!(actual, sha256_hex(&bytes));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!work.path().join("test-model").join("test-model.bin").exists());
    assert!(!work.path().join("test-model").join("test-model.bin.part").exists());
}

#[tokio::test]
async fn install_without_expected_checksum_still_computes_sha256() {
    let work = TempWorkDir::new("athanscribe-nosha").expect("temp dir");
    let bytes = payload(1_024);
    let entry = test_entry(&bytes, None, "http://127.0.0.1:1/unused");
    let reader: &[u8] = &bytes;
    let installed = install_model_from_reader(&entry, work.path(), reader, None, None, None)
        .await
        .expect("install");
    assert_eq!(installed.sha256, sha256_hex(&bytes));
    assert!(installed.metadata.installed);
}

#[tokio::test]
async fn cancelled_download_leaves_no_files() {
    let work = TempWorkDir::new("athanscribe-cancel-dl").expect("temp dir");
    let bytes = payload(1_000);
    let entry = test_entry(&bytes, None, "http://127.0.0.1:1/unused");
    let token = CancelToken::new();
    token.cancel();

    let reader: &[u8] = &bytes;
    let err = install_model_from_reader(&entry, work.path(), reader, None, Some(&token), None)
        .await
        .expect_err("cancelled");
    assert!(matches!(err, CoreError::Cancelled));
    assert!(!work.path().join("test-model").join("test-model.bin").exists());
    assert!(!work.path().join("test-model").join("test-model.bin.part").exists());
}

#[tokio::test]
async fn http_download_streams_from_local_server() {
    let work = TempWorkDir::new("athanscribe-http").expect("temp dir");
    let bytes = payload(150_000);
    let (addr, server) = serve_files(vec![("test-model.bin".to_string(), bytes.clone())]).await;

    let url = format!("http://127.0.0.1:{}/test-model.bin", addr.port());
    let entry = test_entry(&bytes, Some(sha256_hex(&bytes)), &url);
    let (log, callback) = progress_recorder();

    let installed = tokio::time::timeout(
        Duration::from_secs(15),
        download_model(&entry, work.path(), None, Some(&callback)),
    )
    .await
    .expect("timeout")
    .expect("download");
    server.await.expect("server");

    assert_eq!(installed.downloaded_bytes, bytes.len() as u64);
    let final_path = work.path().join("test-model").join("test-model.bin");
    assert_eq!(std::fs::read(&final_path).expect("read"), bytes);
    assert!(!work.path().join("test-model").join("test-model.bin.part").exists());

    let events = log.lock().expect("lock").clone();
    assert_eq!(
        events.last().expect("last").total_bytes,
        Some(bytes.len() as u64)
    );
    assert_eq!(
        events.last().expect("last").downloaded_bytes,
        bytes.len() as u64
    );
}

#[tokio::test]
async fn multi_file_download_installs_weights_and_vocab_with_checksums() {
    let work = TempWorkDir::new("athanscribe-multi").expect("temp dir");
    let weights = payload(140_000);
    let vocab = b"{\"0\": \"<blank>\", \"1\": \"ka\"}".to_vec();
    let base_files = vec![
        ("weights.onnx".to_string(), weights.clone()),
        ("vocab.json".to_string(), vocab.clone()),
    ];
    let (addr, server) = serve_files(base_files).await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let entry = multi_file_entry(&weights, &vocab, &base_url, false);
    let (log, callback) = progress_recorder();

    let installed = tokio::time::timeout(
        Duration::from_secs(20),
        download_model(&entry, work.path(), None, Some(&callback)),
    )
    .await
    .expect("timeout")
    .expect("download");
    server.await.expect("server");

    let model_dir = work.path().join("test-org-multi-model");
    let weights_path = model_dir.join("weights.onnx");
    let vocab_path = model_dir.join("vocab.json");
    assert_eq!(std::fs::read(&weights_path).expect("weights"), weights);
    assert_eq!(std::fs::read(&vocab_path).expect("vocab"), vocab);
    assert!(!weights_path.with_extension("onnx.part").exists());

    let meta = &installed.metadata;
    assert!(meta.installed);
    assert_eq!(meta.backend, Some(ModelBackend::Onnx));
    assert_eq!(
        meta.model_path.as_deref(),
        Some(weights_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        meta.vocab_path.as_deref(),
        Some(vocab_path.to_string_lossy().as_ref())
    );
    assert_eq!(meta.sha256.as_deref(), Some(sha256_hex(&weights).as_str()));
    assert_eq!(installed.downloaded_bytes, (weights.len() + vocab.len()) as u64);

    // Progress covers all files and ends at the combined total.
    let events = log.lock().expect("lock").clone();
    assert!(events.len() >= 2);
    assert_eq!(events.first().expect("first").downloaded_bytes, 0);
    assert_eq!(
        events.last().expect("last").downloaded_bytes,
        (weights.len() + vocab.len()) as u64
    );
    assert!(events.windows(2).all(|pair| pair[0].downloaded_bytes <= pair[1].downloaded_bytes));

    verify_installed_model(meta).await.expect("installed model verifies");
}

#[tokio::test]
async fn multi_file_checksum_mismatch_cleans_up_installed_files() {
    let work = TempWorkDir::new("athanscribe-multi-bad").expect("temp dir");
    let weights = payload(70_000);
    let vocab = b"vocab bytes".to_vec();
    let (addr, server) = serve_files(vec![
        ("weights.onnx".to_string(), weights.clone()),
        ("vocab.json".to_string(), vocab.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let entry = multi_file_entry(&weights, &vocab, &base_url, true);

    let err = tokio::time::timeout(
        Duration::from_secs(20),
        download_model(&entry, work.path(), None, None),
    )
    .await
    .expect("timeout")
    .expect_err("checksum mismatch");
    server.await.expect("server");

    assert!(matches!(err, CoreError::ChecksumMismatch { .. }), "got {err:?}");
    let model_dir = work.path().join("test-org-multi-model");
    assert!(!model_dir.join("weights.onnx").exists());
    assert!(!model_dir.join("vocab.json").exists());
    if let Ok(entries) = std::fs::read_dir(&model_dir) {
        assert!(
            entries.flatten().all(|e| !e.path().to_string_lossy().ends_with(".part")),
            "temp .part files must be cleaned up"
        );
    }
}

#[tokio::test]
async fn verify_installed_model_checks_presence_and_checksum() {
    let work = TempWorkDir::new("athanscribe-verify-model").expect("temp dir");
    let bytes = payload(6_000);
    let entry = test_entry(&bytes, Some(sha256_hex(&bytes)), "http://127.0.0.1:1/unused");
    let reader: &[u8] = &bytes;
    let installed = install_model_from_reader(&entry, work.path(), reader, None, None, None)
        .await
        .expect("install");

    verify_installed_model(&installed.metadata)
        .await
        .expect("intact install");

    // Tampered checksum is reported as a checksum mismatch.
    let mut tampered = installed.metadata.clone();
    tampered.sha256 = Some("0".repeat(64));
    let err = verify_installed_model(&tampered)
        .await
        .expect_err("checksum mismatch");
    assert!(matches!(err, CoreError::ChecksumMismatch { .. }));

    // Missing file on disk.
    let mut missing = installed.metadata.clone();
    missing.model_path = Some(
        work.path()
            .join("gone.bin")
            .to_string_lossy()
            .to_string(),
    );
    let err = verify_installed_model(&missing)
        .await
        .expect_err("missing file");
    assert!(matches!(err, CoreError::Model(message) if message.contains("missing")));

    // Not marked installed.
    let mut not_installed = installed.metadata.clone();
    not_installed.installed = false;
    let err = verify_installed_model(&not_installed)
        .await
        .expect_err("not installed");
    assert!(matches!(err, CoreError::Model(message) if message.contains("not installed")));

    // Missing vocabulary file is surfaced clearly.
    let mut missing_vocab = installed.metadata.clone();
    missing_vocab.vocab_path = Some(
        work.path()
            .join("missing-vocab.json")
            .to_string_lossy()
            .to_string(),
    );
    let err = verify_installed_model(&missing_vocab)
        .await
        .expect_err("missing vocab");
    assert!(matches!(err, CoreError::Model(message) if message.contains("vocabulary file")));

    // Metadata without any recorded checksum only checks presence.
    let mut no_sha = installed.metadata.clone();
    no_sha.sha256 = None;
    verify_installed_model(&no_sha)
        .await
        .expect("presence-only check");

    // file_sha256 matches the in-memory digest.
    let digest = file_sha256(&installed.path).await.expect("hash file");
    assert_eq!(digest, sha256_hex(&bytes));
}

#[tokio::test]
async fn tinyasr_multifile_install_verifies_both_files_and_missing_vad_fails() {
    let work = TempWorkDir::new("athanscribe-tinyasr-verify").expect("temp dir");
    let model_bytes = payload(20_000);
    let vad_bytes = payload(4_000);
    let (addr, server) = serve_files(vec![
        ("my.tzf.gz".to_string(), model_bytes.clone()),
        (TINYASR_VAD_FILENAME.to_string(), vad_bytes.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let base = find_model("telegrammessenger/tinyasr-my").expect("tinyasr entry");
    let entry = ModelCatalogEntry {
        size_bytes: (model_bytes.len() + vad_bytes.len()) as u64,
        sha256: Some(sha256_hex(&model_bytes)),
        files: vec![
            CatalogFile {
                filename: "my.tzf.gz".to_string(),
                download_url: format!("{base_url}/my.tzf.gz"),
                size_bytes: model_bytes.len() as u64,
                sha256: Some(sha256_hex(&model_bytes)),
                role: CatalogFileRole::Weights,
            },
            CatalogFile {
                filename: TINYASR_VAD_FILENAME.to_string(),
                download_url: format!("{base_url}/{TINYASR_VAD_FILENAME}"),
                size_bytes: vad_bytes.len() as u64,
                sha256: Some(sha256_hex(&vad_bytes)),
                role: CatalogFileRole::Support,
            },
        ],
        ..base.clone()
    };

    let installed = tokio::time::timeout(
        Duration::from_secs(20),
        download_model(&entry, work.path(), None, None),
    )
    .await
    .expect("timeout")
    .expect("download");
    server.await.expect("server");

    let model_dir = model_install_dir(work.path(), &entry.model_id);
    assert_eq!(
        std::fs::read(model_dir.join("my.tzf.gz")).expect("model"),
        model_bytes
    );
    let vad_path = model_dir.join(TINYASR_VAD_FILENAME);
    assert_eq!(std::fs::read(&vad_path).expect("vad"), vad_bytes);
    verify_installed_model(&installed.metadata)
        .await
        .expect("multi-file tinyasr install verifies");

    std::fs::remove_file(&vad_path).expect("remove vad");
    let err = verify_installed_model(&installed.metadata)
        .await
        .expect_err("missing VAD");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("Silero VAD")),
        "unexpected error: {err:?}"
    );
}

#[tokio::test]
async fn custom_models_register_validate_and_remove() {
    let db = Database::open_in_memory().expect("open");
    register_catalog(&db).expect("register");
    let work = TempWorkDir::new("athanscribe-custom").expect("temp dir");

    // Local file + vocab registration.
    let model_file = work.path().join("my-model.onnx");
    std::fs::write(&model_file, b"onnx-weights").expect("model");
    let vocab_file = work.path().join("vocab.json");
    std::fs::write(&vocab_file, b"{}").expect("vocab");

    let spec = CustomModelSpec {
        name: "My Local Whisper".to_string(),
        backend: ModelBackend::Onnx,
        source_kind: ModelSourceKind::LocalFile,
        model_path: model_file.to_string_lossy().to_string(),
        vocab_path: Some(vocab_file.to_string_lossy().to_string()),
        projector_path: None,
        extra_args: Some("--beam 5".to_string()),
        language: None,
    };
    let registered = register_custom_model(&db, &spec).expect("register custom");
    assert!(registered.id.starts_with("custom-"));
    assert_eq!(registered.name, "My Local Whisper");
    assert_eq!(registered.source_kind, ModelSourceKind::LocalFile);
    assert_eq!(registered.backend, Some(ModelBackend::Onnx));
    assert_eq!(
        registered.model_path.as_deref(),
        Some(model_file.to_string_lossy().as_ref())
    );
    assert_eq!(
        registered.vocab_path.as_deref(),
        Some(vocab_file.to_string_lossy().as_ref())
    );
    assert_eq!(registered.extra_args.as_deref(), Some("--beam 5"));
    assert!(registered.installed);
    assert_eq!(registered.language, "my");
    assert_eq!(registered.size_bytes, Some(b"onnx-weights".len() as u64));
    assert!(registered.license.is_some());

    let stored = db.get_model(&registered.id).expect("stored");
    assert_eq!(stored, registered);
    verify_installed_model(&stored).await.expect("custom local file verifies");

    // Local directory registration.
    let dir_spec = CustomModelSpec {
        name: "My Local Dir".to_string(),
        backend: ModelBackend::Gguf,
        source_kind: ModelSourceKind::LocalDir,
        model_path: work.path().to_string_lossy().to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: None,
        language: Some("my".to_string()),
    };
    let dir_model = register_custom_model(&db, &dir_spec).expect("register dir");
    assert_eq!(dir_model.source_kind, ModelSourceKind::LocalDir);
    verify_installed_model(&dir_model).await.expect("dir verifies");

    // Hugging Face repo registration (runtime resolves the id).
    let hf_spec = CustomModelSpec {
        name: "HF Seamless".to_string(),
        backend: ModelBackend::Seamless,
        source_kind: ModelSourceKind::HfRepo,
        model_path: "owner/my-model".to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: Some("--mode hf".to_string()),
        language: None,
    };
    let hf_model = register_custom_model(&db, &hf_spec).expect("register hf");
    assert_eq!(hf_model.source_kind, ModelSourceKind::HfRepo);
    assert_eq!(hf_model.model_path.as_deref(), Some("owner/my-model"));
    verify_installed_model(&hf_model)
        .await
        .expect("hf repo needs no local file");

    // Validation failures.
    let missing_file = CustomModelSpec {
        name: "Missing".to_string(),
        backend: ModelBackend::Onnx,
        source_kind: ModelSourceKind::LocalFile,
        model_path: work.path().join("nope.onnx").to_string_lossy().to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: None,
        language: None,
    };
    assert!(matches!(
        register_custom_model(&db, &missing_file),
        Err(CoreError::Model(message)) if message.contains("not found")
    ));

    let bad_hf = CustomModelSpec {
        name: "Bad HF".to_string(),
        backend: ModelBackend::Seamless,
        source_kind: ModelSourceKind::HfRepo,
        model_path: "noslash".to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: None,
        language: None,
    };
    assert!(matches!(
        register_custom_model(&db, &bad_hf),
        Err(CoreError::InvalidConfig(_))
    ));

    let catalog_as_custom = CustomModelSpec {
        name: "Catalog".to_string(),
        backend: ModelBackend::Onnx,
        source_kind: ModelSourceKind::Catalog,
        model_path: "x".to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: None,
        language: None,
    };
    assert!(matches!(
        register_custom_model(&db, &catalog_as_custom),
        Err(CoreError::InvalidConfig(_))
    ));

    let empty_name = CustomModelSpec {
        name: "   ".to_string(),
        backend: ModelBackend::Onnx,
        source_kind: ModelSourceKind::HfRepo,
        model_path: "owner/model".to_string(),
        vocab_path: None,
        projector_path: None,
        extra_args: None,
        language: None,
    };
    assert!(matches!(
        register_custom_model(&db, &empty_name),
        Err(CoreError::InvalidConfig(_))
    ));

    let bad_vocab = CustomModelSpec {
        name: "Bad Vocab".to_string(),
        backend: ModelBackend::Onnx,
        source_kind: ModelSourceKind::LocalFile,
        model_path: model_file.to_string_lossy().to_string(),
        vocab_path: Some(work.path().join("missing-vocab.json").to_string_lossy().to_string()),
        projector_path: None,
        extra_args: None,
        language: None,
    };
    assert!(matches!(
        register_custom_model(&db, &bad_vocab),
        Err(CoreError::Model(message)) if message.contains("vocabulary file")
    ));

    // Catalog model cannot be removed through the custom-model API.
    let err = remove_custom_model(&db, "thura2/freococo-myanmar-asr-onnx")
        .expect_err("catalog removal refused");
    assert!(matches!(err, CoreError::Model(message) if message.contains("catalog")));
    assert!(db.get_model("thura2/freococo-myanmar-asr-onnx").is_ok());

    // Custom models can be removed.
    assert!(remove_custom_model(&db, &registered.id).expect("remove"));
    assert!(matches!(db.get_model(&registered.id), Err(CoreError::NotFound(_))));
    assert!(matches!(
        remove_custom_model(&db, "missing-id"),
        Err(CoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn catalog_sync_and_install_status_round_trip_through_database() {
    let db = Database::open_in_memory().expect("open");
    register_catalog(&db).expect("register");

    let models = db.list_models().expect("list");
    assert_eq!(models.len(), catalog().len());
    assert!(models.iter().all(|m| !m.installed && m.model_path.is_none()));
    assert!(models.iter().all(|m| m.source_kind == ModelSourceKind::Catalog));
    assert!(models.iter().all(|m| m.backend.is_some() && m.license.is_some()));
    for entry in catalog() {
        let saved = db.get_model(&entry.model_id).expect("entry in db");
        assert_eq!(saved.name, entry.display_name);
        assert_eq!(saved.backend, Some(entry.backend));
        assert_eq!(saved.license.as_deref(), Some(entry.license.as_str()));
        assert_eq!(saved.size_bytes, Some(entry.size_bytes));
        assert_eq!(saved.sha256, entry.sha256);
    }

    let entry = find_model("thura2/freococo-myanmar-asr-onnx").expect("entry");
    let work = TempWorkDir::new("athanscribe-db-install").expect("temp dir");
    let local_path = work.path().join(&entry.filename);
    let local_vocab = work.path().join("vocab.json");
    let metadata = installed_metadata(
        entry,
        &local_path,
        Some(&local_vocab),
        "a".repeat(64),
    );
    let installed = InstalledModel {
        metadata: metadata.clone(),
        path: local_path.clone(),
        downloaded_bytes: entry.size_bytes,
        sha256: "a".repeat(64),
    };

    let saved = mark_model_installed(&db, &installed).expect("mark installed");
    assert!(saved.installed);
    assert_eq!(
        saved.model_path.as_deref(),
        Some(local_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        saved.vocab_path.as_deref(),
        Some(local_vocab.to_string_lossy().as_ref())
    );
    assert_eq!(saved.sha256.as_deref(), Some("a".repeat(64).as_str()));

    // Re-registering the catalog keeps install state, paths and digest.
    register_catalog(&db).expect("re-register");
    let after = db.get_model(&entry.model_id).expect("reload");
    assert!(after.installed);
    assert_eq!(
        after.model_path.as_deref(),
        Some(local_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        after.vocab_path.as_deref(),
        Some(local_vocab.to_string_lossy().as_ref())
    );
    assert_eq!(after.sha256.as_deref(), Some("a".repeat(64).as_str()));
}

fn insert_model_fixture(
    conn: &rusqlite::Connection,
    id: &str,
    name: &str,
    backend: &str,
    license: &str,
    installed: bool,
    source_kind: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO models
            (id, name, language, version, path, description, backend, license, size_bytes, sha256,
             installed, created_at, source_kind)
         VALUES (?1, ?2, 'my', NULL, NULL, NULL, ?3, ?4, 1, NULL, ?5, 1, ?6)",
        params![
            id,
            name,
            backend,
            license,
            i64::from(installed),
            source_kind
        ],
    )?;
    Ok(())
}

#[test]
fn register_catalog_prunes_stale_uninstalled_catalog_rows() {
    let db = Database::open_in_memory().expect("open");
    db.with_transaction(|conn| {
        insert_model_fixture(
            conn,
            "omniasr-burmese-gguf",
            "OmniASR",
            "gguf",
            "CC BY-NC 4.0",
            false,
            "catalog",
        )?;
        insert_model_fixture(
            conn,
            "thura2/freococo-myanmar-asr-onnx",
            "Old name",
            "onnx",
            "Apache-2.0",
            true,
            "catalog",
        )?;
        insert_model_fixture(
            conn,
            "hf-test-model",
            "HF model",
            "qwen3_asr",
            "Apache-2.0",
            false,
            "hf_download",
        )?;
        insert_model_fixture(
            conn,
            "local-user-model",
            "User model",
            "onnx",
            "User-provided",
            true,
            "local_file",
        )?;
        Ok(())
    })
    .expect("seed stale rows");

    register_catalog(&db).expect("register catalog");

    assert!(
        matches!(
            db.get_model("omniasr-burmese-gguf"),
            Err(CoreError::NotFound(_))
        ),
        "stale uninstalled placeholder catalog row should be removed"
    );
    let refreshed = db
        .get_model("thura2/freococo-myanmar-asr-onnx")
        .expect("verified entry kept");
    assert!(refreshed.installed, "install state is preserved");
    assert_eq!(refreshed.name, "Freococo Myanmar ASR (ONNX, verified)");
    let hf = db
        .get_model("hf-test-model")
        .expect("uninstalled hf_download row kept");
    assert_eq!(hf.source_kind, ModelSourceKind::HfDownload);
    assert!(
        db.get_model("local-user-model").is_ok(),
        "custom rows are kept"
    );
}

fn seed_installed_model(
    db: &Database,
    models_dir: &Path,
    model_id: &str,
) -> (ModelMetadata, PathBuf) {
    register_catalog(db).expect("register catalog");
    let entry = find_model(model_id).expect("catalog entry");
    let directory = model_install_dir(models_dir, model_id);
    std::fs::create_dir_all(&directory).expect("model dir");
    let primary = directory.join(entry.filename.clone());
    std::fs::write(&primary, payload(1_000)).expect("primary");
    let vocab = directory.join("vocab.json");
    std::fs::write(&vocab, b"{\"<blank>\": 0}").expect("vocab");
    std::fs::write(directory.join("leftover.part"), b"temp").expect("part");
    std::fs::create_dir_all(directory.join("sub")).expect("subdir");
    std::fs::write(directory.join("sub").join("extra.bin"), b"extra").expect("extra");
    let metadata = installed_metadata(entry, &primary, Some(&vocab), "b".repeat(64));
    db.save_model(&metadata).expect("save installed");
    (metadata, directory)
}

#[test]
fn uninstall_catalog_model_deletes_files_and_resets_row_without_touching_history() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-uninstall").expect("temp dir");
    let model_id = "thura2/freococo-myanmar-asr-onnx";
    let (installed, directory) = seed_installed_model(&db, work.path(), model_id);
    assert!(directory.exists());

    // Transcript history referencing this model.
    let job = db.create_job("/audio/khutba.mp3").expect("job");
    let run = db.create_run(&job.id, Some(model_id)).expect("run");
    let segment = db
        .insert_segment(&run.id, None, 0, 0, 1_000, "မင်္ဂလာပါ")
        .expect("segment");

    let expected_size = directory_size_bytes(&directory);
    assert!(expected_size >= 1_000 + 14 + 4 + 5);

    let outcome = uninstall_catalog_model(&db, model_id, work.path()).expect("uninstall");
    assert_eq!(outcome.freed_bytes, expected_size);
    assert!(!directory.exists());
    assert!(!outcome.model.installed);
    assert!(outcome.model.model_path.is_none());
    assert!(outcome.model.vocab_path.is_none());
    assert!(outcome.model.sha256.is_none());
    // Catalog definition fields survive.
    assert_eq!(outcome.model.name, installed.name);
    assert_eq!(outcome.model.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(outcome.model.backend, Some(ModelBackend::Onnx));
    assert_eq!(outcome.model.source_kind, ModelSourceKind::Catalog);

    // Persisted row matches and history is intact.
    let stored = db.get_model(model_id).expect("reload");
    assert!(!stored.installed);
    assert!(stored.model_path.is_none());
    assert!(stored.sha256.is_none());
    let run_after = db.get_run(&run.id).expect("run kept");
    assert_eq!(run_after.model_id.as_deref(), Some(model_id));
    let segment_after = db.get_segment(segment.id).expect("segment kept");
    assert_eq!(segment_after.raw_text, "မင်္ဂလာပါ");

    // Already-uninstalled rows are a successful no-op.
    let again = uninstall_catalog_model(&db, model_id, work.path()).expect("no-op");
    assert_eq!(again.freed_bytes, 0);
    assert!(!again.model.installed);

    // Re-registering the catalog keeps the uninstalled state.
    register_catalog(&db).expect("re-register");
    let after_register = db.get_model(model_id).expect("reload");
    assert!(!after_register.installed);
    assert!(after_register.model_path.is_none());
}

#[test]
fn uninstall_missing_directory_still_clears_state() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-uninstall-missing").expect("temp dir");
    let model_id = "thura2/freococo-myanmar-asr-onnx";
    let (_, directory) = seed_installed_model(&db, work.path(), model_id);
    std::fs::remove_dir_all(&directory).expect("remove dir");

    let outcome = uninstall_catalog_model(&db, model_id, work.path()).expect("uninstall");
    assert_eq!(outcome.freed_bytes, 0);
    assert!(!outcome.model.installed);
    assert!(outcome.model.model_path.is_none());
    assert!(!db.get_model(model_id).expect("stored").installed);
}

#[test]
fn uninstall_refuses_non_catalog_and_unsafe_paths() {
    let db = Database::open_in_memory().expect("open");
    register_catalog(&db).expect("register");
    let work = TempWorkDir::new("athanscribe-uninstall-safety").expect("temp dir");
    let models_dir = work.path().join("models");
    std::fs::create_dir_all(&models_dir).expect("models dir");

    // Unknown model.
    assert!(matches!(
        uninstall_catalog_model(&db, "no-such-model", &models_dir),
        Err(CoreError::NotFound(_))
    ));

    // Custom models cannot be uninstalled through the catalog path.
    let local_file = work.path().join("mine.onnx");
    std::fs::write(&local_file, b"weights").expect("file");
    let custom = register_custom_model(
        &db,
        &CustomModelSpec {
            name: "Mine".to_string(),
            backend: ModelBackend::Onnx,
            source_kind: ModelSourceKind::LocalFile,
            model_path: local_file.to_string_lossy().to_string(),
            vocab_path: None,
            projector_path: None,
            extra_args: None,
            language: None,
        },
    )
    .expect("custom");
    let err = uninstall_catalog_model(&db, &custom.id, &models_dir)
        .expect_err("custom refused");
    assert!(matches!(err, CoreError::Model(message) if message.contains("custom")));
    assert!(local_file.exists());

    // Symlinked install directory is refused.
    let model_id = "thura2/freococo-myanmar-asr-onnx";
    let outside = work.path().join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("freococo.onnx"), b"weights").expect("outside file");
    let entry = find_model(model_id).expect("entry");
    let symlink_dir = model_install_dir(&models_dir, model_id);
    if make_symlink(&outside, &symlink_dir) {
        let metadata = installed_metadata(
            entry,
            &outside.join("freococo.onnx"),
            None,
            "c".repeat(64),
        );
        db.save_model(&metadata).expect("save");
        let err = uninstall_catalog_model(&db, model_id, &models_dir)
            .expect_err("symlink refused");
        assert!(matches!(err, CoreError::Model(message) if message.contains("symbolic link")));
        assert!(outside.join("freococo.onnx").exists());
        assert!(db.get_model(model_id).expect("row").installed);
        remove_directory_symlink(&symlink_dir).expect("remove symlink");
    } else {
        crate::record_optional_test_skip!(
            uninstall_refuses_non_catalog_and_unsafe_paths,
            "symlink",
            "platform could not create a symlink"
        );
    }

    // Recorded model_path outside the expected install folder is refused.
    std::fs::create_dir_all(&symlink_dir).expect("target dir");
    let elsewhere = models_dir.join("other-model");
    std::fs::create_dir_all(&elsewhere).expect("other dir");
    let other_file = elsewhere.join("weights.onnx");
    std::fs::write(&other_file, b"other weights").expect("other file");
    let metadata = installed_metadata(entry, &other_file, None, "d".repeat(64));
    db.save_model(&metadata).expect("save");
    let err = uninstall_catalog_model(&db, model_id, &models_dir)
        .expect_err("outside path refused");
    assert!(matches!(err, CoreError::Model(message) if message.contains("outside the expected install folder")));
    assert!(other_file.exists());
    assert!(db.get_model(model_id).expect("row").installed);
}

#[test]
fn directory_size_counts_regular_files_only() {
    let work = TempWorkDir::new("athanscribe-dir-size").expect("temp dir");
    let target = work.path().join("target");
    std::fs::create_dir_all(target.join("nested")).expect("dirs");
    std::fs::write(target.join("a.bin"), vec![0u8; 100]).expect("a");
    std::fs::write(target.join("nested").join("b.bin"), vec![0u8; 50]).expect("b");
    let outside = work.path().join("outside.bin");
    std::fs::write(&outside, vec![0u8; 400]).expect("outside");
    let _ = make_symlink(&outside, &target.join("link.bin"));
    assert_eq!(directory_size_bytes(&target), 150);
    assert_eq!(directory_size_bytes(&work.path().join("missing")), 0);
}

fn collect_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => stack.push(path),
                Ok(file_type) if file_type.is_file() => files.push(path),
                _ => {}
            }
        }
    }
    files
}

async fn serve_files_logged(
    files: Vec<(String, Vec<u8>)>,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<Vec<String>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for _ in 0..files.len() {
            let (mut socket, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(_) => break,
            };
            let mut request = vec![0u8; 4096];
            let read = socket.read(&mut request).await.unwrap_or(0);
            let request_text = String::from_utf8_lossy(&request[..read]).to_string();
            let path = request_text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            requests.push(path.clone());
            let body = files
                .iter()
                .find(|(name, _)| {
                    path == format!("/{name}") || path == format!("/{}", name.trim_start_matches('/'))
                })
                .map(|(_, bytes)| bytes.clone());
            let response = match body {
                Some(bytes) => {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let mut response = header.into_bytes();
                    response.extend_from_slice(&bytes);
                    response
                }
                None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            };
            let _ = socket.write_all(&response).await;
            let _ = socket.flush().await;
        }
        requests
    });
    (addr, handle)
}

fn pinned(path: &str, base_url: &str, bytes: &[u8], sha256: Option<String>) -> PinnedFile {
    PinnedFile {
        path: path.to_string(),
        url: format!("{base_url}/{path}"),
        size_bytes: bytes.len() as u64,
        sha256,
    }
}

#[tokio::test]
async fn pinned_files_download_in_order_with_relative_paths() {
    let work = TempWorkDir::new("athanscribe-pinned-order").expect("temp dir");
    let weights = payload(90_000);
    let vocab = b"{\"<blank>\": 0}".to_vec();
    let config = b"{\"model\": true}".to_vec();
    let (addr, server) = serve_files_logged(vec![
        ("nested/weights/weights.onnx".to_string(), weights.clone()),
        ("nested/vocab.json".to_string(), vocab.clone()),
        ("config.json".to_string(), config.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let files = vec![
        pinned(
            "nested/weights/weights.onnx",
            &base_url,
            &weights,
            Some(sha256_hex(&weights)),
        ),
        pinned("nested/vocab.json", &base_url, &vocab, Some(sha256_hex(&vocab))),
        pinned("config.json", &base_url, &config, None),
    ];
    let target = work.path().join("model-dir");

    let downloaded = tokio::time::timeout(
        Duration::from_secs(15),
        download_pinned_files(&files, &target, None, None),
    )
    .await
    .expect("timeout")
    .expect("download");
    let requests = server.await.expect("server");

    assert_eq!(
        requests,
        vec![
            "/nested/weights/weights.onnx".to_string(),
            "/nested/vocab.json".to_string(),
            "/config.json".to_string(),
        ]
    );
    let relative_paths: Vec<&str> = downloaded.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        relative_paths,
        vec!["nested/weights/weights.onnx", "nested/vocab.json", "config.json"]
    );

    let weights_path = target.join("nested").join("weights").join("weights.onnx");
    let vocab_path = target.join("nested").join("vocab.json");
    let config_path = target.join("config.json");
    assert_eq!(std::fs::read(&weights_path).expect("weights"), weights);
    assert_eq!(std::fs::read(&vocab_path).expect("vocab"), vocab);
    assert_eq!(std::fs::read(&config_path).expect("config"), config);
    assert_eq!(downloaded[0].local_path, weights_path);
    assert_eq!(downloaded[1].local_path, vocab_path);
    assert_eq!(downloaded[2].local_path, config_path);
    assert_eq!(downloaded[0].sha256, sha256_hex(&weights));
    assert_eq!(downloaded[1].sha256, sha256_hex(&vocab));
    assert_eq!(downloaded[2].sha256, sha256_hex(&config));
    assert_eq!(downloaded[0].size_bytes, weights.len() as u64);
    assert_eq!(downloaded[2].size_bytes, config.len() as u64);
    for file in &downloaded {
        assert!(
            !target.join(format!("{}.part", file.path)).exists(),
            "temp file for {} must be cleaned up",
            file.path
        );
    }
}

#[tokio::test]
async fn pinned_files_report_aggregate_progress_totals() {
    let work = TempWorkDir::new("athanscribe-pinned-progress").expect("temp dir");
    let weights = payload(140_000);
    let vocab = payload(70_000);
    let (addr, server) = serve_files_logged(vec![
        ("weights.bin".to_string(), weights.clone()),
        ("vocab.json".to_string(), vocab.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let files = vec![
        pinned("weights.bin", &base_url, &weights, None),
        pinned("vocab.json", &base_url, &vocab, None),
    ];
    let (log, callback) = progress_recorder();
    let target = work.path().join("model-dir");
    let expected_total = (weights.len() + vocab.len()) as u64;

    tokio::time::timeout(
        Duration::from_secs(15),
        download_pinned_files(&files, &target, None, Some(&callback)),
    )
    .await
    .expect("timeout")
    .expect("download");
    server.await.expect("server");

    let events = log.lock().expect("lock").clone();
    assert!(events.len() >= 2, "expected progress events: {events:?}");
    assert_eq!(events.first().expect("first").downloaded_bytes, 0);
    assert_eq!(events.first().expect("first").total_bytes, Some(expected_total));
    assert_eq!(events.last().expect("last").downloaded_bytes, expected_total);
    assert_eq!(events.last().expect("last").total_bytes, Some(expected_total));
    assert!(events.windows(2).all(|pair| pair[0].downloaded_bytes <= pair[1].downloaded_bytes));
    assert!(events.iter().all(|event| event.downloaded_bytes <= expected_total));
}

#[tokio::test]
async fn pinned_files_cancel_mid_download_cleans_up_every_file() {
    let work = TempWorkDir::new("athanscribe-pinned-cancel").expect("temp dir");
    let first = payload(1_000);
    let second = payload(200_000);
    let (addr, server) = serve_files_logged(vec![
        ("first.bin".to_string(), first.clone()),
        ("nested/second.bin".to_string(), second.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let files = vec![
        pinned("first.bin", &base_url, &first, Some(sha256_hex(&first))),
        pinned(
            "nested/second.bin",
            &base_url,
            &second,
            Some(sha256_hex(&second)),
        ),
    ];
    let target = work.path().join("model-dir");
    let cancel = CancelToken::new();
    let callback_token = cancel.clone();
    let callback = move |progress: DownloadProgress| {
        if progress.downloaded_bytes > 0 {
            callback_token.cancel();
        }
    };

    let err = tokio::time::timeout(
        Duration::from_secs(15),
        download_pinned_files(&files, &target, Some(&cancel), Some(&callback)),
    )
    .await
    .expect("timeout")
    .expect_err("cancelled");
    server.abort();

    assert!(matches!(err, CoreError::Cancelled), "got {err:?}");
    assert!(
        collect_files(&target).is_empty(),
        "no installed or partial files may remain: {:?}",
        collect_files(&target)
    );
    assert!(!target.join("nested").exists(), "empty subdirectories are cleaned up");
}

#[tokio::test]
async fn pinned_files_cancel_while_waiting_for_response_headers() {
    let work = TempWorkDir::new("athanscribe-pinned-cancel-headers").expect("temp dir");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        if let Ok((_socket, _)) = listener.accept().await {
            let _ = accepted_tx.send(());
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
    let files = vec![PinnedFile {
        path: "nested/slow.bin".to_string(),
        url: format!("http://127.0.0.1:{}/slow.bin", addr.port()),
        size_bytes: 10,
        sha256: None,
    }];
    let target = work.path().join("model-dir");
    let cancel = CancelToken::new();
    let cancel_handle = cancel.clone();
    let cancel_task = tokio::spawn(async move {
        let _ = accepted_rx.await;
        cancel_handle.cancel();
    });

    let err = tokio::time::timeout(
        Duration::from_secs(5),
        download_pinned_files(&files, &target, Some(&cancel), None),
    )
    .await
    .expect("timeout")
    .expect_err("cancelled");
    cancel_task.await.expect("cancel task");
    server.abort();

    assert!(matches!(err, CoreError::Cancelled), "got {err:?}");
    assert!(collect_files(&target).is_empty());
    assert!(!target.join("nested").exists());
}

#[tokio::test]
async fn pinned_files_checksum_mismatch_cleans_up_installed_and_partial_files() {
    let work = TempWorkDir::new("athanscribe-pinned-mismatch").expect("temp dir");
    let first = payload(70_000);
    let second = payload(10_000);
    let (addr, server) = serve_files_logged(vec![
        ("weights/first.bin".to_string(), first.clone()),
        ("nested/second.bin".to_string(), second.clone()),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let wrong_sha = "0".repeat(64);
    let files = vec![
        pinned("weights/first.bin", &base_url, &first, Some(sha256_hex(&first))),
        pinned("nested/second.bin", &base_url, &second, Some(wrong_sha.clone())),
    ];
    let target = work.path().join("model-dir");
    std::fs::create_dir_all(&target).expect("target dir");
    let unrelated_part = target.join("unrelated.part");
    std::fs::write(&unrelated_part, b"keep me").expect("unrelated part");

    let err = tokio::time::timeout(
        Duration::from_secs(15),
        download_pinned_files(&files, &target, None, None),
    )
    .await
    .expect("timeout")
    .expect_err("checksum mismatch");
    server.await.expect("server");

    match err {
        CoreError::ChecksumMismatch { expected, actual } => {
            assert_eq!(expected, wrong_sha);
            assert_eq!(actual, sha256_hex(&second));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        collect_files(&target),
        vec![unrelated_part],
        "only the unrelated pre-existing .part file may remain"
    );
    assert!(!target.join("weights").exists(), "empty subdirectories are cleaned up");
    assert!(!target.join("nested").exists(), "empty subdirectories are cleaned up");
}

#[tokio::test]
async fn catalog_download_keeps_unsafe_filename_validation_message() {
    let work = TempWorkDir::new("athanscribe-catalog-unsafe-name").expect("temp dir");
    let bytes = payload(100);
    let mut entry = test_entry(&bytes, None, "http://127.0.0.1:1/unused");
    entry.filename = "../escape.bin".to_string();
    entry.files[0].filename = "../escape.bin".to_string();

    let err = download_model(&entry, work.path(), None, None)
        .await
        .expect_err("unsafe catalog filename rejected");
    assert!(
        matches!(err, CoreError::InvalidConfig(ref message) if message.contains("unsafe catalog file name")),
        "got {err:?}"
    );
    assert!(!work.path().join("escape.bin").exists());
}

#[tokio::test]
async fn pinned_files_reject_path_traversal_before_downloading() {
    let work = TempWorkDir::new("athanscribe-pinned-traversal").expect("temp dir");
    let target = work.path().join("model-dir");
    let bad_paths = [
        "",
        "..",
        "../escape.bin",
        "nested/../../escape.bin",
        "/absolute.bin",
        "nested//double.bin",
        "nested/./dot.bin",
        "nested/trailing/",
        "windows\\escape.bin",
    ];
    for bad_path in bad_paths {
        let files = vec![PinnedFile {
            path: bad_path.to_string(),
            url: "http://127.0.0.1:1/unused.bin".to_string(),
            size_bytes: 1,
            sha256: None,
        }];
        let err = download_pinned_files(&files, &target, None, None)
            .await
            .expect_err("unsafe path rejected");
        assert!(
            matches!(err, CoreError::InvalidConfig(_)),
            "path `{bad_path}` gave {err:?}"
        );
    }

    // Every path is validated before the first request is made.
    let files = vec![
        PinnedFile {
            path: "valid.bin".to_string(),
            url: "http://127.0.0.1:1/valid.bin".to_string(),
            size_bytes: 1,
            sha256: None,
        },
        PinnedFile {
            path: "nested/../escape.bin".to_string(),
            url: "http://127.0.0.1:1/escape.bin".to_string(),
            size_bytes: 1,
            sha256: None,
        },
    ];
    let err = download_pinned_files(&files, &target, None, None)
        .await
        .expect_err("traversal in later entry rejected");
    assert!(matches!(err, CoreError::InvalidConfig(_)), "got {err:?}");

    assert!(collect_files(&target).is_empty());
    assert!(!work.path().join("escape.bin").exists());
}

fn hf_file(path: &str, size_bytes: u64, role: HfFileRole) -> HfModelFile {
    HfModelFile {
        path: path.to_string(),
        size_bytes,
        sha256: None,
        role,
        backend: None,
    }
}

#[tokio::test]
async fn hf_download_model_registers_not_installed_with_pinned_fields() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-download").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_sha = "c".repeat(64);
    let mut main = hf_file("onnx/model.onnx", 100, HfFileRole::Main);
    main.sha256 = Some(main_sha.clone());
    let spec = HfDownloadModelSpec {
        repo_id: "owner/burmese-onnx".to_string(),
        revision: "abc123def".to_string(),
        name: "  Burmese ONNX  ".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![main, hf_file("vocab.json", 20, HfFileRole::Vocab)],
        extra_args: Some("  --threads 2  ".to_string()),
        language: None,
    };

    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    assert!(registered.id.starts_with("hf-"));
    assert_eq!(registered.name, "Burmese ONNX");
    assert_eq!(registered.source_kind, ModelSourceKind::HfDownload);
    assert_eq!(registered.backend, Some(ModelBackend::Onnx));
    assert!(!registered.installed);
    assert_eq!(registered.language, "my");
    assert_eq!(registered.hf_repo.as_deref(), Some("owner/burmese-onnx"));
    assert_eq!(registered.hf_revision.as_deref(), Some("abc123def"));
    assert_eq!(registered.hf_files, spec.files);
    assert_eq!(registered.size_bytes, Some(120));
    assert_eq!(registered.sha256.as_deref(), Some(main_sha.as_str()));
    assert_eq!(registered.extra_args.as_deref(), Some("--threads 2"));
    assert!(
        registered
            .description
            .as_deref()
            .unwrap_or("")
            .contains("owner/burmese-onnx")
    );
    let model_dir = model_install_dir(&models_dir, &registered.id);
    assert_eq!(
        registered.model_path.as_deref(),
        Some(model_dir.join("onnx/model.onnx").to_string_lossy().as_ref())
    );
    assert_eq!(
        registered.vocab_path.as_deref(),
        Some(model_dir.join("vocab.json").to_string_lossy().as_ref())
    );

    let stored = db.get_model(&registered.id).expect("stored");
    assert_eq!(stored, registered);
    let listed = db.list_models().expect("list");
    assert!(listed.iter().any(|model| model.id == registered.id));
    let err = verify_installed_model(&stored)
        .await
        .expect_err("not installed yet");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("not installed yet")),
        "got {err:?}"
    );

    // Whisper GGUF registration records no vocabulary path.
    let gguf_spec = HfDownloadModelSpec {
        repo_id: "owner/whisper-gguf".to_string(),
        revision: "rev-2".to_string(),
        name: "Whisper GGUF".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file("whisper-q4_k_m.gguf", 50, HfFileRole::Main)],
        extra_args: None,
        language: Some("en".to_string()),
    };
    let gguf = register_hf_download_model(&db, &gguf_spec, &models_dir).expect("gguf");
    assert_eq!(gguf.backend, Some(ModelBackend::Gguf));
    assert_eq!(gguf.vocab_path, None);
    assert_eq!(gguf.language, "en");
    assert_eq!(gguf.size_bytes, Some(50));

    // Removing an hf_download registration goes through the app-owned
    // removal path; remove_custom_model refuses it to avoid orphaning files.
    assert!(matches!(
        remove_custom_model(&db, &registered.id),
        Err(CoreError::InvalidConfig(_))
    ));
    assert!(remove_hf_download_model(&db, &registered.id, &models_dir).expect("remove"));
    assert!(matches!(db.get_model(&registered.id), Err(CoreError::NotFound(_))));
    assert!(db.get_model(&gguf.id).is_ok());
}

#[test]
fn hf_download_model_rejects_invalid_selections() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-validation").expect("temp dir");
    let models_dir = work.path().join("models");
    let base = HfDownloadModelSpec {
        repo_id: "owner/repo".to_string(),
        revision: "rev".to_string(),
        name: "Model".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file("model.gguf", 10, HfFileRole::Main)],
        extra_args: None,
        language: None,
    };

    let invalid = [
        HfDownloadModelSpec {
            repo_id: "noslash".to_string(),
            ..base.clone()
        },
        HfDownloadModelSpec {
            revision: "   ".to_string(),
            ..base.clone()
        },
        HfDownloadModelSpec {
            name: "  ".to_string(),
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: Vec::new(),
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![
                hf_file("model.gguf", 10, HfFileRole::Main),
                hf_file("model.gguf", 10, HfFileRole::Main),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![
                hf_file("model.gguf", 10, HfFileRole::Main),
                hf_file("other.gguf", 10, HfFileRole::Main),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![hf_file("model.gguf", 10, HfFileRole::Other)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Onnx,
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![
                hf_file("model.gguf", 10, HfFileRole::Main),
                hf_file("vocab.json", 5, HfFileRole::Vocab),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![hf_file("model.bin", 10, HfFileRole::Main)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Onnx,
            files: vec![hf_file("model.onnx", 10, HfFileRole::Main)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Onnx,
            files: vec![
                hf_file("model.onnx", 10, HfFileRole::Main),
                hf_file("vocab.json", 5, HfFileRole::Vocab),
                hf_file("mmproj.gguf", 5, HfFileRole::Mmproj),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Seamless,
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::TinyAsr,
            files: vec![hf_file("my.tzf.gz", 10, HfFileRole::Main)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Gguf,
            files: vec![HfModelFile {
                path: "qwen.gguf".to_string(),
                size_bytes: 10,
                sha256: None,
                role: HfFileRole::Main,
                backend: Some(ModelBackend::Qwen3Asr),
            }],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Qwen3Asr,
            files: vec![hf_file("model.gguf", 10, HfFileRole::Main)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Qwen3Asr,
            files: vec![
                hf_file("model.gguf", 10, HfFileRole::Main),
                hf_file("mmproj-f16.gguf", 5, HfFileRole::Mmproj),
                hf_file("mmproj-Q8_0.gguf", 5, HfFileRole::Mmproj),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Qwen3Asr,
            files: vec![
                hf_file("model.gguf", 10, HfFileRole::Main),
                hf_file("mmproj-f16.gguf", 5, HfFileRole::Mmproj),
                hf_file("vocab.json", 5, HfFileRole::Vocab),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            backend: ModelBackend::Qwen3Asr,
            files: vec![
                hf_file("model.onnx", 10, HfFileRole::Main),
                hf_file("mmproj-f16.gguf", 5, HfFileRole::Mmproj),
            ],
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![hf_file("../escape.gguf", 10, HfFileRole::Main)],
            ..base.clone()
        },
        HfDownloadModelSpec {
            files: vec![hf_file("/absolute.gguf", 10, HfFileRole::Main)],
            ..base.clone()
        },
    ];
    for spec in invalid {
        let err = register_hf_download_model(&db, &spec, &models_dir)
            .expect_err("invalid selection");
        assert!(
            matches!(err, CoreError::InvalidConfig(_)),
            "spec {:?} gave {err:?}",
            spec
        );
    }
    assert!(db.list_models().expect("list").is_empty());
}

#[tokio::test]
async fn hf_download_model_downloads_pinned_files_records_checksums_and_verifies() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-download-files").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_bytes = payload(140_000);
    let vocab_bytes = b"{\"<blank>\": 0, \"1\": \"ka\"}".to_vec();
    let main_sha = sha256_hex(&main_bytes);
    let vocab_sha = sha256_hex(&vocab_bytes);
    let mut main = hf_file(
        "onnx/model.onnx",
        main_bytes.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(main_sha.clone());
    let vocab = hf_file(
        "vocab.json",
        vocab_bytes.len() as u64,
        HfFileRole::Vocab,
    );
    let spec = HfDownloadModelSpec {
        repo_id: "owner/onnx-model".to_string(),
        revision: "rev-1".to_string(),
        name: "Repo ONNX".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![main, vocab],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let (addr, server) = serve_files_logged(vec![
        (
            "owner/onnx-model/resolve/rev-1/onnx/model.onnx".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/onnx-model/resolve/rev-1/vocab.json".to_string(),
            vocab_bytes.clone(),
        ),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let (log, callback) = progress_recorder();

    let stored = tokio::time::timeout(
        Duration::from_secs(15),
        download_hf_download_model_at(
            &db,
            &registered.id,
            &models_dir,
            &base_url,
            None,
            None,
            Some(&callback),
        ),
    )
    .await
    .expect("timeout")
    .expect("download");
    let requests = server.await.expect("server");

    assert_eq!(
        requests,
        vec![
            "/owner/onnx-model/resolve/rev-1/onnx/model.onnx".to_string(),
            "/owner/onnx-model/resolve/rev-1/vocab.json".to_string(),
        ]
    );
    let model_dir = model_install_dir(&models_dir, &registered.id);
    let main_path = model_dir.join("onnx").join("model.onnx");
    let vocab_path = model_dir.join("vocab.json");
    assert_eq!(std::fs::read(&main_path).expect("main"), main_bytes);
    assert_eq!(std::fs::read(&vocab_path).expect("vocab"), vocab_bytes);

    assert!(stored.installed);
    assert_same_path(stored.model_path.as_deref(), &main_path);
    assert_same_path(stored.vocab_path.as_deref(), &vocab_path);
    let expected_total = (main_bytes.len() + vocab_bytes.len()) as u64;
    assert_eq!(stored.size_bytes, Some(expected_total));
    assert_eq!(stored.sha256.as_deref(), Some(main_sha.as_str()));
    assert_eq!(stored.hf_repo.as_deref(), Some("owner/onnx-model"));
    assert_eq!(stored.hf_revision.as_deref(), Some("rev-1"));
    let stored_main = stored
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Main)
        .expect("main file recorded");
    assert_eq!(stored_main.size_bytes, main_bytes.len() as u64);
    assert_eq!(stored_main.sha256.as_deref(), Some(main_sha.as_str()));
    let stored_vocab = stored
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Vocab)
        .expect("vocab file recorded");
    assert_eq!(stored_vocab.size_bytes, vocab_bytes.len() as u64);
    assert_eq!(
        stored_vocab.sha256.as_deref(),
        Some(vocab_sha.as_str()),
        "actual checksum is recorded for files without an LFS digest"
    );
    assert_eq!(db.get_model(&registered.id).expect("stored row"), stored);

    let events = log.lock().expect("lock").clone();
    assert_eq!(
        events.first().expect("first").total_bytes,
        Some(expected_total)
    );
    assert_eq!(
        events.last().expect("last").downloaded_bytes,
        expected_total
    );

    verify_installed_model(&stored)
        .await
        .expect("fresh download verifies");

    let mut tampered_bytes = main_bytes.clone();
    tampered_bytes[0] ^= 0xff;
    std::fs::write(&main_path, &tampered_bytes).expect("tamper");
    let err = verify_installed_model(&stored)
        .await
        .expect_err("checksum mismatch");
    let message = err.to_string();
    assert!(
        message.contains("checksum") && message.contains("onnx/model.onnx"),
        "{message}"
    );

    std::fs::write(&main_path, &main_bytes[..10]).expect("truncate");
    let err = verify_installed_model(&stored)
        .await
        .expect_err("size mismatch");
    let message = err.to_string();
    assert!(
        message.contains("bytes") && message.contains("onnx/model.onnx"),
        "{message}"
    );
    std::fs::write(&main_path, &main_bytes).expect("restore main");

    std::fs::remove_file(&vocab_path).expect("remove vocab");
    let err = verify_installed_model(&stored)
        .await
        .expect_err("missing file");
    let message = err.to_string();
    assert!(
        message.contains("missing") && message.contains("vocab.json"),
        "{message}"
    );
}

#[tokio::test]
async fn hf_download_sends_token_as_bearer_for_file_requests() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-download-token").expect("temp dir");
    let models_dir = work.path().join("models");
    let bytes = payload(2_000);
    let spec = HfDownloadModelSpec {
        repo_id: "owner/gated-download".to_string(),
        revision: "rev-token".to_string(),
        name: "Gated GGUF".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file(
            "model.gguf",
            bytes.len() as u64,
            HfFileRole::Main,
        )],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen_auth = Arc::new(Mutex::new(None));
    let seen_for_server = Arc::clone(&seen_auth);
    let body = bytes.clone();
    let server = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buffer = vec![0u8; 4096];
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            let text = String::from_utf8_lossy(&buffer[..read]).to_string();
            for line in text.lines() {
                if let Some((name, value)) = line.split_once(':')
                    && name.trim().eq_ignore_ascii_case("authorization")
                {
                    *seen_for_server.lock().expect("lock") = Some(value.trim().to_string());
                }
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let mut response = header.into_bytes();
            response.extend_from_slice(&body);
            let _ = socket.write_all(&response).await;
            let _ = socket.flush().await;
        }
    });
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let stored = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url,
        Some("hf_secret_token"),
        None,
        None,
    )
    .await
    .expect("download");
    server.await.expect("server");

    assert_eq!(
        seen_auth.lock().expect("lock").as_deref(),
        Some("Bearer hf_secret_token")
    );
    assert!(stored.installed);
}

#[tokio::test]
async fn hf_download_cancel_leaves_no_partial_files() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-download-cancel").expect("temp dir");
    let models_dir = work.path().join("models");
    let bytes = payload(200_000);
    let spec = HfDownloadModelSpec {
        repo_id: "owner/cancel-model".to_string(),
        revision: "rev-cancel".to_string(),
        name: "Cancel GGUF".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file(
            "model.gguf",
            bytes.len() as u64,
            HfFileRole::Main,
        )],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let (addr, server) = serve_files_logged(vec![(
        "owner/cancel-model/resolve/rev-cancel/model.gguf".to_string(),
        bytes.clone(),
    )])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let cancel = CancelToken::new();
    let callback_token = cancel.clone();
    let callback = move |progress: DownloadProgress| {
        if progress.downloaded_bytes > 0 {
            callback_token.cancel();
        }
    };

    let err = tokio::time::timeout(
        Duration::from_secs(15),
        download_hf_download_model_at(
            &db,
            &registered.id,
            &models_dir,
            &base_url,
            None,
            Some(&cancel),
            Some(&callback),
        ),
    )
    .await
    .expect("timeout")
    .expect_err("cancelled");
    server.abort();

    assert!(matches!(err, CoreError::Cancelled), "got {err:?}");
    let model_dir = model_install_dir(&models_dir, &registered.id);
    assert!(
        collect_files(&model_dir).is_empty(),
        "no partial or installed files may remain"
    );
    let stored = db.get_model(&registered.id).expect("row");
    assert!(!stored.installed);
    assert_eq!(stored.hf_revision.as_deref(), Some("rev-cancel"));
}

#[tokio::test]
async fn hf_download_uninstall_deletes_files_keeps_pinned_registration_and_allows_redownload() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-uninstall").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_bytes = payload(120_000);
    let vocab_bytes = b"{\"0\": \"<blank>\"}".to_vec();
    let mut main = hf_file(
        "model.onnx",
        main_bytes.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(sha256_hex(&main_bytes));
    let spec = HfDownloadModelSpec {
        repo_id: "owner/keep-model".to_string(),
        revision: "rev-keep".to_string(),
        name: "Keep ONNX".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![
            main,
            hf_file(
                "vocab.json",
                vocab_bytes.len() as u64,
                HfFileRole::Vocab,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let (addr, server) = serve_files_logged(vec![
        (
            "owner/keep-model/resolve/rev-keep/model.onnx".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/keep-model/resolve/rev-keep/vocab.json".to_string(),
            vocab_bytes.clone(),
        ),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let stored = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect("download");
    server.await.expect("server");

    let model_dir = model_install_dir(&models_dir, &registered.id);
    assert!(model_dir.is_dir());
    let freed = directory_size_bytes(&model_dir);
    let outcome = uninstall_catalog_model(&db, &registered.id, &models_dir).expect("uninstall");
    assert_eq!(outcome.freed_bytes, freed);
    assert!(!model_dir.exists());
    assert!(!outcome.model.installed);
    assert_eq!(outcome.model.model_path, None);
    assert_eq!(outcome.model.vocab_path, None);
    assert_eq!(outcome.model.sha256, None);
    assert_eq!(outcome.model.hf_repo.as_deref(), Some("owner/keep-model"));
    assert_eq!(outcome.model.hf_revision.as_deref(), Some("rev-keep"));
    assert_eq!(outcome.model.hf_files, stored.hf_files);
    assert_eq!(outcome.model.backend, Some(ModelBackend::Onnx));
    let persisted = db.get_model(&registered.id).expect("row kept");
    assert!(!persisted.installed);
    assert_eq!(persisted.hf_revision.as_deref(), Some("rev-keep"));
    assert_eq!(persisted.hf_files, stored.hf_files);

    let (addr2, server2) = serve_files_logged(vec![
        (
            "owner/keep-model/resolve/rev-keep/model.onnx".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/keep-model/resolve/rev-keep/vocab.json".to_string(),
            vocab_bytes.clone(),
        ),
    ])
    .await;
    let base_url2 = format!("http://127.0.0.1:{}", addr2.port());
    let again = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url2,
        None,
        None,
        None,
    )
    .await
    .expect("re-download");
    server2.await.expect("server");
    assert!(again.installed);
    assert_eq!(
        again.model_path.as_deref(),
        Some(model_dir.join("model.onnx").to_string_lossy().as_ref())
    );
    assert_eq!(
        again.vocab_path.as_deref(),
        Some(model_dir.join("vocab.json").to_string_lossy().as_ref())
    );
    verify_installed_model(&again).await.expect("verifies again");
}

#[test]
fn hf_download_remove_deletes_app_folder_and_row_and_refuses_unsafe_paths() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-remove").expect("temp dir");
    let models_dir = work.path().join("models");
    std::fs::create_dir_all(&models_dir).expect("models dir");

    let spec = HfDownloadModelSpec {
        repo_id: "owner/rm-model".to_string(),
        revision: "rev-rm".to_string(),
        name: "Remove GGUF".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file("model.gguf", 4, HfFileRole::Main)],
        extra_args: None,
        language: None,
    };
    let model = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let model_dir = model_install_dir(&models_dir, &model.id);
    std::fs::create_dir_all(&model_dir).expect("model dir");
    std::fs::write(model_dir.join("model.gguf"), b"data").expect("model file");
    let stale_dir = models_dir.join(format!(
        ".{}-update-stale",
        model_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "model".to_string())
    ));
    std::fs::create_dir_all(&stale_dir).expect("stale update dir");
    std::fs::write(stale_dir.join("old.gguf"), b"stale").expect("stale file");
    let sibling = models_dir.join("other-model");
    std::fs::create_dir_all(&sibling).expect("sibling dir");
    std::fs::write(sibling.join("keep.bin"), b"keep").expect("sibling file");
    let user_file = work.path().join("user.bin");
    std::fs::write(&user_file, b"user").expect("user file");

    assert!(remove_hf_download_model(&db, &model.id, &models_dir).expect("remove"));
    assert!(!model_dir.exists());
    assert!(
        !stale_dir.exists(),
        "stale hidden update/backup generations are cleaned on remove"
    );
    assert!(sibling.join("keep.bin").exists());
    assert!(user_file.exists());
    assert!(matches!(
        db.get_model(&model.id),
        Err(CoreError::NotFound(_))
    ));

    assert!(matches!(
        remove_hf_download_model(&db, "missing", &models_dir),
        Err(CoreError::NotFound(_))
    ));
    register_catalog(&db).expect("catalog");
    let err = remove_hf_download_model(&db, "thura2/freococo-myanmar-asr-onnx", &models_dir)
        .expect_err("catalog refused");
    assert!(matches!(err, CoreError::Model(ref message) if message.contains("catalog")));

    let local_file = work.path().join("mine.onnx");
    std::fs::write(&local_file, b"weights").expect("local file");
    let local = register_custom_model(
        &db,
        &CustomModelSpec {
            name: "Mine".to_string(),
            backend: ModelBackend::Onnx,
            source_kind: ModelSourceKind::LocalFile,
            model_path: local_file.to_string_lossy().to_string(),
            vocab_path: None,
            projector_path: None,
            extra_args: None,
            language: None,
        },
    )
    .expect("local custom");
    let err = remove_hf_download_model(&db, &local.id, &models_dir)
        .expect_err("local custom refused");
    assert!(matches!(
        err,
        CoreError::Model(ref message) if message.contains("not a Hugging Face download model")
    ));
    assert!(remove_custom_model(&db, &local.id).expect("remove local custom"));
    assert!(
        local_file.exists(),
        "legacy local custom removal keeps its files"
    );

    let spec2 = HfDownloadModelSpec {
        repo_id: "owner/symlink-model".to_string(),
        revision: "rev-2".to_string(),
        name: "Symlink GGUF".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file("model.gguf", 4, HfFileRole::Main)],
        extra_args: None,
        language: None,
    };
    let model2 = register_hf_download_model(&db, &spec2, &models_dir).expect("register 2");
    let dir2 = model_install_dir(&models_dir, &model2.id);
    let outside = work.path().join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("model.gguf"), b"data").expect("outside file");
    if make_symlink(&outside, &dir2) {
        let err = remove_hf_download_model(&db, &model2.id, &models_dir)
            .expect_err("symlink refused");
        assert!(
            matches!(err, CoreError::Model(ref message) if message.contains("symbolic link"))
        );
        assert!(outside.join("model.gguf").exists());
        assert!(db.get_model(&model2.id).is_ok());
        remove_directory_symlink(&dir2).expect("remove symlink");
    } else {
        crate::record_optional_test_skip!(
            hf_download_remove_deletes_app_folder_and_row_and_refuses_unsafe_paths,
            "symlink",
            "platform could not create a symlink"
        );
    }
    std::fs::create_dir_all(&dir2).expect("dir2");

    let elsewhere = models_dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    let elsewhere_file = elsewhere.join("model.gguf");
    std::fs::write(&elsewhere_file, b"elsewhere").expect("elsewhere file");
    let mut metadata = db.get_model(&model2.id).expect("model2 row");
    metadata.model_path = Some(elsewhere_file.to_string_lossy().to_string());
    db.save_model(&metadata).expect("save outside path");
    let err = remove_hf_download_model(&db, &model2.id, &models_dir)
        .expect_err("outside path refused");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("outside the expected install folder"))
    );
    assert!(elsewhere_file.exists());
    assert!(db.get_model(&model2.id).is_ok());
}

#[tokio::test]
async fn hf_download_failure_clears_previous_install_files_and_state() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-redownload-failure").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_bytes = payload(10_000);
    let vocab_bytes = b"{\"0\": \"<blank>\"}".to_vec();
    let mut main = hf_file(
        "model.onnx",
        main_bytes.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(sha256_hex(&main_bytes));
    let spec = HfDownloadModelSpec {
        repo_id: "owner/redownload".to_string(),
        revision: "rev".to_string(),
        name: "Redownload ONNX".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![
            main,
            hf_file(
                "vocab.json",
                vocab_bytes.len() as u64,
                HfFileRole::Vocab,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let (addr, server) = serve_files_logged(vec![
        (
            "owner/redownload/resolve/rev/model.onnx".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/redownload/resolve/rev/vocab.json".to_string(),
            vocab_bytes.clone(),
        ),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let first = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect("first download");
    server.await.expect("server");
    assert!(first.installed);
    let model_dir = model_install_dir(&models_dir, &registered.id);
    assert!(model_dir.is_dir());

    // The second download succeeds for the main file and fails for the
    // vocabulary; all files from the earlier install must be removed.
    let (addr2, server2) = serve_files_logged(vec![
        (
            "owner/redownload/resolve/rev/model.onnx".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/redownload/resolve/rev/unused.bin".to_string(),
            b"unused".to_vec(),
        ),
    ])
    .await;
    let base_url2 = format!("http://127.0.0.1:{}", addr2.port());
    let err = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url2,
        None,
        None,
        None,
    )
    .await
    .expect_err("second file missing");
    server2.await.expect("server");
    assert!(err.to_string().contains("404"), "{err}");
    assert!(
        collect_files(&model_dir).is_empty(),
        "old and partial files must be removed after a failed re-download"
    );
    assert!(!model_dir.exists());

    let stored = db.get_model(&registered.id).expect("row");
    assert!(!stored.installed);
    assert_eq!(stored.model_path, None);
    assert_eq!(stored.vocab_path, None);
    assert_eq!(stored.sha256, None);
    assert_eq!(stored.hf_repo.as_deref(), Some("owner/redownload"));
    assert_eq!(stored.hf_revision.as_deref(), Some("rev"));
    assert_eq!(stored.hf_files, first.hf_files);

    let outcome = uninstall_catalog_model(&db, &registered.id, &models_dir)
        .expect("uninstall no-op after failed download");
    assert_eq!(outcome.freed_bytes, 0);
    assert!(!outcome.model.installed);
}

struct UpdateHfServer {
    addr: std::net::SocketAddr,
    handle: tokio::task::JoinHandle<()>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl UpdateHfServer {
    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("lock").clone()
    }
}

impl Drop for UpdateHfServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn start_update_hf_server(
    repo_id: &str,
    head_sha: &str,
    tree: Vec<(&str, u64, Option<&str>)>,
    files: Vec<(&str, Vec<u8>)>,
) -> UpdateHfServer {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let repo_id = repo_id.to_string();
    let head_sha = head_sha.to_string();
    let tree_json = serde_json::Value::Array(
        tree.into_iter()
            .map(|(path, size, oid)| {
                let mut entry = serde_json::json!({"type": "file", "path": path, "size": size});
                if let Some(oid) = oid {
                    entry["lfs"] = serde_json::json!({"oid": oid, "size": size});
                }
                entry
            })
            .collect(),
    );
    let files: std::collections::HashMap<String, Vec<u8>> = files
        .into_iter()
        .map(|(path, bytes)| (path.to_string(), bytes))
        .collect();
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
            let target = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            requests_for_task
                .lock()
                .expect("lock")
                .push(target.clone());
            let path_only = target.split('?').next().unwrap_or("/").to_string();
            let info_path = format!("/api/models/{repo_id}");
            let tree_prefix = format!("/api/models/{repo_id}/tree/");
            let resolve_marker = format!("/{repo_id}/resolve/");
            let (status, content_type, body) = if path_only == info_path {
                (
                    200u16,
                    "application/json",
                    serde_json::to_vec(&serde_json::json!({"sha": head_sha})).expect("json"),
                )
            } else if path_only.starts_with(&tree_prefix) {
                (
                    200u16,
                    "application/json",
                    serde_json::to_vec(&tree_json).expect("json"),
                )
            } else if let Some(rest) = path_only.strip_prefix(&resolve_marker) {
                let path = rest.split_once('/').map(|(_, path)| path).unwrap_or("");
                match files.get(path) {
                    Some(bytes) => (200u16, "application/octet-stream", bytes.clone()),
                    None => (404u16, "application/octet-stream", Vec::new()),
                }
            } else {
                (404u16, "application/json", Vec::new())
            };
            let reason = match status {
                200 => "OK",
                404 => "Not Found",
                _ => "Error",
            };
            let header = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let mut response = header.into_bytes();
            response.extend_from_slice(&body);
            let _ = socket.write_all(&response).await;
            let _ = socket.flush().await;
        }
    });
    UpdateHfServer {
        addr,
        handle,
        requests,
    }
}

async fn install_hf_onnx_at_revision(
    db: &Database,
    models_dir: &Path,
    repo_id: &str,
    revision: &str,
    main_bytes: &[u8],
    vocab_bytes: &[u8],
) -> ModelMetadata {
    let main_oid = sha256_hex(main_bytes);
    let mut main = hf_file(
        "onnx/model.onnx",
        main_bytes.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(main_oid.clone());
    let spec = HfDownloadModelSpec {
        repo_id: repo_id.to_string(),
        revision: revision.to_string(),
        name: "Update target".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![
            main,
            hf_file("vocab.json", vocab_bytes.len() as u64, HfFileRole::Vocab),
        ],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(db, &spec, models_dir).expect("register");
    let server = start_update_hf_server(
        repo_id,
        revision,
        vec![
            ("onnx/model.onnx", main_bytes.len() as u64, Some(main_oid.as_str())),
            ("vocab.json", vocab_bytes.len() as u64, None),
        ],
        vec![
            ("onnx/model.onnx", main_bytes.to_vec()),
            ("vocab.json", vocab_bytes.to_vec()),
        ],
    )
    .await;
    let base_url = server.base_url();
    download_hf_download_model_at(db, &registered.id, models_dir, &base_url, None, None, None)
        .await
        .expect("initial download")
}

#[tokio::test]
async fn hf_update_check_reports_up_to_date_and_available_revisions_best_effort() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-update-check").expect("temp dir");
    let models_dir = work.path().join("models");
    register_catalog(&db).expect("catalog");
    for (name, revision) in [("Current model", "rev-2"), ("Outdated model", "rev-1")] {
        let spec = HfDownloadModelSpec {
            repo_id: "owner/check-model".to_string(),
            revision: revision.to_string(),
            name: name.to_string(),
            backend: ModelBackend::Gguf,
            files: vec![hf_file("model.gguf", 10, HfFileRole::Main)],
            extra_args: None,
            language: None,
        };
        register_hf_download_model(&db, &spec, &models_dir).expect("register");
    }
    let server = start_update_hf_server("owner/check-model", "rev-2", Vec::new(), Vec::new())
        .await;
    let states = check_hf_model_updates_at(&db, &server.base_url(), None)
        .await
        .expect("check updates");
    assert_eq!(states.len(), 2, "only hf_download models are checked");
    let current = states
        .iter()
        .find(|state| state.pinned_revision == "rev-2")
        .expect("current state");
    assert!(!current.update_available);
    assert_eq!(current.latest_sha, "rev-2");
    let outdated = states
        .iter()
        .find(|state| state.pinned_revision == "rev-1")
        .expect("outdated state");
    assert!(outdated.update_available);
    assert_eq!(outdated.latest_sha, "rev-2");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let offline_addr = listener.local_addr().expect("addr");
    drop(listener);
    let offline = check_hf_model_updates_at(
        &db,
        &format!("http://127.0.0.1:{}", offline_addr.port()),
        None,
    )
    .await
    .expect("best-effort offline check");
    assert!(offline.is_empty());
}

#[tokio::test]
async fn hf_update_replaces_files_removes_stale_content_and_updates_checksums() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-update-replace").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(4_000);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/update-model",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    std::fs::write(model_dir.join("stale.bin"), b"stale").expect("stale file");

    let new_main = payload(9_000);
    let new_vocab = b"new vocab".to_vec();
    let new_main_sha = sha256_hex(&new_main);
    let new_vocab_sha = sha256_hex(&new_vocab);
    let server = start_update_hf_server(
        "owner/update-model",
        "rev-2",
        vec![
            (
                "onnx/model.onnx",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("vocab.json", new_vocab.len() as u64, None),
        ],
        vec![
            ("onnx/model.onnx", new_main.clone()),
            ("vocab.json", new_vocab.clone()),
        ],
    )
    .await;
    let outcome = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("update");
    assert!(!outcome.needs_repick);
    assert!(outcome.missing_files.is_empty());
    assert_eq!(outcome.latest_sha, "rev-2");
    assert_eq!(outcome.repo_id, "owner/update-model");

    let updated = db.get_model(&installed.id).expect("stored row");
    assert_eq!(updated.hf_revision.as_deref(), Some("rev-2"));
    assert!(updated.installed);
    assert_eq!(
        updated.size_bytes,
        Some((new_main.len() + new_vocab.len()) as u64)
    );
    assert_eq!(updated.sha256.as_deref(), Some(new_main_sha.as_str()));
    assert!(
        updated
            .description
            .as_deref()
            .unwrap_or("")
            .contains("rev-2")
    );
    let main_record = updated
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Main)
        .expect("main record");
    assert_eq!(main_record.size_bytes, new_main.len() as u64);
    assert_eq!(main_record.sha256.as_deref(), Some(new_main_sha.as_str()));
    let vocab_record = updated
        .hf_files
        .iter()
        .find(|file| file.role == HfFileRole::Vocab)
        .expect("vocab record");
    assert_eq!(vocab_record.size_bytes, new_vocab.len() as u64);
    assert_eq!(vocab_record.sha256.as_deref(), Some(new_vocab_sha.as_str()));

    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("new main"),
        new_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("new vocab"),
        new_vocab
    );
    assert!(!model_dir.join("stale.bin").exists(), "stale files are removed");
    let hidden_leftovers: Vec<String> = std::fs::read_dir(&models_dir)
        .expect("models dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(hidden_leftovers.is_empty(), "{hidden_leftovers:?}");
    verify_installed_model(&updated)
        .await
        .expect("updated model verifies");
}

#[tokio::test]
async fn hf_update_vanished_file_returns_repick_and_keeps_working_files() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-update-vanished").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(3_000);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/vanish-model",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let new_main = payload(5_000);
    let new_main_sha = sha256_hex(&new_main);
    let server = start_update_hf_server(
        "owner/vanish-model",
        "rev-2",
        vec![(
            "onnx/model.onnx",
            new_main.len() as u64,
            Some(new_main_sha.as_str()),
        )],
        vec![("onnx/model.onnx", new_main)],
    )
    .await;
    let outcome = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("update outcome");
    assert!(outcome.needs_repick);
    assert_eq!(outcome.missing_files, vec!["vocab.json".to_string()]);
    assert_eq!(outcome.latest_sha, "rev-2");
    assert_eq!(outcome.repo_id, "owner/vanish-model");
    assert_eq!(outcome.model, None);

    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("old main"),
        old_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("old vocab"),
        old_vocab
    );
    let stored = db.get_model(&installed.id).expect("row");
    assert_eq!(stored.hf_revision.as_deref(), Some("rev-1"));
    assert!(stored.installed);
    assert_eq!(stored, installed);
}

#[tokio::test]
async fn hf_update_failure_keeps_old_files_and_revision_intact() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-update-failure").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(3_500);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/fail-model",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let new_main = payload(6_000);
    let new_vocab = b"new vocab".to_vec();
    let new_main_sha = sha256_hex(&new_main);
    // The tree lists both files, but only the main file can be served.
    let server = start_update_hf_server(
        "owner/fail-model",
        "rev-2",
        vec![
            (
                "onnx/model.onnx",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("vocab.json", new_vocab.len() as u64, None),
        ],
        vec![("onnx/model.onnx", new_main)],
    )
    .await;
    let err = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect_err("update failure");
    assert!(err.to_string().contains("404"), "{err}");

    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("old main"),
        old_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("old vocab"),
        old_vocab
    );
    let stored = db.get_model(&installed.id).expect("row");
    assert_eq!(stored, installed);
    assert_eq!(stored.hf_revision.as_deref(), Some("rev-1"));
    assert!(stored.installed);
    let hidden_leftovers: Vec<String> = std::fs::read_dir(&models_dir)
        .expect("models dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(hidden_leftovers.is_empty(), "{hidden_leftovers:?}");
    verify_installed_model(&stored)
        .await
        .expect("old model still verifies");
}

#[tokio::test]
async fn hf_repick_updates_existing_model_record_for_vanished_files() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-repick").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(2_500);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/repick-model",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let new_main = payload(4_500);
    let new_vocab = b"new vocab".to_vec();
    let new_main_sha = sha256_hex(&new_main);
    let server = start_update_hf_server(
        "owner/repick-model",
        "rev-2",
        vec![
            (
                "onnx/new-model.onnx",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("vocab_new.json", new_vocab.len() as u64, None),
        ],
        vec![
            ("onnx/new-model.onnx", new_main.clone()),
            ("vocab_new.json", new_vocab.clone()),
        ],
    )
    .await;
    let base_url = server.base_url();
    let outcome = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect("update outcome");
    assert!(outcome.needs_repick);
    assert_eq!(
        outcome.missing_files,
        vec!["onnx/model.onnx".to_string(), "vocab.json".to_string()]
    );
    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("old main"),
        old_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("old vocab"),
        old_vocab
    );

    let mut new_main_file = hf_file(
        "onnx/new-model.onnx",
        new_main.len() as u64,
        HfFileRole::Main,
    );
    new_main_file.sha256 = Some(new_main_sha.clone());
    let base_spec = HfDownloadModelSpec {
        repo_id: "owner/repick-model".to_string(),
        revision: "rev-2".to_string(),
        name: "Update target".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![
            new_main_file.clone(),
            hf_file(
                "vocab_new.json",
                new_vocab.len() as u64,
                HfFileRole::Vocab,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let wrong_repo = HfDownloadModelSpec {
        repo_id: "owner/other-repo".to_string(),
        ..base_spec.clone()
    };
    let err = repick_hf_download_model_at(
        &db,
        &installed.id,
        &wrong_repo,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect_err("repo mismatch refused");
    assert!(matches!(err, CoreError::InvalidConfig(_)));
    assert_eq!(db.get_model(&installed.id).expect("row"), installed);

    let outcome = repick_hf_download_model_at(
        &db,
        &installed.id,
        &base_spec,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect("repick");
    assert!(!outcome.needs_repick);
    assert_eq!(outcome.model_id, installed.id);
    assert_eq!(outcome.latest_sha, "rev-2");
    let updated = db.get_model(&installed.id).expect("existing row updated");
    assert_eq!(db.list_models().expect("list").len(), 1, "no duplicate row");
    assert_eq!(updated.id, installed.id);
    assert_eq!(updated.hf_revision.as_deref(), Some("rev-2"));
    assert_eq!(
        updated
            .hf_files
            .iter()
            .map(|file| (file.path.as_str(), file.role, file.size_bytes))
            .collect::<Vec<_>>(),
        vec![
            ("onnx/new-model.onnx", HfFileRole::Main, new_main.len() as u64),
            (
                "vocab_new.json",
                HfFileRole::Vocab,
                new_vocab.len() as u64
            ),
        ]
    );
    assert_eq!(
        updated
            .hf_files
            .iter()
            .find(|file| file.role == HfFileRole::Main)
            .and_then(|file| file.sha256.as_deref()),
        Some(new_main_sha.as_str())
    );
    assert!(
        updated
            .hf_files
            .iter()
            .find(|file| file.role == HfFileRole::Vocab)
            .and_then(|file| file.sha256.as_deref())
            .is_some(),
        "actual vocab checksum is recorded"
    );
    assert!(updated.installed);
    assert_same_path(
        updated.model_path.as_deref(),
        &model_dir.join("onnx").join("new-model.onnx"),
    );
    assert_same_path(
        updated.vocab_path.as_deref(),
        &model_dir.join("vocab_new.json"),
    );
    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("new-model.onnx")).expect("new main"),
        new_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab_new.json")).expect("new vocab"),
        new_vocab
    );
    assert!(
        !model_dir.join("onnx").join("model.onnx").exists(),
        "old selected files are replaced"
    );
    assert!(!model_dir.join("vocab.json").exists());
    verify_installed_model(&updated)
        .await
        .expect("re-picked model verifies");
}

#[tokio::test]
async fn hf_repick_downloads_the_inspected_revision_not_head() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-repick-pin").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(2_000);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/pin-model",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);

    let new_main = payload(4_000);
    let new_vocab = b"new vocab".to_vec();
    let new_main_sha = sha256_hex(&new_main);
    let server = start_update_hf_server(
        "owner/pin-model",
        "rev-3",
        vec![
            (
                "onnx/new-model.onnx",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("vocab_new.json", new_vocab.len() as u64, None),
        ],
        vec![
            ("onnx/new-model.onnx", new_main.clone()),
            ("vocab_new.json", new_vocab.clone()),
        ],
    )
    .await;
    let mut new_main_file = hf_file(
        "onnx/new-model.onnx",
        new_main.len() as u64,
        HfFileRole::Main,
    );
    new_main_file.sha256 = Some(new_main_sha.clone());
    let spec = HfDownloadModelSpec {
        repo_id: "owner/pin-model".to_string(),
        revision: "rev-2".to_string(),
        name: "Pinned re-pick".to_string(),
        backend: ModelBackend::Onnx,
        files: vec![
            new_main_file,
            hf_file(
                "vocab_new.json",
                new_vocab.len() as u64,
                HfFileRole::Vocab,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let outcome = repick_hf_download_model_at(
        &db,
        &installed.id,
        &spec,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("repick pinned revision");
    assert_eq!(outcome.latest_sha, "rev-2");
    let updated = db.get_model(&installed.id).expect("row");
    assert_eq!(updated.hf_revision.as_deref(), Some("rev-2"));
    assert!(
        updated
            .description
            .as_deref()
            .unwrap_or("")
            .contains("rev-2")
    );
    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("new-model.onnx")).expect("new main"),
        new_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab_new.json")).expect("new vocab"),
        new_vocab
    );
    let requests = server.requests();
    assert!(
        requests.iter().any(|path| path.contains("/tree/rev-2")),
        "{requests:?}"
    );
    assert!(
        requests
            .iter()
            .filter(|path| path.contains("/resolve/"))
            .all(|path| path.contains("/resolve/rev-2/")),
        "{requests:?}"
    );
}

#[tokio::test]
async fn hf_update_cancelled_after_download_leaves_old_install_intact() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-update-cancel").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(3_000);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/cancel-update",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let new_main = payload(5_000);
    let new_vocab = b"new vocab".to_vec();
    let new_main_sha = sha256_hex(&new_main);
    let server = start_update_hf_server(
        "owner/cancel-update",
        "rev-2",
        vec![
            (
                "onnx/model.onnx",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("vocab.json", new_vocab.len() as u64, None),
        ],
        vec![
            ("onnx/model.onnx", new_main.clone()),
            ("vocab.json", new_vocab.clone()),
        ],
    )
    .await;
    let total = (new_main.len() + new_vocab.len()) as u64;
    let cancel = CancelToken::new();
    let callback_token = cancel.clone();
    let callback = move |progress: DownloadProgress| {
        if progress.total_bytes == Some(total) && progress.downloaded_bytes == total {
            callback_token.cancel();
        }
    };
    let err = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        Some(&cancel),
        Some(&callback),
    )
    .await
    .expect_err("cancelled before swap");
    assert!(matches!(err, CoreError::Cancelled), "got {err:?}");
    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("old main"),
        old_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("old vocab"),
        old_vocab
    );
    let stored = db.get_model(&installed.id).expect("row");
    assert_eq!(stored, installed);
    let hidden_leftovers: Vec<String> = std::fs::read_dir(&models_dir)
        .expect("models dir")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(hidden_leftovers.is_empty(), "{hidden_leftovers:?}");
}

#[tokio::test]
async fn reconcile_model_generations_restores_backup_after_interrupted_swap() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-reconcile-restore").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = payload(4_000);
    let old_vocab = b"old vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/reconcile",
        "rev-1",
        &old_main,
        &old_vocab,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let slug = model_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "model".to_string());
    let backup = models_dir.join(format!(".{slug}-old-crash"));
    let staging = models_dir.join(format!(".{slug}-update-crash"));
    std::fs::rename(&model_dir, &backup).expect("move old install to backup");
    std::fs::create_dir_all(model_dir.join("onnx")).expect("active dir");
    // New generation with the same sizes but different bytes: recovery must
    // use the recorded checksums, not only file sizes.
    let mut new_main = old_main.clone();
    new_main[0] ^= 0xff;
    std::fs::write(model_dir.join("onnx").join("model.onnx"), &new_main).expect("new main");
    std::fs::write(model_dir.join("vocab.json"), b"new vocab").expect("new vocab");
    std::fs::create_dir_all(&staging).expect("stale staging");
    std::fs::write(staging.join("partial.bin"), b"partial").expect("staging file");

    let report = reconcile_model_generations(&db, &models_dir).expect("reconcile");
    assert_eq!(report.backups_restored, 1);
    assert_eq!(report.staging_removed, 1);
    assert!(!backup.exists());
    assert!(!staging.exists());
    assert_eq!(
        std::fs::read(model_dir.join("onnx").join("model.onnx")).expect("restored main"),
        old_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("vocab.json")).expect("restored vocab"),
        old_vocab
    );
    verify_installed_model(&installed)
        .await
        .expect("restored generation verifies");
}

#[test]
fn reconcile_model_generations_removes_partial_uncommitted_download() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-reconcile-partial").expect("temp dir");
    let models_dir = work.path().join("models");
    let spec = HfDownloadModelSpec {
        repo_id: "owner/partial".to_string(),
        revision: "rev-1".to_string(),
        name: "Partial".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file("model.gguf", 4, HfFileRole::Main)],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let model_dir = model_install_dir(&models_dir, &registered.id);
    std::fs::create_dir_all(&model_dir).expect("partial dir");
    std::fs::write(model_dir.join("model.gguf.part"), b"part").expect("partial file");

    let report = reconcile_model_generations(&db, &models_dir).expect("reconcile");
    assert_eq!(report.partial_removed, 1);
    assert!(!model_dir.exists());
    let stored = db.get_model(&registered.id).expect("row kept");
    assert!(!stored.installed);
    assert_eq!(stored.hf_revision.as_deref(), Some("rev-1"));
}

#[tokio::test]
async fn reconcile_model_generations_keeps_matching_active_and_removes_backup() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-reconcile-clean").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_bytes = payload(3_000);
    let vocab_bytes = b"vocab".to_vec();
    let installed = install_hf_onnx_at_revision(
        &db,
        &models_dir,
        "owner/reconcile-clean",
        "rev-1",
        &main_bytes,
        &vocab_bytes,
    )
    .await;
    let model_dir = model_install_dir(&models_dir, &installed.id);
    let slug = model_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "model".to_string());
    let backup = models_dir.join(format!(".{slug}-old-done"));
    std::fs::create_dir_all(&backup).expect("backup dir");
    std::fs::write(backup.join("old.bin"), b"old").expect("backup file");

    let report = reconcile_model_generations(&db, &models_dir).expect("reconcile");
    assert_eq!(report.backups_removed, 1);
    assert_eq!(report.backups_restored, 0);
    assert!(!backup.exists());
    assert!(model_dir.join("onnx").join("model.onnx").is_file());
    verify_installed_model(&installed)
        .await
        .expect("active generation still verifies");
}

#[tokio::test]
async fn hf_update_requires_repick_when_gguf_architecture_changes() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-arch-change").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = gguf_bytes("whisper", 2_000);
    let spec = HfDownloadModelSpec {
        repo_id: "owner/arch-change".to_string(),
        revision: "rev-1".to_string(),
        name: "Arch change".to_string(),
        backend: ModelBackend::Gguf,
        files: vec![hf_file(
            "model-Q4_K_M.gguf",
            old_main.len() as u64,
            HfFileRole::Main,
        )],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let server = start_update_hf_server(
        "owner/arch-change",
        "rev-1",
        vec![("model-Q4_K_M.gguf", old_main.len() as u64, None)],
        vec![("model-Q4_K_M.gguf", old_main.clone())],
    )
    .await;
    let installed = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("initial download");
    let model_dir = model_install_dir(&models_dir, &installed.id);

    let new_main = gguf_bytes("qwen3vl", 2_500);
    let server = start_update_hf_server(
        "owner/arch-change",
        "rev-2",
        vec![("model-Q4_K_M.gguf", new_main.len() as u64, None)],
        vec![("model-Q4_K_M.gguf", new_main.clone())],
    )
    .await;
    let outcome = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("update outcome");
    assert!(outcome.needs_repick);
    assert_eq!(
        outcome.missing_files,
        vec!["model-Q4_K_M.gguf".to_string()]
    );
    assert_eq!(outcome.latest_sha, "rev-2");
    assert_eq!(
        std::fs::read(model_dir.join("model-Q4_K_M.gguf")).expect("old main"),
        old_main
    );
    let stored = db.get_model(&installed.id).expect("row");
    assert_eq!(stored, installed);
    verify_installed_model(&stored)
        .await
        .expect("old install still verifies");
}

#[tokio::test]
async fn hf_download_qwen3_pair_registers_downloads_verifies_and_removes() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-qwen3-pair").expect("temp dir");
    let models_dir = work.path().join("models");
    let main_bytes = payload(60_000);
    let projector_bytes = payload(9_000);
    let main_sha = sha256_hex(&main_bytes);
    let projector_sha = sha256_hex(&projector_bytes);
    let mut main = hf_file(
        "qwen3-asr-Q4_K_M.gguf",
        main_bytes.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(main_sha.clone());
    let spec = HfDownloadModelSpec {
        repo_id: "owner/qwen3-asr-gguf".to_string(),
        revision: "rev-qwen".to_string(),
        name: "Repo Qwen3-ASR".to_string(),
        backend: ModelBackend::Qwen3Asr,
        files: vec![
            main,
            hf_file(
                "mmproj-f16.gguf",
                projector_bytes.len() as u64,
                HfFileRole::Mmproj,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let model_dir = model_install_dir(&models_dir, &registered.id);
    assert_eq!(registered.backend, Some(ModelBackend::Qwen3Asr));
    assert_eq!(registered.vocab_path, None);
    assert_eq!(
        registered.projector_path.as_deref(),
        Some(model_dir.join("mmproj-f16.gguf").to_string_lossy().as_ref())
    );
    assert_eq!(
        registered.model_path.as_deref(),
        Some(
            model_dir
                .join("qwen3-asr-Q4_K_M.gguf")
                .to_string_lossy()
                .as_ref()
        )
    );
    assert_eq!(
        registered.size_bytes,
        Some((main_bytes.len() + projector_bytes.len()) as u64)
    );

    let (addr, server) = serve_files_logged(vec![
        (
            "owner/qwen3-asr-gguf/resolve/rev-qwen/qwen3-asr-Q4_K_M.gguf".to_string(),
            main_bytes.clone(),
        ),
        (
            "owner/qwen3-asr-gguf/resolve/rev-qwen/mmproj-f16.gguf".to_string(),
            projector_bytes.clone(),
        ),
    ])
    .await;
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let stored = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &base_url,
        None,
        None,
        None,
    )
    .await
    .expect("download pair");
    let requests = server.await.expect("server");
    assert_eq!(
        requests,
        vec![
            "/owner/qwen3-asr-gguf/resolve/rev-qwen/qwen3-asr-Q4_K_M.gguf".to_string(),
            "/owner/qwen3-asr-gguf/resolve/rev-qwen/mmproj-f16.gguf".to_string(),
        ]
    );
    let main_path = model_dir.join("qwen3-asr-Q4_K_M.gguf");
    let projector_path = model_dir.join("mmproj-f16.gguf");
    assert_eq!(std::fs::read(&main_path).expect("main"), main_bytes);
    assert_eq!(
        std::fs::read(&projector_path).expect("projector"),
        projector_bytes
    );
    assert!(stored.installed);
    assert_eq!(
        stored.model_path.as_deref(),
        Some(main_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        stored.projector_path.as_deref(),
        Some(projector_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        stored
            .hf_files
            .iter()
            .find(|file| file.role == HfFileRole::Mmproj)
            .and_then(|file| file.sha256.as_deref()),
        Some(projector_sha.as_str())
    );
    verify_installed_model(&stored)
        .await
        .expect("downloaded qwen3 pair verifies");

    std::fs::remove_file(&projector_path).expect("remove projector");
    let err = verify_installed_model(&stored)
        .await
        .expect_err("missing projector file");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("projector file")),
        "got {err:?}"
    );

    let uninstalled =
        uninstall_catalog_model(&db, &registered.id, &models_dir).expect("uninstall pair");
    assert!(!uninstalled.model.installed);
    assert_eq!(uninstalled.model.model_path, None);
    assert_eq!(uninstalled.model.projector_path, None);
    assert_eq!(uninstalled.model.hf_files.len(), 2);
    assert!(!model_dir.exists(), "uninstall deletes both pair files");

    assert!(remove_hf_download_model(&db, &registered.id, &models_dir).expect("remove"));
    assert!(matches!(
        db.get_model(&registered.id),
        Err(CoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn hf_update_and_repick_replace_qwen3_pair_and_remove_stale_projector() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-hf-qwen3-update").expect("temp dir");
    let models_dir = work.path().join("models");
    let old_main = gguf_bytes("qwen3vl", 5_000);
    let old_projector = payload(1_500);
    let main_sha = sha256_hex(&old_main);
    let mut main = hf_file(
        "qwen3-asr-Q4_K_M.gguf",
        old_main.len() as u64,
        HfFileRole::Main,
    );
    main.sha256 = Some(main_sha.clone());
    let spec = HfDownloadModelSpec {
        repo_id: "owner/qwen3-update".to_string(),
        revision: "rev-1".to_string(),
        name: "Qwen3 Update".to_string(),
        backend: ModelBackend::Qwen3Asr,
        files: vec![
            main,
            hf_file(
                "mmproj-f16.gguf",
                old_projector.len() as u64,
                HfFileRole::Mmproj,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let registered = register_hf_download_model(&db, &spec, &models_dir).expect("register");
    let server = start_update_hf_server(
        "owner/qwen3-update",
        "rev-1",
        vec![
            (
                "qwen3-asr-Q4_K_M.gguf",
                old_main.len() as u64,
                Some(main_sha.as_str()),
            ),
            ("mmproj-f16.gguf", old_projector.len() as u64, None),
        ],
        vec![
            ("qwen3-asr-Q4_K_M.gguf", old_main.clone()),
            ("mmproj-f16.gguf", old_projector.clone()),
        ],
    )
    .await;
    let installed = download_hf_download_model_at(
        &db,
        &registered.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("initial pair download");
    let model_dir = model_install_dir(&models_dir, &registered.id);
    std::fs::write(model_dir.join("mmproj-stale.gguf"), b"stale").expect("stale projector");

    let new_main = gguf_bytes("qwen3vl", 7_000);
    let new_projector = payload(2_000);
    let new_main_sha = sha256_hex(&new_main);
    let new_projector_sha = sha256_hex(&new_projector);
    let server = start_update_hf_server(
        "owner/qwen3-update",
        "rev-2",
        vec![
            (
                "qwen3-asr-Q4_K_M.gguf",
                new_main.len() as u64,
                Some(new_main_sha.as_str()),
            ),
            ("mmproj-f16.gguf", new_projector.len() as u64, None),
        ],
        vec![
            ("qwen3-asr-Q4_K_M.gguf", new_main.clone()),
            ("mmproj-f16.gguf", new_projector.clone()),
        ],
    )
    .await;
    let outcome = update_hf_download_model_at(
        &db,
        &installed.id,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("pair update");
    assert!(!outcome.needs_repick);
    let updated = db.get_model(&installed.id).expect("updated row");
    assert_eq!(updated.hf_revision.as_deref(), Some("rev-2"));
    assert_eq!(
        updated.projector_path.as_deref(),
        Some(model_dir.join("mmproj-f16.gguf").to_string_lossy().as_ref())
    );
    assert_eq!(
        std::fs::read(model_dir.join("qwen3-asr-Q4_K_M.gguf")).expect("new main"),
        new_main
    );
    assert_eq!(
        std::fs::read(model_dir.join("mmproj-f16.gguf")).expect("new projector"),
        new_projector
    );
    assert!(
        !model_dir.join("mmproj-stale.gguf").exists(),
        "stale projector files are removed on update"
    );
    assert_eq!(
        updated
            .hf_files
            .iter()
            .find(|file| file.role == HfFileRole::Mmproj)
            .and_then(|file| file.sha256.as_deref()),
        Some(new_projector_sha.as_str())
    );
    verify_installed_model(&updated)
        .await
        .expect("updated pair verifies");

    // Re-picking a different projector filename replaces the pair in place
    // and drops the old projector file.
    let repick_main = gguf_bytes("qwen3vl", 6_500);
    let repick_projector = payload(1_800);
    let repick_main_sha = sha256_hex(&repick_main);
    let server = start_update_hf_server(
        "owner/qwen3-update",
        "rev-3",
        vec![
            (
                "qwen3-asr-Q5_K_M.gguf",
                repick_main.len() as u64,
                Some(repick_main_sha.as_str()),
            ),
            ("mmproj-Q8_0.gguf", repick_projector.len() as u64, None),
        ],
        vec![
            ("qwen3-asr-Q5_K_M.gguf", repick_main.clone()),
            ("mmproj-Q8_0.gguf", repick_projector.clone()),
        ],
    )
    .await;
    let repick_spec = HfDownloadModelSpec {
        repo_id: "owner/qwen3-update".to_string(),
        revision: "rev-3".to_string(),
        name: "Qwen3 Update".to_string(),
        backend: ModelBackend::Qwen3Asr,
        files: vec![
            hf_file(
                "qwen3-asr-Q5_K_M.gguf",
                repick_main.len() as u64,
                HfFileRole::Main,
            ),
            hf_file(
                "mmproj-Q8_0.gguf",
                repick_projector.len() as u64,
                HfFileRole::Mmproj,
            ),
        ],
        extra_args: None,
        language: None,
    };
    let repicked = repick_hf_download_model_at(
        &db,
        &installed.id,
        &repick_spec,
        &models_dir,
        &server.base_url(),
        None,
        None,
        None,
    )
    .await
    .expect("pair repick");
    assert!(!repicked.needs_repick);
    let final_model = db.get_model(&installed.id).expect("repicked row");
    assert_eq!(final_model.id, installed.id);
    assert_eq!(final_model.hf_revision.as_deref(), Some("rev-3"));
    assert_eq!(
        final_model.projector_path.as_deref(),
        Some(
            model_dir
                .join("mmproj-Q8_0.gguf")
                .to_string_lossy()
                .as_ref()
        )
    );
    assert!(model_dir.join("mmproj-Q8_0.gguf").is_file());
    assert!(!model_dir.join("mmproj-f16.gguf").exists());
    assert!(!model_dir.join("qwen3-asr-Q4_K_M.gguf").exists());
    verify_installed_model(&final_model)
        .await
        .expect("repicked pair verifies");
}

#[tokio::test]
async fn qwen3_asr_custom_model_requires_projector_and_verifies_both_files() {
    let db = Database::open_in_memory().expect("open");
    let work = TempWorkDir::new("athanscribe-qwen3-custom").expect("temp dir");
    let main = work.path().join("model-Q4_K_M.gguf");
    let projector = work.path().join("mmproj-f16.gguf");
    std::fs::write(&main, b"main-weights").expect("main");
    std::fs::write(&projector, b"projector-weights").expect("projector");
    let spec = CustomModelSpec {
        name: "Local Qwen3-ASR".to_string(),
        backend: ModelBackend::Qwen3Asr,
        source_kind: ModelSourceKind::LocalFile,
        model_path: main.to_string_lossy().to_string(),
        vocab_path: None,
        projector_path: Some(projector.to_string_lossy().to_string()),
        extra_args: Some(" -ngl 99 ".to_string()),
        language: None,
    };
    let model = register_custom_model(&db, &spec).expect("register qwen3");
    assert_eq!(model.backend, Some(ModelBackend::Qwen3Asr));
    assert_eq!(
        model.projector_path.as_deref(),
        Some(projector.to_string_lossy().as_ref())
    );
    assert_eq!(model.extra_args.as_deref(), Some("-ngl 99"));
    assert_eq!(db.get_model(&model.id).expect("roundtrip"), model);
    verify_installed_model(&model).await.expect("verifies");

    std::fs::remove_file(&projector).expect("remove projector");
    let err = verify_installed_model(&model)
        .await
        .expect_err("missing projector");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("projector file") && message.contains("mmproj-f16.gguf")),
        "got {err:?}"
    );

    let mut missing_reference = model.clone();
    missing_reference.projector_path = None;
    let err = verify_installed_model(&missing_reference)
        .await
        .expect_err("no projector recorded");
    assert!(
        matches!(err, CoreError::Model(ref message) if message.contains("no projector file recorded")),
        "got {err:?}"
    );

    let without_projector = CustomModelSpec {
        projector_path: None,
        ..spec.clone()
    };
    assert!(matches!(
        register_custom_model(&db, &without_projector),
        Err(CoreError::InvalidConfig(message)) if message.contains("projector")
    ));
    let wrong_source = CustomModelSpec {
        source_kind: ModelSourceKind::LocalDir,
        model_path: work.path().to_string_lossy().to_string(),
        ..spec.clone()
    };
    assert!(matches!(
        register_custom_model(&db, &wrong_source),
        Err(CoreError::InvalidConfig(_))
    ));
    let wrong_extension = CustomModelSpec {
        model_path: work.path().join("model.bin").to_string_lossy().to_string(),
        ..spec.clone()
    };
    std::fs::write(work.path().join("model.bin"), b"main").expect("bin");
    assert!(matches!(
        register_custom_model(&db, &wrong_extension),
        Err(CoreError::InvalidConfig(message)) if message.contains(".gguf")
    ));
}
