const RELEASES_PAGE_URL = "https://github.com/naylin-dev/AthanScribe/releases";

export type UpdatePhase = "idle" | "checking" | "up_to_date" | "available" | "error";

export interface UpdateState {
  phase: UpdatePhase;
  currentVersion: string | null;
  availableVersion: string | null;
  notes: string | null;
  error: string | null;
}

/** Fresh state for a session that has not checked for updates yet. */
export function initialUpdateState(currentVersion: string | null): UpdateState {
  return {
    phase: "idle",
    currentVersion,
    availableVersion: null,
    notes: null,
    error: null,
  };
}

/** Display form of a version string, with a single leading `v`. */
export function formatVersion(version: string | null | undefined): string {
  const trimmed = (version ?? "").trim();
  if (!trimmed) return "";
  return `v${trimmed.replace(/^v/i, "")}`;
}

/** Whether the launch check should run for this build mode. */
export function shouldRunLaunchCheck(isDev: boolean): boolean {
  return !isDev;
}

/** Badge shown on the header version pill when an update is available. */
export function updateBadge(state: UpdateState): { visible: boolean; label: string } {
  if (state.phase === "available") {
    return { visible: true, label: "Update available" };
  }
  return { visible: false, label: "" };
}

/** Whether a manual check can start right now. */
export function canCheckForUpdates(state: UpdateState): boolean {
  return state.phase !== "checking";
}

/** GitHub release page for a known version, else the releases index. */
export function releasePageUrl(version: string | null | undefined): string {
  const trimmed = (version ?? "").trim().replace(/^v/i, "");
  if (!trimmed) return RELEASES_PAGE_URL;
  return `${RELEASES_PAGE_URL}/tag/v${encodeURIComponent(trimmed)}`;
}

/** Headline and supporting text for the current update phase. */
export function statusCopy(state: UpdateState): { title: string; detail: string } {
  switch (state.phase) {
    case "checking":
      return {
        title: "Checking for updates…",
        detail: "You can close this dialog while the check finishes.",
      };
    case "up_to_date": {
      const current = formatVersion(state.currentVersion);
      return {
        title: "You’re up to date",
        detail: current
          ? `AthanScribe ${current} is the newest version available.`
          : "AthanScribe is on the newest version available.",
      };
    }
    case "available": {
      const available = (state.availableVersion ?? "").trim().replace(/^v/i, "");
      return {
        title: available ? `Version ${available} is available` : "A newer version is available",
        detail: "A newer release of AthanScribe is ready to download.",
      };
    }
    case "error":
      return {
        title: "Update check failed",
        detail:
          state.error ??
          "Could not check for updates. Try again or download the release manually from the release page.",
      };
    case "idle":
    default:
      return {
        title: "Updates have not been checked yet",
        detail:
          "Check whether a newer version of AthanScribe is available. Nothing is downloaded automatically.",
      };
  }
}

/** Release notes as displayable text, with a fallback when the release has none. */
export function releaseNotesText(notes: string | null | undefined): string {
  const trimmed = (notes ?? "").trim();
  return trimmed || "No release notes were provided for this release.";
}
