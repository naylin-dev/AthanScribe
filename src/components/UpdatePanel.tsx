import {
  canCheckForUpdates,
  formatVersion,
  releaseNotesText,
  statusCopy,
  type UpdatePhase,
  type UpdateState,
} from "../appUpdates";
import Icon, { type IconName } from "./Icon";

interface Props {
  state: UpdateState;
  onClose: () => void;
  onCheck: () => void;
  onOpenReleasePage: () => void;
}

const PHASE_ICON: Record<UpdatePhase, IconName> = {
  idle: "info",
  checking: "loader",
  up_to_date: "checkCircle",
  available: "download",
  error: "xCircle",
};

export default function UpdatePanel({ state, onClose, onCheck, onOpenReleasePage }: Props) {
  const copy = statusCopy(state);
  const checking = state.phase === "checking";
  const canCheck = canCheckForUpdates(state);
  const currentVersion = formatVersion(state.currentVersion) || "unknown";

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
              <Icon name={PHASE_ICON[state.phase]} size={22} className={checking ? "spin" : ""} />
            </span>
            <div className="update-status-text" aria-live="polite">
              <p className="update-status-title">{copy.title}</p>
              <p className="update-status-detail">{copy.detail}</p>
            </div>
          </div>

          {state.phase === "available" && (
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
            {(state.phase === "up_to_date" || state.phase === "available") && (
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
                <button type="button" className="btn btn-secondary" onClick={onClose}>
                  Close
                </button>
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
              <button type="button" className="btn btn-primary" onClick={onClose}>
                Close
              </button>
            ) : state.phase === "error" ? (
              <>
                <button type="button" className="btn btn-secondary" onClick={onClose}>
                  Close
                </button>
                <button type="button" className="btn btn-primary" onClick={onCheck}>
                  <Icon name="refresh" size={15} />
                  Retry
                </button>
              </>
            ) : (
              <button type="button" className="btn btn-secondary" onClick={onClose}>
                Close
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
