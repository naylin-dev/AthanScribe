//! Deterministic offline transcriber used for tests and UI development.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use crate::asr::{
    ChunkTranscription, TranscribedSegment, Transcriber, TranscriptionRequest, wait_for_cancel,
};
use crate::audio::CancelToken;
use crate::error::{CoreError, Result};

/// Deterministic Burmese sample outputs cycled across chunks.
pub const MOCK_SAMPLE_TEXTS: &[&str] = &[
    "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆိုပါတယ်",
    "ဤစာသားသည် စမ်းသပ်မှုအတွက် ထုတ်လုပ်ထားသော မြန်မာစာသား ဖြစ်ပါသည်",
    "အသံဖိုင်ကို အပိုင်းများခွဲ၍ စာသားပြောင်းလဲပေးနေပါသည်",
];

/// Lightweight mock ASR backend.
///
/// - `with_delay` simulates inference latency (and makes cancellation testable).
/// - `failing_on_chunk` simulates a backend error for one chunk index.
/// - `cancelling_on_chunk` cancels a shared [`CancelToken`] mid-run.
/// - `with_cancel_token` lets the mock observe external cancellation.
#[derive(Clone)]
pub struct MockTranscriber {
    delay: Duration,
    texts: Vec<String>,
    fail_on_chunk: Option<u32>,
    cancelling_on_chunk: Option<u32>,
    cancel: Option<CancelToken>,
    emit_speakers: bool,
    calls: std::sync::Arc<AtomicU32>,
}

impl Default for MockTranscriber {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTranscriber {
    /// Create a mock that responds immediately with the default sample texts.
    pub fn new() -> Self {
        Self {
            delay: Duration::ZERO,
            texts: MOCK_SAMPLE_TEXTS.iter().map(|s| s.to_string()).collect(),
            fail_on_chunk: None,
            cancelling_on_chunk: None,
            cancel: None,
            emit_speakers: false,
            calls: std::sync::Arc::new(AtomicU32::new(0)),
        }
    }

    /// Simulate inference taking `delay` per chunk.
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Use custom transcript texts, cycled by `chunk_index`.
    pub fn with_texts<I, S>(mut self, texts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.texts = texts.into_iter().map(Into::into).collect();
        self
    }

    /// Return [`CoreError::Asr`] when transcribing the given chunk index.
    pub fn failing_on_chunk(mut self, chunk_index: u32) -> Self {
        self.fail_on_chunk = Some(chunk_index);
        self
    }

    /// Cancel the shared token when transcribing the given chunk index.
    pub fn cancelling_on_chunk(mut self, chunk_index: u32) -> Self {
        self.cancelling_on_chunk = Some(chunk_index);
        self
    }

    /// Observe an external cancellation token.
    pub fn with_cancel_token(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// Attach deterministic speaker labels (`SPEAKER_1`, `SPEAKER_2`, …).
    pub fn with_speaker_labels(mut self) -> Self {
        self.emit_speakers = true;
        self
    }

    /// Number of `transcribe` calls made so far.
    pub fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }

    async fn wait(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
            || cancel.is_some_and(CancelToken::is_cancelled)
        {
            return Err(CoreError::Cancelled);
        }
        if !self.delay.is_zero() {
            tokio::select! {
                _ = tokio::time::sleep(self.delay) => {}
                _ = wait_for_cancel(self.cancel.as_ref()) => return Err(CoreError::Cancelled),
                _ = wait_for_cancel(cancel) => return Err(CoreError::Cancelled),
            }
        }
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
            || cancel.is_some_and(CancelToken::is_cancelled)
        {
            return Err(CoreError::Cancelled);
        }
        if self.cancelling_on_chunk == Some(request.chunk_index) {
            if let Some(token) = &self.cancel {
                token.cancel();
            }
            return Err(CoreError::Cancelled);
        }
        if self.fail_on_chunk == Some(request.chunk_index) {
            return Err(CoreError::Asr(format!(
                "mock transcriber failed on chunk {}",
                request.chunk_index
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl Transcriber for MockTranscriber {
    fn name(&self) -> &str {
        "mock-transcriber"
    }

    async fn transcribe(
        &self,
        request: &TranscriptionRequest,
        cancel: Option<&CancelToken>,
    ) -> Result<ChunkTranscription> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.wait(request, cancel).await?;

        if self.texts.is_empty() {
            return Ok(ChunkTranscription::default());
        }
        let text = &self.texts[(request.chunk_index as usize) % self.texts.len()];
        let speaker = if self.emit_speakers {
            Some(format!("SPEAKER_{}", (request.chunk_index % 2) + 1))
        } else {
            None
        };

        Ok(ChunkTranscription::new(vec![TranscribedSegment {
            start_ms: request.start_ms,
            end_ms: request.end_ms,
            text: text.clone(),
            speaker,
        }]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    fn request(chunk_index: u32, start_ms: i64, end_ms: i64) -> TranscriptionRequest {
        TranscriptionRequest {
            chunk_index,
            audio_path: PathBuf::from(format!("/tmp/chunk_{chunk_index:04}.wav")),
            start_ms,
            end_ms,
            language: "my".to_string(),
        }
    }

    #[tokio::test]
    async fn mock_returns_deterministic_burmese_text_and_timestamps() {
        let mock = MockTranscriber::new();
        let result = mock.transcribe(&request(0, 0, 60_000), None).await.expect("ok");
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.segments[0].text, MOCK_SAMPLE_TEXTS[0]);
        assert_eq!(result.segments[0].start_ms, 0);
        assert_eq!(result.segments[0].end_ms, 60_000);
        assert!(result.segments[0].speaker.is_none());

        // Cyclic deterministic output per chunk index.
        let second = mock.transcribe(&request(1, 58_000, 118_000), None).await.expect("ok");
        assert_eq!(second.segments[0].text, MOCK_SAMPLE_TEXTS[1]);
        assert_eq!(second.segments[0].start_ms, 58_000);
        let wrapped = mock
            .transcribe(&request(MOCK_SAMPLE_TEXTS.len() as u32, 0, 1_000), None)
            .await
            .expect("ok");
        assert_eq!(wrapped.segments[0].text, MOCK_SAMPLE_TEXTS[0]);
        assert_eq!(mock.calls(), 3);
        assert_eq!(mock.name(), "mock-transcriber");
    }

    #[tokio::test]
    async fn mock_supports_custom_texts_and_speaker_labels() {
        let mock = MockTranscriber::new()
            .with_texts(["ပထမ", "ဒုတိယ"])
            .with_speaker_labels();
        let first = mock.transcribe(&request(0, 0, 1_000), None).await.expect("ok");
        assert_eq!(first.segments[0].text, "ပထမ");
        assert_eq!(first.segments[0].speaker.as_deref(), Some("SPEAKER_1"));
        let second = mock.transcribe(&request(1, 1_000, 2_000), None).await.expect("ok");
        assert_eq!(second.segments[0].text, "ဒုတိယ");
        assert_eq!(second.segments[0].speaker.as_deref(), Some("SPEAKER_2"));
    }

    #[tokio::test]
    async fn mock_simulates_failure_on_configured_chunk() {
        let mock = MockTranscriber::new().failing_on_chunk(1);
        assert!(mock.transcribe(&request(0, 0, 1_000), None).await.is_ok());
        let err = mock
            .transcribe(&request(1, 1_000, 2_000), None)
            .await
            .expect_err("must fail");
        assert!(matches!(&err, CoreError::Asr(message) if message.contains("chunk 1")));
        // Later chunks still succeed.
        assert!(mock.transcribe(&request(2, 2_000, 3_000), None).await.is_ok());
    }

    #[tokio::test]
    async fn mock_respects_pre_cancelled_token() {
        let token = CancelToken::new();
        token.cancel();
        let mock = MockTranscriber::new().with_cancel_token(token);
        let err = mock
            .transcribe(&request(0, 0, 1_000), None)
            .await
            .expect_err("cancelled");
        assert!(matches!(err, CoreError::Cancelled));
    }

    #[tokio::test]
    async fn mock_is_interruptible_during_delay() {
        let token = CancelToken::new();
        let mock = Arc::new(
            MockTranscriber::new()
                .with_delay(Duration::from_secs(30))
                .with_cancel_token(token.clone()),
        );
        let canceller = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            canceller.cancel();
        });

        let started = Instant::now();
        let err = mock
            .transcribe(&request(0, 0, 1_000), None)
            .await
            .expect_err("cancelled");
        assert!(matches!(err, CoreError::Cancelled));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "mock did not stop promptly: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn mock_can_cancel_shared_token_on_chunk() {
        let token = CancelToken::new();
        let mock = MockTranscriber::new()
            .with_cancel_token(token.clone())
            .cancelling_on_chunk(1);
        assert!(mock.transcribe(&request(0, 0, 1_000), None).await.is_ok());
        assert!(!token.is_cancelled());
        let err = mock
            .transcribe(&request(1, 1_000, 2_000), None)
            .await
            .expect_err("cancelled");
        assert!(matches!(err, CoreError::Cancelled));
        assert!(token.is_cancelled());
    }
}
