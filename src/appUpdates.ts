import type { Platform } from "@tauri-apps/plugin-os";

const RELEASES_PAGE_URL = "https://github.com/naylin-dev/AthanScribe/releases";

export type UpdatePhase =
  | "idle"
  | "checking"
  | "up_to_date"
  | "available"
  | "downloading"
  | "downloaded"
  | "installing"
  | "error";

export type UpdateErrorOperation = "check" | "download" | "install";

const ERROR_COPY: Record<
  UpdateErrorOperation,
  { title: string; failure: (target: string) => string }
> = {
  check: {
    title: "Update check failed",
    failure: () =>
      "Could not check for updates. Try again or download the release manually from the release page.",
  },
  download: {
    title: "Update download failed",
    failure: (target) =>
      `Could not download ${target}. Try again or download the release manually from the release page.`,
  },
  install: {
    title: "Update install failed",
    failure: (target) =>
      `Could not install ${target}. Try again or download the release manually from the release page.`,
  },
};

export type PostInstallStep = "relaunch" | "expect-exit";

export interface UpdateState {
  phase: UpdatePhase;
  currentVersion: string | null;
  availableVersion: string | null;
  notes: string | null;
  downloadedBytes: number;
  totalBytes: number | null;
  error: string | null;
  errorOperation: UpdateErrorOperation | null;
}

export interface UpdateRelease {
  version: string;
  notes: string | null;
}

export type DownloadChunk =
  | { kind: "started"; contentLength: number | null }
  | { kind: "progress"; chunkLength: number };

export interface ActiveWork {
  transcriptionRunning: boolean;
  modelDownloadActive: boolean;
}

/** Fresh state for a session that has not checked for updates yet. */
export function initialUpdateState(currentVersion: string | null): UpdateState {
  return {
    phase: "idle",
    currentVersion,
    availableVersion: null,
    notes: null,
    downloadedBytes: 0,
    totalBytes: null,
    error: null,
    errorOperation: null,
  };
}

/** Trim whitespace and strip a single leading `v`/`V` from a version string. */
function normalizeVersion(version: string | null | undefined): string {
  return (version ?? "").trim().replace(/^v/i, "");
}

/** Display form of a version string, with a single leading `v`. */
export function formatVersion(version: string | null | undefined): string {
  const trimmed = normalizeVersion(version);
  if (!trimmed) return "";
  return `v${trimmed}`;
}

/** Whether the launch check should run for this build mode. */
export function shouldRunLaunchCheck(isDev: boolean): boolean {
  return !isDev;
}

/** Info toast announced when the launch check finds a newer release. */
export function launchToast(version: string | null | undefined): {
  title: string;
  message: string;
} {
  const label = formatVersion(version);
  return {
    title: "Update available",
    message: label
      ? `${label} is ready to download. Open the version pill in the header to see what changed.`
      : "A newer version is ready to download. Open the version pill in the header to see what changed.",
  };
}

/**
 * Badge shown on the header version pill only in the "available" phase. Once
 * the user starts downloading, the panel itself communicates the pending
 * install, so the badge stays hidden.
 */
export function updateBadge(state: UpdateState): { visible: boolean; label: string } {
  if (state.phase === "available") {
    return { visible: true, label: "Update available" };
  }
  return { visible: false, label: "" };
}

/** Whether a manual check can start right now. */
export function canCheckForUpdates(state: UpdateState): boolean {
  return (
    state.phase !== "checking" &&
    state.phase !== "downloading" &&
    state.phase !== "installing"
  );
}

/** GitHub release page for a known version, else the releases index. */
export function releasePageUrl(version: string | null | undefined): string {
  const trimmed = normalizeVersion(version);
  if (!trimmed) return RELEASES_PAGE_URL;
  return `${RELEASES_PAGE_URL}/tag/v${encodeURIComponent(trimmed)}`;
}

/** Begin a check when the current phase allows one. */
export function startCheck(state: UpdateState): UpdateState {
  if (!canCheckForUpdates(state)) return state;
  return { ...state, phase: "checking", error: null, errorOperation: null };
}

/** Reset download progress and error fields carried between update phases. */
function clearTransient(state: UpdateState): UpdateState {
  return { ...state, downloadedBytes: 0, totalBytes: null, error: null, errorOperation: null };
}

/** Apply a finished check: a release is available, or the app is current. */
export function nextCheckState(state: UpdateState, release: UpdateRelease | null): UpdateState {
  if (!release) {
    return {
      ...clearTransient(state),
      phase: "up_to_date",
      availableVersion: null,
      notes: null,
    };
  }
  return {
    ...clearTransient(state),
    phase: "available",
    availableVersion: release.version,
    notes: release.notes,
  };
}

/** Whether an operation can start from its ready phase or a retry of that operation. */
function canStartOperation(
  state: UpdateState,
  operation: UpdateErrorOperation,
  readyPhase: UpdatePhase,
): boolean {
  return (
    state.phase === readyPhase ||
    (state.phase === "error" && state.errorOperation === operation)
  );
}

/** Whether a download can start: an available update or a failed download retry. */
export function canStartDownload(state: UpdateState): boolean {
  return canStartOperation(state, "download", "available");
}

/** Begin downloading from an available update or a failed download. */
export function startDownload(state: UpdateState): UpdateState {
  if (!canStartDownload(state)) return state;
  return { ...clearTransient(state), phase: "downloading" };
}

/** Apply one chunk event from the updater download stream. */
export function nextDownloadState(state: UpdateState, chunk: DownloadChunk): UpdateState {
  if (state.phase !== "downloading") return state;
  switch (chunk.kind) {
    case "started":
      return {
        ...state,
        downloadedBytes: 0,
        totalBytes:
          chunk.contentLength !== null && chunk.contentLength > 0 ? chunk.contentLength : null,
      };
    case "progress":
      return {
        ...state,
        downloadedBytes: state.downloadedBytes + Math.max(0, chunk.chunkLength),
      };
    default:
      return state;
  }
}

/**
 * Mark the download complete once the download call itself resolves, which is
 * when the verified bytes are actually installed-ready.
 */
export function completeDownload(state: UpdateState): UpdateState {
  if (state.phase !== "downloading") return state;
  return { ...state, phase: "downloaded" };
}

/** Record a check, download or install failure while keeping the target version. */
export function failUpdate(
  state: UpdateState,
  operation: UpdateErrorOperation,
  message: string,
): UpdateState {
  return { ...state, phase: "error", error: message, errorOperation: operation };
}

/** Whether an install can start: a downloaded update or a failed install retry. */
export function canStartInstall(state: UpdateState): boolean {
  return canStartOperation(state, "install", "downloaded");
}

/** Begin installing from a downloaded update or a failed install. */
export function startInstall(state: UpdateState): UpdateState {
  if (!canStartInstall(state)) return state;
  return { ...state, phase: "installing", error: null, errorOperation: null };
}

/** Which operation a Retry action should repeat, or null when not in error. */
export function retryOperation(state: UpdateState): UpdateErrorOperation | null {
  if (state.phase !== "error") return null;
  return state.errorOperation ?? "check";
}

/** Download completion percentage, or null while the total size is unknown. */
export function downloadPercent(
  downloadedBytes: number,
  totalBytes: number | null,
): number | null {
  if (totalBytes === null || totalBytes <= 0) return null;
  const ratio = (Math.max(0, downloadedBytes) / totalBytes) * 100;
  return Math.min(100, Math.floor(ratio));
}

/** Whether Install and restart can run right now, with a reason when blocked. */
export function canInstallUpdate(
  state: UpdateState,
  work: ActiveWork,
): { allowed: boolean; reason: string | null } {
  if (state.phase === "installing") {
    return { allowed: false, reason: "Installation is already in progress." };
  }
  if (!canStartInstall(state)) {
    return { allowed: false, reason: "The update has not finished downloading." };
  }
  if (work.transcriptionRunning) {
    return {
      allowed: false,
      reason: "A transcription job is running and must finish or be cancelled before installing.",
    };
  }
  if (work.modelDownloadActive) {
    return {
      allowed: false,
      reason: "A model download is in progress and must finish before installing.",
    };
  }
  return { allowed: true, reason: null };
}

/** How the app finishes an install on the current platform. */
export function postInstallStep(platform: Platform | null | undefined): PostInstallStep {
  return platform === "windows" ? "expect-exit" : "relaunch";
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
      const available = normalizeVersion(state.availableVersion);
      return {
        title: available ? `Version ${available} is available` : "A newer version is available",
        detail: "A newer release of AthanScribe is ready to download.",
      };
    }
    case "downloading": {
      const target = formatVersion(state.availableVersion);
      return {
        title: target ? `Downloading ${target}…` : "Downloading update…",
        detail: "You can close and reopen this dialog without losing download progress.",
      };
    }
    case "downloaded": {
      const target = formatVersion(state.availableVersion);
      return {
        title: target ? `${target} is downloaded and ready` : "Update is downloaded and ready",
        detail: "Install now to update AthanScribe. The app will close and reopen automatically.",
      };
    }
    case "installing": {
      const target = formatVersion(state.availableVersion);
      return {
        title: target ? `Installing ${target}…` : "Installing update…",
        detail: "AthanScribe will close and restart automatically when installation completes.",
      };
    }
    case "error": {
      const target = formatVersion(state.availableVersion) || "the update";
      const failure = ERROR_COPY[state.errorOperation ?? "check"] ?? ERROR_COPY.check;
      return {
        title: failure.title,
        detail: state.error ?? failure.failure(target),
      };
    }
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
