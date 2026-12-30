import { useEffect, useMemo, useState } from "react";

import { api, basename, errorMessage, formatTimestamp } from "../api";
import {
  basePreviewText,
  convertPreviewMap,
  previewConversionKey,
} from "../previewConversion";
import type { Encoding, JobTranscript, TranscriptSegment } from "../types";
import Icon from "./Icon";
import type { ToastData } from "./Toast";

interface Props {
  transcript: JobTranscript;
  onSegmentUpdated: (segment: TranscriptSegment) => void;
  notify: (kind: ToastData["kind"], message: string) => void;
  onOpenExport: () => void;
}

type Notify = (kind: ToastData["kind"], message: string) => void;

function SegmentRow({
  segment,
  viewedText,
  encoding,
  showRaw,
  onUpdated,
  notify,
}: {
  segment: TranscriptSegment;
  viewedText: string;
  encoding: Encoding;
  showRaw: boolean;
  onUpdated: (segment: TranscriptSegment) => void;
  notify: Notify;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(segment.edited_text ?? segment.raw_text);
  const [speakerDraft, setSpeakerDraft] = useState(segment.speaker ?? "");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setDraft(segment.edited_text ?? segment.raw_text);
  }, [segment.edited_text, segment.raw_text]);

  useEffect(() => {
    setSpeakerDraft(segment.speaker ?? "");
  }, [segment.speaker]);

  const canEdit = encoding === "unicode" && !showRaw;
  const dirty = draft !== (segment.edited_text ?? segment.raw_text);
  const hasEdit = segment.edited_text !== null;
  const indexLabel = String(segment.chunk_index + 1).padStart(3, "0");

  const saveText = async () => {
    setSaving(true);
    try {
      const nextEdited = draft === segment.raw_text ? null : draft;
      const updated = await api.updateSegmentText(segment.id, nextEdited);
      onUpdated(updated);
      setEditing(false);
      notify("success", `Segment ${indexLabel} saved`);
    } catch (error) {
      notify("error", `Could not save segment: ${errorMessage(error)}`);
    } finally {
      setSaving(false);
    }
  };

  const resetToRaw = async () => {
    setSaving(true);
    try {
      const updated = await api.updateSegmentText(segment.id, null);
      onUpdated(updated);
      setDraft(updated.raw_text);
      setEditing(false);
      notify("success", `Segment ${indexLabel} reset to raw text`);
    } catch (error) {
      notify("error", `Could not reset segment: ${errorMessage(error)}`);
    } finally {
      setSaving(false);
    }
  };

  const cancelEdit = () => {
    setDraft(segment.edited_text ?? segment.raw_text);
    setEditing(false);
  };

  const saveSpeaker = async () => {
    const next = speakerDraft.trim();
    const normalized = next === "" ? null : next;
    if (normalized === segment.speaker) return;
    try {
      const updated = await api.updateSegmentSpeaker(segment.id, normalized);
      onUpdated(updated);
      notify("success", `Speaker updated for segment ${indexLabel}`);
    } catch (error) {
      notify("error", `Could not save speaker: ${errorMessage(error)}`);
    }
  };

  const copyTimestamp = async () => {
    const stamp = formatTimestamp(segment.start_ms);
    try {
      await navigator.clipboard.writeText(stamp);
      notify("info", `Copied ${stamp}`);
    } catch {
      notify("info", `Timestamp: ${stamp}`);
    }
  };

  return (
    <li className={`segment-card ${hasEdit ? "has-edit" : ""} ${editing ? "is-editing" : ""}`}>
      <div className="segment-meta">
        <span className="mono seg-index">#{indexLabel}</span>
        <button
          type="button"
          className="timestamp-chip mono"
          onClick={copyTimestamp}
          title="Click to copy timestamp"
        >
          <span>{formatTimestamp(segment.start_ms)}</span>
          <Icon name="copy" size={12} />
        </button>
        <span className="mono seg-arrow">→ {formatTimestamp(segment.end_ms)}</span>
        {hasEdit && !editing && <span className="pill badge-edited">Edited</span>}
        {editing && <span className="pill badge-editing">Editing</span>}
        {encoding === "zawgyi" && <span className="pill badge-warn">Zawgyi preview</span>}
        {showRaw && <span className="pill badge-neutral">Raw output</span>}

        <div className="segment-meta-right">
          {canEdit && !editing && (
            <button
              type="button"
              className="icon-btn"
              onClick={() => setEditing(true)}
              title="Edit segment text"
              aria-label={`Edit segment ${indexLabel}`}
            >
              <Icon name="edit" size={15} />
            </button>
          )}
          <label className="speaker-field">
            <span className="speaker-label">Speaker</span>
            <input
              type="text"
              value={speakerDraft}
              placeholder="Unassigned"
              onChange={(event) => setSpeakerDraft(event.target.value)}
              onBlur={() => void saveSpeaker()}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.currentTarget.blur();
                }
              }}
            />
          </label>
        </div>
      </div>

      {editing ? (
        <div className="segment-edit">
          <label className="field-label" htmlFor={`segment-edit-${segment.id}`}>
            Segment text
          </label>
          <textarea
            id={`segment-edit-${segment.id}`}
            className="segment-textarea burmese"
            value={draft}
            rows={Math.min(8, Math.max(3, Math.ceil(draft.length / 68)))}
            onChange={(event) => setDraft(event.target.value)}
            spellCheck={false}
            autoFocus
          />
          <div className="segment-actions">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => void saveText()}
              disabled={!dirty || saving}
            >
              <Icon name="save" size={14} />
              {saving ? "Saving…" : "Save"}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => void resetToRaw()}
              disabled={saving || !hasEdit}
              title={hasEdit ? "Discard the edited text" : "No edits to reset"}
            >
              <Icon name="rotateCcw" size={14} />
              Reset to raw
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => setDraft(segment.raw_text)}
              disabled={draft === segment.raw_text || saving}
            >
              <Icon name="copy" size={14} />
              Copy raw into editor
            </button>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={cancelEdit}
              disabled={saving}
            >
              Cancel
            </button>
            <span className="segment-note">Raw model output preserved separately</span>
          </div>
        </div>
      ) : (
        <>
          {canEdit ? (
            <button
              type="button"
              className="segment-text segment-edit-trigger burmese"
              lang="my"
              onClick={() => setEditing(true)}
              title="Edit segment text"
            >
              {viewedText || "-"}
            </button>
          ) : (
            <p className="segment-text burmese" lang="my">
              {viewedText || "-"}
            </p>
          )}
          {showRaw && (
            <p className="segment-footnote">
              Viewing untouched raw model output (read-only). Turn off “View raw text” to edit.
            </p>
          )}
          {encoding === "zawgyi" && (
            <p className="segment-footnote">
              Zawgyi preview is read-only. Switch back to Unicode to edit this segment.
            </p>
          )}
        </>
      )}
    </li>
  );
}

export default function TranscriptEditor({
  transcript,
  onSegmentUpdated,
  notify,
  onOpenExport,
}: Props) {
  const [encoding, setEncoding] = useState<Encoding>("unicode");
  const [showRaw, setShowRaw] = useState(false);
  const [zawgyiText, setZawgyiText] = useState<Record<number, string>>({});
  const segments = transcript.segments;
  // Stable key of the displayed base texts; a speaker-only edit leaves it
  // unchanged so the Zawgyi preview is not reconverted for nothing.
  const conversionKey = previewConversionKey(segments, showRaw);
  const conversionItems = useMemo(
    () =>
      segments.map((segment) => ({
        id: segment.id,
        text: basePreviewText(segment, showRaw),
      })),
    // `conversionKey` captures `segments` and `showRaw` as far as the preview
    // cares; speaker-only updates keep the previous items and map.
    [conversionKey],
  );

  useEffect(() => {
    let cancelled = false;
    if (encoding !== "zawgyi") {
      setZawgyiText({});
      return;
    }
    const run = async () => {
      const converted = await convertPreviewMap(
        conversionItems.map((item) => item.id),
        conversionItems.map((item) => item.text),
        (texts) => api.convertMyanmarTexts(texts, "zawgyi"),
      );
      if (!cancelled) {
        setZawgyiText(converted);
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [encoding, conversionItems]);

  const runId = transcript.run_id;
  const activeRun = transcript.runs.find((run) => run.id === runId);
  const modelLabel = activeRun?.model_id ?? "MockTranscriber";

  return (
    <>
      <header className="workspace-head">
        <div className="workspace-title-row">
          <h1>{basename(transcript.job.source_path)}</h1>
          <span className="pill pill-neutral">
            {segments.length} segment{segments.length === 1 ? "" : "s"}
          </span>
        </div>
        <p className="workspace-sub">
          Run: <span className="mono">{runId ? runId.slice(0, 12) : "-"}</span>
          {" · "}Model: <span className="mono">{modelLabel}</span>
        </p>
      </header>

      <div className="transcript-toolbar">
        <div className="segmented" role="group" aria-label="Display script">
          <button
            type="button"
            className={encoding === "unicode" ? "active" : ""}
            aria-pressed={encoding === "unicode"}
            onClick={() => setEncoding("unicode")}
          >
            Unicode
          </button>
          <button
            type="button"
            className={encoding === "zawgyi" ? "active" : ""}
            aria-pressed={encoding === "zawgyi"}
            onClick={() => setEncoding("zawgyi")}
          >
            Zawgyi
          </button>
        </div>

        <label className="toggle-pill">
          <input
            type="checkbox"
            checked={showRaw}
            onChange={(event) => setShowRaw(event.target.checked)}
          />
          <span className="toggle-pill-box" aria-hidden="true" />
          <span>View raw text</span>
        </label>

        <button
          type="button"
          className="btn btn-primary"
          onClick={onOpenExport}
          disabled={!runId || segments.length === 0}
        >
          <Icon name="upload" size={15} />
          Export…
        </button>
      </div>

      {!runId || segments.length === 0 ? (
        <div className="empty-card">
          <span className="empty-icon">
            <Icon name="fileAudio" size={22} />
          </span>
          <h3>No transcript segments yet</h3>
          <p>
            Segments appear here after a transcription run completes its chunk merging and
            persistence stage.
          </p>
        </div>
      ) : (
        <ul className="segment-list">
          {segments.map((segment) => {
            const base = basePreviewText(segment, showRaw);
            const viewedText = encoding === "zawgyi" ? (zawgyiText[segment.id] ?? base) : base;
            return (
              <SegmentRow
                key={segment.id}
                segment={segment}
                viewedText={viewedText}
                encoding={encoding}
                showRaw={showRaw}
                onUpdated={onSegmentUpdated}
                notify={notify}
              />
            );
          })}
        </ul>
      )}
    </>
  );
}
