/**
 * Helpers for the read-only Zawgyi preview in the transcript editor.
 *
 * Stored text always stays canonical Myanmar Unicode. The preview converts the
 * displayed base texts in one bulk call and keys the result by segment id, so
 * speaker-only edits reuse the existing conversion map.
 */

export interface PreviewSegmentText {
  id: number;
  raw_text: string;
  edited_text: string | null;
}

/** Base text shown for a segment: untouched raw output or the user's edit. */
export function basePreviewText(segment: PreviewSegmentText, showRaw: boolean): string {
  return showRaw ? segment.raw_text : segment.edited_text ?? segment.raw_text;
}

/**
 * Stable key for the conversion map: changes only when the segment ids or
 * their displayed base texts change, so a speaker-only update keeps the key
 * and the preview is not reconverted.
 */
export function previewConversionKey(
  segments: ReadonlyArray<PreviewSegmentText>,
  showRaw: boolean,
): string {
  return segments
    .map((segment) => `${segment.id}\u0001${basePreviewText(segment, showRaw)}`)
    .join("\u0000");
}

/**
 * Map bulk-converted texts back by segment id. A length mismatch (unexpected
 * backend reply) yields an empty map so callers fall back to the base text.
 */
export function mapConvertedTexts(
  ids: ReadonlyArray<number>,
  converted: ReadonlyArray<string>,
): Record<number, string> {
  if (ids.length !== converted.length) return {};
  const map: Record<number, string> = {};
  ids.forEach((id, index) => {
    map[id] = converted[index];
  });
  return map;
}
