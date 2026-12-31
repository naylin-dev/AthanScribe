import { useEffect, useState } from "react";

import { basename, formatDuration } from "../api";
import type { Theme } from "../theme";
import type { AudioProbe, PipelineStage, ProgressEvent } from "../types";
import ContextHeader from "./ContextHeader";
import Icon from "./Icon";

interface Props {
  progress: ProgressEvent | null;
  fileName: string;
  probe: AudioProbe | null;
  modelName: string;
  modelRuntimeText: string;
  startedAt: number | null;
  canCancel: boolean;
  theme: Theme;
  onToggleTheme: () => void;
  onCancel: () => void;
}

const STAGES: { stage: PipelineStage; label: string }[] = [
  { stage: "preprocessing", label: "Preparing" },
  { stage: "transcribing", label: "Transcribing" },
  { stage: "merging", label: "Merging" },
  { stage: "persisting", label: "Saving" },
];

const STAGE_ORDER: PipelineStage[] = STAGES.map((item) => item.stage);

function stageState(
  item: PipelineStage,
  progress: ProgressEvent | null,
  terminal: boolean,
): "done" | "active" | "pending" {
  if (!progress) return item === "preprocessing" ? "active" : "pending";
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
  return STAGE_ORDER.indexOf(item) < STAGE_ORDER.indexOf(progress.stage) ? "done" : "pending";
}

/** `MM:SS` (or `H:MM:SS` past an hour) for elapsed and remaining time. */
export function formatElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  const pad = (value: number) => String(value).padStart(2, "0");
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${pad(minutes)}:${pad(seconds)}`;
}

function audioMeta(probe: AudioProbe | null): string {
  if (!probe) return "Audio metadata unavailable";
  const format = probe.format_name.split(",").pop()?.trim().toUpperCase() || "Audio";
  const rate =
    probe.sample_rate >= 1000
      ? `${Math.round(probe.sample_rate / 1000)} kHz`
      : `${probe.sample_rate} Hz`;
  return `${formatDuration(probe.duration_ms)} · ${format} · ${rate}`;
}

export default function TranscribeRunning({
  progress,
  fileName,
  probe,
  modelName,
  modelRuntimeText,
  startedAt,
  canCancel,
  theme,
  onToggleTheme,
  onCancel,
}: Props) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const terminal =
    progress !== null &&
    (progress.stage === "completed" ||
      progress.stage === "failed" ||
      progress.stage === "cancelled");
  const percent = progress ? Math.max(0, Math.min(100, progress.percent)) : 0;
  const hasChunks = progress !== null && progress.total_chunks > 0;
  const elapsedMs = startedAt !== null ? Math.max(0, now - startedAt) : 0;
  const remainingMs =
    hasChunks && percent > 0 && percent < 100
      ? (elapsedMs * (100 - percent)) / percent
      : null;

  const chunkLabel = hasChunks
    ? `Chunk ${Math.min(progress?.current_chunk ?? 0, progress?.total_chunks ?? 0)} of ${progress?.total_chunks}`
    : progress?.stage === "merging"
      ? "Merging chunks…"
      : progress?.stage === "persisting"
        ? "Saving transcript…"
        : progress?.message
          ? progress.message
          : "Preparing audio…";

  return (
    <>
      <ContextHeader
        title="Transcribing audio"
        badge={
          <span className="badge badge-accent">
            <span className="label-sm">Transcribing</span>
          </span>
        }
        theme={theme}
        onToggleTheme={onToggleTheme}
      />
      <main className="running-grid">
        <aside aria-label="Active job summary" className="running-rail">
          <div className="stack-xs">
            <span className="label-sm muted">Active job</span>
            <p className="title-md break-all">{basename(fileName)}</p>
            <p className="mono-sm mono-muted mono-muted-strong">{audioMeta(probe)}</p>
          </div>
          <div className="running-rail-divider">
            <span className="label-sm muted">Model</span>
            <p className="body-md strong">{modelName}</p>
            <p className="body-sm muted">{modelRuntimeText}</p>
          </div>
        </aside>

        <section aria-label="Transcription progress" className="running-main">
          <div className="running-main-inner">
            <div className="stack-xs">
              <h2 className="headline-md">Transcribing segments</h2>
              <p className="body-md muted">
                Decoding Burmese speech locally. You can switch to Jobs or Models while this runs.
              </p>
            </div>

            <ol aria-label="Transcription stages" className="stage-stepper">
              {STAGES.map((item) => {
                const state = stageState(item.stage, progress, terminal);
                return (
                  <li key={item.stage} className={`stage-step stage-step-${state}`}>
                    {state === "done" ? (
                      <span className="stage-step-label stage-step-done">
                        <Icon name="check_circle" size={15} />
                        <span className="label-md">{item.label}</span>
                      </span>
                    ) : state === "active" ? (
                      <span className="stage-step-label stage-step-active">
                        <Icon name="graphic_eq" size={15} />
                        <span className="label-md">{item.label}</span>
                      </span>
                    ) : (
                      <span className="label-md muted">{item.label}</span>
                    )}
                  </li>
                );
              })}
            </ol>

            <div className="progress-card">
              <div className="progress-card-top">
                <span className="title-md">{chunkLabel}</span>
                <span className="mono-md progress-percent">
                  {hasChunks ? `${percent}%` : "…"}
                </span>
              </div>
              <div
                className="progress-track"
                role="progressbar"
                aria-label="Transcription progress"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={hasChunks ? percent : undefined}
              >
                <div className="progress-fill" style={{ width: `${percent}%` }} />
              </div>
              <div className="progress-metrics">
                <span className="mono-sm mono-muted mono-muted-strong">
                  Elapsed: {formatElapsed(elapsedMs)}
                </span>
                <span className="mono-sm mono-muted mono-muted-strong">
                  Est. remaining: {remainingMs === null ? "—" : formatElapsed(remainingMs)}
                </span>
              </div>
            </div>

            {canCancel && (
              <div className="row-between">
                <button type="button" className="btn btn-secondary btn-sm" onClick={onCancel}>
                  <span>Cancel transcription</span>
                </button>
              </div>
            )}
          </div>
        </section>
      </main>
    </>
  );
}
