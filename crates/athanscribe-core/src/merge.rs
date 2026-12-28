//! Merge chunk transcripts into one ordered, de-duplicated timeline.
//!
//! Long audio is transcribed in overlapping chunks. The trailing text of one
//! chunk therefore repeats as the leading text of the next. Deduplication is
//! character-based (not word-based) so Burmese script, which does not put
//! spaces between words, is handled the same way as Latin text.

use serde::{Deserialize, Serialize};

use crate::asr::TranscribedSegment;
use crate::models::TranscriptSegment;

/// Longest overlap (in Unicode scalar values) that will be searched for.
const MAX_OVERLAP_CHARS: usize = 240;
/// Shortest overlap accepted as a duplicate; shorter coincidences are ignored.
const MIN_OVERLAP_CHARS: usize = 4;

/// Transcript text produced for one chunk, positioned on the audio timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkTranscript {
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

/// Timed sub-segments produced for one chunk, together with the chunk span.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkSegments {
    pub chunk_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Ordered segments as returned by the transcriber (absolute timeline).
    pub segments: Vec<TranscribedSegment>,
}

/// One entry of the merged timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedSegment {
    pub chunk_index: u32,
    /// Start of this (sub-)segment on the job timeline.
    pub start_ms: i64,
    /// End of this (sub-)segment on the job timeline.
    pub end_ms: i64,
    /// Text contributed by this segment after removing any overlap duplicate.
    pub text: String,
    /// Speaker label reported for this segment, when the transcriber had one.
    pub speaker: Option<String>,
}

/// Ordered, de-duplicated result of merging all chunks of a transcription run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedTranscript {
    pub segments: Vec<MergedSegment>,
}

/// Join text fragments using the transcript boundary rule: a single ASCII
/// space is inserted only when both sides touch ASCII alphanumerics; Myanmar
/// script fragments are concatenated directly.
pub fn join_text_fragments<'a, I>(fragments: I) -> String
where
    I: IntoIterator<Item = &'a str>,
{
    let mut out = String::new();
    let mut last_char: Option<char> = None;
    for fragment in fragments {
        let text = fragment.trim();
        if text.is_empty() {
            continue;
        }
        if let (Some(prev), Some(next)) = (last_char, text.chars().next())
            && prev.is_ascii_alphanumeric()
            && next.is_ascii_alphanumeric()
        {
            out.push(' ');
        }
        out.push_str(text);
        last_char = text.chars().next_back();
    }
    out
}

impl MergedTranscript {
    /// Full transcript text, joining segments in timeline order.
    ///
    /// A single space is inserted between segments only when both sides touch
    /// ASCII alphanumerics (Latin words); scriptio-continua text such as
    /// Myanmar is concatenated directly.
    pub fn text(&self) -> String {
        join_text_fragments(self.segments.iter().map(|s| s.text.as_str()))
    }

    /// Whether any segment contains text.
    pub fn is_empty(&self) -> bool {
        self.segments.iter().all(|s| s.text.trim().is_empty())
    }
}

/// Find the largest `k` such that the last `k` chars of `tail` equal the
/// first `k` chars of `next`, ignoring matches shorter than
/// [`MIN_OVERLAP_CHARS`]. Returns 0 when there is no usable overlap.
fn overlap_len(tail: &[char], next: &[char]) -> usize {
    let max_k = tail.len().min(next.len()).min(MAX_OVERLAP_CHARS);
    if max_k < MIN_OVERLAP_CHARS {
        return 0;
    }
    for k in (MIN_OVERLAP_CHARS..=max_k).rev() {
        if tail[tail.len() - k..] == next[..k] {
            return k;
        }
    }
    0
}

/// Merge chunk sub-segments into one ordered, de-duplicated timeline.
///
/// Chunks are ordered by `start_ms` (then `chunk_index`). When a chunk overlaps
/// the previous chunks in time, the longest suffix/prefix duplicate between
/// the text merged so far and the start of this chunk's text is removed once
/// and spread across the chunk's leading pieces, so every sub-segment keeps its
/// own timestamps and speaker label.
pub fn merge_chunk_segments(chunks: &[ChunkSegments]) -> MergedTranscript {
    let mut order: Vec<&ChunkSegments> = chunks.iter().collect();
    order.sort_by_key(|c| (c.start_ms, c.chunk_index));

    let mut merged_chars: Vec<char> = Vec::new();
    let mut segments = Vec::new();
    let mut timeline_end_ms: i64 = 0;

    for chunk in order {
        let chunk_text = join_text_fragments(chunk.segments.iter().map(|s| s.text.as_str()));
        let chunk_chars: Vec<char> = chunk_text.chars().collect();

        let overlaps_in_time = chunk.start_ms < timeline_end_ms;
        let duplicate = if overlaps_in_time && !merged_chars.is_empty() && !chunk_chars.is_empty() {
            let max_tail = merged_chars.len().min(MAX_OVERLAP_CHARS);
            let tail = &merged_chars[merged_chars.len() - max_tail..];
            overlap_len(tail, &chunk_chars)
        } else {
            0
        };

        // `skip` is the number of leading characters of `chunk_text` that are
        // duplicates; walking the pieces in the same order `join_text_fragments`
        // joined them (including any inserted ASCII boundary space) spends that
        // budget exactly once and leaves every piece its own timestamps.
        let mut skip = duplicate;
        // Last char of `chunk_text` so far, to mirror the boundary spaces
        // `join_text_fragments` inserted between this chunk's pieces.
        let mut chunk_last_char: Option<char> = None;
        for piece in &chunk.segments {
            let trimmed = piece.text.trim();
            let mut remainder = String::new();
            if !trimmed.is_empty() {
                let chars: Vec<char> = trimmed.chars().collect();
                if skip > 0
                    && let (Some(prev), Some(next)) = (chunk_last_char, chars.first().copied())
                    && prev.is_ascii_alphanumeric()
                    && next.is_ascii_alphanumeric()
                {
                    skip -= 1;
                }
                let duplicate_here = skip.min(chars.len());
                skip -= duplicate_here;
                if duplicate_here < chars.len() {
                    let rest: String = chars[duplicate_here..].iter().collect();
                    remainder = if duplicate_here > 0 {
                        rest.trim_start().to_string()
                    } else {
                        rest
                    };
                }
                chunk_last_char = chars.last().copied();
            }
            if !remainder.is_empty() {
                if let (Some(prev), Some(first)) =
                    (merged_chars.last().copied(), remainder.chars().next())
                    && prev.is_ascii_alphanumeric()
                    && first.is_ascii_alphanumeric()
                {
                    merged_chars.push(' ');
                }
                merged_chars.extend(remainder.chars());
            }
            // Normalize malformed backend times (negative starts or inverted
            // spans) so persisted segments always satisfy the DB constraints.
            let start_ms = piece.start_ms.max(0);
            let end_ms = piece.end_ms.max(start_ms);
            segments.push(MergedSegment {
                chunk_index: chunk.chunk_index,
                start_ms,
                end_ms,
                text: remainder,
                speaker: piece.speaker.clone(),
            });
        }
        timeline_end_ms = timeline_end_ms.max(chunk.end_ms);
    }

    MergedTranscript { segments }
}

/// Merge chunk transcripts into one ordered, de-duplicated timeline.
///
/// Each chunk is treated as one timed piece spanning the chunk, with no
/// speaker label. Chunks are ordered by `start_ms` (then `chunk_index`). When
/// a chunk overlaps the previous chunk in time, the longest suffix/prefix
/// duplicate is removed from the later chunk's text. Chunk offsets are
/// preserved on every segment.
pub fn merge_chunk_transcripts(chunks: &[ChunkTranscript]) -> MergedTranscript {
    let timed: Vec<ChunkSegments> = chunks
        .iter()
        .map(|chunk| ChunkSegments {
            chunk_index: chunk.chunk_index,
            start_ms: chunk.start_ms,
            end_ms: chunk.end_ms,
            segments: vec![TranscribedSegment {
                start_ms: chunk.start_ms,
                end_ms: chunk.end_ms,
                text: chunk.text.clone(),
                speaker: None,
            }],
        })
        .collect();
    merge_chunk_segments(&timed)
}

/// Merge persisted transcript segments, preferring `edited_text` when present.
pub fn merge_segments(segments: &[TranscriptSegment]) -> MergedTranscript {
    let chunks: Vec<ChunkTranscript> = segments
        .iter()
        .map(|segment| ChunkTranscript {
            chunk_index: segment.chunk_index,
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            text: segment.display_text().to_string(),
        })
        .collect();
    merge_chunk_transcripts(&chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_overlap_is_deduplicated_at_chunk_boundary() {
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: "the quick brown fox jumps over the lazy".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
                text: "over the lazy dog sleeps".to_string(),
            },
        ];

        let merged = merge_chunk_transcripts(&chunks);
        assert_eq!(merged.segments.len(), 2);
        assert_eq!(
            merged.segments[0].text,
            "the quick brown fox jumps over the lazy"
        );
        assert_eq!(merged.segments[1].text, "dog sleeps");
        assert_eq!(
            merged.text(),
            "the quick brown fox jumps over the lazy dog sleeps"
        );
        // offsets of each chunk are preserved
        assert_eq!(merged.segments[1].start_ms, 58_000);
        assert_eq!(merged.segments[1].end_ms, 118_000);
    }

    #[test]
    fn burmese_overlap_is_deduplicated_without_word_boundaries() {
        let first = "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆို";
        let second = "AthanScribe မှ ကြိုဆိုပါတယ်";
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: first.to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
                text: second.to_string(),
            },
        ];

        let merged = merge_chunk_transcripts(&chunks);
        assert_eq!(merged.segments[0].text, first);
        assert_eq!(merged.segments[1].text, "ပါတယ်");
        assert_eq!(
            merged.text(),
            "မင်္ဂလာပါ ကျွန်တော် AthanScribe မှ ကြိုဆိုပါတယ်"
        );

        // Pure Myanmar text with no spaces at all.
        let pure = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: "ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံတွင် နေထိုင်သည်".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
                text: "မြန်မာနိုင်ငံတွင် နေထိုင်သည်။ ပျော်ရွှင်သည်".to_string(),
            },
        ];
        let merged = merge_chunk_transcripts(&pure);
        assert_eq!(merged.segments[1].text, "။ ပျော်ရွှင်သည်");
        assert_eq!(
            merged.text(),
            "ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံတွင် နေထိုင်သည်။ ပျော်ရွှင်သည်"
        );
    }

    #[test]
    fn non_overlapping_chunks_are_not_deduplicated() {
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 10_000,
                text: "same words".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 20_000,
                end_ms: 30_000,
                text: "same words".to_string(),
            },
        ];
        let merged = merge_chunk_transcripts(&chunks);
        assert_eq!(merged.segments[0].text, "same words");
        assert_eq!(merged.segments[1].text, "same words");
        // ASCII boundaries get a space when joined.
        assert_eq!(merged.text(), "same words same words");
    }

    #[test]
    fn chunks_are_ordered_by_start_time_and_ties_by_index() {
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 2,
                start_ms: 116_000,
                end_ms: 150_000,
                text: "third".to_string(),
            },
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: "first".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
                text: "second".to_string(),
            },
        ];
        let merged = merge_chunk_transcripts(&chunks);
        let indices: Vec<u32> = merged.segments.iter().map(|s| s.chunk_index).collect();
        assert_eq!(indices, vec![0, 1, 2]);
        assert_eq!(merged.segments[0].start_ms, 0);
        assert_eq!(merged.segments[2].end_ms, 150_000);
    }

    #[test]
    fn fully_duplicated_chunk_contributes_no_extra_text() {
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: "မင်္ဂလာပါခင်ဗျာ".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 62_000,
                text: "မင်္ဂလာပါခင်ဗျာ".to_string(),
            },
        ];
        let merged = merge_chunk_transcripts(&chunks);
        assert_eq!(merged.segments[1].text, "");
        assert_eq!(merged.text(), "မင်္ဂလာပါခင်ဗျာ");
    }

    #[test]
    fn merge_segments_prefers_edited_text_and_preserves_raw() {
        let segment = |id: i64, chunk_index: u32, start_ms, end_ms, raw: &str| TranscriptSegment {
            id,
            run_id: "run".to_string(),
            chunk_id: None,
            chunk_index,
            start_ms,
            end_ms,
            raw_text: raw.to_string(),
            edited_text: None,
            speaker: None,
            created_at: 0,
            updated_at: 0,
        };
        let mut segments = vec![
            segment(1, 0, 0, 60_000, "မင်္ဂလာပါ ကျွန်"),
            segment(2, 1, 58_000, 90_000, "ကျွန်တော် AthanScribe ပါ"),
        ];
        segments[0].edited_text = Some("မင်္ဂလာပါ ကျွန်တော်".to_string());

        let merged = merge_segments(&segments);
        assert_eq!(merged.segments[0].text, "မင်္ဂလာပါ ကျွန်တော်");
        assert_eq!(merged.segments[1].text, "AthanScribe ပါ");
        assert_eq!(merged.text(), "မင်္ဂလာပါ ကျွန်တော်AthanScribe ပါ");
        // raw text of the persisted segments is untouched
        assert_eq!(segments[1].raw_text, "ကျွန်တော် AthanScribe ပါ");
    }

    #[test]
    fn short_accidental_matches_are_left_alone() {
        let chunks = vec![
            ChunkTranscript {
                chunk_index: 0,
                start_ms: 0,
                end_ms: 60_000,
                text: "abc".to_string(),
            },
            ChunkTranscript {
                chunk_index: 1,
                start_ms: 58_000,
                end_ms: 118_000,
                text: "abc def".to_string(),
            },
        ];
        let merged = merge_chunk_transcripts(&chunks);
        // "abc" is only 3 chars, below MIN_OVERLAP_CHARS, so nothing is removed.
        assert_eq!(merged.segments[1].text, "abc def");
    }

    fn piece(start_ms: i64, end_ms: i64, text: &str, speaker: Option<&str>) -> TranscribedSegment {
        TranscribedSegment {
            start_ms,
            end_ms,
            text: text.to_string(),
            speaker: speaker.map(str::to_string),
        }
    }

    #[test]
    fn subsegments_keep_their_own_timestamps_and_speakers() {
        let chunks = vec![ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 3_000,
            segments: vec![
                piece(0, 700, "မင်္ဂလာပါ", None),
                piece(700, 1_600, "ကျွန်တော် AthanScribe", Some("SPEAKER_1")),
                piece(1_600, 2_400, "မှ ကြိုဆိုပါ", Some("SPEAKER_1")),
                piece(2_400, 3_000, "   ", None),
            ],
        }];
        let merged = merge_chunk_segments(&chunks);
        assert_eq!(merged.segments.len(), 4);
        let spans: Vec<(i64, i64)> = merged
            .segments
            .iter()
            .map(|segment| (segment.start_ms, segment.end_ms))
            .collect();
        assert_eq!(
            spans,
            vec![(0, 700), (700, 1_600), (1_600, 2_400), (2_400, 3_000)]
        );
        assert_eq!(merged.segments[0].text, "မင်္ဂလာပါ");
        assert_eq!(merged.segments[1].text, "ကျွန်တော် AthanScribe");
        assert_eq!(merged.segments[1].speaker.as_deref(), Some("SPEAKER_1"));
        assert_eq!(merged.segments[2].speaker.as_deref(), Some("SPEAKER_1"));
        assert_eq!(merged.segments[3].text, "");
        assert_eq!(
            merged.text(),
            "မင်္ဂလာပါကျွန်တော် AthanScribeမှ ကြိုဆိုပါ"
        );
    }

    #[test]
    fn overlapping_chunk_subsegments_deduplicate_without_losing_timestamps_or_speakers() {
        let first = ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 1_500,
            segments: vec![
                piece(0, 700, "မင်္ဂလာပါ", None),
                piece(700, 1_500, "ကျွန်တော် AthanScribe", None),
            ],
        };
        let second = ChunkSegments {
            chunk_index: 1,
            start_ms: 1_000,
            end_ms: 2_500,
            segments: vec![
                piece(1_050, 1_800, "AthanScribe မှ ကြိုဆိုပါ", Some("SPEAKER_1")),
                piece(1_800, 2_500, "ဒုတိယအပိုင်း", Some("SPEAKER_1")),
            ],
        };
        let third = ChunkSegments {
            chunk_index: 2,
            start_ms: 2_000,
            end_ms: 3_000,
            segments: vec![piece(2_000, 3_000, "ဒုတိယအပိုင်းနောက်ဆုံး", None)],
        };

        let merged = merge_chunk_segments(&[third, first, second]);
        assert_eq!(merged.segments.len(), 5);
        let texts: Vec<&str> = merged
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect();
        assert_eq!(
            texts,
            vec![
                "မင်္ဂလာပါ",
                "ကျွန်တော် AthanScribe",
                "မှ ကြိုဆိုပါ",
                "ဒုတိယအပိုင်း",
                "နောက်ဆုံး",
            ]
        );
        // Sub-segments keep their own timestamps after deduplication.
        assert_eq!(
            (merged.segments[2].start_ms, merged.segments[2].end_ms),
            (1_050, 1_800)
        );
        assert_eq!(
            (merged.segments[4].start_ms, merged.segments[4].end_ms),
            (2_000, 3_000)
        );
        assert_eq!(merged.segments[2].speaker.as_deref(), Some("SPEAKER_1"));
        assert!(merged.segments[4].speaker.is_none());
        assert_eq!(
            merged.text(),
            "မင်္ဂလာပါကျွန်တော် AthanScribeမှ ကြိုဆိုပါဒုတိယအပိုင်းနောက်ဆုံး"
        );
    }

    #[test]
    fn duplicate_spanning_pieces_is_removed_once() {
        let first = ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 2_000,
            segments: vec![piece(0, 2_000, "အစ မင်္ဂလာပါခင်ဗျာ", None)],
        };
        let second = ChunkSegments {
            chunk_index: 1,
            start_ms: 1_000,
            end_ms: 3_000,
            segments: vec![
                piece(1_000, 1_800, "မင်္ဂလာပါ", Some("SPEAKER_2")),
                piece(1_800, 3_000, "ခင်ဗျာ နောက်ဆုံး", Some("SPEAKER_2")),
            ],
        };
        let merged = merge_chunk_segments(&[first, second]);
        assert_eq!(merged.segments.len(), 3);
        assert_eq!(merged.segments[1].text, "");
        assert_eq!(merged.segments[1].start_ms, 1_000);
        assert_eq!(merged.segments[1].speaker.as_deref(), Some("SPEAKER_2"));
        assert_eq!(merged.segments[2].text, "နောက်ဆုံး");
        assert_eq!(merged.segments[2].start_ms, 1_800);
        assert_eq!(merged.segments[2].speaker.as_deref(), Some("SPEAKER_2"));
        assert_eq!(merged.text(), "အစ မင်္ဂလာပါခင်ဗျာနောက်ဆုံး");
    }

    #[test]
    fn ascii_pieces_join_with_single_spaces_across_chunks() {
        let first = ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 10_000,
            segments: vec![
                piece(0, 4_000, "hello world", Some("Speaker 1")),
                piece(4_000, 10_000, "foo bar", None),
            ],
        };
        let second = ChunkSegments {
            chunk_index: 1,
            start_ms: 8_000,
            end_ms: 16_000,
            segments: vec![piece(8_000, 16_000, "foo bar baz qux", None)],
        };
        let merged = merge_chunk_segments(&[first, second]);
        assert_eq!(merged.text(), "hello world foo bar baz qux");
        assert_eq!(merged.segments[2].text, "baz qux");
        assert_eq!(merged.segments[0].speaker.as_deref(), Some("Speaker 1"));
        assert_eq!(merged.segments[2].start_ms, 8_000);
    }

    #[test]
    fn duplicate_spanning_an_ascii_boundary_space_is_spent_once() {
        let first = ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 10_000,
            segments: vec![piece(0, 10_000, "say hello world", None)],
        };
        let second = ChunkSegments {
            chunk_index: 1,
            start_ms: 8_000,
            end_ms: 20_000,
            segments: vec![
                piece(8_000, 9_000, "hello", Some("SPEAKER_2")),
                piece(9_000, 20_000, "world foo bar", Some("SPEAKER_2")),
            ],
        };
        let merged = merge_chunk_segments(&[first, second]);
        assert_eq!(merged.segments.len(), 3);
        // "hello world" (11 chars) duplicates the tail across the inserted
        // separator between the two pieces; the first piece is fully spent and
        // the separator counts toward the duplicate.
        assert_eq!(merged.segments[1].text, "");
        assert_eq!(merged.segments[2].text, "foo bar");
        assert_eq!(merged.segments[2].speaker.as_deref(), Some("SPEAKER_2"));
        assert_eq!(
            (merged.segments[2].start_ms, merged.segments[2].end_ms),
            (9_000, 20_000)
        );
        assert_eq!(merged.text(), "say hello world foo bar");
    }

    #[test]
    fn malformed_piece_timestamps_are_normalized() {
        let chunks = vec![ChunkSegments {
            chunk_index: 0,
            start_ms: 0,
            end_ms: 3_000,
            segments: vec![
                piece(-120, 500, "first", None),
                piece(1_500, 900, "second", None),
                piece(2_000, 3_000, "third", None),
            ],
        }];
        let merged = merge_chunk_segments(&chunks);
        let spans: Vec<(i64, i64)> = merged
            .segments
            .iter()
            .map(|segment| (segment.start_ms, segment.end_ms))
            .collect();
        assert_eq!(spans, vec![(0, 500), (1_500, 1_500), (2_000, 3_000)]);
        assert_eq!(merged.segments[0].text, "first");
        assert_eq!(merged.segments[1].text, "second");
    }
}
