//! Native TinyASR runner backed by the in-process [`tinyasr`] crate.
//!
//! TinyASR ships compressed model files: the `.tzf.gz` recognizer (INT4
//! Zipformer2 transducer with its end-of-turn head) and a gzipped Silero VAD
//! ONNX graph (`silero_vad.onnx.gz`). Both are decompressed in memory and
//! loaded once through [`tinyasr::Models::load`]; no Python or external
//! binary is needed. Each normalized 16 kHz WAV chunk is decoded with the
//! full-context pass (`beam = 4`) and mapped to transcript segments whose
//! timestamps are clamped to the chunk's span on the job timeline.
//!
//! Inference is a blocking native call, so cancellation is checked before
//! and after each chunk instead of interrupting it mid-decode.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use flate2::read::GzDecoder;

use crate::asr::{ChunkTranscription, TranscribedSegment, Transcriber, TranscriptionRequest};
use crate::audio::{CancelToken, read_normalized_wav_samples};
use crate::error::{CoreError, Result};

/// File name of the Silero VAD graph expected beside a TinyASR model file.
pub const TINYASR_VAD_FILENAME: &str = "silero_vad.onnx.gz";

/// Beam width of the full-context decoding pass (the upstream default).
const TINYASR_BEAM: usize = 4;

/// Upper bound on the decoder thread count, keeping per-chunk latency sane.
const MAX_TINYASR_THREADS: usize = 4;

/// Decoder threads: available parallelism capped at four.
fn inference_threads() -> usize {
    std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(MAX_TINYASR_THREADS)
}

/// Decompress a gzipped model file into memory.
fn gunzip_file(path: &Path, label: &str) -> Result<Vec<u8>> {
    if !path.is_file() {
        return Err(CoreError::Model(format!(
            "{label} file not found at `{}`; download or register the model",
            path.display()
        )));
    }
    let file = std::fs::File::open(path).map_err(|err| {
        CoreError::Model(format!(
            "could not read {label} file `{}`: {err}",
            path.display()
        ))
    })?;
    let mut decoder = GzDecoder::new(file);
    let mut bytes = Vec::new();
    decoder.read_to_end(&mut bytes).map_err(|err| {
        CoreError::Asr(format!(
            "could not decompress {label} file `{}`: {err}",
            path.display()
        ))
    })?;
    Ok(bytes)
}

/// Join one decoded piece's words into segment text.
///
/// Words are separated by a single space unless `join` is set (scripts cut
/// into characters or syllables attach without a space); blank words are
/// filtered out.
fn join_piece_text(words: &[tinyasr::Word]) -> String {
    let mut text = String::new();
    for word in words {
        let piece = word.text.trim();
        if piece.is_empty() {
            continue;
        }
        if !text.is_empty() && !word.join {
            text.push(' ');
        }
        text.push_str(piece);
    }
    text
}

/// Convert a relative word time (seconds) into a clamped job-timeline offset.
fn clamped_ms(seconds: f32, chunk_start_ms: i64, max_ms: i64) -> i64 {
    let delta = if seconds.is_finite() {
        (f64::from(seconds) * 1000.0).round() as i64
    } else {
        0
    };
    chunk_start_ms
        .saturating_add(delta)
        .clamp(chunk_start_ms, max_ms)
}

/// Map decoded pieces to transcript segments on the job timeline.
///
/// Empty pieces are dropped; each remaining piece becomes one segment whose
/// first/last word times are offset by the chunk start and clamped to the
/// chunk's `start_ms..=end_ms` span.
fn pieces_to_segments(
    pieces: Vec<Vec<tinyasr::Word>>,
    chunk_start_ms: i64,
    chunk_end_ms: i64,
) -> Vec<TranscribedSegment> {
    let max_ms = chunk_end_ms.max(chunk_start_ms);
    let mut segments = Vec::new();
    for piece in pieces {
        let text = join_piece_text(&piece);
        if text.is_empty() {
            continue;
        }
        let first_start = piece
            .iter()
            .find(|word| !word.text.trim().is_empty())
            .map(|word| word.start)
            .unwrap_or(0.0);
        let last_end = piece
            .iter()
            .rev()
            .find(|word| !word.text.trim().is_empty())
            .map(|word| word.end)
            .unwrap_or(first_start);
        let start_ms = clamped_ms(first_start, chunk_start_ms, max_ms);
        let end_ms = clamped_ms(last_end, chunk_start_ms, max_ms).max(start_ms);
        segments.push(TranscribedSegment {
            start_ms,
            end_ms,
            text,
            speaker: None,
        });
    }
    segments
}

/// Run the full-context transcription pass over one chunk's samples.
fn run_tinyasr_inference(
    models: &tinyasr::Models,
    samples: &[f32],
    language: &str,
    chunk_start_ms: i64,
    chunk_end_ms: i64,
) -> Result<Vec<TranscribedSegment>> {
    let mut transcription = tinyasr::Transcription::new(models, language, TINYASR_BEAM)
        .map_err(|err| CoreError::Asr(format!("TinyASR rejected language `{language}`: {err}")))?;
    transcription.push(samples);
    transcription.finish();
    let pieces: Vec<Vec<tinyasr::Word>> = transcription.collect();
    Ok(pieces_to_segments(pieces, chunk_start_ms, chunk_end_ms))
}

/// Native TinyASR transcriber backed by the in-process `tinyasr` crate.
pub struct TinyAsrTranscriber {
    model_path: PathBuf,
    vad_path: PathBuf,
    models: Arc<tinyasr::Models>,
}

impl std::fmt::Debug for TinyAsrTranscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TinyAsrTranscriber")
            .field("model_path", &self.model_path)
            .field("vad_path", &self.vad_path)
            .finish_non_exhaustive()
    }
}

impl TinyAsrTranscriber {
    /// Decompress and load a `.tzf.gz` model and its sibling Silero VAD graph.
    ///
    /// Missing files return [`CoreError::Model`] with an actionable message;
    /// corrupt gzip streams or model loading failures return [`CoreError::Asr`].
    pub fn new(model_path: impl Into<PathBuf>, vad_path: impl Into<PathBuf>) -> Result<Self> {
        let model_path = model_path.into();
        let vad_path = vad_path.into();
        let asr_bytes = gunzip_file(&model_path, "TinyASR model")?;
        let vad_bytes = gunzip_file(&vad_path, "Silero VAD")?;
        let mut models = tinyasr::Models::load(tinyasr::Files {
            asr: &asr_bytes,
            vad: &vad_bytes,
        })
        .map_err(|err| CoreError::Asr(format!("failed to load TinyASR model: {err}")))?;
        models.set_threads(inference_threads());
        Ok(Self {
            model_path,
            vad_path,
            models: Arc::new(models),
        })
    }

    /// Path of the loaded TinyASR model file.
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// Path of the loaded Silero VAD graph.
    pub fn vad_path(&self) -> &Path {
        &self.vad_path
    }
}

#[async_trait]
impl Transcriber for TinyAsrTranscriber {
    fn name(&self) -> &str {
        "native-tinyasr"
    }

    /// Native TinyASR inference is a blocking call, so an in-flight decode
    /// cannot be interrupted mid-inference. Cancellation is checked before
    /// the chunk is decoded and again once inference returns, so a cancel
    /// request takes effect after the current chunk completes at the latest.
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

        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }

        let models = Arc::clone(&self.models);
        let language = request.language.clone();
        let start_ms = request.start_ms;
        let end_ms = request.end_ms;
        let segments = tokio::task::spawn_blocking(move || {
            run_tinyasr_inference(&models, &samples, &language, start_ms, end_ms)
        })
        .await
        .map_err(|err| CoreError::Io(std::io::Error::other(err.to_string())))??;

        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(CoreError::Cancelled);
        }

        Ok(ChunkTranscription::new(segments))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    fn word(text: &str, start: f32, end: f32, join: bool) -> tinyasr::Word {
        tinyasr::Word {
            text: text.to_string(),
            start,
            end,
            join,
        }
    }

    fn write_gzip(path: &Path, bytes: &[u8]) {
        let file = std::fs::File::create(path).expect("create gzip");
        let mut encoder = GzEncoder::new(file, Compression::default());
        encoder.write_all(bytes).expect("write gzip");
        encoder.finish().expect("finish gzip");
    }

    #[test]
    fn pieces_to_segments_joins_words_and_honors_join_flag() {
        let pieces = vec![
            vec![
                word("မင်္ဂ", 0.0, 0.5, false),
                word("လာပါ", 0.5, 1.0, false),
                word("။", 1.0, 1.1, true),
            ],
            vec![word("   ", 0.0, 0.1, false)],
            vec![
                word("next", 1.5, 2.0, false),
                word("word", 2.0, 2.5, false),
            ],
        ];
        let segments = pieces_to_segments(pieces, 1_000, 10_000);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "မင်္ဂ လာပါ။");
        assert_eq!(segments[0].start_ms, 1_000);
        assert_eq!(segments[0].end_ms, 2_100);
        assert!(segments[0].speaker.is_none());
        assert_eq!(segments[1].text, "next word");
        assert_eq!(segments[1].start_ms, 2_500);
        assert_eq!(segments[1].end_ms, 3_500);
    }

    #[test]
    fn pieces_to_segments_clamps_timestamps_to_the_chunk_span() {
        let pieces = vec![vec![
            word("before", -1.0, 0.5, false),
            word("after", 20.0, 40.0, false),
        ]];
        let segments = pieces_to_segments(pieces, 5_000, 8_000);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].start_ms, 5_000);
        assert_eq!(segments[0].end_ms, 8_000);

        // A reversed chunk span still yields a valid, non-inverted segment.
        let segments = pieces_to_segments(
            vec![vec![word("edge", f32::NAN, f32::INFINITY, false)]],
            4_000,
            3_000,
        );
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].start_ms, 4_000);
        assert_eq!(segments[0].end_ms, 4_000);
    }

    #[test]
    fn tinyasr_reports_missing_vad_clearly() {
        let work = TempWorkDir::new("athanscribe-tinyasr-missing-vad").expect("temp dir");
        let model = work.path().join("my.tzf.gz");
        write_gzip(&model, b"not a real tinyasr model");
        let missing_vad = work.path().join(TINYASR_VAD_FILENAME);
        let err = TinyAsrTranscriber::new(&model, &missing_vad)
            .expect_err("missing VAD");
        assert!(
            matches!(err, CoreError::Model(ref message) if message.contains("Silero VAD") && message.contains(TINYASR_VAD_FILENAME)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn tinyasr_reports_invalid_gzip_clearly() {
        let work = TempWorkDir::new("athanscribe-tinyasr-bad-gzip").expect("temp dir");
        let model = work.path().join("my.tzf.gz");
        std::fs::write(&model, b"not gzip at all").expect("write model");
        let vad = work.path().join(TINYASR_VAD_FILENAME);
        write_gzip(&vad, b"not a real vad graph");
        let err = TinyAsrTranscriber::new(&model, &vad)
            .expect_err("invalid gzip");
        assert!(
            matches!(err, CoreError::Asr(ref message) if message.contains("decompress") && message.contains("TinyASR model")),
            "unexpected error: {err:?}"
        );

        let vad_model = work.path().join("valid-model.tzf.gz");
        write_gzip(&vad_model, b"not a real tinyasr model");
        let bad_vad = work.path().join("bad-vad.onnx.gz");
        write_gzip(&bad_vad, b"ok");
        std::fs::write(&bad_vad, b"corrupt gzip").expect("corrupt vad");
        let err = TinyAsrTranscriber::new(&vad_model, &bad_vad)
            .expect_err("invalid VAD gzip");
        assert!(
            matches!(err, CoreError::Asr(ref message) if message.contains("decompress") && message.contains("Silero VAD")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn tinyasr_models_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<tinyasr::Models>();
    }
}
