import { basename, formatDateTime, formatTimestamp, statusLabel } from "../api";
import type { JobStatus, TranscriptionJob } from "../types";
import Icon, { type IconName } from "./Icon";

interface Props {
  jobs: TranscriptionJob[];
  loading: boolean;
  onOpenJob: (jobId: string) => void;
  onRefresh: () => void;
}

const STATUS_ICONS: Record<JobStatus, IconName> = {
  queued: "clock",
  preprocessing: "sliders",
  transcribing: "waveform",
  merging: "layers",
  completed: "fileAudio",
  failed: "alertTriangle",
  cancelled: "xCircle",
};

function statusSubline(job: TranscriptionJob): string {
  if (job.status === "failed" && job.error) return job.error;
  switch (job.status) {
    case "queued":
      return "Waiting in local queue";
    case "preprocessing":
      return "Transcoding to 16 kHz mono";
    case "transcribing":
      return "Transcribing audio chunks";
    case "merging":
      return "De-duplicating chunk overlaps";
    case "completed":
      return "Transcription completed (open to review and edit)";
    case "failed":
      return "Transcription failed";
    case "cancelled":
      return "Cancelled";
    default:
      return statusLabel(job.status);
  }
}

export default function JobsHistory({ jobs, loading, onOpenJob, onRefresh }: Props) {
  return (
    <>
      <div className="page-head">
        <div>
          <h1>Jobs history</h1>
          <p className="page-sub">
            All local transcription jobs, newest first. Click any job to open it in the Transcribe
            editor.
          </p>
        </div>
        <div className="page-actions">
          <button type="button" className="btn btn-secondary" onClick={onRefresh} disabled={loading}>
            <Icon name="refresh" size={15} />
            {loading ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </div>

      {jobs.length === 0 ? (
        <div className="empty-card">
          <span className="empty-icon">
            <Icon name="history" size={22} />
          </span>
          <h3>No transcription jobs yet</h3>
          <p>
            Start one from the Transcribe tab. Completed and failed jobs stay here on this device
            so you can reopen or export them later.
          </p>
        </div>
      ) : (
        <ul className="job-list">
          {jobs.map((job) => (
            <li key={job.id}>
              <button
                type="button"
                className={`job-row job-${job.status}`}
                onClick={() => onOpenJob(job.id)}
              >
                <span className="job-icon">
                  <Icon name={STATUS_ICONS[job.status]} size={19} />
                </span>
                <span className="job-main">
                  <span className="job-name">{basename(job.source_path)}</span>
                  <span className={`job-sub ${job.status === "failed" ? "is-error" : ""}`}>
                    {statusSubline(job)}
                  </span>
                </span>
                <span className="mono job-duration">
                  {job.duration_ms !== null ? formatTimestamp(job.duration_ms) : "-"}
                </span>
                <span className="mono job-date">{formatDateTime(job.created_at)}</span>
                <span className={`pill pill-dot job-status status-${job.status}`}>
                  {statusLabel(job.status)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
