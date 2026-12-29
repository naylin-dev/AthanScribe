import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/appUpdates.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const {
  canCheckForUpdates,
  canInstallUpdate,
  canStartDownload,
  canStartInstall,
  completeDownload,
  downloadPercent,
  failUpdate,
  formatVersion,
  initialUpdateState,
  launchToast,
  nextCheckState,
  nextDownloadState,
  postInstallStep,
  releaseNotesText,
  releasePageUrl,
  retryOperation,
  shouldRunLaunchCheck,
  startCheck,
  startDownload,
  startInstall,
  statusCopy,
  updateBadge,
} = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);

const baseState = initialUpdateState("1.4.2");
const idleWork = { transcriptionRunning: false, modelDownloadActive: false };
const downloadedState = {
  ...baseState,
  phase: "downloaded",
  availableVersion: "1.5.0",
  downloadedBytes: 1200,
  totalBytes: 1200,
};

test("initial state is unchecked and keeps the current version", () => {
  const state = initialUpdateState("1.4.2");
  assert.equal(state.phase, "idle");
  assert.equal(state.currentVersion, "1.4.2");
  assert.equal(state.availableVersion, null);
  assert.equal(state.notes, null);
  assert.equal(state.error, null);
  assert.equal(state.errorOperation, null);
  assert.equal(state.downloadedBytes, 0);
  assert.equal(state.totalBytes, null);
  assert.equal(initialUpdateState(null).currentVersion, null);
});

test("version labels keep a single leading v", () => {
  assert.equal(formatVersion("1.4.2"), "v1.4.2");
  assert.equal(formatVersion("v1.5.0"), "v1.5.0");
  assert.equal(formatVersion(" 1.5.0 "), "v1.5.0");
  assert.equal(formatVersion(""), "");
  assert.equal(formatVersion(null), "");
});

test("badge only shows for an available update", () => {
  assert.deepEqual(updateBadge(baseState), { visible: false, label: "" });
  assert.deepEqual(updateBadge({ ...baseState, phase: "checking" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge({ ...baseState, phase: "up_to_date" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge({ ...baseState, phase: "error" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge({ ...baseState, phase: "downloading" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge(downloadedState), { visible: false, label: "" });
  assert.deepEqual(updateBadge({ ...baseState, phase: "installing" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(
    updateBadge({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    { visible: true, label: "Update available" },
  );
});

test("release page targets the tagged release when a version is known", () => {
  assert.equal(
    releasePageUrl("1.5.0"),
    "https://github.com/naylin-dev/AthanScribe/releases/tag/v1.5.0",
  );
  assert.equal(
    releasePageUrl("v1.5.0"),
    "https://github.com/naylin-dev/AthanScribe/releases/tag/v1.5.0",
  );
  assert.equal(releasePageUrl(null), "https://github.com/naylin-dev/AthanScribe/releases");
  assert.equal(releasePageUrl(""), "https://github.com/naylin-dev/AthanScribe/releases");
  assert.equal(releasePageUrl("   "), "https://github.com/naylin-dev/AthanScribe/releases");
});

test("launch check is skipped in development builds", () => {
  assert.equal(shouldRunLaunchCheck(true), false);
  assert.equal(shouldRunLaunchCheck(false), true);
});

test("launch toast names the version found at launch", () => {
  assert.deepEqual(launchToast("1.5.0"), {
    title: "Update available",
    message: "v1.5.0 is ready to download. Open the version pill in the header to see what changed.",
  });
  assert.deepEqual(launchToast("v1.5.0"), {
    title: "Update available",
    message: "v1.5.0 is ready to download. Open the version pill in the header to see what changed.",
  });
  assert.deepEqual(launchToast(null), {
    title: "Update available",
    message:
      "A newer version is ready to download. Open the version pill in the header to see what changed.",
  });
  assert.deepEqual(launchToast(""), {
    title: "Update available",
    message:
      "A newer version is ready to download. Open the version pill in the header to see what changed.",
  });
});

test("checking is blocked while a check, download or install is in flight", () => {
  assert.equal(canCheckForUpdates(baseState), true);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "checking" }), false);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "downloading" }), false);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "installing" }), false);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "up_to_date" }), true);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "error" }), true);
  assert.equal(
    canCheckForUpdates({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    true,
  );
  assert.equal(canCheckForUpdates(downloadedState), true);
});

test("status copy describes each phase in plain language", () => {
  assert.deepEqual(statusCopy(baseState), {
    title: "Updates have not been checked yet",
    detail:
      "Check whether a newer version of AthanScribe is available. Nothing is downloaded automatically.",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "checking" }), {
    title: "Checking for updates…",
    detail: "You can close this dialog while the check finishes.",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "up_to_date" }), {
    title: "You’re up to date",
    detail: "AthanScribe v1.4.2 is the newest version available.",
  });
  assert.deepEqual(statusCopy({ ...baseState, currentVersion: null, phase: "up_to_date" }), {
    title: "You’re up to date",
    detail: "AthanScribe is on the newest version available.",
  });
  assert.deepEqual(
    statusCopy({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    {
      title: "Version 1.5.0 is available",
      detail: "A newer release of AthanScribe is ready to download.",
    },
  );
  assert.deepEqual(
    statusCopy({
      ...baseState,
      phase: "downloading",
      availableVersion: "1.5.0",
      downloadedBytes: 64,
      totalBytes: 100,
    }),
    {
      title: "Downloading v1.5.0…",
      detail: "You can close and reopen this dialog without losing download progress.",
    },
  );
  assert.deepEqual(statusCopy({ ...baseState, phase: "downloading" }), {
    title: "Downloading update…",
    detail: "You can close and reopen this dialog without losing download progress.",
  });
  assert.deepEqual(statusCopy(downloadedState), {
    title: "v1.5.0 is downloaded and ready",
    detail: "Install now to update AthanScribe. The app will close and reopen automatically.",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "downloaded" }), {
    title: "Update is downloaded and ready",
    detail: "Install now to update AthanScribe. The app will close and reopen automatically.",
  });
  assert.deepEqual(
    statusCopy({ ...baseState, phase: "installing", availableVersion: "1.5.0" }),
    {
      title: "Installing v1.5.0…",
      detail: "AthanScribe will close and restart automatically when installation completes.",
    },
  );
  assert.deepEqual(statusCopy({ ...baseState, phase: "error", error: "network unreachable" }), {
    title: "Update check failed",
    detail: "network unreachable",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "error" }), {
    title: "Update check failed",
    detail:
      "Could not check for updates. Try again or download the release manually from the release page.",
  });
  assert.deepEqual(
    statusCopy({
      ...baseState,
      phase: "error",
      errorOperation: "download",
      availableVersion: "1.5.0",
    }),
    {
      title: "Update download failed",
      detail:
        "Could not download v1.5.0. Try again or download the release manually from the release page.",
    },
  );
  assert.deepEqual(
    statusCopy({
      ...baseState,
      phase: "error",
      errorOperation: "install",
      availableVersion: "1.5.0",
    }),
    {
      title: "Update install failed",
      detail:
        "Could not install v1.5.0. Try again or download the release manually from the release page.",
    },
  );
  assert.deepEqual(
    statusCopy({
      ...baseState,
      phase: "error",
      errorOperation: "download",
      error: "connection interrupted",
    }),
    { title: "Update download failed", detail: "connection interrupted" },
  );
});

test("release notes fall back when a release has none", () => {
  assert.equal(releaseNotesText("  Faster decoding\n- Fixes  "), "Faster decoding\n- Fixes");
  assert.equal(releaseNotesText(""), "No release notes were provided for this release.");
  assert.equal(releaseNotesText(null), "No release notes were provided for this release.");
});

test("download percentage is omitted when the total is unknown", () => {
  assert.equal(downloadPercent(0, null), null);
  assert.equal(downloadPercent(100, null), null);
  assert.equal(downloadPercent(100, 0), null);
  assert.equal(downloadPercent(100, -50), null);
  assert.equal(downloadPercent(0, 200), 0);
  assert.equal(downloadPercent(50, 200), 25);
  assert.equal(downloadPercent(64, 100), 64);
  assert.equal(downloadPercent(1, 3), 33);
  assert.equal(downloadPercent(150, 100), 100);
  assert.equal(downloadPercent(-10, 100), 0);
});

test("download and install eligibility predicates share the retry rules", () => {
  const available = { ...baseState, phase: "available", availableVersion: "1.5.0" };
  const downloadError = {
    ...baseState,
    phase: "error",
    errorOperation: "download",
    availableVersion: "1.5.0",
  };
  const checkError = { ...baseState, phase: "error", errorOperation: "check" };
  const installError = {
    ...downloadedState,
    phase: "error",
    errorOperation: "install",
  };

  assert.equal(canStartDownload(available), true);
  assert.equal(canStartDownload(downloadError), true);
  assert.equal(canStartDownload(baseState), false);
  assert.equal(canStartDownload(downloadedState), false);
  assert.equal(canStartDownload(installError), false);
  assert.equal(canStartDownload(checkError), false);

  assert.equal(canStartInstall(downloadedState), true);
  assert.equal(canStartInstall(installError), true);
  assert.equal(canStartInstall(baseState), false);
  assert.equal(canStartInstall(available), false);
  assert.equal(canStartInstall(downloadError), false);
  assert.equal(canStartInstall(checkError), false);
});

test("check transitions only run when a check is allowed", () => {
  const started = startCheck(baseState);
  assert.equal(started.phase, "checking");
  assert.equal(started.error, null);
  assert.equal(started.errorOperation, null);

  const busy = { ...baseState, phase: "downloading", downloadedBytes: 50 };
  assert.deepEqual(startCheck(busy), busy);

  const available = nextCheckState(started, { version: "1.5.0", notes: "Fixes" });
  assert.equal(available.phase, "available");
  assert.equal(available.availableVersion, "1.5.0");
  assert.equal(available.notes, "Fixes");
  assert.equal(available.downloadedBytes, 0);
  assert.equal(available.totalBytes, null);
  assert.equal(available.error, null);
  assert.equal(available.errorOperation, null);

  const current = nextCheckState(started, null);
  assert.equal(current.phase, "up_to_date");
  assert.equal(current.availableVersion, null);
  assert.equal(current.notes, null);
});

test("download transitions reset progress, accumulate chunks and mark completion", () => {
  const available = { ...baseState, phase: "available", availableVersion: "1.5.0" };
  const downloading = startDownload(available);
  assert.equal(downloading.phase, "downloading");
  assert.equal(downloading.downloadedBytes, 0);
  assert.equal(downloading.totalBytes, null);
  assert.equal(downloading.error, null);

  const fromCheckError = startDownload({
    ...baseState,
    phase: "error",
    errorOperation: "check",
    availableVersion: "1.5.0",
  });
  assert.equal(fromCheckError.phase, "error");

  const fromDownloadError = startDownload({
    ...baseState,
    phase: "error",
    errorOperation: "download",
    availableVersion: "1.5.0",
    downloadedBytes: 80,
    totalBytes: 200,
  });
  assert.equal(fromDownloadError.phase, "downloading");
  assert.equal(fromDownloadError.downloadedBytes, 0);
  assert.equal(fromDownloadError.totalBytes, null);

  const started = nextDownloadState(downloading, { kind: "started", contentLength: 2000 });
  assert.equal(started.totalBytes, 2000);
  assert.equal(started.downloadedBytes, 0);

  const unknownTotal = nextDownloadState(downloading, { kind: "started", contentLength: null });
  assert.equal(unknownTotal.totalBytes, null);

  const chunk1 = nextDownloadState(started, { kind: "progress", chunkLength: 500 });
  const chunk2 = nextDownloadState(chunk1, { kind: "progress", chunkLength: 700 });
  assert.equal(chunk2.downloadedBytes, 1200);
  assert.equal(chunk2.totalBytes, 2000);
  assert.equal(downloadPercent(chunk2.downloadedBytes, chunk2.totalBytes), 60);

  const completed = completeDownload(chunk2);
  assert.equal(completed.phase, "downloaded");
  assert.equal(completed.downloadedBytes, 1200);
  assert.equal(completed.totalBytes, 2000);

  const late = nextDownloadState(completed, { kind: "progress", chunkLength: 100 });
  assert.equal(late, completed);

  const completedWhenIdle = completeDownload(available);
  assert.equal(completedWhenIdle, available);

  const ignored = nextDownloadState(available, { kind: "progress", chunkLength: 100 });
  assert.equal(ignored, available);
});

test("failure states keep the target version and record the failed operation", () => {
  const downloading = {
    ...baseState,
    phase: "downloading",
    availableVersion: "1.5.0",
    downloadedBytes: 500,
    totalBytes: 2000,
  };
  const failedDownload = failUpdate(downloading, "download", "connection interrupted");
  assert.equal(failedDownload.phase, "error");
  assert.equal(failedDownload.error, "connection interrupted");
  assert.equal(failedDownload.errorOperation, "download");
  assert.equal(failedDownload.availableVersion, "1.5.0");
  assert.equal(failedDownload.downloadedBytes, 500);

  const failedCheck = failUpdate({ ...baseState, phase: "checking" }, "check", "offline");
  assert.equal(failedCheck.errorOperation, "check");

  const failedInstall = failUpdate(downloadedState, "install", "installer failed");
  assert.equal(failedInstall.phase, "error");
  assert.equal(failedInstall.errorOperation, "install");
  assert.equal(failedInstall.downloadedBytes, 1200);
});

test("retry targets the operation that failed", () => {
  assert.equal(
    retryOperation({ ...baseState, phase: "error", errorOperation: "download" }),
    "download",
  );
  assert.equal(
    retryOperation({ ...baseState, phase: "error", errorOperation: "install" }),
    "install",
  );
  assert.equal(
    retryOperation({ ...baseState, phase: "error", errorOperation: "check" }),
    "check",
  );
  assert.equal(retryOperation({ ...baseState, phase: "error", errorOperation: null }), "check");
  assert.equal(retryOperation(baseState), null);
  assert.equal(retryOperation(downloadedState), null);
  assert.equal(retryOperation({ ...baseState, phase: "downloading" }), null);
});

test("install transitions only start from a downloaded or failed-install state", () => {
  const installing = startInstall(downloadedState);
  assert.equal(installing.phase, "installing");
  assert.equal(installing.error, null);
  assert.equal(installing.errorOperation, null);

  const retryInstall = startInstall({
    ...downloadedState,
    phase: "error",
    errorOperation: "install",
    error: "installer failed",
  });
  assert.equal(retryInstall.phase, "installing");
  assert.equal(retryInstall.error, null);

  const available = { ...baseState, phase: "available", availableVersion: "1.5.0" };
  assert.deepEqual(startInstall(available), available);

  const downloadError = {
    ...baseState,
    phase: "error",
    errorOperation: "download",
    availableVersion: "1.5.0",
  };
  assert.deepEqual(startInstall(downloadError), downloadError);
});

test("install eligibility blocks active work with an explanatory reason", () => {
  assert.deepEqual(canInstallUpdate(downloadedState, idleWork), {
    allowed: true,
    reason: null,
  });
  assert.deepEqual(
    canInstallUpdate(
      { ...baseState, phase: "available", availableVersion: "1.5.0" },
      idleWork,
    ),
    { allowed: false, reason: "The update has not finished downloading." },
  );
  assert.deepEqual(canInstallUpdate({ ...baseState, phase: "installing" }, idleWork), {
    allowed: false,
    reason: "Installation is already in progress.",
  });
  assert.deepEqual(
    canInstallUpdate(downloadedState, { transcriptionRunning: true, modelDownloadActive: false }),
    {
      allowed: false,
      reason: "A transcription job is running and must finish or be cancelled before installing.",
    },
  );
  assert.deepEqual(
    canInstallUpdate(downloadedState, { transcriptionRunning: true, modelDownloadActive: true }),
    {
      allowed: false,
      reason: "A transcription job is running and must finish or be cancelled before installing.",
    },
  );
  assert.deepEqual(
    canInstallUpdate(downloadedState, { transcriptionRunning: false, modelDownloadActive: true }),
    {
      allowed: false,
      reason: "A model download is in progress and must finish before installing.",
    },
  );

  const installError = {
    ...downloadedState,
    phase: "error",
    errorOperation: "install",
    error: "installer failed",
  };
  assert.deepEqual(canInstallUpdate(installError, idleWork), {
    allowed: true,
    reason: null,
  });
  assert.deepEqual(
    canInstallUpdate(installError, { transcriptionRunning: true, modelDownloadActive: false }),
    {
      allowed: false,
      reason: "A transcription job is running and must finish or be cancelled before installing.",
    },
  );
  assert.deepEqual(
    canInstallUpdate(installError, { transcriptionRunning: false, modelDownloadActive: true }),
    {
      allowed: false,
      reason: "A model download is in progress and must finish before installing.",
    },
  );
  for (const operation of ["check", "download"]) {
    assert.deepEqual(
      canInstallUpdate(
        { ...baseState, phase: "error", errorOperation: operation, availableVersion: "1.5.0" },
        idleWork,
      ),
      { allowed: false, reason: "The update has not finished downloading." },
    );
  }
});

test("post-install step expects exit on Windows and relaunch elsewhere", () => {
  assert.equal(postInstallStep("windows"), "expect-exit");
  assert.equal(postInstallStep("macos"), "relaunch");
  assert.equal(postInstallStep("linux"), "relaunch");
  assert.equal(postInstallStep("freebsd"), "relaunch");
  assert.equal(postInstallStep("darwin"), "relaunch");
  assert.equal(postInstallStep(""), "relaunch");
  assert.equal(postInstallStep(null), "relaunch");
  assert.equal(postInstallStep(undefined), "relaunch");
});
