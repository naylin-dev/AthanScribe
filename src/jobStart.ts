/**
 * Decide how the Transcribe rail should treat a job that has just resolved
 * from `createAndStartJob`.
 *
 * A backend job can emit a terminal progress event (`failed`, `cancelled`,
 * `completed`) before `createAndStartJob` resolves — for example when the
 * model check fails immediately. Marking the job active afterwards would
 * re-lock the audio rail as "Transcription in progress" with no running task.
 */
import type { PipelineStage } from "./types";

export interface StartRaceState {
  /** Job id returned by `createAndStartJob`. */
  jobId: string;
  /** Model used for the job, or `null` for the offline mock transcriber. */
  modelId: string | null;
  /** Job ids for which a terminal progress event already arrived. */
  finishedJobIds: ReadonlySet<string>;
  /**
   * Job status read back from the backend after the start call resolved, when
   * available; a terminal status finishes the job even without an event yet.
   */
  jobStatus?: string | null;
}

export type StartOutcome =
  | { kind: "active"; jobId: string; modelId: string | null; startStage: PipelineStage }
  | { kind: "finished"; jobId: string };

const TERMINAL_JOB_STATUSES: ReadonlySet<string> = new Set([
  "completed",
  "failed",
  "cancelled",
]);

export function resolveStartOutcome({
  jobId,
  modelId,
  finishedJobIds,
  jobStatus = null,
}: StartRaceState): StartOutcome {
  if (finishedJobIds.has(jobId) || (jobStatus !== null && TERMINAL_JOB_STATUSES.has(jobStatus))) {
    return { kind: "finished", jobId };
  }
  return { kind: "active", jobId, modelId, startStage: "preprocessing" };
}
