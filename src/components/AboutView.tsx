import {
  canCheckForUpdates,
  formatVersion,
  releaseNotesText,
  statusCopy,
  type UpdateState,
} from "../appUpdates";
import type { Theme } from "../theme";
import type { AppInfo, BackendTools, ToolPreflight } from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";

interface Props {
  info: AppInfo | null;
  audioTools: ToolPreflight | null;
  backendTools: BackendTools | null;
  toolsChecking: boolean;
  updateState: UpdateState;
  installBlockedReason: string | null;
  theme: Theme;
  onToggleTheme: () => void;
  onRecheckTools: () => void;
  onCheckUpdates: () => void;
  onDownloadUpdate: () => void;
  onInstallUpdate: () => void;
  onRetryUpdate: () => void;
  onOpenUpdates: () => void;
}

type ToolAvailability = "unknown" | "available" | "missing";

interface ToolRow {
  name: string;
  description: string;
  availability: ToolAvailability;
}

function ToolBadge({ availability }: { availability: ToolAvailability }) {
  if (availability === "available") {
    return (
      <span className="badge badge-success">
        <Icon name="check_circle" size={13} />
        <span className="label-sm">Available</span>
      </span>
    );
  }
  if (availability === "missing") {
    return (
      <span className="badge badge-warning">
        <Icon name="warning" size={13} />
        <span className="label-sm">Missing</span>
      </span>
    );
  }
  return (
    <span className="badge badge-status">
      <span className="label-sm">Checking…</span>
    </span>
  );
}

function toolRows(
  audioTools: ToolPreflight | null,
  backendTools: BackendTools | null,
): ToolRow[] {
  const audioAvailability = (name: string): ToolAvailability =>
    audioTools === null ? "unknown" : audioTools.missing.includes(name) ? "missing" : "available";
  return [
    {
      name: "ffmpeg",
      description: "Audio decoding & resampling",
      availability: audioAvailability("ffmpeg"),
    },
    {
      name: "ffprobe",
      description: "Audio metadata inspection",
      availability: audioAvailability("ffprobe"),
    },
    {
      name: "whisper-cli",
      description: "Local whisper.cpp speech inference",
      availability:
        backendTools === null ? "unknown" : backendTools.whisper_cli ? "available" : "missing",
    },
    {
      name: "llama-server",
      description: "Local Qwen3-ASR inference runner",
      availability:
        backendTools === null ? "unknown" : backendTools.llama_server ? "available" : "missing",
    },
  ];
}

export default function AboutView({
  info,
  audioTools,
  backendTools,
  toolsChecking,
  updateState,
  installBlockedReason,
  theme,
  onToggleTheme,
  onRecheckTools,
  onCheckUpdates,
  onDownloadUpdate,
  onInstallUpdate,
  onRetryUpdate,
  onOpenUpdates,
}: Props) {
  const copy = statusCopy(updateState);
  const checkingUpdate = updateState.phase === "checking";
  const canCheck = canCheckForUpdates(updateState);
  const currentVersion = formatVersion(updateState.currentVersion) || "unknown";
  const availableVersion = formatVersion(updateState.availableVersion);
  const installBlocked = installBlockedReason !== null;
  const rows = toolRows(audioTools, backendTools);
  const anyMissing = rows.some((row) => row.availability === "missing");
  const guidance: string[] = [];
  if (audioTools && audioTools.missing.length > 0) {
    const text = [audioTools.message, audioTools.guidance]
      .map((part) => (part ?? "").trim())
      .filter((part) => part !== "")
      .join(" ");
    if (text) guidance.push(text);
  }
  if (backendTools && !backendTools.whisper_cli) {
    guidance.push("Install whisper-cli (for example `brew install whisper.cpp`) to run GGUF models.");
  }
  if (backendTools && !backendTools.llama_server) {
    guidance.push("Install llama-server (for example `brew install llama.cpp`) to run Qwen3-ASR models.");
  }
  const notes = releaseNotesText(
    updateState.phase === "available" || updateState.phase === "downloaded"
      ? updateState.notes
      : null,
  )
    .split(/\r?\n/)
    .map((line) => line.trim().replace(/^[-*•]\s*/, ""))
    .filter((line) => line !== "");

  return (
    <>
      <ContextHeader
        title="About & environment"
        subtitle={info ? `${info.name} ${formatVersion(info.version)}` : "AthanScribe"}
        monoSubtitle
        theme={theme}
        onToggleTheme={onToggleTheme}
      />

      <main className="page">
        <section aria-labelledby="about-updates-heading" className="section-stack">
          <h2 id="about-updates-heading" className="title-md headline-font">
            Application updates
          </h2>
          <div className="card card-padded">
            <div className="update-status-row">
              <div className="update-status-copy">
                <div className="update-title-row">
                  <span className="title-md">{copy.title}</span>
                  <span className="badge badge-accent">
                    <span className="label-sm">Current: {currentVersion}</span>
                  </span>
                </div>
                <p className="body-sm muted">{copy.detail}</p>
              </div>
              <div className="row-tight">
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={onCheckUpdates}
                  disabled={!canCheck}
                >
                  {checkingUpdate ? "Checking…" : "Check for updates"}
                </button>
                {updateState.phase === "available" && (
                  <button type="button" className="btn btn-primary btn-sm" onClick={onDownloadUpdate}>
                    <span>Download &amp; install</span>
                  </button>
                )}
                {updateState.phase === "downloaded" && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={onInstallUpdate}
                    disabled={installBlocked}
                  >
                    <span>Install and restart</span>
                  </button>
                )}
                {updateState.phase === "error" && (
                  <button type="button" className="btn btn-primary btn-sm" onClick={onRetryUpdate}>
                    <span>Retry</span>
                  </button>
                )}
              </div>
            </div>

            {updateState.phase === "downloaded" && installBlocked && installBlockedReason && (
              <div className="notice notice-warning notice-inline">
                <Icon name="clock" size={15} className="warning-icon" />
                <span className="body-sm">{installBlockedReason}</span>
              </div>
            )}

            {notes.length > 0 && (
              <div className="update-notes">
                <span className="label-md">
                  Release notes ({availableVersion || "latest release"})
                </span>
                <ul className="notes-list">
                  {notes.slice(0, 3).map((line, index) => (
                    <li key={index} className="body-sm muted">
                      • {line}
                    </li>
                  ))}
                </ul>
              </div>
            )}

            <div className="card-foot-row">
              <button type="button" className="btn btn-tertiary btn-tertiary-sm" onClick={onOpenUpdates}>
                <span>Open updates</span>
                <Icon name="chevron_right" size={15} />
              </button>
              <span className="body-sm muted">Updates are checked against the GitHub release manifest.</span>
            </div>
          </div>
        </section>

        <section aria-labelledby="about-tools-heading" className="section-stack">
          <div className="section-head">
            <h2 id="about-tools-heading" className="title-md headline-font">
              External tools
            </h2>
            <button
              type="button"
              className="btn btn-tertiary btn-tertiary-sm"
              onClick={onRecheckTools}
              disabled={toolsChecking}
            >
              <Icon name="refresh" size={15} className={toolsChecking ? "spin" : undefined} />
              <span>{toolsChecking ? "Checking…" : "Re-check tools"}</span>
            </button>
          </div>

          <div className="card">
            <div className="list-divide">
              {rows.map((row) => (
                <div key={row.name} className="tool-row">
                  <div className="tool-row-copy">
                    <span className="mono-md mono-muted-strong">{row.name}</span>
                    <span className="body-sm muted">{row.description}</span>
                  </div>
                  <ToolBadge availability={row.availability} />
                </div>
              ))}
            </div>
            {anyMissing && guidance.length > 0 && (
              <div className="tool-guidance">
                {guidance.map((line, index) => (
                  <p key={index} className="body-sm muted">
                    {line}
                  </p>
                ))}
              </div>
            )}
          </div>
        </section>
      </main>
    </>
  );
}
