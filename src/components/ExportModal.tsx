import { useState } from "react";

import { api, errorMessage } from "../api";
import { hasExportFilename, normalizeExportPath } from "../exportPath";
import {
  defaultExportOptions,
  type Encoding,
  type ExportFormat,
  type ExportOptions,
} from "../types";
import Icon from "./Icon";
import ModalDialog from "./ModalDialog";
import type { ToastData } from "./Toast";

interface Props {
  jobId: string;
  runId: string;
  segmentCount: number;
  editedCount: number;
  fileName: string;
  onClose: () => void;
  onExported: (path: string) => void;
  notify: (kind: ToastData["kind"], message: string) => void;
}

const FORMATS: { value: ExportFormat; label: string }[] = [
  { value: "srt", label: "SRT" },
  { value: "txt", label: "TXT" },
  { value: "json", label: "JSON" },
  { value: "docx", label: "DOCX" },
];

const FORMAT_NOTES: Record<ExportFormat, { title: string; detail: string }> = {
  srt: {
    title: "SRT subtitle options",
    detail: "Uses standard SubRip UTF-8 timing (HH:MM:SS,mmm) per segment.",
  },
  txt: {
    title: "TXT text options",
    detail: "Writes one segment per line using the encoding and content options above.",
  },
  json: {
    title: "JSON export options",
    detail: "Includes every segment with timing, speaker, raw output and edited text.",
  },
  docx: {
    title: "DOCX document options",
    detail: "Uses Noto Sans Myanmar in Word with the script and content options above.",
  },
};

// Limit repeat confirmation dialogs when an OS picker returns mismatched names.
const MAX_CONFIRM_ATTEMPTS = 3;

export default function ExportModal({
  jobId,
  runId,
  segmentCount,
  editedCount,
  fileName,
  onClose,
  onExported,
  notify,
}: Props) {
  const [format, setFormat] = useState<ExportFormat>("srt");
  const [encoding, setEncoding] = useState<Encoding>("unicode");
  const [useEdited, setUseEdited] = useState(true);
  const [cleanup, setCleanup] = useState(true);
  const [includeMetadata, setIncludeMetadata] = useState(true);
  const [includeTimestamps, setIncludeTimestamps] = useState(true);
  const [includeSpeakers, setIncludeSpeakers] = useState(true);
  const [path, setPath] = useState("");
  // The displayed proposal may change with the format; only a path returned
  // exactly by the save panel has been confirmed for overwriting.
  const [confirmedPath, setConfirmedPath] = useState("");
  const [busy, setBusy] = useState(false);
  const [choosingPath, setChoosingPath] = useState(false);

  const locked = busy || choosingPath;
  const note = FORMAT_NOTES[format];

  const choosePath = async () => {
    if (locked) return;
    setChoosingPath(true);
    try {
      const defaultPath = path.trim()
        ? normalizeExportPath(path.trim(), format)
        : `transcript.${format}`;
      const picked = await api.pickSavePath(defaultPath, format);
      if (picked) {
        setPath(picked);
        setConfirmedPath(picked);
      } else {
        notify("info", "Export cancelled");
      }
    } catch (error) {
      notify("error", `Could not open save dialog: ${errorMessage(error)}`);
    } finally {
      setChoosingPath(false);
    }
  };

  const handleExport = async () => {
    if (locked) return;
    const chosen = path.trim();
    if (!chosen) {
      notify("error", "Choose a destination file first.");
      return;
    }
    const options: ExportOptions = {
      ...defaultExportOptions(),
      encoding,
      use_edited_text: useEdited,
      cleanup_text: cleanup,
      include_metadata: includeMetadata,
      include_timestamps: includeTimestamps,
      include_speakers: includeSpeakers,
    };
    try {
      let finalPath = normalizeExportPath(chosen, format);
      let confirmed = confirmedPath;
      let attempts = 0;
      // A format change or normalization (including trimming) may propose a
      // different file. Ask the save panel again before writing to that file.
      while (finalPath !== confirmed || !hasExportFilename(finalPath)) {
        setChoosingPath(true);
        setPath(finalPath);
        const picked = await api.pickSavePath(finalPath, format);
        if (!picked) {
          notify("info", "Export cancelled");
          return;
        }
        confirmed = picked;
        setConfirmedPath(picked);
        finalPath = normalizeExportPath(picked.trim(), format);
        setPath(finalPath);
        if (finalPath === confirmed && hasExportFilename(finalPath)) break;

        attempts++;
        notify("error", `Choose a destination ending in .${format}.`);
        if (attempts >= MAX_CONFIRM_ATTEMPTS) return;
      }
      setChoosingPath(false);
      setBusy(true);
      const written = await api.exportTranscript(jobId, runId, format, options, finalPath);
      onExported(written);
      onClose();
    } catch (error) {
      notify("error", `Export failed: ${errorMessage(error)}`);
    } finally {
      setChoosingPath(false);
      setBusy(false);
    }
  };

  return (
    <ModalDialog
      className="modal-medium"
      labelledBy="export-dialog-title"
      onEscape={onClose}
      escapeEnabled={!locked}
    >
      <header className="modal-head">
        <div className="modal-head-copy">
          <h2 id="export-dialog-title" className="modal-title">
            Export transcript
          </h2>
          <p className="modal-sub">
            {fileName} · {segmentCount} segment{segmentCount === 1 ? "" : "s"}
          </p>
        </div>
        <button
          type="button"
          className="icon-button"
          onClick={onClose}
          disabled={locked}
          aria-label="Close dialog"
        >
          <Icon name="close" size={18} />
        </button>
      </header>

      <div className="modal-body">
        <div className="stack-xs">
          <span className="label-md">Output format</span>
          <div className="format-grid" role="radiogroup" aria-label="Export format">
            {FORMATS.map((item) => (
              <label
                key={item.value}
                className={`format-option${format === item.value ? " is-active" : ""}`}
              >
                <input
                  type="radio"
                  name="export-format"
                  className="sr-only"
                  checked={format === item.value}
                  disabled={locked}
                  onChange={() => {
                    // Keep the chosen directory and propose a matching filename.
                    if (item.value !== format) {
                      setPath((previous) => normalizeExportPath(previous.trim(), item.value));
                    }
                    setFormat(item.value);
                  }}
                />
                <span className="label-md">{item.label}</span>
              </label>
            ))}
          </div>
        </div>

        <div className="form-grid-2">
          <div className="stack-xs">
            <span className="label-md">Myanmar encoding</span>
            <div className="segmented segmented-block" role="group" aria-label="Myanmar encoding">
              <button
                type="button"
                className={encoding === "unicode" ? "is-active" : ""}
                aria-pressed={encoding === "unicode"}
                disabled={locked}
                onClick={() => setEncoding("unicode")}
              >
                <span className="label-md">Unicode</span>
              </button>
              <button
                type="button"
                className={encoding === "zawgyi" ? "is-active" : ""}
                aria-pressed={encoding === "zawgyi"}
                disabled={locked}
                onClick={() => setEncoding("zawgyi")}
              >
                <span className="label-md">Zawgyi</span>
              </button>
            </div>
          </div>

          <div className="stack-xs">
            <span className="label-md">Transcript source</span>
            <div className="segmented segmented-block" role="group" aria-label="Transcript source">
              <button
                type="button"
                className={useEdited ? "is-active" : ""}
                aria-pressed={useEdited}
                disabled={locked}
                onClick={() => setUseEdited(true)}
              >
                <span className="label-md">Edited ({editedCount})</span>
              </button>
              <button
                type="button"
                className={!useEdited ? "is-active" : ""}
                aria-pressed={!useEdited}
                disabled={locked}
                onClick={() => setUseEdited(false)}
              >
                <span className="label-md">Raw output</span>
              </button>
            </div>
          </div>
        </div>

        <div className="stack-sm">
          <span className="label-md">Included content</span>
          <div className="checkbox-grid">
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={includeTimestamps}
                disabled={locked}
                onChange={(event) => setIncludeTimestamps(event.target.checked)}
              />
              <span className="body-md">Timestamps</span>
            </label>
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={includeSpeakers}
                disabled={locked}
                onChange={(event) => setIncludeSpeakers(event.target.checked)}
              />
              <span className="body-md">Speaker labels</span>
            </label>
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={includeMetadata}
                disabled={locked}
                onChange={(event) => setIncludeMetadata(event.target.checked)}
              />
              <span className="body-md">Metadata header</span>
            </label>
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={cleanup}
                disabled={locked}
                onChange={(event) => setCleanup(event.target.checked)}
              />
              <span className="body-md">Clean text (strip tags)</span>
            </label>
          </div>
        </div>

        <div className="detail-box">
          <span className="label-sm muted">{note.title}</span>
          <p className="body-sm muted">{note.detail}</p>
        </div>

        <div className="stack-xs">
          <label className="label-md" htmlFor="export-destination">
            Destination path
          </label>
          <div className="input-row">
            <input
              id="export-destination"
              type="text"
              className="field-input mono-sm mono"
              value={path}
              disabled={locked}
              readOnly
              placeholder="Choose a destination file…"
            />
            <button
              type="button"
              className="btn btn-secondary input-row-btn"
              onClick={() => void choosePath()}
              disabled={locked}
            >
              <span>Browse</span>
            </button>
          </div>
        </div>
      </div>

      <footer className="modal-foot modal-foot-end">
        <button type="button" className="btn btn-tertiary" onClick={onClose} disabled={locked}>
          <span>Cancel</span>
        </button>
        <button
          type="button"
          className="btn btn-primary btn-sm"
          onClick={() => void handleExport()}
          disabled={locked || !path.trim()}
          title={!path.trim() ? "Choose a destination path first." : undefined}
        >
          <Icon name="download" size={16} />
          <span>
            {choosingPath
              ? "Choosing file…"
              : busy
                ? "Exporting…"
                : `Export ${format.toUpperCase()}`}
          </span>
        </button>
      </footer>
    </ModalDialog>
  );
}
