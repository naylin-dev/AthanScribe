import { basename, formatBytes, formatDuration } from "../api";
import type { ToolNotice } from "../toolPreflight";
import type { AudioProbe, ModelMetadata } from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";
import type { Theme } from "../theme";

export interface InstalledEngineOption {
  model: ModelMetadata;
  hint: string;
}

export interface UnavailableEngineOption {
  model: ModelMetadata;
  reason: string;
}

interface Props {
  filePath: string | null;
  probe: AudioProbe | null;
  probing: boolean;
  installedOptions: InstalledEngineOption[];
  unavailableOptions: UnavailableEngineOption[];
  modelChoice: string;
  selectedModelName: string;
  starting: boolean;
  installLocked: boolean;
  hasLatestJob: boolean;
  startBlockedReason: string | null;
  toolNotice: ToolNotice | null;
  dragActive: boolean;
  theme: Theme;
  onToggleTheme: () => void;
  onPick: () => void;
  onClear: () => void;
  onOpenLatestJob: () => void;
  onModelChoice: (value: string) => void;
  onStart: () => void;
  onManageModels: () => void;
}

function channelLabel(channels: number): string {
  if (channels === 1) return "Mono";
  if (channels === 2) return "Stereo";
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

function sampleRateLabel(rate: number): string {
  return rate >= 1000 ? `${Math.round(rate / 1000)} kHz` : `${rate} Hz`;
}

function audioMeta(probe: AudioProbe | null, probing: boolean): string {
  if (probing) return "Probing duration…";
  if (!probe) return "Metadata unavailable";
  return [
    formatDuration(probe.duration_ms),
    formatLabel(probe),
    sampleRateLabel(probe.sample_rate),
    channelLabel(probe.channels),
  ].join(" · ");
}

function ToolNoticeCard({ notice }: { notice: ToolNotice }) {
  return (
    <div role="status" className="notice notice-warning notice-row">
      <div className="notice-main">
        <Icon name="warning" size={18} className="notice-icon" />
        <div className="notice-copy">
          <span className="notice-title">{notice.title}</span>
          <span className="notice-detail">{notice.detail}</span>
        </div>
      </div>
    </div>
  );
}

export default function TranscribeSetup({
  filePath,
  probe,
  probing,
  installedOptions,
  unavailableOptions,
  modelChoice,
  selectedModelName,
  starting,
  installLocked,
  hasLatestJob,
  startBlockedReason,
  toolNotice,
  dragActive,
  theme,
  onToggleTheme,
  onPick,
  onClear,
  onOpenLatestJob,
  onModelChoice,
  onStart,
  onManageModels,
}: Props) {
  if (!filePath) {
    return (
      <>
        <ContextHeader title="Transcribe" theme={theme} onToggleTheme={onToggleTheme} />
        <main className="view-center">
          <div className="stack-xl empty-shell">
            <div className="stack-sm">
              <h2 className="headline-lg">Transcribe Myanmar audio locally</h2>
              <p className="body-lg muted pretty">
                Select an audio or video file to transcribe into Burmese text. All processing runs
                offline on your computer using locally installed speech models.
              </p>
            </div>

            {toolNotice && <ToolNoticeCard notice={toolNotice} />}

            <div
              className={`dropzone${dragActive ? " is-dragging" : ""}`}
              aria-label="Audio drop target"
            >
              <div className="dropzone-title">
                <Icon name="upload_file" size={20} className="accent-icon" />
                <span className="title-md">Drop an audio file here, or browse from disk</span>
              </div>
              <p className="body-sm muted">
                Supports WAV, MP3, M4A, FLAC, OGG, and MP4 audio tracks.
              </p>
              <div className="row-wrap pt-xs">
                <button type="button" className="btn btn-primary" onClick={onPick}>
                  <Icon name="folder_open" size={18} />
                  <span>Choose audio</span>
                </button>
                {hasLatestJob && (
                  <button type="button" className="btn btn-secondary" onClick={onOpenLatestJob}>
                    <Icon name="history" size={18} />
                    <span>Open latest job</span>
                  </button>
                )}
              </div>
            </div>

            {installedOptions.length === 0 && (
              <div role="status" className="notice notice-warning notice-row">
                <div className="notice-main">
                  <Icon name="warning" size={18} className="notice-icon" />
                  <div className="notice-copy">
                    <span className="notice-title">No usable speech model installed</span>
                    <span className="notice-detail">
                      Install a local Myanmar model before starting transcription.
                    </span>
                  </div>
                </div>
                <button type="button" className="btn btn-secondary btn-sm" onClick={onManageModels}>
                  <span>Get models</span>
                </button>
              </div>
            )}
          </div>
        </main>
      </>
    );
  }

  const workLocked = installLocked || starting;
  const startDisabled = workLocked || probing || startBlockedReason !== null;
  const disabledReason = installLocked
    ? "Installing an app update. Starting is paused until installation finishes."
    : probing
      ? "Probing duration…"
      : starting
        ? "Starting…"
        : startBlockedReason;

  return (
    <>
      <ContextHeader
        title="New transcription"
        subtitle="Ready to run locally"
        theme={theme}
        onToggleTheme={onToggleTheme}
      />
      <main className="setup-grid">
        <section aria-label="Transcription setup" className="setup-rail">
          <div className="setup-rail-body">
            <div className="stack-sm">
              <div className="section-head">
                <h2 className="title-sm">Audio source</h2>
                <div className="row-tight">
                  <button
                    type="button"
                    className="btn btn-tertiary btn-tertiary-sm"
                    onClick={onPick}
                    disabled={workLocked}
                  >
                    <span>Change</span>
                  </button>
                  <button
                    type="button"
                    className="btn btn-tertiary btn-tertiary-sm"
                    onClick={onClear}
                    disabled={workLocked}
                  >
                    <span>Clear</span>
                  </button>
                </div>
              </div>

              <div className="audio-card">
                <div className="audio-card-row">
                  <Icon name="audio_file" size={20} className="accent-icon audio-card-icon" />
                  <div className="audio-card-copy">
                    <p className="title-md break-all">{basename(filePath)}</p>
                    <p className="mono-sm mono-muted">{audioMeta(probe, probing)}</p>
                  </div>
                </div>
              </div>
            </div>

            <div className="stack-sm">
              <div className="section-head">
                <h2 className="title-sm">Speech model</h2>
                <button type="button" className="link-btn" onClick={onManageModels}>
                  Manage models
                </button>
              </div>

              <div className="stack-xs" role="radiogroup" aria-label="Speech models">
                {installedOptions.length > 0 && (
                  <>
                    <span className="label-sm muted">Installed</span>
                    {installedOptions.map(({ model, hint }) => {
                      const selected = modelChoice === model.id;
                      return (
                        <label
                          key={model.id}
                          className={`model-option${selected ? " is-selected" : ""}`}
                        >
                          <input
                            type="radio"
                            name="speech-model"
                            checked={selected}
                            disabled={workLocked}
                            onChange={() => onModelChoice(model.id)}
                          />
                          <span className="model-option-body">
                            <span className="model-option-top">
                              <span className="title-sm">{model.name}</span>
                              <span className="mono-sm mono-muted">
                                {model.size_bytes ? formatBytes(model.size_bytes) : ""}
                              </span>
                            </span>
                            <span className="body-sm muted">{hint}</span>
                          </span>
                        </label>
                      );
                    })}
                  </>
                )}

                {unavailableOptions.length > 0 && (
                  <div className="stack-xs pt-sm">
                    <span className="label-sm muted">Unavailable</span>
                    {unavailableOptions.map(({ model, reason }) => (
                      <div key={model.id} className="model-option is-unavailable">
                        <input
                          type="radio"
                          name="speech-model"
                          checked={modelChoice === model.id}
                          disabled
                          readOnly
                        />
                        <span className="model-option-body">
                          <span className="model-option-top">
                            <span className="title-sm">{model.name}</span>
                            <span className="mono-sm mono-muted">
                              {model.size_bytes ? formatBytes(model.size_bytes) : ""}
                            </span>
                          </span>
                          <span className="body-sm error-text">{reason}</span>
                        </span>
                      </div>
                    ))}
                  </div>
                )}

                <div className="mock-engine">
                  <label className={`model-option is-mock${modelChoice === "mock" ? " is-selected" : ""}`}>
                    <input
                      type="radio"
                      name="speech-model"
                      checked={modelChoice === "mock"}
                      disabled={workLocked}
                      onChange={() => onModelChoice("mock")}
                    />
                    <span className="model-option-body">
                      <span className="row-tight">
                        <Icon name="science" size={15} className="warning-icon" />
                        <span className="label-md warning-ink">Diagnostic Mock Engine</span>
                      </span>
                      <span className="body-sm muted">
                        Developer test mode only. Emits placeholder segments; does not transcribe
                        audio.
                      </span>
                    </span>
                  </label>
                </div>
              </div>
            </div>
          </div>

          <div className="setup-rail-footer">
            <div className="setup-rail-summary">
              <span className="body-sm truncate">{basename(filePath)}</span>
              <span className="mono-sm mono-muted truncate">{selectedModelName}</span>
            </div>
            <button
              type="button"
              className="btn btn-primary btn-block"
              onClick={onStart}
              disabled={startDisabled}
            >
              <Icon name="play_arrow" size={18} />
              <span>Start transcription</span>
            </button>
            {startDisabled && disabledReason && (
              <p className="body-sm muted">{disabledReason}</p>
            )}
          </div>
        </section>

        <section aria-label="Ready workspace overview" className="setup-overview">
          <div className="setup-overview-inner">
            {toolNotice && <ToolNoticeCard notice={toolNotice} />}
            <span className="offline-badge">
              <Icon name="shield_lock" size={15} className="accent-icon" />
              <span className="label-sm">100% offline processing</span>
            </span>
            <h2 className="headline-md">Ready to transcribe locally</h2>
            <p className="body-md muted pretty">
              Audio is decoded with <span className="mono-sm mono">ffmpeg</span> and processed on
              your machine using <strong className="strong">{selectedModelName}</strong>. No audio
              leaves this device.
            </p>
            <ul className="overview-list">
              <li className="body-sm muted">Output saved automatically to local job history</li>
              <li className="body-sm muted">Raw transcript preserved alongside your edits</li>
              <li className="body-sm muted">
                Unicode &amp; Zawgyi display switching available after completion
              </li>
            </ul>
          </div>
        </section>
      </main>
    </>
  );
}
