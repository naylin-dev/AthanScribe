import { useCallback, useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";

import { errorMessage } from "./api";
import {
  canCheckForUpdates,
  failUpdate,
  initialUpdateState,
  nextCheckState,
  nextDownloadState,
  postInstallStep,
  releasePageUrl,
  startCheck,
  startDownload,
  startInstall,
  type DownloadChunk,
  type UpdateState,
} from "./appUpdates";

type UpdateNotify = (kind: "success" | "error" | "info", message: string, title?: string) => void;

export interface AppUpdates {
  state: UpdateState;
  checkForUpdates: () => Promise<void>;
  downloadUpdate: () => Promise<void>;
  installUpdate: () => Promise<void>;
  retry: () => Promise<void>;
  openReleasePage: () => Promise<void>;
}

function currentPlatform(): string {
  return typeof navigator === "undefined" ? "" : navigator.userAgent || navigator.platform || "";
}

/**
 * Owns the update session above the panel: the update handle, download
 * progress and install state survive closing and reopening the dialog.
 */
export function useAppUpdates(currentVersion: string | null, notify: UpdateNotify): AppUpdates {
  const [state, setState] = useState<UpdateState>(() => initialUpdateState(currentVersion));
  const stateRef = useRef(state);
  const updateRef = useRef<Update | null>(null);
  const installedRef = useRef(false);
  const checkBusyRef = useRef(false);
  const downloadBusyRef = useRef(false);
  const installBusyRef = useRef(false);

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

  const checkForUpdates = useCallback(async () => {
    if (checkBusyRef.current || !canCheckForUpdates(stateRef.current)) return;
    checkBusyRef.current = true;
    setState((prev) => startCheck(prev));
    try {
      const update = await check();
      if (update) {
        const release = { version: update.version, notes: update.body ?? null };
        replaceUpdate(update);
        installedRef.current = false;
        setState((prev) => nextCheckState(prev, release));
      } else {
        replaceUpdate(null);
        installedRef.current = false;
        setState((prev) => nextCheckState(prev, null));
      }
    } catch (error) {
      setState((prev) => failUpdate(prev, "check", errorMessage(error)));
    } finally {
      checkBusyRef.current = false;
    }
  }, [replaceUpdate]);

  const downloadUpdate = useCallback(async () => {
    if (downloadBusyRef.current) return;
    const current = stateRef.current;
    const allowed =
      current.phase === "available" ||
      (current.phase === "error" && current.errorOperation === "download");
    if (!allowed) return;
    const update = updateRef.current;
    if (!update) {
      setState((prev) =>
        failUpdate(prev, "download", "No update is available to download. Check again."),
      );
      return;
    }
    downloadBusyRef.current = true;
    installedRef.current = false;
    setState((prev) => startDownload(prev));
    try {
      await update.download((event) => {
        const chunk: DownloadChunk =
          event.event === "Started"
            ? { kind: "started", contentLength: event.data.contentLength ?? null }
            : event.event === "Progress"
              ? { kind: "progress", chunkLength: event.data.chunkLength }
              : { kind: "finished" };
        setState((prev) => nextDownloadState(prev, chunk));
      });
      // Safety net in case the stream resolves without a Finished event.
      setState((prev) =>
        prev.phase === "downloading" ? nextDownloadState(prev, { kind: "finished" }) : prev,
      );
    } catch (error) {
      setState((prev) => failUpdate(prev, "download", errorMessage(error)));
    } finally {
      downloadBusyRef.current = false;
    }
  }, []);

  const installUpdate = useCallback(async () => {
    if (installBusyRef.current) return;
    const current = stateRef.current;
    const allowed =
      current.phase === "downloaded" ||
      (current.phase === "error" && current.errorOperation === "install");
    if (!allowed) return;
    installBusyRef.current = true;
    setState((prev) => startInstall(prev));
    try {
      if (installedRef.current) {
        // Install already succeeded; only the restart step failed last time.
        await relaunch();
      } else {
        const update = updateRef.current;
        if (!update) {
          throw new Error("The downloaded update is no longer available. Check again.");
        }
        await update.install();
        installedRef.current = true;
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

  const retry = useCallback(async () => {
    const current = stateRef.current;
    if (current.phase !== "error") return;
    if (current.errorOperation === "download") {
      await downloadUpdate();
    } else if (current.errorOperation === "install") {
      await installUpdate();
    } else {
      await checkForUpdates();
    }
  }, [checkForUpdates, downloadUpdate, installUpdate]);

  const openReleasePage = useCallback(async () => {
    try {
      await openUrl(releasePageUrl(state.availableVersion));
    } catch (error) {
      notify("error", errorMessage(error), "Could not open release page");
    }
  }, [notify, state.availableVersion]);

  return { state, checkForUpdates, downloadUpdate, installUpdate, retry, openReleasePage };
}
