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
  fileName: string;
  onClose: () => void;
  onExported: (path: string) => void;
  notify: (kind: ToastData["kind"], message: string) => void;
}

const FORMATS: { value: ExportFormat; label: string; description: string }[] = [
  { value: "srt", label: "SRT", description: "Subtitle cues" },
  { value: "txt", label: "TXT", description: "Plain text" },
  { value: "json", label: "JSON", description: "Full metadata" },
  { value: "docx", label: "DOCX", description: "Noto Sans MM" },
];

// Limit repeat confirmation dialogs when an OS picker returns mismatched names.
const MAX_CONFIRM_ATTEMPTS = 3;

export default function ExportModal({
  jobId,
  runId,
  segmentCount,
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
      className="export-modal"
      label="Export transcript"
      onEscape={onClose}
      escapeEnabled={!locked}
    >
        <div className="modal-head">
          <div>
            <h2>Export transcript</h2>
            <p className="modal-sub">
              Save {segmentCount} segment{segmentCount === 1 ? "" : "s"} from {fileName} to your
              computer.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            disabled={locked}
            aria-label="Close export dialog"
          >
            <Icon name="close" size={16} />
          </button>
        </div>

        <div className="modal-body">
          <section className="form-section">
            <h3 className="form-section-title">Export format</h3>
            <div className="format-grid" role="group" aria-label="Export format">
              {FORMATS.map((item) => (
                <button
                  key={item.value}
                  type="button"
                  className={`format-option ${format === item.value ? "active" : ""}`}
                  aria-pressed={format === item.value}
                  disabled={locked}
                  onClick={() => {
                    // Keep the chosen directory and propose a matching filename.
                    if (item.value !== format) {
                      setPath((previous) => normalizeExportPath(previous.trim(), item.value));
                    }
                    setFormat(item.value);
                  }}
                >
                  <strong>{item.label}</strong>
                  <span>{item.description}</span>
                </button>
              ))}
            </div>
          </section>

          <div className="form-two-col">
            <section className="form-section">
              <h3 className="form-section-title">Output script</h3>
              <div className="radio-list" role="group" aria-label="Output script">
                <button
                  type="button"
                  className={`radio-card ${encoding === "unicode" ? "active" : ""}`}
                  aria-pressed={encoding === "unicode"}
                  disabled={locked}
                  onClick={() => setEncoding("unicode")}
                >
                  <span className="radio-dot" aria-hidden="true" />
                  <span>Myanmar Unicode (recommended)</span>
                </button>
                <button
                  type="button"
                  className={`radio-card ${encoding === "zawgyi" ? "active" : ""}`}
                  aria-pressed={encoding === "zawgyi"}
                  disabled={locked}
                  onClick={() => setEncoding("zawgyi")}
                >
                  <span className="radio-dot" aria-hidden="true" />
                  <span>Zawgyi (legacy viewers)</span>
                </button>
              </div>
            </section>

            <section className="form-section">
              <h3 className="form-section-title">Text source</h3>
              <div className="radio-list" role="group" aria-label="Text source">
                <button
                  type="button"
                  className={`radio-card ${useEdited ? "active" : ""}`}
                  aria-pressed={useEdited}
                  disabled={locked}
                  onClick={() => setUseEdited(true)}
                >
                  <span className="radio-dot" aria-hidden="true" />
                  <span>Edited text when available</span>
                </button>
                <button
                  type="button"
                  className={`radio-card ${!useEdited ? "active" : ""}`}
                  aria-pressed={!useEdited}
                  disabled={locked}
                  onClick={() => setUseEdited(false)}
                >
                  <span className="radio-dot" aria-hidden="true" />
                  <span>Raw model output only</span>
                </button>
              </div>
            </section>
          </div>

          <section className="form-section">
            <h3 className="form-section-title">Formatting options</h3>
            <div className="checkbox-grid">
              <label className="checkbox-item">
                <input
                  type="checkbox"
                  checked={includeMetadata}
                  disabled={locked}
                  onChange={(event) => setIncludeMetadata(event.target.checked)}
                />
                <span className="checkbox-box" aria-hidden="true">
                  <Icon name="check" size={12} />
                </span>
                <span>Include metadata header</span>
              </label>
              <label className="checkbox-item">
                <input
                  type="checkbox"
                  checked={includeTimestamps}
                  disabled={locked}
                  onChange={(event) => setIncludeTimestamps(event.target.checked)}
                />
                <span className="checkbox-box" aria-hidden="true">
                  <Icon name="check" size={12} />
                </span>
                <span>Include timestamps</span>
              </label>
              <label className="checkbox-item">
                <input
                  type="checkbox"
                  checked={includeSpeakers}
                  disabled={locked}
                  onChange={(event) => setIncludeSpeakers(event.target.checked)}
                />
                <span className="checkbox-box" aria-hidden="true">
                  <Icon name="check" size={12} />
                </span>
                <span>Include speaker labels</span>
              </label>
              <label className="checkbox-item">
                <input
                  type="checkbox"
                  checked={cleanup}
                  disabled={locked}
                  onChange={(event) => setCleanup(event.target.checked)}
                />
                <span className="checkbox-box" aria-hidden="true">
                  <Icon name="check" size={12} />
                </span>
                <span>Clean whitespace &amp; punctuation</span>
              </label>
            </div>
          </section>

          <section className="form-section">
            <h3 id="export-destination-heading" className="form-section-title">
              Destination file
            </h3>
            <div className="dest-row">
              <input
                type="text"
                className="mono dest-input"
                aria-labelledby="export-destination-heading"
                value={path}
                disabled={locked}
                readOnly
                placeholder="Choose a destination file…"
              />
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => void choosePath()}
                disabled={locked}
              >
                <Icon name="folder" size={15} />
                Browse…
              </button>
            </div>
          </section>
        </div>

        <div className="modal-foot">
          <button type="button" className="btn btn-secondary" onClick={onClose} disabled={locked}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void handleExport()}
            disabled={locked || !path.trim()}
          >
            <Icon name="download" size={15} />
            {choosingPath ? "Choosing file…" : busy ? "Exporting…" : "Confirm export"}
          </button>
        </div>
    </ModalDialog>
  );
}
