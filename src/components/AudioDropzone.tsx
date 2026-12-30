import { basename, formatTimestamp } from "../api";
import { engineHint, selectableEngineModels } from "../modelRuntime";
import type { AudioProbe, BackendTools, ModelMetadata } from "../types";
import Icon from "./Icon";

interface Props {
  filePath: string | null;
  probe: AudioProbe | null;
  probing: boolean;
  models: ModelMetadata[];
  modelChoice: string;
  backendTools: BackendTools | null;
  starting: boolean;
  locked: boolean;
  installLocked: boolean;
  onPick: () => void;
  onClear: () => void;
  onModelChoice: (value: string) => void;
  onStart: () => void;
}

function channelLabel(channels: number): string {
  if (channels === 1) return "Mono (1 ch)";
  if (channels === 2) return "Stereo (2 ch)";
  return `${channels} ch`;
}

function formatLabel(probe: AudioProbe): string {
  const name = probe.format_name.toLowerCase();
  const codec = (probe.codec_name ?? "").toLowerCase();
  let container = probe.format_name.split(",").pop()?.trim().toUpperCase() || "Audio";
  if (name.includes("mp3")) container = "MP3";
  else if (name.includes("wav")) container = "WAV";
  else if (name.includes("flac")) container = "FLAC";
  else if (name.includes("ogg")) container = "OGG";
  else if (name.includes("mp4") || name.includes("mov")) container = "M4A";
  if (codec && codec !== container.toLowerCase() && codec !== "pcm_s16le") {
    return `${container} / ${codec.toUpperCase()}`;
  }
  return container;
}

export default function AudioDropzone({
  filePath,
  probe,
  probing,
  models,
  modelChoice,
  backendTools,
  starting,
  locked,
  installLocked,
  onPick,
  onClear,
  onModelChoice,
  onStart,
}: Props) {
  const installedModels = models.filter((model) => model.installed);
  const selectableModels = selectableEngineModels(models);
  const workLocked = locked || installLocked;

  return (
    <>
      <section className="rail-section">
        <div className="section-head">
          <h2>Audio source</h2>
          {locked ? (
            <span className="muted small">Locked while running</span>
          ) : installLocked ? (
            <span className="muted small">Locked while installing update</span>
          ) : filePath ? (
            <div className="section-head-actions">
              <button
                type="button"
                className="link-btn"
                onClick={onPick}
                disabled={starting || installLocked}
              >
                Change
              </button>
              <button
                type="button"
                className="link-btn muted"
                onClick={onClear}
                disabled={starting || installLocked}
              >
                Clear
              </button>
            </div>
          ) : null}
        </div>

        {filePath ? (
          <div className="audio-card">
            <div className="audio-file-row">
              <div className="audio-file-icon">
                <Icon name="fileAudio" size={18} />
              </div>
              <div className="audio-file-meta">
                <strong title={filePath}>{basename(filePath)}</strong>
                <span className="mono audio-path" title={filePath}>
                  {filePath}
                </span>
              </div>
            </div>
            <div className="audio-detail-grid">
              <div className="audio-detail">
                <span className="detail-label">Duration</span>
                <span className="mono detail-value">
                  {probing ? "Probing…" : probe ? formatTimestamp(probe.duration_ms) : "—"}
                </span>
              </div>
              <div className="audio-detail">
                <span className="detail-label">Sample rate</span>
                <span className="mono detail-value">
                  {probe ? `${probe.sample_rate.toLocaleString("en-US")} Hz` : "—"}
                </span>
              </div>
              <div className="audio-detail">
                <span className="detail-label">Channels</span>
                <span className="mono detail-value">
                  {probe ? channelLabel(probe.channels) : "—"}
                </span>
              </div>
              <div className="audio-detail">
                <span className="detail-label">Format</span>
                <span className="mono detail-value">{probe ? formatLabel(probe) : "—"}</span>
              </div>
            </div>
          </div>
        ) : (
          <button
            type="button"
            className="audio-empty"
            onClick={onPick}
            disabled={workLocked || starting}
          >
            <span className="audio-empty-icon">
              <Icon name="upload" size={18} />
            </span>
            <span className="audio-empty-text">
              <strong>Choose audio file</strong>
              <span className="muted">WAV · MP3 · M4A · FLAC · OGG · WEBM</span>
            </span>
          </button>
        )}
      </section>

      <section className="rail-section">
        <div className="section-head">
          <h2>Transcription engine</h2>
        </div>
        <div className="field">
          <label className="field-label" htmlFor="engine-model-select">
            Installed model or test runner
          </label>
          <div className="select-wrap">
            <select
              id="engine-model-select"
              value={modelChoice}
              onChange={(event) => onModelChoice(event.target.value)}
              disabled={workLocked || starting}
            >
              <option value="mock">MockTranscriber (offline test output)</option>
              {selectableModels.map((model) => (
                <option key={model.id} value={model.id}>
                  {model.name}
                  {model.source_kind !== "catalog" ? " (custom)" : ""}
                  {!model.installed ? " — not installed" : ""}
                </option>
              ))}
            </select>
            <span className="select-caret">
              <Icon name="chevronDown" size={14} />
            </span>
          </div>
        </div>
        <p className="field-hint">{engineHint(modelChoice, models, backendTools)}</p>
        {installedModels.length === 0 && (
          <p className="field-hint">
            No local models installed yet — download one in the <strong>Models</strong> tab, or
            register a custom model.
          </p>
        )}

        <button
          type="button"
          className={`btn btn-block ${workLocked ? "btn-in-progress" : "btn-primary"}`}
          onClick={onStart}
          disabled={!filePath || workLocked || starting || probing}
        >
          <Icon name={workLocked ? "hourglass" : "play"} size={14} />
          {locked
            ? "Transcription in progress…"
            : installLocked
              ? "Installing update…"
              : starting
                ? "Starting…"
                : "Start transcription"}
        </button>
      </section>
    </>
  );
}
