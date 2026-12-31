import { useEffect, useMemo, useRef, useState } from "react";

import { api, basename, errorMessage, formatDateTime, formatTimestamp, statusLabel } from "../api";
import {
  basePreviewText,
  convertPreviewMap,
  previewConversionKey,
} from "../previewConversion";
import type { Theme } from "../theme";
import type { Encoding, JobTranscript, TranscriptSegment } from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";
import type { ToastData } from "./Toast";

interface Props {
  transcript: JobTranscript;
  modelLabel: string;
  theme: Theme;
  onToggleTheme: () => void;
  onSegmentUpdated: (segment: TranscriptSegment) => void;
  notify: (kind: ToastData["kind"], message: string) => void;
  onOpenExport: () => void;
  onNewJob: () => void;
}

type Notify = (kind: ToastData["kind"], message: string) => void;

function SegmentRow({
  segment,
  viewedText,
  encoding,
  showRaw,
  onUpdated,
  notify,
  onSaved,
}: {
  segment: TranscriptSegment;
  viewedText: string;
  encoding: Encoding;
  showRaw: boolean;
  onUpdated: (segment: TranscriptSegment) => void;
  notify: Notify;
  onSaved: (message: string) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(segment.edited_text ?? segment.raw_text);
  const [speakerDraft, setSpeakerDraft] = useState(segment.speaker ?? "");
  const [editingSpeaker, setEditingSpeaker] = useState(false);
  const [saving, setSaving] = useState(false);
  const speakerInputRef = useRef<HTMLInputElement>(null);
  const skipSpeakerSaveRef = useRef(false);

  useEffect(() => {
    setDraft(segment.edited_text ?? segment.raw_text);
  }, [segment.edited_text, segment.raw_text]);

  useEffect(() => {
    setSpeakerDraft(segment.speaker ?? "");
  }, [segment.speaker]);

  useEffect(() => {
    if (editingSpeaker) {
      speakerInputRef.current?.focus();
      speakerInputRef.current?.select();
    }
  }, [editingSpeaker]);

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
      onSaved(`Segment #${indexLabel} saved`);
      notify("success", `Segment #${indexLabel} saved`);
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
      onSaved(`Segment #${indexLabel} reset to raw text`);
      notify("success", `Segment #${indexLabel} reset to raw text`);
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
    if (skipSpeakerSaveRef.current) {
      skipSpeakerSaveRef.current = false;
      setEditingSpeaker(false);
      return;
    }
    const next = speakerDraft.trim();
    const normalized = next === "" ? null : next;
    setEditingSpeaker(false);
    if (normalized === segment.speaker) return;
    try {
      const updated = await api.updateSegmentSpeaker(segment.id, normalized);
      onUpdated(updated);
      notify("success", `Speaker updated for segment #${indexLabel}`);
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
    <article
      className={`segment${editing ? " is-editing" : ""}`}
      aria-label={editing ? `Editing segment ${indexLabel}` : undefined}
    >
      <div className="segment-head">
        <div className="segment-meta">
          <span className="mono-sm mono-muted">#{indexLabel}</span>
          <button
            type="button"
            className="timestamp-button mono-sm mono-muted"
            onClick={() => void copyTimestamp()}
            title="Click to copy timestamp"
          >
            {formatTimestamp(segment.start_ms)}
          </button>
          <span className="mono-sm mono-muted">→ {formatTimestamp(segment.end_ms)}</span>

          {editingSpeaker ? (
            <input
              ref={speakerInputRef}
              type="text"
              className="speaker-input"
              aria-label={`Speaker for segment ${indexLabel}`}
              value={speakerDraft}
              placeholder="Speaker"
              onChange={(event) => setSpeakerDraft(event.target.value)}
              onBlur={() => void saveSpeaker()}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.currentTarget.blur();
                } else if (event.key === "Escape") {
                  skipSpeakerSaveRef.current = true;
                  setSpeakerDraft(segment.speaker ?? "");
                  setEditingSpeaker(false);
                }
              }}
            />
          ) : segment.speaker ? (
            <button
              type="button"
              className="speaker-label label-md"
              onClick={() => setEditingSpeaker(true)}
              title="Edit speaker label"
            >
              {segment.speaker}
            </button>
          ) : (
            <button
              type="button"
              className="speaker-add label-md"
              onClick={() => setEditingSpeaker(true)}
              title="Add a speaker label"
            >
              Add speaker
            </button>
          )}

          {editing ? (
            dirty && (
              <span className="badge badge-accent">
                <span className="badge-dot" aria-hidden="true" />
                <span className="label-sm">Unsaved changes</span>
              </span>
            )
          ) : hasEdit ? (
            <span className="badge badge-warning">
              <Icon name="edit" size={13} />
              <span className="label-sm">Edited</span>
            </span>
          ) : (
            <span className="badge badge-status">
              <span className="label-sm">Original</span>
            </span>
          )}
          {encoding === "zawgyi" && (
            <span className="badge badge-status">
              <span className="label-sm">Zawgyi preview</span>
            </span>
          )}
          {showRaw && (
            <span className="badge badge-status">
              <span className="label-sm">Raw output</span>
            </span>
          )}
        </div>

        {editing ? (
          <span className="body-sm muted">Editing segment</span>
        ) : (
          canEdit && (
            <button
              type="button"
              className="btn btn-tertiary btn-tertiary-sm"
              onClick={() => setEditing(true)}
              aria-label={`Edit segment ${indexLabel}`}
            >
              <Icon name="edit" size={15} />
              <span>Edit</span>
            </button>
          )
        )}
      </div>

      {editing ? (
        <>
          <label className="sr-only" htmlFor={`segment-edit-${segment.id}`}>
            Transcript text for segment {indexLabel}
          </label>
          <textarea
            id={`segment-edit-${segment.id}`}
            className="segment-textarea transcript-body"
            value={draft}
            rows={Math.min(8, Math.max(3, Math.ceil(draft.length / 68)))}
            onChange={(event) => setDraft(event.target.value)}
            spellCheck={false}
            lang="my"
            autoFocus
          />
          <div className="segment-edit-actions">
            <button
              type="button"
              className="btn btn-tertiary"
              onClick={() => void resetToRaw()}
              disabled={saving || !hasEdit}
              title={hasEdit ? "Discard the edited text" : "No edits to reset"}
            >
              <Icon name="restart_alt" size={16} />
              <span>Reset to raw</span>
            </button>
            <div className="row-tight">
              <button
                type="button"
                className="btn btn-tertiary"
                onClick={cancelEdit}
                disabled={saving}
              >
                <span>Cancel</span>
              </button>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                onClick={() => void saveText()}
                disabled={!dirty || saving}
              >
                <Icon name="save" size={16} />
                <span>{saving ? "Saving…" : "Save"}</span>
              </button>
            </div>
          </div>
        </>
      ) : (
        <>
          <p className="transcript-body transcript-text" lang="my">
            {viewedText || "-"}
          </p>
          {showRaw && (
            <p className="body-sm muted">
              Viewing untouched raw model output (read-only). Turn off “Show raw output” to edit.
            </p>
          )}
          {encoding === "zawgyi" && (
            <p className="body-sm muted">
              Zawgyi preview is read-only. Switch back to Unicode to edit this segment.
            </p>
          )}
        </>
      )}
    </article>
  );
}

function StatusBadge({ status }: { status: JobTranscript["job"]["status"] }) {
  if (status === "completed") {
    return (
      <span className="badge badge-success" role="status">
        <Icon name="check_circle" size={14} />
        <span className="label-sm">Completed</span>
      </span>
    );
  }
  if (status === "failed") {
    return (
      <span className="badge badge-error" role="status">
        <Icon name="error" size={14} />
        <span className="label-sm">Failed</span>
      </span>
    );
  }
  return (
    <span className="badge badge-status" role="status">
      <span className="label-sm">{statusLabel(status)}</span>
    </span>
  );
}

export default function TranscriptEditor({
  transcript,
  modelLabel,
  theme,
  onToggleTheme,
  onSegmentUpdated,
  notify,
  onOpenExport,
  onNewJob,
}: Props) {
  const [encoding, setEncoding] = useState<Encoding>("unicode");
  const [showRaw, setShowRaw] = useState(false);
  const [zawgyiText, setZawgyiText] = useState<Record<number, string>>({});
  const [savedLabel, setSavedLabel] = useState<string | null>(null);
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

  useEffect(() => {
    if (!savedLabel) return;
    const timer = window.setTimeout(() => setSavedLabel(null), 5000);
    return () => window.clearTimeout(timer);
  }, [savedLabel]);

  const runId = transcript.run_id;
  const activeRun = transcript.runs.find((run) => run.id === runId);
  const runTime = formatDateTime(activeRun?.created_at ?? transcript.job.created_at);
  const editedCount = segments.filter((segment) => segment.edited_text !== null).length;

  return (
    <>
      <ContextHeader
        title={basename(transcript.job.source_path)}
        badge={<StatusBadge status={transcript.job.status} />}
        theme={theme}
        onToggleTheme={onToggleTheme}
      >
        <button type="button" className="btn btn-secondary btn-sm" onClick={onNewJob}>
          <Icon name="add" size={16} />
          <span>New job</span>
        </button>
      </ContextHeader>

      <main className="editor">
        <section aria-label="Job context" className="editor-context">
          <div className="editor-context-inner">
            <dl className="context-list">
              <div className="context-pair">
                <dt className="label-md muted">Model:</dt>
                <dd className="body-sm strong">{modelLabel}</dd>
              </div>
              <div className="context-pair">
                <dt className="label-md muted">Run:</dt>
                <dd className="mono-sm mono-muted-strong">{runTime}</dd>
              </div>
              <div className="context-pair">
                <dt className="label-md muted">Segments:</dt>
                <dd className="mono-sm mono-muted-strong">{segments.length}</dd>
              </div>
              <div className="context-pair">
                <dt className="label-md muted">Edited:</dt>
                <dd
                  className={`mono-sm ${editedCount > 0 ? "warning-ink" : "mono-muted-strong"}`}
                >
                  {editedCount} modified
                </dd>
              </div>
            </dl>
            <span className="body-sm muted">Raw output preserved separately</span>
          </div>
        </section>

        <section aria-label="Transcript toolbar" className="editor-toolbar">
          <div className="editor-toolbar-left">
            <div className="row-tight">
              <span className="label-md muted">Script display</span>
              <div className="segmented" role="group" aria-label="Script encoding display">
                <button
                  type="button"
                  className={encoding === "unicode" ? "is-active" : ""}
                  aria-pressed={encoding === "unicode"}
                  onClick={() => setEncoding("unicode")}
                >
                  <span className="label-md">Unicode</span>
                </button>
                <button
                  type="button"
                  className={encoding === "zawgyi" ? "is-active" : ""}
                  aria-pressed={encoding === "zawgyi"}
                  onClick={() => setEncoding("zawgyi")}
                >
                  <span className="label-md">Zawgyi</span>
                </button>
              </div>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={showRaw}
                onChange={(event) => setShowRaw(event.target.checked)}
              />
              <span className="label-md">Show raw output</span>
            </label>
          </div>

          <div className="editor-toolbar-right">
            {savedLabel && (
              <span className="saved-note body-sm" role="status">
                <Icon name="check" size={15} />
                <span>{savedLabel}</span>
              </span>
            )}
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={onOpenExport}
              disabled={!runId || segments.length === 0}
              title={
                !runId || segments.length === 0
                  ? "Segments appear after a transcription run completes."
                  : undefined
              }
            >
              <Icon name="download" size={16} />
              <span>Export</span>
            </button>
          </div>
        </section>

        <section aria-label="Transcript segments" className="editor-segments">
          {!runId || segments.length === 0 ? (
            <div className="empty-card">
              <span className="empty-card-icon">
                <Icon name="fileAudio" size={22} />
              </span>
              <h3 className="title-md">No transcript segments yet</h3>
              <p className="body-sm muted">
                Segments appear here after a transcription run completes its chunk merging and
                persistence stage.
              </p>
            </div>
          ) : (
            <div className="segment-list">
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
                    onSaved={setSavedLabel}
                  />
                );
              })}
            </div>
          )}
        </section>
      </main>
    </>
  );
}
