//! Transcript exporters: SRT, TXT, JSON and DOCX.
//!
//! Exporters only read stored segments. `raw_text` is always preserved in
//! memory and in the JSON payload; the output encoding toggle
//! ([`Encoding::Zawgyi`]) affects rendered text only.

use std::io::Cursor;
use std::path::Path;

use docx_rs::{Docx, Paragraph, Run, RunFonts, Table, TableCell, TableRow};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::error::{CoreError, Result};
use crate::models::TranscriptSegment;
use crate::myanmar::{CleanupOptions, Encoding, clean_text, convert_text};

/// Default font family applied to DOCX runs for Myanmar script.
pub const DEFAULT_DOCX_FONT: &str = "Noto Sans Myanmar";

/// Supported export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Srt,
    Txt,
    Json,
    Docx,
}

impl ExportFormat {
    /// File extension without the dot.
    pub fn extension(&self) -> &'static str {
        match self {
            ExportFormat::Srt => "srt",
            ExportFormat::Txt => "txt",
            ExportFormat::Json => "json",
            ExportFormat::Docx => "docx",
        }
    }

    /// Parse a format from a file extension (case-insensitive).
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "srt" => Some(ExportFormat::Srt),
            "txt" => Some(ExportFormat::Txt),
            "json" => Some(ExportFormat::Json),
            "docx" => Some(ExportFormat::Docx),
            _ => None,
        }
    }
}

/// Options shared by all exporters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    /// Output script: canonical Unicode, or Zawgyi for legacy viewers.
    pub encoding: Encoding,
    /// Use `edited_text` when present instead of `raw_text`.
    pub use_edited_text: bool,
    /// Run Myanmar whitespace/punctuation cleanup on rendered text.
    pub cleanup_text: bool,
    /// Include job/run metadata (TXT header, DOCX header, JSON always).
    pub include_metadata: bool,
    /// Prefix TXT lines with `[start --> end]` timestamps.
    pub include_timestamps: bool,
    /// Include speaker labels in TXT and DOCX output.
    pub include_speakers: bool,
    /// Maximum characters per SRT/TXT line; 0 disables wrapping.
    pub max_line_chars: usize,
    /// Font family applied to DOCX runs.
    pub docx_font: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            encoding: Encoding::Unicode,
            use_edited_text: true,
            cleanup_text: true,
            include_metadata: true,
            include_timestamps: true,
            include_speakers: true,
            max_line_chars: 42,
            docx_font: DEFAULT_DOCX_FONT.to_string(),
        }
    }
}

/// Job/run metadata recorded alongside exported transcripts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportMetadata {
    pub job_id: Option<String>,
    pub run_id: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub source_path: Option<String>,
    pub duration_ms: Option<i64>,
    pub title: Option<String>,
    pub generated_at: Option<i64>,
}

impl ExportMetadata {
    /// Metadata for a job/run export.
    pub fn new(
        job_id: impl Into<String>,
        run_id: impl Into<String>,
        model_id: Option<&str>,
        duration_ms: Option<i64>,
    ) -> Self {
        Self {
            job_id: Some(job_id.into()),
            run_id: Some(run_id.into()),
            model_id: model_id.map(str::to_string),
            model_name: None,
            source_path: None,
            duration_ms,
            title: None,
            generated_at: Some(crate::models::now_ms()),
        }
    }
}

/// Structured JSON export payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonTranscript {
    pub job_id: Option<String>,
    pub run_id: Option<String>,
    pub model_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub encoding: Encoding,
    pub segments: Vec<JsonSegment>,
}

/// One segment inside the JSON payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonSegment {
    pub id: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub raw_text: String,
    pub edited_text: Option<String>,
    pub display_text: String,
    pub speaker: Option<String>,
}

fn ordered_segments(segments: &[TranscriptSegment]) -> Vec<TranscriptSegment> {
    let mut ordered = segments.to_vec();
    ordered.sort_by_key(|s| (s.start_ms, s.chunk_index, s.id));
    ordered
}

fn render_segment_text(segment: &TranscriptSegment, options: &ExportOptions) -> String {
    let base = if options.use_edited_text {
        segment.display_text()
    } else {
        segment.raw_text.as_str()
    };
    let cleaned = if options.cleanup_text {
        clean_text(base, &CleanupOptions::default())
    } else {
        base.trim().to_string()
    };
    convert_text(&cleaned, options.encoding)
}

/// Format milliseconds as `HH:MM:SS,mmm` (SRT and display timestamps).
pub fn format_srt_timestamp(ms: i64) -> String {
    let total = ms.max(0);
    let hours = total / 3_600_000;
    let minutes = (total % 3_600_000) / 60_000;
    let seconds = (total % 60_000) / 1_000;
    let millis = total % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

/// Wrap `text` into lines of at most `max_line_chars` Unicode scalar values,
/// never splitting a grapheme cluster (so combining marks and Myanmar
/// ligature sequences stay attached to their base character).
///
/// Breaks at whitespace when possible and otherwise at the last grapheme
/// boundary. `max_line_chars == 0` disables wrapping.
pub fn wrap_text(text: &str, max_line_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim_end_matches('\r').trim();
        if paragraph.is_empty() {
            continue;
        }
        if max_line_chars == 0 {
            lines.push(paragraph.to_string());
            continue;
        }
        wrap_paragraph(paragraph, max_line_chars, &mut lines);
    }
    lines
}

fn wrap_paragraph(paragraph: &str, max_chars: usize, lines: &mut Vec<String>) {
    let mut line = String::new();
    let mut line_chars = 0usize;
    let mut last_space_after: Option<usize> = None;

    for grapheme in paragraph.graphemes(true) {
        let width = grapheme.chars().count();
        let is_space = grapheme.chars().all(char::is_whitespace);
        line.push_str(grapheme);
        line_chars += width;
        if is_space {
            last_space_after = Some(line.len());
        }
        if line_chars > max_chars {
            let mut broke = false;
            if let Some(pos) = last_space_after {
                let head = line[..pos].trim_end().to_string();
                if !head.is_empty() {
                    let tail = line[pos..].trim_start().to_string();
                    lines.push(head);
                    line = tail;
                    line_chars = line.chars().count();
                    last_space_after = None;
                    broke = true;
                }
            }
            if !broke {
                let cut = line.len() - grapheme.len();
                let head = line[..cut].trim_end().to_string();
                if !head.is_empty() {
                    lines.push(head);
                    line = if is_space {
                        String::new()
                    } else {
                        grapheme.to_string()
                    };
                    line_chars = line.chars().count();
                }
                last_space_after = None;
            }
        }
    }

    let last = line.trim().to_string();
    if !last.is_empty() {
        lines.push(last);
    }
}

fn metadata_lines(metadata: &ExportMetadata, options: &ExportOptions) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(
        metadata
            .title
            .clone()
            .unwrap_or_else(|| "AthanScribe Transcript".to_string()),
    );
    if let Some(job_id) = &metadata.job_id {
        lines.push(format!("Job: {job_id}"));
    }
    if let Some(run_id) = &metadata.run_id {
        lines.push(format!("Run: {run_id}"));
    }
    if let Some(model_id) = &metadata.model_id {
        lines.push(format!("Model ID: {model_id}"));
    }
    if let Some(model_name) = &metadata.model_name {
        lines.push(format!("Model: {model_name}"));
    }
    if let Some(source_path) = &metadata.source_path {
        lines.push(format!("Source: {source_path}"));
    }
    if let Some(duration_ms) = metadata.duration_ms {
        lines.push(format!("Duration: {}", format_srt_timestamp(duration_ms)));
    }
    lines.push(format!("Encoding: {}", options.encoding));
    lines
}

// ----------------------------------------------------------------------
// SRT
// ----------------------------------------------------------------------

/// Render segments as SubRip (SRT) text.
///
/// Cues are numbered sequentially, timestamps use `HH:MM:SS,mmm`, and cue
/// text is wrapped on grapheme boundaries.
pub fn to_srt(segments: &[TranscriptSegment], options: &ExportOptions) -> String {
    let mut out = String::new();
    let mut cue_number = 0usize;

    for segment in ordered_segments(segments) {
        let text = render_segment_text(&segment, options);
        if text.is_empty() {
            continue;
        }
        let lines = wrap_text(&text, options.max_line_chars);
        if lines.is_empty() {
            continue;
        }
        cue_number += 1;
        let end_ms = segment.end_ms.max(segment.start_ms);
        out.push_str(&cue_number.to_string());
        out.push('\n');
        out.push_str(&format_srt_timestamp(segment.start_ms));
        out.push_str(" --> ");
        out.push_str(&format_srt_timestamp(end_ms));
        out.push('\n');
        out.push_str(&lines.join("\n"));
        out.push_str("\n\n");
    }

    out
}

// ----------------------------------------------------------------------
// TXT
// ----------------------------------------------------------------------

/// Render segments as plain text, optionally with a metadata header,
/// timestamps and speaker labels.
pub fn to_txt(
    segments: &[TranscriptSegment],
    metadata: Option<&ExportMetadata>,
    options: &ExportOptions,
) -> String {
    let mut lines: Vec<String> = Vec::new();

    if options.include_metadata
        && let Some(meta) = metadata
    {
        lines.extend(metadata_lines(meta, options));
        lines.push(String::new());
    }

    for segment in ordered_segments(segments) {
        let text = render_segment_text(&segment, options);
        if text.is_empty() {
            continue;
        }
        let mut line = String::new();
        if options.include_timestamps {
            line.push_str(&format!(
                "[{} --> {}] ",
                format_srt_timestamp(segment.start_ms),
                format_srt_timestamp(segment.end_ms)
            ));
        }
        if options.include_speakers
            && let Some(speaker) = segment
                .speaker
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            line.push_str(speaker);
            line.push_str(": ");
        }
        line.push_str(&text);
        lines.push(line);
    }

    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

// ----------------------------------------------------------------------
// JSON
// ----------------------------------------------------------------------

/// Serialize the transcript as a structured JSON payload.
///
/// `raw_text` and `edited_text` are stored verbatim (canonical Unicode);
/// `display_text` is rendered according to [`ExportOptions`].
pub fn to_json(
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<String> {
    let payload = JsonTranscript {
        job_id: metadata.job_id.clone(),
        run_id: metadata.run_id.clone(),
        model_id: metadata.model_id.clone(),
        duration_ms: metadata.duration_ms,
        encoding: options.encoding,
        segments: ordered_segments(segments)
            .into_iter()
            .map(|segment| {
                let display_text = render_segment_text(&segment, options);
                JsonSegment {
                    id: segment.id,
                    start_ms: segment.start_ms,
                    end_ms: segment.end_ms,
                    raw_text: segment.raw_text,
                    edited_text: segment.edited_text,
                    display_text,
                    speaker: segment.speaker,
                }
            })
            .collect(),
    };
    Ok(serde_json::to_string_pretty(&payload)?)
}

// ----------------------------------------------------------------------
// DOCX
// ----------------------------------------------------------------------

/// Build a `.docx` document with a metadata header and a transcript table.
///
/// Myanmar text runs use the font family from [`ExportOptions::docx_font`]
/// (default `Noto Sans Myanmar`) in all script slots so Word does not
/// substitute a Latin-only font.
pub fn to_docx_bytes(
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<Vec<u8>> {
    let font = options.docx_font.clone();
    let fonts = || {
        RunFonts::new()
            .ascii(font.clone())
            .hi_ansi(font.clone())
            .east_asia(font.clone())
            .cs(font.clone())
    };
    let text_run = |text: &str, size: usize, bold: bool| {
        let mut run = Run::new().add_text(text).size(size).fonts(fonts());
        if bold {
            run = run.bold();
        }
        run
    };
    let cell = |text: &str, bold: bool| {
        TableCell::new().add_paragraph(Paragraph::new().add_run(text_run(text, 20, bold)))
    };

    let title = metadata
        .title
        .clone()
        .unwrap_or_else(|| "AthanScribe Transcript".to_string());
    let mut doc = Docx::new()
        .default_fonts(fonts())
        .add_paragraph(Paragraph::new().add_run(text_run(&title, 32, true)));

    if options.include_metadata {
        for line in metadata_lines(metadata, options).into_iter().skip(1) {
            doc = doc.add_paragraph(Paragraph::new().add_run(text_run(&line, 22, false)));
        }
    }

    let ordered = ordered_segments(segments);
    if ordered.is_empty() {
        doc = doc.add_paragraph(Paragraph::new().add_run(text_run(
            "No transcript segments.",
            22,
            false,
        )));
    } else {
        let mut header_cells = vec![cell("#", true), cell("Start", true), cell("End", true)];
        if options.include_speakers {
            header_cells.push(cell("Speaker", true));
        }
        header_cells.push(cell("Text", true));
        let mut rows = vec![TableRow::new(header_cells)];

        for (index, segment) in ordered.iter().enumerate() {
            let mut cells = vec![
                cell(&(index + 1).to_string(), false),
                cell(&format_srt_timestamp(segment.start_ms), false),
                cell(&format_srt_timestamp(segment.end_ms), false),
            ];
            if options.include_speakers {
                cells.push(cell(segment.speaker.as_deref().unwrap_or(""), false));
            }
            let text = render_segment_text(segment, options);
            cells.push(cell(&text, false));
            rows.push(TableRow::new(cells));
        }

        doc = doc.add_table(Table::new(rows));
    }

    let mut cursor = Cursor::new(Vec::new());
    doc.pack(&mut cursor).map_err(|err| {
        CoreError::Io(std::io::Error::other(format!(
            "failed to write docx archive: {err}"
        )))
    })?;
    Ok(cursor.into_inner())
}

// ----------------------------------------------------------------------
// File output
// ----------------------------------------------------------------------

/// Render the transcript in `format` and return the encoded bytes.
pub fn export_to_bytes(
    format: ExportFormat,
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<Vec<u8>> {
    match format {
        ExportFormat::Srt => Ok(to_srt(segments, options).into_bytes()),
        ExportFormat::Txt => Ok(to_txt(segments, Some(metadata), options).into_bytes()),
        ExportFormat::Json => Ok(to_json(segments, metadata, options)?.into_bytes()),
        ExportFormat::Docx => to_docx_bytes(segments, metadata, options),
    }
}

/// Render the transcript in `format` and write it to `path`.
pub fn export_to_file(
    format: ExportFormat,
    path: impl AsRef<Path>,
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<()> {
    let bytes = export_to_bytes(format, segments, metadata, options)?;
    std::fs::write(path, bytes).map_err(CoreError::Io)
}

/// Write SRT text to `path`.
pub fn write_srt(
    path: impl AsRef<Path>,
    segments: &[TranscriptSegment],
    options: &ExportOptions,
) -> Result<()> {
    std::fs::write(path, to_srt(segments, options)).map_err(CoreError::Io)
}

/// Write TXT text to `path`.
pub fn write_txt(
    path: impl AsRef<Path>,
    segments: &[TranscriptSegment],
    metadata: Option<&ExportMetadata>,
    options: &ExportOptions,
) -> Result<()> {
    std::fs::write(path, to_txt(segments, metadata, options)).map_err(CoreError::Io)
}

/// Write the JSON payload to `path`.
pub fn write_json(
    path: impl AsRef<Path>,
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<()> {
    std::fs::write(path, to_json(segments, metadata, options)?).map_err(CoreError::Io)
}

/// Write a `.docx` document to `path`.
pub fn write_docx(
    path: impl AsRef<Path>,
    segments: &[TranscriptSegment],
    metadata: &ExportMetadata,
    options: &ExportOptions,
) -> Result<()> {
    std::fs::write(path, to_docx_bytes(segments, metadata, options)?).map_err(CoreError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TempWorkDir;

    fn segment(
        id: i64,
        chunk_index: u32,
        start_ms: i64,
        end_ms: i64,
        raw: &str,
        edited: Option<&str>,
        speaker: Option<&str>,
    ) -> TranscriptSegment {
        TranscriptSegment {
            id,
            run_id: "run-1".to_string(),
            chunk_id: None,
            chunk_index,
            start_ms,
            end_ms,
            raw_text: raw.to_string(),
            edited_text: edited.map(str::to_string),
            speaker: speaker.map(str::to_string),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn sample_segments() -> Vec<TranscriptSegment> {
        vec![
            segment(
                1,
                0,
                0,
                60_000,
                "မင်္ဂလာပါ ကျွန်တော်",
                Some("မင်္ဂလာပါ ကျွန်တော်"),
                Some("Speaker 1"),
            ),
            segment(
                2,
                1,
                58_000,
                118_000,
                "AthanScribe ပါ",
                None,
                Some("Speaker 2"),
            ),
        ]
    }

    fn sample_metadata() -> ExportMetadata {
        let mut meta = ExportMetadata::new("job-123", "run-456", Some("model-1"), Some(118_000));
        meta.model_name = Some("test-model".to_string());
        meta
    }

    #[test]
    fn srt_timestamps_handle_edge_cases() {
        assert_eq!(format_srt_timestamp(0), "00:00:00,000");
        assert_eq!(format_srt_timestamp(1), "00:00:00,001");
        assert_eq!(format_srt_timestamp(999), "00:00:00,999");
        assert_eq!(format_srt_timestamp(1_000), "00:00:01,000");
        assert_eq!(format_srt_timestamp(59_999), "00:00:59,999");
        assert_eq!(format_srt_timestamp(60_000), "00:01:00,000");
        assert_eq!(format_srt_timestamp(61_500), "00:01:01,500");
        assert_eq!(format_srt_timestamp(3_599_999), "00:59:59,999");
        assert_eq!(format_srt_timestamp(3_600_000), "01:00:00,000");
        assert_eq!(format_srt_timestamp(3_661_002), "01:01:01,002");
        assert_eq!(format_srt_timestamp(36_000_000), "10:00:00,000");
        assert_eq!(format_srt_timestamp(366_100_000), "101:41:40,000");
        // Negative values clamp to zero rather than producing odd timestamps.
        assert_eq!(format_srt_timestamp(-500), "00:00:00,000");
    }

    #[test]
    fn srt_output_has_sequential_cues_and_exact_timestamps() {
        let segments = sample_segments();
        let options = ExportOptions::default();
        let srt = to_srt(&segments, &options);

        assert!(srt.starts_with("1\n00:00:00,000 --> 00:01:00,000\n"));
        assert!(srt.contains("\n\n2\n00:00:58,000 --> 00:01:58,000\n"));
        assert!(srt.contains("မင်္ဂလာပါ ကျွန်တော်"));
        assert!(srt.ends_with("\n\n"));
        // No metadata header in SRT.
        assert!(!srt.contains("Job:"));

        // Empty segments produce empty output.
        assert!(to_srt(&[], &options).is_empty());
    }

    #[test]
    fn srt_export_keeps_subsegment_cue_timestamps() {
        let segments = vec![
            segment(1, 0, 0, 700, "မင်္ဂလာပါ", None, None),
            segment(
                2,
                0,
                700,
                1_500,
                "ကျွန်တော် AthanScribe",
                None,
                Some("SPEAKER_1"),
            ),
            segment(
                3,
                1,
                1_050,
                1_800,
                "မှ ကြိုဆိုပါ",
                None,
                Some("SPEAKER_1"),
            ),
            segment(4, 2, 2_000, 3_000, "နောက်ဆုံး", Some("edited line"), None),
        ];
        let options = ExportOptions::default();
        let srt = to_srt(&segments, &options);

        // Each sub-segment becomes its own cue with its own timestamps.
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:00,700\n"));
        assert!(srt.contains("\n\n2\n00:00:00,700 --> 00:00:01,500\n"));
        assert!(srt.contains("\n\n3\n00:00:01,050 --> 00:00:01,800\n"));
        assert!(srt.contains("\n\n4\n00:00:02,000 --> 00:00:03,000\n"));
        assert!(srt.contains("edited line"));
        assert!(!srt.contains("\n\n5\n"));
    }

    #[test]
    fn srt_output_can_switch_to_zawgyi() {
        let segments = vec![segment(1, 0, 0, 5_000, "မင်္ဂလာပါ", None, None)];
        let options = ExportOptions {
            encoding: Encoding::Zawgyi,
            ..ExportOptions::default()
        };
        let srt = to_srt(&segments, &options);
        assert!(srt.contains("မဂၤလာပါ"), "srt was: {srt}");
        assert!(!srt.contains("မင်္ဂလာပါ"));

        // JSON keeps raw_text in canonical Unicode while display_text is Zawgyi.
        let json = to_json(&segments, &sample_metadata(), &options).expect("json");
        let parsed: JsonTranscript = serde_json::from_str(&json).expect("parse");
        assert_eq!(parsed.encoding, Encoding::Zawgyi);
        assert_eq!(parsed.segments[0].raw_text, "မင်္ဂလာပါ");
        assert_eq!(parsed.segments[0].display_text, "မဂၤလာပါ");
    }

    #[test]
    fn srt_wrapping_never_splits_grapheme_clusters() {
        // Pure Myanmar text without spaces: wrapping must happen at grapheme
        // boundaries, never leaving a combining mark at the start of a line.
        let burmese = "မင်္ဂလာပါကျွန်တော်ခင်ဗျာမင်္ဂလာပါကျွန်တော်ခင်ဗျာ";
        let lines = wrap_text(burmese, 10);
        assert!(lines.len() > 1, "text should wrap: {lines:?}");
        for line in &lines {
            assert!(
                line.chars().count() <= 10,
                "line `{line}` exceeds width: {}",
                line.chars().count()
            );
            let first = line.chars().next().expect("non-empty line");
            assert!(
                !matches!(
                    first,
                    '\u{103A}' | '\u{1037}' | '\u{1038}' | '\u{102D}'..='\u{1032}' | '\u{1036}'
                ),
                "line `{line}` starts with a combining mark"
            );
        }
        assert_eq!(lines.concat(), burmese);

        // ASCII text breaks at spaces.
        let ascii = wrap_text("the quick brown fox jumps over the lazy dog", 16);
        assert!(ascii.iter().all(|l| l.chars().count() <= 16));
        assert_eq!(ascii.join(" "), "the quick brown fox jumps over the lazy dog");

        // No wrapping when disabled or when text is short.
        assert_eq!(wrap_text("short text", 0), vec!["short text"]);
        assert_eq!(wrap_text("short text", 42), vec!["short text"]);
    }

    #[test]
    fn srt_cue_text_is_wrapped_per_options() {
        let long = "မင်္ဂလာပါကျွန်တော်ခင်ဗျာမင်္ဂလာပါကျွန်တော်ခင်ဗျာ";
        let segments = vec![segment(1, 0, 0, 5_000, long, None, None)];
        let options = ExportOptions {
            max_line_chars: 12,
            ..ExportOptions::default()
        };
        let srt = to_srt(&segments, &options);
        let lines: Vec<&str> = srt.lines().filter(|l| !l.is_empty()).collect();
        // cue number, timestamp, then wrapped lines
        assert_eq!(lines[0], "1");
        assert_eq!(lines[1], "00:00:00,000 --> 00:00:05,000");
        for line in &lines[2..] {
            assert!(line.chars().count() <= 12, "line too wide: `{line}`");
        }
        assert_eq!(lines[2..].concat(), long);
    }

    #[test]
    fn txt_respects_timestamps_speakers_and_metadata_options() {
        let segments = sample_segments();
        let meta = sample_metadata();
        let options = ExportOptions::default();

        let full = to_txt(&segments, Some(&meta), &options);
        assert!(full.contains("AthanScribe Transcript"));
        assert!(full.contains("Job: job-123"));
        assert!(full.contains("Run: run-456"));
        assert!(full.contains("Model ID: model-1"));
        assert!(full.contains("Duration: 00:01:58,000"));
        assert!(full.contains("Encoding: unicode"));
        assert!(full.contains("[00:00:00,000 --> 00:01:00,000] Speaker 1: မင်္ဂလာပါ ကျွန်တော်"));
        assert!(full.contains("[00:00:58,000 --> 00:01:58,000] Speaker 2: AthanScribe ပါ"));

        // Timestamps off.
        let no_ts = to_txt(
            &segments,
            Some(&meta),
            &ExportOptions {
                include_timestamps: false,
                ..ExportOptions::default()
            },
        );
        assert!(!no_ts.contains("-->"));
        assert!(no_ts.contains("Speaker 1: မင်္ဂလာပါ ကျွန်တော်"));

        // Speakers off.
        let no_speakers = to_txt(
            &segments,
            Some(&meta),
            &ExportOptions {
                include_speakers: false,
                ..ExportOptions::default()
            },
        );
        assert!(!no_speakers.contains("Speaker 1:"));
        assert!(no_speakers.contains("မင်္ဂလာပါ ကျွန်တော်"));

        // Metadata header off.
        let no_meta = to_txt(
            &segments,
            Some(&meta),
            &ExportOptions {
                include_metadata: false,
                ..ExportOptions::default()
            },
        );
        assert!(!no_meta.contains("Job: job-123"));
        assert!(no_meta.contains("Speaker 1"));
    }

    #[test]
    fn txt_can_choose_between_edited_and_raw_text() {
        let segments = vec![segment(
            1,
            0,
            0,
            5_000,
            "မူရင်းစာသား",
            Some("ပြင်ထားသောစာသား"),
            None,
        )];
        let meta = sample_metadata();

        let edited = to_txt(&segments, Some(&meta), &ExportOptions::default());
        assert!(edited.contains("ပြင်ထားသောစာသား"));
        assert!(!edited.contains("မူရင်းစာသား"));

        let raw = to_txt(
            &segments,
            Some(&meta),
            &ExportOptions {
                use_edited_text: false,
                ..ExportOptions::default()
            },
        );
        assert!(raw.contains("မူရင်းစာသား"));
        assert!(!raw.contains("ပြင်ထားသောစာသား"));

        // The stored segment itself is never mutated by exporting.
        assert_eq!(segments[0].raw_text, "မူရင်းစာသား");
        assert_eq!(segments[0].edited_text.as_deref(), Some("ပြင်ထားသောစာသား"));
    }

    #[test]
    fn json_round_trips_through_serde() {
        let segments = sample_segments();
        let meta = sample_metadata();
        let options = ExportOptions::default();

        let json = to_json(&segments, &meta, &options).expect("serialize");
        let parsed: JsonTranscript = serde_json::from_str(&json).expect("deserialize");

        assert_eq!(parsed.job_id.as_deref(), Some("job-123"));
        assert_eq!(parsed.run_id.as_deref(), Some("run-456"));
        assert_eq!(parsed.model_id.as_deref(), Some("model-1"));
        assert_eq!(parsed.duration_ms, Some(118_000));
        assert_eq!(parsed.encoding, Encoding::Unicode);
        assert_eq!(parsed.segments.len(), 2);

        let first = &parsed.segments[0];
        assert_eq!(first.id, 1);
        assert_eq!(first.start_ms, 0);
        assert_eq!(first.end_ms, 60_000);
        assert_eq!(first.raw_text, "မင်္ဂလာပါ ကျွန်တော်");
        assert_eq!(first.edited_text.as_deref(), Some("မင်္ဂလာပါ ကျွန်တော်"));
        assert_eq!(first.display_text, "မင်္ဂလာပါ ကျွန်တော်");
        assert_eq!(first.speaker.as_deref(), Some("Speaker 1"));

        // Serializing the parsed payload again is stable.
        let reserialized = serde_json::to_string_pretty(&parsed).expect("reserialize");
        assert_eq!(reserialized, json);

        // Raw JSON includes the required keys.
        for key in [
            "\"job_id\"",
            "\"run_id\"",
            "\"model_id\"",
            "\"duration_ms\"",
            "\"encoding\"",
            "\"segments\"",
            "\"raw_text\"",
            "\"edited_text\"",
            "\"display_text\"",
            "\"speaker\"",
        ] {
            assert!(json.contains(key), "missing key {key} in {json}");
        }
    }

    #[test]
    fn docx_export_is_a_valid_docx_with_myanmar_text() {
        let segments = sample_segments();
        let meta = sample_metadata();
        let options = ExportOptions::default();

        let bytes = to_docx_bytes(&segments, &meta, &options).expect("docx bytes");
        assert!(bytes.len() > 1_000, "docx looks too small: {}", bytes.len());
        assert_eq!(&bytes[0..2], b"PK");

        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
        let mut document_xml = String::new();
        {
            use std::io::Read;
            let mut file = archive.by_name("word/document.xml").expect("document.xml");
            file.read_to_string(&mut document_xml).expect("read xml");
        }
        assert!(document_xml.contains("AthanScribe Transcript"));
        assert!(document_xml.contains("Job: job-123"));
        assert!(document_xml.contains("မင်္ဂလာပါ ကျွန်တော်"));
        assert!(document_xml.contains("AthanScribe ပါ"));
        assert!(document_xml.contains("Noto Sans Myanmar"));
        assert!(document_xml.contains("Speaker 1"));
        assert!(document_xml.contains("00:00:00,000"));
    }

    #[test]
    fn export_to_file_writes_all_four_formats() {
        let work = TempWorkDir::new("athanscribe-export").expect("temp dir");
        let segments = sample_segments();
        let meta = sample_metadata();
        let options = ExportOptions::default();

        for format in [
            ExportFormat::Srt,
            ExportFormat::Txt,
            ExportFormat::Json,
            ExportFormat::Docx,
        ] {
            let path = work.path().join(format!("transcript.{}", format.extension()));
            export_to_file(format, &path, &segments, &meta, &options).expect("write");
            let metadata = std::fs::metadata(&path).expect("written file");
            assert!(metadata.len() > 0, "{format:?} output is empty");
        }

        assert_eq!(ExportFormat::from_extension("SRT"), Some(ExportFormat::Srt));
        assert_eq!(ExportFormat::from_extension(".docx"), Some(ExportFormat::Docx));
        assert_eq!(ExportFormat::from_extension("pdf"), None);
    }

    #[test]
    fn segments_are_exported_in_timeline_order() {
        let segments = vec![
            segment(3, 2, 116_000, 150_000, "third segment", None, None),
            segment(1, 0, 0, 60_000, "first segment", None, None),
            segment(2, 1, 58_000, 118_000, "second segment", None, None),
        ];
        let meta = sample_metadata();
        let options = ExportOptions {
            include_metadata: false,
            include_timestamps: false,
            ..ExportOptions::default()
        };

        let txt = to_txt(&segments, Some(&meta), &options);
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines, vec!["first segment", "second segment", "third segment"]);

        let json = to_json(&segments, &meta, &options).expect("json");
        let parsed: JsonTranscript = serde_json::from_str(&json).expect("parse");
        let starts: Vec<i64> = parsed.segments.iter().map(|s| s.start_ms).collect();
        assert_eq!(starts, vec![0, 58_000, 116_000]);

        let srt = to_srt(&segments, &options);
        let first = srt.find("first segment").expect("first");
        let second = srt.find("second segment").expect("second");
        let third = srt.find("third segment").expect("third");
        assert!(first < second && second < third);
    }
}
