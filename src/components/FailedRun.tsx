import { basename } from "../api";
import type { Theme } from "../theme";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";

interface Props {
  fileName: string;
  error: string | null;
  modelName: string | null;
  theme: Theme;
  onToggleTheme: () => void;
  onChooseModel: () => void;
  onReturnToJobs: () => void;
}

/** Terminal state for a job that failed before producing a transcript. */
export default function FailedRun({
  fileName,
  error,
  modelName,
  theme,
  onToggleTheme,
  onChooseModel,
  onReturnToJobs,
}: Props) {
  const message = (error ?? "").trim() || "The transcription job ended without an error message.";
  const diagnostic = modelName ? `${message}\nModel: ${modelName}` : message;

  return (
    <>
      <ContextHeader
        title={basename(fileName)}
        badge={
          <span className="badge badge-error" role="status">
            <Icon name="error" size={14} />
            <span className="label-sm">Failed</span>
          </span>
        }
        theme={theme}
        onToggleTheme={onToggleTheme}
      />
      <main className="view-center">
        <div className="stack-lg failed-shell">
          <div role="alert" className="error-card">
            <div className="error-card-head">
              <Icon name="error" size={20} />
              <h2 className="title-lg">Transcription could not complete</h2>
            </div>
            <p className="body-md muted">
              The job stopped before any transcript segments were saved. Review the diagnostic
              below, then start again with another model.
            </p>
          </div>

          <div className="diagnostic-card">
            <span className="label-md muted">Runtime diagnostic</span>
            <pre className="diagnostic-text">{diagnostic}</pre>
          </div>

          <div className="row-wrap">
            <button type="button" className="btn btn-primary" onClick={onChooseModel}>
              <Icon name="tune" size={18} />
              <span>Choose another model</span>
            </button>
            <button type="button" className="btn btn-secondary" onClick={onReturnToJobs}>
              <Icon name="history" size={18} />
              <span>Return to Jobs</span>
            </button>
          </div>
        </div>
      </main>
    </>
  );
}
