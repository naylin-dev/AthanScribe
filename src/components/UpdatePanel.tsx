import { formatBytes } from "../api";
import {
  canCheckForUpdates,
  downloadPercent,
  formatVersion,
  releaseNotesText,
  statusCopy,
  type UpdatePhase,
  type UpdateState,
} from "../appUpdates";
import Icon, { type IconName } from "./Icon";

interface Props {
  state: UpdateState;
  installBlockedReason: string | null;
  onClose: () => void;
  onCheck: () => void;
  onDownload: () => void;
  onInstall: () => void;
  onRetry: () => void;
  onOpenReleasePage: () => void;
}

const PHASE_ICON: Record<UpdatePhase, IconName> = {
  idle: "info",
  checking: "loader",
  up_to_date: "checkCircle",
  available: "download",
  downloading: "download",
  downloaded: "checkCircle",
  installing: "loader",
  error: "xCircle",
};

function CloseButton({ primary = false, onClose }: { primary?: boolean; onClose: () => void }) {
  return (
    <button
      type="button"
      className={`btn ${primary ? "btn-primary" : "btn-secondary"}`}
      onClick={onClose}
    >
      Close
    </button>
  );
}

export default function UpdatePanel({
  state,
  installBlockedReason,
  onClose,
  onCheck,
  onDownload,
  onInstall,
  onRetry,
  onOpenReleasePage,
}: Props) {
  const copy = statusCopy(state);
  const checking = state.phase === "checking";
  const installing = state.phase === "installing";
  const canCheck = canCheckForUpdates(state);
  const currentVersion = formatVersion(state.currentVersion) || "unknown";
  const installBlocked = installBlockedReason !== null;
  const detail =
    state.phase === "downloaded" && installBlocked
      ? "Install is paused until active work finishes."
      : copy.detail;
  const percent = downloadPercent(state.downloadedBytes, state.totalBytes);
  const downloadedText = state.downloadedBytes > 0 ? formatBytes(state.downloadedBytes) : "0 B";
  const progressText =
    state.totalBytes && state.totalBytes > 0
      ? `${downloadedText} of ${formatBytes(state.totalBytes)}`
      : `${downloadedText} downloaded`;
  const showNotes = state.phase === "available" || state.phase === "downloaded";
  const showCheckLink = canCheck && state.phase !== "idle" && state.phase !== "checking";

  return (
    <div
      className="modal-scrim"
      role="dialog"
      aria-modal="true"
      aria-labelledby="update-dialog-title"
    >
      <div className="modal-card update-modal">
        <div className="modal-head">
          <div>
            <h2 id="update-dialog-title">Software update</h2>
            <p className="modal-sub">
              Current version:{" "}
              <span className="mono update-current-version">{currentVersion}</span>
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close software update dialog"
          >
            <Icon name="close" size={16} />
          </button>
        </div>

        <div className="modal-body update-body">
          <div className={`update-status update-status-${state.phase}`}>
            <span className="update-status-icon" aria-hidden="true">
              <Icon
                name={PHASE_ICON[state.phase]}
                size={22}
                className={checking || installing ? "spin" : ""}
              />
            </span>
            <div className="update-status-text" aria-live="polite">
              <p className="update-status-title">{copy.title}</p>
              <p className="update-status-detail">{detail}</p>
            </div>
          </div>

          {state.phase === "downloading" && (
            <div className="update-progress">
              <div className="update-progress-row">
                <span className="update-progress-percent mono">
                  {percent === null ? "…" : `${percent}%`}
                </span>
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
              <p className="update-progress-bytes mono">{progressText}</p>
            </div>
          )}

          {installBlocked && installBlockedReason && (
            <div className="update-blocked" id="update-install-blocked">
              <span className="update-blocked-icon" aria-hidden="true">
                <Icon name="clock" size={15} />
              </span>
              <span>{installBlockedReason}</span>
            </div>
          )}

          {showNotes && (
            <section className="update-notes-section">
              <h3 className="form-section-title">Release notes</h3>
              <div className="update-notes" tabIndex={0}>
                {releaseNotesText(state.notes)}
              </div>
            </section>
          )}
        </div>

        <div className="modal-foot update-foot">
          <div className="update-foot-links">
            {showCheckLink && (
              <button
                type="button"
                className="update-link"
                onClick={onCheck}
                disabled={!canCheck}
              >
                <Icon name="refresh" size={14} />
                {state.phase === "up_to_date" ? "Check again" : "Check now"}
              </button>
            )}
            <button type="button" className="update-link" onClick={onOpenReleasePage}>
              View release page
              <Icon name="externalLink" size={13} />
            </button>
          </div>

          <div className="update-foot-actions">
            {state.phase === "idle" || state.phase === "checking" ? (
              <>
                <CloseButton onClose={onClose} />
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={onCheck}
                  disabled={!canCheck}
                >
                  <Icon
                    name={checking ? "loader" : "refresh"}
                    size={15}
                    className={checking ? "spin" : ""}
                  />
                  {checking ? "Checking…" : "Check now"}
                </button>
              </>
            ) : state.phase === "up_to_date" ? (
              <CloseButton primary onClose={onClose} />
            ) : state.phase === "available" ? (
              <>
                <CloseButton onClose={onClose} />
                <button type="button" className="btn btn-primary" onClick={onDownload}>
                  <Icon name="download" size={15} />
                  Download
                </button>
              </>
            ) : state.phase === "downloaded" ? (
              <>
                <CloseButton onClose={onClose} />
                <span
                  className="update-install-wrap"
                  title={installBlockedReason ?? undefined}
                  data-tip={installBlockedReason ?? undefined}
                >
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={onInstall}
                    disabled={installBlocked}
                    aria-describedby={installBlocked ? "update-install-blocked" : undefined}
                  >
                    <Icon name="download" size={15} />
                    Install and restart
                  </button>
                </span>
              </>
            ) : state.phase === "error" ? (
              <>
                <CloseButton onClose={onClose} />
                {state.errorOperation === "install" ? (
                  <span
                    className="update-install-wrap"
                    title={installBlockedReason ?? undefined}
                    data-tip={installBlockedReason ?? undefined}
                  >
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={onRetry}
                      disabled={installBlocked}
                      aria-describedby={installBlocked ? "update-install-blocked" : undefined}
                    >
                      <Icon name="refresh" size={15} />
                      Retry
                    </button>
                  </span>
                ) : (
                  <button type="button" className="btn btn-primary" onClick={onRetry}>
                    <Icon name="refresh" size={15} />
                    Retry
                  </button>
                )}
              </>
            ) : (
              <CloseButton onClose={onClose} />
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
