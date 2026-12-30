import { useCallback, useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { platform, type Platform } from "@tauri-apps/plugin-os";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";

import { errorMessage } from "./api";
import type { ToastData } from "./components/Toast";
import {
  canCheckForUpdates,
  canInstallUpdate,
  canStartDownload,
  completeDownload,
  failUpdate,
  initialUpdateState,
  launchToast,
  nextCheckState,
  nextDownloadState,
  postInstallStep,
  releasePageUrl,
  retryOperation,
  shouldRunLaunchCheck,
  startCheck,
  startDownload,
  startInstall,
  type ActiveWork,
  type DownloadChunk,
  type UpdateState,
} from "./appUpdates";

// A hung update request must not leave Check now disabled indefinitely.
const CHECK_TIMEOUT_MS = 30_000;

export interface AppUpdates {
  state: UpdateState;
  runLaunchCheck: () => Promise<void>;
  checkForUpdates: () => Promise<void>;
  downloadUpdate: () => Promise<void>;
  installUpdate: (work: ActiveWork) => Promise<void>;
  retry: (work: ActiveWork) => Promise<void>;
  openReleasePage: () => Promise<void>;
}

function currentPlatform(): Platform | null {
  try {
    return platform();
  } catch {
    // Outside the Tauri shell the plugin internals are absent; fall back to relaunch.
    return null;
  }
}

/**
 * Owns the update session above the panel: the update handle, download
 * progress and install state survive closing and reopening the dialog.
 */
export function useAppUpdates(
  currentVersion: string | null,
  notify: (kind: ToastData["kind"], message: string, title?: string) => void,
): AppUpdates {
  const [state, setState] = useState<UpdateState>(() => initialUpdateState(currentVersion));
  const stateRef = useRef(state);
  const updateRef = useRef<Update | null>(null);
  const installSucceededRef = useRef(false);
  const checkBusyRef = useRef(false);
  const downloadBusyRef = useRef(false);
  const installBusyRef = useRef(false);
  const launchCheckStartedRef = useRef(false);

  useEffect(() => {
    stateRef.current = state;
  }, [state]);

  useEffect(() => {
    setState((prev) =>
      prev.currentVersion === currentVersion ? prev : { ...prev, currentVersion },
    );
  }, [currentVersion]);

  const replaceUpdate = useCallback((next: Update | null) => {
    const previous = updateRef.current;
    updateRef.current = next;
    if (previous && previous !== next) {
      void previous.close().catch(() => {
        // Releasing the previous update handle is best-effort.
      });
    }
  }, []);

  const performCheck = useCallback(async () => {
    if (checkBusyRef.current || !canCheckForUpdates(stateRef.current)) return null;
    checkBusyRef.current = true;
    setState((prev) => startCheck(prev));
    try {
      const update = await check({ timeout: CHECK_TIMEOUT_MS });
      if (update) {
        const release = { version: update.version, notes: update.body ?? null };
        replaceUpdate(update);
        installSucceededRef.current = false;
        setState((prev) => nextCheckState(prev, release));
        return release;
      }
      replaceUpdate(null);
      installSucceededRef.current = false;
      setState((prev) => nextCheckState(prev, null));
      return null;
    } catch (error) {
      setState((prev) => failUpdate(prev, "check", errorMessage(error)));
      return null;
    } finally {
      checkBusyRef.current = false;
    }
  }, [replaceUpdate]);

  const checkForUpdates = useCallback(async () => {
    await performCheck();
  }, [performCheck]);

  const runLaunchCheck = useCallback(async () => {
    if (launchCheckStartedRef.current) return;
    launchCheckStartedRef.current = true;
    if (!shouldRunLaunchCheck(import.meta.env.DEV)) return;
    const release = await performCheck();
    if (release) {
      const toast = launchToast(release.version);
      notify("info", toast.message, toast.title);
    }
  }, [notify, performCheck]);

  const downloadUpdate = useCallback(async () => {
    if (downloadBusyRef.current) return;
    const current = stateRef.current;
    if (!canStartDownload(current)) return;
    const update = updateRef.current;
    if (!update) {
      setState((prev) =>
        failUpdate(prev, "download", "No update is available to download. Check again."),
      );
      return;
    }
    downloadBusyRef.current = true;
    installSucceededRef.current = false;
    setState((prev) => startDownload(prev));
    try {
      await update.download((event) => {
        // Completion is driven by the download promise resolving, after the
        // plugin has verified the bytes and stored them for install.
        if (event.event === "Finished") return;
        const chunk: DownloadChunk =
          event.event === "Started"
            ? { kind: "started", contentLength: event.data.contentLength ?? null }
            : { kind: "progress", chunkLength: event.data.chunkLength };
        setState((prev) => nextDownloadState(prev, chunk));
      });
      setState((prev) => completeDownload(prev));
    } catch (error) {
      setState((prev) => failUpdate(prev, "download", errorMessage(error)));
    } finally {
      downloadBusyRef.current = false;
    }
  }, []);

  const installUpdate = useCallback(async (work: ActiveWork) => {
    if (installBusyRef.current) return;
    const current = stateRef.current;
    if (!canInstallUpdate(current, work).allowed) return;
    installBusyRef.current = true;
    setState((prev) => startInstall(prev));
    try {
      if (installSucceededRef.current) {
        // Install already succeeded; only the restart step failed last time.
        await relaunch();
      } else {
        const update = updateRef.current;
        if (!update) {
          throw new Error("The downloaded update is no longer available. Check again.");
        }
        await update.install();
        installSucceededRef.current = true;
        // Windows exits the app while installing; macOS/Linux need a relaunch.
        if (postInstallStep(currentPlatform()) === "relaunch") {
          await relaunch();
        }
      }
    } catch (error) {
      setState((prev) => failUpdate(prev, "install", errorMessage(error)));
    } finally {
      installBusyRef.current = false;
    }
  }, []);

  const retry = useCallback(
    async (work: ActiveWork) => {
      const operation = retryOperation(stateRef.current);
      if (operation === "download") {
        await downloadUpdate();
      } else if (operation === "install") {
        await installUpdate(work);
      } else if (operation === "check") {
        await checkForUpdates();
      }
    },
    [checkForUpdates, downloadUpdate, installUpdate],
  );

  const openReleasePage = useCallback(async () => {
    try {
      await openUrl(releasePageUrl(state.availableVersion));
    } catch (error) {
      notify("error", errorMessage(error), "Could not open release page");
    }
  }, [notify, state.availableVersion]);

  return {
    state,
    runLaunchCheck,
    checkForUpdates,
    downloadUpdate,
    installUpdate,
    retry,
    openReleasePage,
  };
}
