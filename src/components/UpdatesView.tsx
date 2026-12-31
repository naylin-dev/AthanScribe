import { formatBytes, formatDateTime } from "../api";
import {
  canCheckForUpdates,
  downloadPercent,
  formatVersion,
  releaseNotesText,
  statusCopy,
  type UpdateState,
} from "../appUpdates";
import type { Theme } from "../theme";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";

interface Props {
  state: UpdateState;
  installBlockedReason: string | null;
  lastCheckedAt: number | null;
  theme: Theme;
  onToggleTheme: () => void;
  onCheck: () => void;
  onDownload: () => void;
  onInstall: () => void;
  onRetry: () => void;
  onOpenReleasePage: () => void;
}

function lastCheckedLabel(lastCheckedAt: number | null, checking: boolean): string {
  if (checking) return "Checking release manifest…";
  if (lastCheckedAt === null) return "Not checked yet";
  const date = new Date(lastCheckedAt);
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  if (date.toDateString() === now.toDateString()) {
    return `Last checked today at ${pad(date.getHours())}:${pad(date.getMinutes())}`;
  }
  return `Last checked ${formatDateTime(lastCheckedAt)}`;
}

function noteLines(notes: string | null): string[] {
  return releaseNotesText(notes)
    .split(/\r?\n/)
    .map((line) => line.trim().replace(/^[-*•]\s*/, ""))
    .filter((line) => line !== "");
}

export default function UpdatesView({
  state,
  installBlockedReason,
  lastCheckedAt,
  theme,
  onToggleTheme,
  onCheck,
  onDownload,
  onInstall,
  onRetry,
  onOpenReleasePage,
}: Props) {
  const copy = statusCopy(state);
  const checking = state.phase === "checking";
  const downloading = state.phase === "downloading";
  const installing = state.phase === "installing";
  const canCheck = canCheckForUpdates(state);
  const currentVersion = formatVersion(state.currentVersion) || "unknown";
  const availableVersion = formatVersion(state.availableVersion);
  const percent = downloadPercent(state.downloadedBytes, state.totalBytes);
  const downloadedText = state.downloadedBytes > 0 ? formatBytes(state.downloadedBytes) : "0 B";
  const progressText =
    state.totalBytes && state.totalBytes > 0
      ? `${percent ?? 0}% · ${downloadedText} / ${formatBytes(state.totalBytes)}`
      : `${downloadedText} downloaded`;
  const hasRelease =
    state.phase === "available" ||
    downloading ||
    state.phase === "downloaded" ||
    installing ||
    (state.phase === "error" && state.errorOperation !== "check");
  const heading = hasRelease ? "Available update" : "Application status";
  const installBlocked = installBlockedReason !== null;
  const showNotes = state.phase === "available" || state.phase === "downloaded";
  const notes = noteLines(state.notes);

  return (
    <>
      <ContextHeader
        title="Updates"
        subtitle={currentVersion === "unknown" ? "Checking version…" : `${currentVersion} installed`}
        monoSubtitle
        theme={theme}
        onToggleTheme={onToggleTheme}
      />

      <main className="page">
        <section aria-labelledby="update-section-heading" className="section-stack">
          <div className="section-head">
            <h2 id="update-section-heading" className="title-md headline-font">
              {heading}
            </h2>
            <span className="body-sm muted tabular">{lastCheckedLabel(lastCheckedAt, checking)}</span>
          </div>

          <div className="card card-padded">
            {state.phase === "up_to_date" ? (
              <div className="update-status-row">
                <div className="update-status-copy">
                  <div className="update-title-row">
                    <Icon name="check_circle" size={20} className="success-ink" />
                    <span className="title-md">AthanScribe is up to date</span>
                    <span className="badge badge-success">
                      <span className="label-sm">{currentVersion}</span>
                    </span>
                  </div>
                  <p className="body-md muted pretty">
                    No updates are available. Your local speech models and transcription jobs run
                    independently offline.
                  </p>
                </div>
                <div className="row-tight">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={onCheck}
                    disabled={!canCheck}
                  >
                    <span>Check for updates</span>
                  </button>
                </div>
              </div>
            ) : state.phase === "idle" || checking ? (
              <div className="update-status-row">
                <div className="update-status-copy">
                  <div className="update-title-row">
                    <Icon
                      name={checking ? "autorenew" : "info"}
                      size={20}
                      className={checking ? "accent-icon spin" : "accent-icon"}
                    />
                    <span className="title-md">{copy.title}</span>
                  </div>
                  <p className="body-md muted pretty">{copy.detail}</p>
                </div>
                <div className="row-tight">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={onCheck}
                    disabled={!canCheck}
                  >
                    {checking ? "Checking…" : "Check for updates"}
                  </button>
                </div>
              </div>
            ) : state.phase === "error" ? (
              <div className="update-status-row">
                <div className="update-status-copy">
                  <div className="update-title-row">
                    <Icon name="error" size={20} className="error-ink" />
                    <span className="title-md">{copy.title}</span>
                  </div>
                  <p className="body-md muted pretty">{copy.detail}</p>
                </div>
                <div className="row-tight">
                  <button type="button" className="btn btn-primary btn-sm" onClick={onRetry}>
                    <Icon name="refresh" size={16} />
                    <span>Retry</span>
                  </button>
                </div>
              </div>
            ) : (
              <>
                <div className="update-status-row">
                  <div className="update-status-copy">
                    <div className="update-title-row">
                      <span className="title-md">
                        {availableVersion ? `AthanScribe ${availableVersion}` : copy.title}
                      </span>
                      {state.phase === "available" && (
                        <span className="badge badge-accent">
                          <span className="badge-dot" aria-hidden="true" />
                          <span className="label-sm">Ready to download</span>
                        </span>
                      )}
                    </div>
                    <p className="body-md muted pretty">{copy.detail}</p>
                  </div>
                  <div className="row-tight">
                    {canCheck && (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={onCheck}
                      >
                        <span>Check for updates</span>
                      </button>
                    )}
                    {state.phase === "available" && (
                      <button type="button" className="btn btn-primary btn-sm" onClick={onDownload}>
                        <span>Download &amp; install</span>
                      </button>
                    )}
                    {downloading && (
                      <button type="button" className="btn btn-primary btn-sm" disabled>
                        <span>Downloading…</span>
                      </button>
                    )}
                    {state.phase === "downloaded" && (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        onClick={onInstall}
                        disabled={installBlocked}
                        aria-describedby={installBlocked ? "update-install-blocked" : undefined}
                      >
                        <Icon name="download" size={16} />
                        <span>Install and restart</span>
                      </button>
                    )}
                    {installing && (
                      <button type="button" className="btn btn-primary btn-sm" disabled>
                        <span>Installing…</span>
                      </button>
                    )}
                  </div>
                </div>

                {downloading && (
                  <div className="update-progress">
                    <div className="update-progress-head">
                      <span className="label-md">
                        Downloading AthanScribe-{state.availableVersion ?? "update"}…
                      </span>
                      <span className="mono-sm mono-muted tabular">{progressText}</span>
                    </div>
                    <div
                      className="update-progress-track"
                      role="progressbar"
                      aria-label="Update download progress"
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={percent ?? undefined}
                    >
                      <div className="update-progress-fill" style={{ width: `${percent ?? 0}%` }} />
                    </div>
                  </div>
                )}

                {state.phase === "downloaded" && installBlocked && installBlockedReason && (
                  <div className="notice notice-warning notice-inline" id="update-install-blocked">
                    <Icon name="clock" size={15} className="warning-icon" />
                    <span className="body-sm">{installBlockedReason}</span>
                  </div>
                )}

                {showNotes && (
                  <div className="update-notes">
                    <span className="label-md">
                      What changed in {availableVersion || "this release"}
                    </span>
                    {notes.length > 0 ? (
                      <ul className="notes-list">
                        {notes.map((line, index) => (
                          <li key={index} className="body-sm muted">
                            • {line}
                          </li>
                        ))}
                      </ul>
                    ) : (
                      <p className="body-sm muted">{releaseNotesText(state.notes)}</p>
                    )}
                  </div>
                )}
              </>
            )}

            <div className="card-foot-row">
              <span className="body-sm muted row-tight">
                <Icon name="verified_user" size={15} className="success-ink" />
                <span>Signed release · SHA-256 verified before install</span>
              </span>
              <div className="row-tight">
                <span className="body-sm muted">Local models and jobs are preserved</span>
                <button type="button" className="btn btn-tertiary btn-tertiary-sm" onClick={onOpenReleasePage}>
                  <span>Release page</span>
                  <Icon name="open_in_new" size={14} />
                </button>
              </div>
            </div>
          </div>
        </section>
      </main>
    </>
  );
}
