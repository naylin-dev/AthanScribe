import { useCallback, useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { check } from "@tauri-apps/plugin-updater";

import { errorMessage } from "./api";
import {
  canCheckForUpdates,
  initialUpdateState,
  releasePageUrl,
  type UpdateState,
} from "./appUpdates";

type UpdateNotify = (kind: "success" | "error" | "info", message: string, title?: string) => void;

export interface AppUpdates {
  state: UpdateState;
  checkForUpdates: () => Promise<void>;
  openReleasePage: () => Promise<void>;
}

/**
 * Owns the update check state for the session. Lives above the panel so
 * closing and reopening the dialog keeps whatever was already learned.
 */
export function useAppUpdates(currentVersion: string | null, notify: UpdateNotify): AppUpdates {
  const [state, setState] = useState<UpdateState>(() => initialUpdateState(currentVersion));
  const checkingRef = useRef(false);

  useEffect(() => {
    setState((prev) =>
      prev.currentVersion === currentVersion ? prev : { ...prev, currentVersion },
    );
  }, [currentVersion]);

  const checkForUpdates = useCallback(async () => {
    if (checkingRef.current) return;
    checkingRef.current = true;
    setState((prev) => {
      if (!canCheckForUpdates(prev)) return prev;
      return { ...prev, phase: "checking", error: null };
    });
    try {
      const update = await check();
      if (update) {
        const availableVersion = update.version;
        const notes = update.body ?? null;
        await update.close().catch(() => {
          // Releasing the update handle is best-effort; metadata is already read.
        });
        setState((prev) => ({
          ...prev,
          phase: "available",
          availableVersion,
          notes,
          error: null,
        }));
      } else {
        setState((prev) => ({
          ...prev,
          phase: "up_to_date",
          availableVersion: null,
          notes: null,
          error: null,
        }));
      }
    } catch (error) {
      setState((prev) => ({ ...prev, phase: "error", error: errorMessage(error) }));
    } finally {
      checkingRef.current = false;
    }
  }, []);

  const openReleasePage = useCallback(async () => {
    try {
      await openUrl(releasePageUrl(state.availableVersion));
    } catch (error) {
      notify("error", errorMessage(error), "Could not open release page");
    }
  }, [notify, state.availableVersion]);

  return { state, checkForUpdates, openReleasePage };
}
