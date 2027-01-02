//! Native ONNX Runtime runner for CTC speech-recognition models.
//!
//! Uses the [`ort`] crate (ONNX Runtime bindings) so ONNX models such as
//! `thura2/freococo-myanmar-asr-onnx` run entirely inside the app with no
//! Python dependency. The model contract implemented here is the verified
//! freococo ONNX export:
//!
//! - input: 16 kHz mono `f32` samples in `-1.0..=1.0`, shape `[1, samples]`
//!   (the log-mel front end is inside the graph);
//! - output: per-frame syllable ids / logits `[1, frames, vocab]` (or
//!   `[frames, vocab]`);
//! - decoding: greedy CTC, collapse repeated ids, drop blank id 0, look ids
//!   up in `vocab.json` (token -> id), join tokens with single spaces;
//! - clips shorter than 0.5 s produce an empty result, matching upstream.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde_json::Value;

use crate::asr::{ChunkTranscription, TranscribedSegment, Transcriber, TranscriptionRequest};
use crate::audio::{CancelToken, read_normalized_wav_samples};
use crate::error::{CoreError, Result};

/// Minimum clip length (0.5 s at 16 kHz) before the model returns syllables.
const MIN_SAMPLES_FOR_CTC: usize = 8_000;

/// ONNX Runtime allows only one environment per process; create it lazily.
fn environment() -> Result<&'static Environment> {
    static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
    if let Some(env) = ENVIRONMENT.get() {
        return Ok(env);
    }
    static INIT_LOCK: Mutex<()> = Mutex::new(());
    let _guard = INIT_LOCK
        .lock()
        .map_err(|_| CoreError::Asr("ONNX Runtime initialisation lock poisoned".to_string()))?;
    if let Some(env) = ENVIRONMENT.get() {
        return Ok(env);
    }
    let env = ort::init()
        .build()
        .map_err(|err| CoreError::Asr(format!("failed to initialise ONNX Runtime: {err}")))?;
    let _ = ENVIRONMENT.set(env);
    ENVIRONMENT
        .get()
        .ok_or_else(|| CoreError::Asr("ONNX Runtime environment unavailable".to_string()))
}

/// Load a CTC vocabulary from `vocab.json`.
///
/// Accepts both a token -> id object (for example freococo's `vocab.json`) and
/// an id-indexed array of tokens.
pub fn load_ctc_vocab(path: &Path) -> Result<BTreeMap<i64, String>> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        CoreError::Model(format!(
            "could not read vocabulary file `{}`: {err}",
            path.display()
        ))
    })?;
    let value: Value = serde_json::from_str(&text).map_err(|err| {
        CoreError::Model(format!(
            "invalid vocabulary JSON in `{}`: {err}",
            path.display()
        ))
    })?;

    let mut vocab = BTreeMap::new();
    match value {
        Value::Object(map) => {
            for (token, id) in map {
                if let Some(id) = id.as_i64() {
                    vocab.insert(id, token);
                } else if let Some(id) = id.as_u64() {
                    vocab.insert(id as i64, token);
                }
            }
        }
        Value::Array(items) => {
            for (index, token) in items.iter().enumerate() {
                if let Some(token) = token.as_str() {
                    vocab.insert(index as i64, token.to_string());
                }
            }
        }
        _ => {
            return Err(CoreError::Model(format!(
                "unsupported vocabulary format in `{}`; expected a token -> id map",
                path.display()
            )));
        }
    }

    if vocab.is_empty() {
        return Err(CoreError::Model(format!(
            "vocabulary file `{}` is empty",
            path.display()
        )));
    }
    Ok(vocab)
}

/// Greedy CTC decode of per-frame token ids.
///
/// Repeats are collapsed, blank id 0 is dropped, and special tokens are
/// skipped. Tokens are joined with single spaces (syllable-separated output).
pub fn decode_ctc_ids(ids: impl IntoIterator<Item = i64>, vocab: &BTreeMap<i64, String>) -> String {
    let mut pieces: Vec<String> = Vec::new();
    let mut previous: i64 = -1;

    for id in ids {
        if id == previous {
            continue;
        }
        previous = id;
        if id == 0 {
            continue;
        }
        if let Some(token) = vocab.get(&id) {
            let token = token.trim();
            if !token.is_empty() && !matches!(token, "<blank>" | "<pad>" | "<s>" | "</s>") {
                pieces.push(token.to_string());
            }
        }
    }

    pieces.join(" ")
}

/// Greedy CTC decode from a frame-major logits/probability buffer of shape
/// `frames x vocab_size`.
pub fn decode_ctc_logits(
    logits: &[f32],
    frames: usize,
    vocab_size: usize,
    vocab: &BTreeMap<i64, String>,
) -> String {
    if frames == 0 || vocab_size == 0 || logits.len() < frames.saturating_mul(vocab_size) {
        return String::new();
    }

    let mut ids = Vec::with_capacity(frames);
    for frame in 0..frames {
        let row = &logits[frame * vocab_size..(frame + 1) * vocab_size];
        let mut best_id = 0i64;
        let mut best_value = f32::NEG_INFINITY;
        for (index, &value) in row.iter().enumerate() {
            if value.is_finite() && value > best_value {
                best_value = value;
                best_id = index as i64;
            }
        }
        ids.push(best_id);
    }

    decode_ctc_ids(ids, vocab)
}

fn run_ctc_inference(
    session: &Mutex<Session>,
    vocab: &BTreeMap<i64, String>,
    samples: &[f32],
) -> Result<String> {
    let mut session = session
        .lock()
        .map_err(|_| CoreError::Asr("ONNX session lock poisoned".to_string()))?;

    let tensor = Tensor::from_array(([1usize, samples.len()], samples.to_vec()))
        .map_err(|err| CoreError::Asr(format!("failed to create ONNX input tensor: {err}")))?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|err| CoreError::Asr(format!("ONNX inference failed: {err}")))?;

    let output = &outputs[0];

    // Some ONNX CTC exports (including thura2/freococo-myanmar-asr-onnx) emit
    // per-frame syllable ids directly as int64; others emit f32 logits that
    // need argmax first. Support both.
    if let Ok(view) = output.try_extract_array::<f32>() {
        let shape: Vec<usize> = view.shape().to_vec();
        let (frames, vocab_size) = match shape.as_slice() {
            [1, frames, vocab_size] | [frames, vocab_size] => (*frames, *vocab_size),
            other => {
                return Err(CoreError::Asr(format!(
                    "unexpected ONNX CTC output shape {other:?}; expected [1, frames, vocab] or [frames, vocab]"
                )));
            }
        };
        let flat: Vec<f32> = view.iter().copied().collect();
        return Ok(decode_ctc_logits(&flat, frames, vocab_size, vocab));
    }

    let ids = output.try_extract_array::<i64>().map_err(|err| {
        CoreError::Asr(format!(
            "unexpected ONNX output tensor: {err} (expected i64 syllable ids or f32 logits)"
        ))
    })?;
    let flat: Vec<i64> = ids.iter().copied().collect();
    Ok(decode_ctc_ids(flat, vocab))
}

/// Native ONNX CTC transcriber backed by ONNX Runtime (`ort`).
pub struct OnnxCtcTranscriber {
    model_path: PathBuf,
    vocab_path: PathBuf,
    vocab: BTreeMap<i64, String>,
    session: Arc<Mutex<Session>>,
}

impl OnnxCtcTranscriber {
    /// Load the ONNX model and vocabulary.
    ///
    /// Missing files return [`CoreError::Model`] with an actionable message;
    /// runtime/session failures return [`CoreError::Asr`].
    pub fn new(model_path: impl Into<PathBuf>, vocab_path: impl Into<PathBuf>) -> Result<Self> {
        let model_path = model_path.into();
        let vocab_path = vocab_path.into();

        if !model_path.is_file() {
            return Err(CoreError::Model(format!(
                "ONNX model file not found at `{}`; download or register the model",
                model_path.display()
            )));
        }
        if !vocab_path.is_file() {
            return Err(CoreError::Model(format!(
                "vocabulary file not found at `{}`; download or register the model",
                vocab_path.display()
            )));
        }

        let vocab = load_ctc_vocab(&vocab_path)?;
        let env = environment()?;
        let session = Session::builder(env)
            .map_err(|err| CoreError::Asr(format!("failed to create ONNX session builder: {err}")))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| CoreError::Asr(format!("failed to configure ONNX session: {err}")))?
            .with_intra_threads(4)
            .map_err(|err| CoreError::Asr(format!("failed to configure ONNX threads: {err}")))?
            .commit_from_file(&model_path)
            .map_err(|err| {
                CoreError::Asr(format!(
                    "failed to load ONNX model `{}`: {err}",
                    model_path.display()
                ))
            })?;

        Ok(Self {
            model_path,
            vocab_path,
            vocab,
            session: Arc::new(Mutex::new(session)),
        })
    }

    /// Path of the loaded ONNX model file.
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// Path of the loaded vocabulary file.
    pub fn vocab_path(&self) -> &Path {
        &self.vocab_path
    }
}

#[async_trait]
impl Transcriber for OnnxCtcTranscriber {
    fn name(&self) -> &str {
        "native-onnx-ctc"
    }

    /// Native ONNX Runtime inference is a blocking call, so an in-flight
    /// `run_ctc_inference` cannot be interrupted mid-inference. Cancellation
    /// is checked before the chunk starts and again once inference returns,
    /// so a cancel request takes effect after the current chunk completes at
    /// the latest.
    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }
        if !request.audio_path.is_file() {
            return Err(CoreError::Asr(format!(
                "audio chunk not found at `{}`",
                request.audio_path.display()
            )));
        }

        let audio_path = request.audio_path.clone();
        let samples = tokio::task::spawn_blocking(move || read_normalized_wav_samples(&audio_path))
            .await
            .map_err(|err| CoreError::Io(std::io::Error::other(err.to_string())))??;

        // Upstream behavior: clips under 0.5 s produce an empty transcript.
        if samples.len() < MIN_SAMPLES_FOR_CTC {
            return Ok(ChunkTranscription::default());
        }

        let session = Arc::clone(&self.session);
        let vocab = self.vocab.clone();
        let text = tokio::task::spawn_blocking(move || run_ctc_inference(&session, &vocab, &samples))
            .await
            .map_err(|err| CoreError::Io(std::io::Error::other(err.to_string())))??;

        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }

        Ok(ChunkTranscription::new(vec![TranscribedSegment {
            start_ms: request.start_ms,
            end_ms: request.end_ms,
            text,
            speaker: None,
        }]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use std::io::Write;

    fn sample_vocab() -> BTreeMap<i64, String> {
        BTreeMap::from([
            (0, "<blank>".to_string()),
            (1, "<unk>".to_string()),
            (2, "က".to_string()),
            (3, "ခ".to_string()),
            (4, "။".to_string()),
        ])
    }

    #[test]
    fn vocab_loads_from_object_and_array_formats() {
        let work = TempWorkDir::new("athanscribe-vocab").expect("temp dir");

        let object_path = work.path().join("vocab-object.json");
        std::fs::write(
            &object_path,
            r#"{"<blank>": 0, "<unk>": 1, "က": 2, "ခ": 3, "။": 4}"#,
        )
        .expect("write vocab");
        let vocab = load_ctc_vocab(&object_path).expect("object vocab");
        assert_eq!(vocab.get(&0).map(String::as_str), Some("<blank>"));
        assert_eq!(vocab.get(&2).map(String::as_str), Some("က"));
        assert_eq!(vocab.len(), 5);

        let array_path = work.path().join("vocab-array.json");
        std::fs::write(&array_path, r#"["<blank>", "<unk>", "က"]"#).expect("write vocab");
        let vocab = load_ctc_vocab(&array_path).expect("array vocab");
        assert_eq!(vocab.get(&2).map(String::as_str), Some("က"));

        let bad_path = work.path().join("bad.json");
        std::fs::write(&bad_path, "not json").expect("write");
        assert!(matches!(
            load_ctc_vocab(&bad_path),
            Err(CoreError::Model(message)) if message.contains("invalid vocabulary JSON")
        ));

        let empty_path = work.path().join("empty.json");
        std::fs::write(&empty_path, "{}").expect("write");
        assert!(matches!(
            load_ctc_vocab(&empty_path),
            Err(CoreError::Model(message)) if message.contains("empty")
        ));

        assert!(matches!(
            load_ctc_vocab(&work.path().join("missing.json")),
            Err(CoreError::Model(message)) if message.contains("could not read vocabulary")
        ));
    }

    #[test]
    fn greedy_ctc_collapses_repeats_drops_blank_and_joins_tokens() {
        let vocab = sample_vocab();

        // Repeated syllable ids collapse, blank id 0 is dropped.
        assert_eq!(
            decode_ctc_ids([2, 2, 0, 3, 3, 2, 0, 4], &vocab),
            "က ခ က ။"
        );

        // Adjacent blanks and leading/trailing blanks are harmless.
        assert_eq!(decode_ctc_ids([0, 0, 2, 0, 0, 2], &vocab), "က က");

        // Non-blank vocab entries are kept; unknown ids are ignored.
        assert_eq!(decode_ctc_ids([1, 2, 99, 3], &vocab), "<unk> က ခ");

        // Empty input yields empty text.
        assert_eq!(decode_ctc_ids(std::iter::empty(), &vocab), "");
    }

    #[test]
    fn ctc_logits_decode_argmax_per_frame() {
        let vocab = sample_vocab();
        // 4 frames x 5 vocab entries; frame winners: 2, 2, 0, 3.
        let logits: Vec<f32> = vec![
            0.0, 0.0, 0.9, 0.1, 0.0, // id 2
            0.0, 0.0, 0.8, 0.2, 0.0, // id 2 (repeat)
            0.9, 0.0, 0.1, 0.0, 0.0, // id 0 (blank)
            0.0, 0.0, 0.0, 0.7, 0.3, // id 3
        ];
        assert_eq!(decode_ctc_logits(&logits, 4, 5, &vocab), "က ခ");

        // Degenerate inputs are handled without panicking.
        assert_eq!(decode_ctc_logits(&[], 0, 5, &vocab), "");
        assert_eq!(decode_ctc_logits(&[0.0; 4], 2, 5, &vocab), "");
    }

    #[test]
    fn onnx_transcriber_reports_missing_files_clearly() {
        let work = TempWorkDir::new("athanscribe-onnx-missing").expect("temp dir");
        let missing_model = work.path().join("missing.onnx");
        let existing_vocab = work.path().join("vocab.json");
        std::fs::write(&existing_vocab, r#"{"<blank>": 0, "က": 1}"#).expect("write");

        let err = OnnxCtcTranscriber::new(&missing_model, &existing_vocab)
            .err()
            .expect("missing model");
        assert!(matches!(err, CoreError::Model(message) if message.contains("ONNX model file not found")));

        let existing_model = work.path().join("model.onnx");
        std::fs::write(&existing_model, b"not a real onnx graph").expect("write");
        let err = OnnxCtcTranscriber::new(&existing_model, work.path().join("missing-vocab.json"))
            .err()
            .expect("missing vocab");
        assert!(matches!(err, CoreError::Model(message) if message.contains("vocabulary file not found")));
    }

    fn write_silence_wav(path: &Path, duration_ms: u64) {
        let data_len = (duration_ms * 32) as u32;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&(data_len + 36).to_le_bytes());
        header.extend_from_slice(b"WAVE");
        header.extend_from_slice(b"fmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&16_000u32.to_le_bytes());
        header.extend_from_slice(&32_000u32.to_le_bytes());
        header.extend_from_slice(&2u16.to_le_bytes());
        header.extend_from_slice(&16u16.to_le_bytes());
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data_len.to_le_bytes());
        let mut file = std::fs::File::create(path).expect("create wav");
        file.write_all(&header).expect("header");
        file.write_all(&vec![0u8; data_len as usize]).expect("data");
        file.flush().expect("flush");
    }

    #[tokio::test]
    async fn short_clip_returns_empty_transcript_without_inference() {
        let work = TempWorkDir::new("athanscribe-onnx-short").expect("temp dir");
        let model = work.path().join("model.onnx");
        let vocab = work.path().join("vocab.json");
        // The 0.2 s clip returns before touching the ONNX session, so the
        // placeholder model file never needs to be a valid graph.
        std::fs::write(&model, b"placeholder").expect("model");
        std::fs::write(&vocab, r#"{"<blank>": 0, "က": 1}"#).expect("vocab");
        let wav = work.path().join("short.wav");
        write_silence_wav(&wav, 200);

        // Session loading happens in `new`, so use an env-gated real model only
        // when available; otherwise just assert the helper-level behavior.
        if let (Ok(model_env), Ok(vocab_env)) = (
            std::env::var("ATHANSCRIBE_TEST_ONNX_MODEL"),
            std::env::var("ATHANSCRIBE_TEST_ONNX_VOCAB"),
        ) {
            let transcriber = OnnxCtcTranscriber::new(&model_env, &vocab_env).expect("load model");
            assert_eq!(transcriber.name(), "native-onnx-ctc");
            let request = TranscriptionRequest {
                chunk_index: 0,
                audio_path: wav,
                start_ms: 0,
                end_ms: 200,
                language: "my".to_string(),
            };
            let result = transcriber.transcribe(&request, None).await.expect("short clip");
            assert!(result.segments.is_empty());
        } else {
            crate::record_optional_test_skip!(
                short_clip_returns_empty_transcript_without_inference,
                "onnx-model",
                "set ATHANSCRIBE_TEST_ONNX_MODEL / ATHANSCRIBE_TEST_ONNX_VOCAB"
            );
        }
    }

    #[tokio::test]
    async fn real_freococo_model_runs_when_configured() {
        let (Ok(model), Ok(vocab)) = (
            std::env::var("ATHANSCRIBE_TEST_ONNX_MODEL"),
            std::env::var("ATHANSCRIBE_TEST_ONNX_VOCAB"),
        ) else {
            crate::skip_optional_test!(
                real_freococo_model_runs_when_configured,
                "onnx-model",
                "set ATHANSCRIBE_TEST_ONNX_MODEL / ATHANSCRIBE_TEST_ONNX_VOCAB"
            );
        };

        let work = TempWorkDir::new("athanscribe-onnx-real").expect("temp dir");
        let wav = work.path().join("chunk.wav");
        match std::env::var("ATHANSCRIBE_TEST_ONNX_AUDIO") {
            Ok(audio) => {
                std::fs::copy(&audio, &wav).expect("copy test audio");
            }
            Err(_) => write_silence_wav(&wav, 1_000),
        }

        let transcriber = OnnxCtcTranscriber::new(&model, &vocab).expect("load freococo model");
        let request = TranscriptionRequest {
            chunk_index: 0,
            audio_path: wav,
            start_ms: 1_000,
            end_ms: 2_000,
            language: "my".to_string(),
        };
        let result = transcriber.transcribe(&request, None).await.expect("native inference");
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.segments[0].start_ms, 1_000);
        assert_eq!(result.segments[0].end_ms, 2_000);
        assert!(result.segments[0].speaker.is_none());
        eprintln!("freococo native transcript: {:?}", result.segments[0].text);
    }
}
