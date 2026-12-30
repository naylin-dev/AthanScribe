import type { PipelineStage, ProgressEvent } from "../types";
import Icon from "./Icon";

interface Props {
  progress: ProgressEvent;
  canCancel: boolean;
  onCancel: () => void;
}

const STAGE_LABELS: Record<PipelineStage, string> = {
  preprocessing: "Preprocessing",
  transcribing: "Transcribing",
  merging: "Merging",
  persisting: "Persisting",
  completed: "Completed",
  failed: "Failed",
  cancelled: "Cancelled",
};

const STAGES: { stage: PipelineStage; label: string; hint: string }[] = [
  { stage: "preprocessing", label: "Preprocessing", hint: "16 kHz mono" },
  { stage: "transcribing", label: "Transcribing", hint: "" },
  { stage: "merging", label: "Merging", hint: "Overlap dedup" },
  { stage: "persisting", label: "Persisting", hint: "SQLite" },
];

const STAGE_ORDER: PipelineStage[] = [
  "preprocessing",
  "transcribing",
  "merging",
  "persisting",
];

function stageState(
  item: PipelineStage,
  progress: ProgressEvent,
  terminal: boolean,
): "done" | "active" | "pending" {
  if (progress.stage === "completed") return "done";
  if (progress.stage === "failed" || progress.stage === "cancelled") {
    // Stages finished before the failure/cancel keep their check mark.
    const fullyTranscribed =
      progress.total_chunks > 0 && progress.current_chunk >= progress.total_chunks;
    if (item === "preprocessing") return progress.total_chunks > 0 ? "done" : "pending";
    if (item === "transcribing") return fullyTranscribed ? "done" : "pending";
    return "pending";
  }
  if (!terminal && progress.stage === item) return "active";
  const currentIndex = STAGE_ORDER.indexOf(progress.stage);
  const itemIndex = STAGE_ORDER.indexOf(item);
  return itemIndex < currentIndex ? "done" : "pending";
}

export default function JobProgressBar({ progress, canCancel, onCancel }: Props) {
  const terminal =
    progress.stage === "completed" ||
    progress.stage === "failed" ||
    progress.stage === "cancelled";
  const percent = Math.max(0, Math.min(100, progress.percent));
  const statusClass =
    progress.stage === "completed"
      ? "pill-success"
      : progress.stage === "failed"
        ? "pill-error"
        : progress.stage === "cancelled"
          ? "pill-warning"
          : "pill-teal";

  return (
    <section className="rail-section">
      <div className="section-head">
        <h2>{terminal ? "Latest run" : "Live job progress"}</h2>
        <span className={`pill pill-dot ${statusClass}`}>{STAGE_LABELS[progress.stage]}</span>
      </div>

      <div className={`progress-card stage-${progress.stage}`}>
        <div className="progress-stats">
          <span className="mono progress-chunks">
            {progress.total_chunks > 0
              ? `Chunk ${Math.min(progress.current_chunk, progress.total_chunks)} / ${progress.total_chunks}`
              : progress.stage === "preprocessing"
                ? "Preparing audio…"
                : progress.message
                  ? "Job ended"
                  : "Waiting…"}
          </span>
          {progress.stage === "preprocessing" ? (
            <span className="mono progress-percent" aria-hidden="true" />
          ) : (
            <span className="mono progress-percent">{percent}%</span>
          )}
        </div>

        <div
          className="progress-track"
          role="progressbar"
          aria-label="Transcription job progress"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={progress.stage === "preprocessing" ? undefined : percent}
        >
          <div
            className={`progress-fill ${progress.stage === "preprocessing" ? "is-indeterminate" : ""}`}
            // Dynamic width is the only inline style the UI needs; the CSP in
            // src-tauri/tauri.conf.json allows style-src 'unsafe-inline' for it
            // (script-src stays 'self' with no unsafe-inline or unsafe-eval).
            style={progress.stage === "preprocessing" ? undefined : { width: `${percent}%` }}
          />
        </div>

        <ul className="stage-list">
          {STAGES.map((item) => {
            const state = stageState(item.stage, progress, terminal);
            const hint =
              item.stage === "transcribing" && progress.total_chunks > 0
                ? `${progress.current_chunk} / ${progress.total_chunks}`
                : item.hint;
            return (
              <li key={item.stage} className={`stage-row stage-${state}`}>
                <span className="stage-icon">
                  {state === "done" ? (
                    <Icon name="checkCircle" size={15} />
                  ) : state === "active" ? (
                    <Icon
                      name={progress.stage === "transcribing" ? "loader" : "circle"}
                      size={15}
                      className={progress.stage === "transcribing" ? "spin" : undefined}
                    />
                  ) : (
                    <Icon name="circle" size={15} />
                  )}
                </span>
                <span className="stage-label">{item.label}</span>
                <span className="stage-hint mono">{hint}</span>
              </li>
            );
          })}
        </ul>

        {progress.message && (
          <p className={`progress-message ${progress.stage === "failed" ? "is-error" : ""}`}>
            {progress.message}
          </p>
        )}

        {canCancel && !terminal && (
          <button type="button" className="btn btn-danger btn-block" onClick={onCancel}>
            <Icon name="xCircle" size={15} />
            Cancel job
          </button>
        )}
      </div>
    </section>
  );
}
