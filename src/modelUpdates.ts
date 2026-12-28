import type { HfModelUpdateOutcome, HfModelUpdateState } from "./types";

/** Map update-check results by model id. */
export function updateStatesById(
  states: readonly HfModelUpdateState[],
): Record<string, HfModelUpdateState> {
  const map: Record<string, HfModelUpdateState> = {};
  for (const state of states) {
    map[state.model_id] = state;
  }
  return map;
}

/** Badge shown on a model card when its repository has a newer revision. */
export function updateBadge(state: HfModelUpdateState | null | undefined): {
  visible: boolean;
  label: string;
} {
  if (state?.update_available) {
    return { visible: true, label: "Update available" };
  }
  return { visible: false, label: "" };
}

/** Whether the explicit Update action can run right now. */
export function canRunUpdate(
  state: HfModelUpdateState | null | undefined,
  busyReason: string | null,
  updating: boolean,
): { allowed: boolean; reason: string | null } {
  if (!state?.update_available) {
    return { allowed: false, reason: "Model is up to date." };
  }
  if (updating) {
    return { allowed: false, reason: "An update is already in progress." };
  }
  if (busyReason) {
    return { allowed: false, reason: busyReason };
  }
  return { allowed: true, reason: null };
}

/** Whether an update result means the user must re-pick files upstream. */
export function shouldReopenRepoBrowser(outcome: HfModelUpdateOutcome): boolean {
  return outcome.needs_repick && outcome.missing_files.length > 0;
}
