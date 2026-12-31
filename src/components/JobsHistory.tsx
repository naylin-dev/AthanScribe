import { useMemo, useState } from "react";

import { basename, formatDateTime, formatDuration, statusLabel } from "../api";
import type { Theme } from "../theme";
import type { JobStatus, ProgressEvent, TranscriptionJob } from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";

interface Props {
  jobs: TranscriptionJob[];
  loading: boolean;
  selectedJobId: string | null;
  progress: Record<string, ProgressEvent>;
  theme: Theme;
  onToggleTheme: () => void;
  onOpenJob: (jobId: string) => void;
  onRefresh: () => void;
}

const TERMINAL_STATUSES: JobStatus[] = ["completed", "failed", "cancelled"];

function isTerminal(status: JobStatus): boolean {
  return TERMINAL_STATUSES.includes(status);
}

function StatusBadge({ job, percent }: { job: TranscriptionJob; percent: number | null }) {
  if (job.status === "completed") {
    return (
      <span className="badge badge-success">
        <Icon name="check_circle" size={13} />
        <span className="label-sm">Completed</span>
      </span>
    );
  }
  if (job.status === "failed") {
    return (
      <span className="badge badge-error">
        <Icon name="error" size={13} />
        <span className="label-sm">Failed</span>
      </span>
    );
  }
  if (job.status === "cancelled") {
    return (
      <span className="badge badge-status">
        <span className="label-sm">Cancelled</span>
      </span>
    );
  }
  return (
    <span className="badge badge-accent">
      <span className="badge-dot" aria-hidden="true" />
      <span className="label-sm">
        {percent !== null ? `Running · ${percent}%` : statusLabel(job.status)}
      </span>
    </span>
  );
}

export default function JobsHistory({
  jobs,
  loading,
  selectedJobId,
  progress,
  theme,
  onToggleTheme,
  onOpenJob,
  onRefresh,
}: Props) {
  const [filter, setFilter] = useState("");
  const query = filter.trim().toLowerCase();
  const filtered = useMemo(
    () =>
      query === ""
        ? jobs
        : jobs.filter((job) => basename(job.source_path).toLowerCase().includes(query)),
    [jobs, query],
  );
  const countLabel =
    query === ""
      ? `Showing ${jobs.length} local job${jobs.length === 1 ? "" : "s"}`
      : `Showing ${filtered.length} of ${jobs.length} local jobs`;

  return (
    <>
      <ContextHeader
        title="Jobs"
        subtitle="Local transcription history"
        theme={theme}
        onToggleTheme={onToggleTheme}
      >
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          onClick={onRefresh}
          disabled={loading}
        >
          <Icon name="refresh" size={16} className={loading ? "spin" : undefined} />
          <span>{loading ? "Refreshing…" : "Refresh"}</span>
        </button>
      </ContextHeader>

      <main className="page">
        <div className="page-filter-row">
          <div className="search-field">
            <Icon name="search" size={16} className="search-icon" />
            <input
              type="search"
              className="field-input field-input-sm search-input"
              aria-label="Filter jobs by filename"
              placeholder="Filter by filename…"
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
            />
          </div>
          <span className="body-sm muted">{countLabel}</span>
        </div>

        {jobs.length === 0 ? (
          <div className="empty-card">
            <span className="empty-card-icon">
              <Icon name="history" size={22} />
            </span>
            <h3 className="title-md">No transcription jobs yet</h3>
            <p className="body-sm muted">
              Start one from the Transcribe view. Completed and failed jobs stay here on this
              device so you can reopen or export them later.
            </p>
          </div>
        ) : filtered.length === 0 ? (
          <div className="empty-card">
            <span className="empty-card-icon">
              <Icon name="search" size={22} />
            </span>
            <h3 className="title-md">No jobs match “{filter.trim()}”</h3>
            <p className="body-sm muted">Try a different part of the file name.</p>
          </div>
        ) : (
          <div className="list-card">
            {filtered.map((job) => {
              const rawPercent = progress[job.id]?.percent ?? null;
              const percent =
                rawPercent !== null && rawPercent >= 0
                  ? Math.min(100, Math.round(rawPercent))
                  : null;
              const date = formatDateTime(job.created_at).slice(0, 10);
              const duration = formatDuration(job.duration_ms);
              const subParts = duration === "-" ? [date] : [duration, date];
              const terminal = isTerminal(job.status);
              const isSelected = selectedJobId === job.id;
              return (
                <div key={job.id} className={`list-row${isSelected ? " is-selected" : ""}`}>
                  <div className="list-row-main">
                    <div className="list-row-title">
                      <span className="title-md break-all">{basename(job.source_path)}</span>
                      <StatusBadge job={job} percent={percent} />
                      {isSelected && <span className="label-sm accent-ink">Currently open</span>}
                    </div>
                    <p className="body-sm muted">
                      <span className="mono-sm">{subParts.join(" · ")}</span>
                    </p>
                    {job.status === "failed" && (
                      <p className="body-sm error-text">
                        {(job.error ?? "").trim() || "Transcription failed without a message."}
                      </p>
                    )}
                  </div>
                  <button
                    type="button"
                    className={`btn btn-sm ${
                      job.status === "completed" && isSelected ? "btn-primary" : "btn-secondary"
                    }`}
                    onClick={() => onOpenJob(job.id)}
                  >
                    <span>
                      {!terminal
                        ? "View progress"
                        : job.status === "failed"
                          ? "Inspect error"
                          : "Open transcript"}
                    </span>
                  </button>
                </div>
              );
            })}
          </div>
        )}
      </main>
    </>
  );
}
