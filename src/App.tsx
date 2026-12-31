import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";

import { api, basename, errorMessage, formatBytes } from "./api";
import AboutView from "./components/AboutView";
import ExportModal from "./components/ExportModal";
import FailedRun from "./components/FailedRun";
import JobsHistory from "./components/JobsHistory";
import ModelsView from "./components/ModelsView";
import Sidebar, { type SidebarStatus } from "./components/Sidebar";
import Toast, { type ToastData } from "./components/Toast";
import TranscribeRunning from "./components/TranscribeRunning";
import TranscribeSetup, {
  type InstalledEngineOption,
  type UnavailableEngineOption,
} from "./components/TranscribeSetup";
import TranscriptEditor from "./components/TranscriptEditor";
import UpdatesView from "./components/UpdatesView";
import { canInstallUpdate, canStartInstall, formatVersion, updateBadge } from "./appUpdates";
import { useAppUpdates } from "./useAppUpdates";
import { missingBackendTool } from "./backendTools";
import { resolveStartOutcome } from "./jobStart";
import { engineHint, modelRuntimeLabel, selectableEngineModels } from "./modelRuntime";
import { updateStatesById } from "./modelUpdates";
import {
  parseSidebarCollapsed,
  SIDEBAR_STORAGE_KEY,
  sidebarCollapsedValue,
  type Tab,
} from "./navigation";
import { nextTheme, parseTheme, THEME_STORAGE_KEY, type Theme } from "./theme";
import { formatToolNotice, type ToolNotice } from "./toolPreflight";
import type {
  AppInfo,
  AudioProbe,
  BackendTools,
  CustomModelSpec,
  DownloadProgress,
  HfDownloadModelSpec,
  HfModelUpdateState,
  JobTranscript,
  ModelActionResult,
  ModelMetadata,
  PipelineStage,
  ProgressEvent,
  ToolPreflight,
  TranscriptSegment,
  TranscriptionJob,
} from "./types";

const TERMINAL_STAGES: PipelineStage[] = ["completed", "failed", "cancelled"];
const TERMINAL_STATUSES = new Set(["completed", "failed", "cancelled"]);
const AUDIO_EXTENSIONS = ["wav", "mp3", "m4a", "flac", "ogg", "aac", "opus", "mp4", "webm"];

function isTerminal(stage: PipelineStage): boolean {
  return TERMINAL_STAGES.includes(stage);
}

function isAudioPath(path: string): boolean {
  const lower = path.toLowerCase();
  return AUDIO_EXTENSIONS.some((extension) => lower.endsWith(`.${extension}`));
}

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [theme, setTheme] = useState<Theme>(
    () => parseTheme(document.documentElement.dataset.theme) ?? "dark",
  );
  const [hasStoredTheme, setHasStoredTheme] = useState<boolean>(() => {
    try {
      return parseTheme(window.localStorage.getItem(THEME_STORAGE_KEY)) !== null;
    } catch {
      return false;
    }
  });
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(() => {
    try {
      return parseSidebarCollapsed(window.localStorage.getItem(SIDEBAR_STORAGE_KEY));
    } catch {
      return false;
    }
  });
  const [audioTools, setAudioTools] = useState<ToolPreflight | null>(null);
  const [backendTools, setBackendTools] = useState<BackendTools | null>(null);
  const [toolsChecking, setToolsChecking] = useState(false);
  const [tab, setTab] = useState<Tab>("transcribe");
  const [toast, setToast] = useState<ToastData | null>(null);

  const [jobs, setJobs] = useState<TranscriptionJob[]>([]);
  const [jobsLoading, setJobsLoading] = useState(false);
  const [models, setModels] = useState<ModelMetadata[]>([]);
  const [modelsLoading, setModelsLoading] = useState(false);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [modelUpdates, setModelUpdates] = useState<Record<string, HfModelUpdateState>>({});
  const updateCheckSeqRef = useRef(0);

  const [selectedJobId, setSelectedJobId] = useState<string | null>(null);
  const [transcript, setTranscript] = useState<JobTranscript | null>(null);
  const selectedJobIdRef = useRef<string | null>(null);

  const [activeJobId, setActiveJobId] = useState<string | null>(null);
  const activeJobIdRef = useRef<string | null>(null);
  const [jobStartedAt, setJobStartedAt] = useState<number | null>(null);
  const [jobProgress, setJobProgress] = useState<Record<string, ProgressEvent>>({});
  // Jobs started from this UI that use an installed model, keyed by job id.
  const [activeModelJobs, setActiveModelJobs] = useState<Record<string, string>>({});
  const finishedJobIdsRef = useRef<Set<string>>(new Set());

  const [downloadProgress, setDownloadProgress] = useState<Record<string, DownloadProgress>>({});
  const [downloading, setDownloading] = useState<Record<string, boolean>>({});
  const [updatingModelId, setUpdatingModelId] = useState<string | null>(null);

  const [audioPath, setAudioPath] = useState<string | null>(null);
  const [audioProbe, setAudioProbe] = useState<AudioProbe | null>(null);
  const [probing, setProbing] = useState(false);
  const [dragActive, setDragActive] = useState(false);
  const [modelChoice, setModelChoice] = useState("mock");
  const [starting, setStarting] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [lastUpdateCheckedAt, setLastUpdateCheckedAt] = useState<number | null>(null);

  const notify = useCallback(
    (kind: ToastData["kind"], message: string, title?: string) => {
      setToast({ kind, message, title });
    },
    [],
  );

  const appUpdates = useAppUpdates(info?.version ?? null, notify);
  const installInProgress = appUpdates.state.phase === "installing";

  useEffect(() => {
    void appUpdates.runLaunchCheck();
  }, [appUpdates.runLaunchCheck]);

  const previousUpdatePhaseRef = useRef(appUpdates.state.phase);
  useEffect(() => {
    const phase = appUpdates.state.phase;
    if (previousUpdatePhaseRef.current === "checking" && phase !== "checking") {
      setLastUpdateCheckedAt(Date.now());
    }
    previousUpdatePhaseRef.current = phase;
  }, [appUpdates.state.phase]);

  useEffect(() => {
    selectedJobIdRef.current = selectedJobId;
  }, [selectedJobId]);

  useEffect(() => {
    activeJobIdRef.current = activeJobId;
  }, [activeJobId]);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    if (hasStoredTheme) return;
    const media = window.matchMedia?.("(prefers-color-scheme: light)");
    if (!media) return;
    const onChange = (event: MediaQueryListEvent) => setTheme(event.matches ? "light" : "dark");
    media.addEventListener?.("change", onChange);
    return () => media.removeEventListener?.("change", onChange);
  }, [hasStoredTheme]);

  const toggleTheme = () => {
    const next = nextTheme(theme);
    setTheme(next);
    setHasStoredTheme(true);
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, next);
    } catch {
      // Storage can be unavailable; the active theme still applies this run.
    }
  };

  const toggleSidebar = () => {
    setSidebarCollapsed((current) => {
      const next = !current;
      try {
        window.localStorage.setItem(SIDEBAR_STORAGE_KEY, sidebarCollapsedValue(next));
      } catch {
        // Storage can be unavailable; the collapse state still applies this run.
      }
      return next;
    });
  };

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), 7000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const refreshJobs = useCallback(async () => {
    setJobsLoading(true);
    try {
      setJobs(await api.listJobs());
    } catch (error) {
      notify("error", errorMessage(error), "Could not load jobs");
    } finally {
      setJobsLoading(false);
    }
  }, [notify]);

  const refreshModels = useCallback(async () => {
    setModelsLoading(true);
    try {
      setModels(await api.listModels());
      setModelsError(null);
    } catch (error) {
      const message = errorMessage(error);
      setModelsError(message);
      notify("error", message, "Could not load models");
    } finally {
      setModelsLoading(false);
    }
  }, [notify]);

  const refreshModelUpdates = useCallback(async () => {
    const requestId = ++updateCheckSeqRef.current;
    try {
      const states = updateStatesById(await api.checkModelUpdates());
      if (updateCheckSeqRef.current === requestId) {
        setModelUpdates(states);
      }
    } catch {
      // Best-effort and silent when offline or the token is missing/rejected.
    }
  }, []);

  const refreshTools = useCallback(async () => {
    setToolsChecking(true);
    try {
      const [audio, backend] = await Promise.allSettled([
        api.checkAudioTools(),
        api.checkBackendTools(),
      ]);
      if (audio.status === "fulfilled") setAudioTools(audio.value);
      if (backend.status === "fulfilled") setBackendTools(backend.value);
    } finally {
      setToolsChecking(false);
    }
  }, []);

  const openJob = useCallback(
    async (jobId: string, options?: { running?: boolean }) => {
      if (options?.running) {
        setTranscript(null);
        setSelectedJobId(jobId);
        setTab("transcribe");
        setExportOpen(false);
        finishedJobIdsRef.current.delete(jobId);
        setActiveJobId(jobId);
        setJobStartedAt((previous) => previous ?? Date.now());
        return;
      }
      try {
        const data = await api.getJobTranscript(jobId);
        setTranscript(data);
        setSelectedJobId(jobId);
        setTab("transcribe");
        setExportOpen(false);
      } catch (error) {
        notify("error", errorMessage(error), "Could not load transcript");
      }
    },
    [notify],
  );

  /** Drop all active-job state for a job that reached a terminal stage. */
  const clearActiveJob = useCallback((jobId: string) => {
    setActiveJobId((current) => (current === jobId ? null : current));
    finishedJobIdsRef.current.add(jobId);
    setActiveModelJobs((prev) => {
      if (!(jobId in prev)) return prev;
      const next = { ...prev };
      delete next[jobId];
      return next;
    });
  }, []);

  useEffect(() => {
    void (async () => {
      try {
        setInfo(await api.appInfo());
      } catch (error) {
        notify("error", errorMessage(error), "Backend unavailable");
      }
    })();
    void refreshTools();
    void refreshJobs();
    void refreshModels();
    void refreshModelUpdates();
  }, [notify, refreshJobs, refreshModels, refreshModelUpdates, refreshTools]);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    void (async () => {
      try {
        unlisteners.push(
          await api.onJobProgress((payload) => {
            if (!active) return;
            setJobProgress((prev) => ({ ...prev, [payload.job_id]: payload.event }));
            const stage = payload.event.stage;
            if (!isTerminal(stage)) {
              setJobStartedAt((previous) => previous ?? Date.now());
              return;
            }

            clearActiveJob(payload.job_id);
            if (activeJobIdRef.current === payload.job_id) {
              setJobStartedAt(null);
            }
            void refreshJobs();
            if (stage === "failed") {
              notify(
                "error",
                payload.event.message ?? "unknown error",
                "Transcription failed",
              );
            } else if (stage === "cancelled") {
              notify("info", "The transcription job was stopped.", "Transcription cancelled");
            }
            if (selectedJobIdRef.current === payload.job_id) {
              void openJob(payload.job_id);
            }
          }),
        );

        unlisteners.push(
          await api.onModelDownloadProgress((payload) => {
            if (!active) return;
            setDownloadProgress((prev) => ({ ...prev, [payload.model_id]: payload.progress }));
          }),
        );

        unlisteners.push(
          await api.onModelDownloadFinished((payload) => {
            if (!active) return;
            setDownloading((prev) => {
              const next = { ...prev };
              delete next[payload.model_id];
              return next;
            });
            setDownloadProgress((prev) => {
              const next = { ...prev };
              delete next[payload.model_id];
              return next;
            });
            void refreshModels();
            if (payload.success) {
              notify(
                "success",
                payload.model ? payload.model.name : payload.model_id,
                "Model installed",
              );
            } else if ((payload.error ?? "").toLowerCase().includes("cancel")) {
              notify("info", "The download was cancelled.", "Model download cancelled");
            } else {
              notify("error", payload.error ?? "unknown error", "Model download failed");
            }
          }),
        );
      } catch (error) {
        if (active) {
          notify("error", errorMessage(error), "Could not subscribe to backend events");
        }
      }
    })();

    return () => {
      active = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [notify, openJob, refreshJobs, refreshModels, clearActiveJob]);

  const probePath = useCallback(
    async (path: string) => {
      setAudioPath(path);
      setAudioProbe(null);
      setProbing(true);
      try {
        setAudioProbe(await api.probeAudioFile(path));
      } catch (error) {
        notify("error", errorMessage(error), "Could not probe audio file");
      } finally {
        setProbing(false);
      }
    },
    [notify],
  );

  const dropLockedRef = useRef(false);
  dropLockedRef.current =
    tab !== "transcribe" || activeJobId !== null || transcript !== null || starting;

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        const webview = getCurrentWebview();
        unlisten = await webview.onDragDropEvent((event) => {
          if (cancelled) return;
          if (event.payload.type === "enter" || event.payload.type === "over") {
            if (!dropLockedRef.current) setDragActive(true);
          } else if (event.payload.type === "drop") {
            setDragActive(false);
            if (dropLockedRef.current) return;
            const path = event.payload.paths.find(isAudioPath);
            if (path) void probePath(path);
          } else {
            setDragActive(false);
          }
        });
      } catch {
        // Drag and drop needs the Tauri shell; outside it the picker still works.
      }
    })();
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [probePath]);

  const handlePickAudio = async () => {
    try {
      const path = await api.pickAudioFile();
      if (!path) return;
      await probePath(path);
    } catch (error) {
      notify("error", errorMessage(error), "Could not open file picker");
    }
  };

  const handleStartJob = async () => {
    if (!audioPath || installInProgress) return;
    setStarting(true);
    try {
      const modelId = modelChoice === "mock" ? null : modelChoice;
      const job = await api.createAndStartJob(audioPath, modelId);
      // A fast failure/completion event can arrive before this promise
      // resolves. Check both the event-derived set and the job's current
      // status so an ended job never re-locks the rail.
      let jobStatus: string | null = null;
      try {
        const latest = await api.listJobs();
        jobStatus = latest.find((item) => item.id === job.id)?.status ?? null;
      } catch {
        // Status backstop is best-effort; the progress event path still applies.
      }
      const outcome = resolveStartOutcome({
        jobId: job.id,
        modelId,
        finishedJobIds: finishedJobIdsRef.current,
        jobStatus,
      });
      setSelectedJobId(job.id);
      setTranscript(null);
      setTab("transcribe");
      if (outcome.kind === "active") {
        const activeModelId = outcome.modelId;
        setActiveJobId(outcome.jobId);
        setJobStartedAt(Date.now());
        if (activeModelId) {
          setActiveModelJobs((prev) => ({ ...prev, [outcome.jobId]: activeModelId }));
        }
        setJobProgress((prev) => ({
          ...prev,
          [outcome.jobId]: {
            stage: outcome.startStage,
            current_chunk: 0,
            total_chunks: 0,
            percent: 0,
            message: null,
          },
        }));
      } else {
        // The job already reached a terminal stage: clear any active state
        // for it and show its real result (error or transcript).
        clearActiveJob(outcome.jobId);
        void openJob(outcome.jobId);
      }
      await refreshJobs();
    } catch (error) {
      notify("error", errorMessage(error), "Could not start transcription");
    } finally {
      setStarting(false);
    }
  };

  const handleCancelJob = async () => {
    if (!activeJobId) return;
    try {
      const cancelled = await api.cancelJob(activeJobId);
      if (!cancelled) {
        notify("info", "Job is no longer running.", "Nothing to cancel");
      }
    } catch (error) {
      notify("error", errorMessage(error), "Could not cancel job");
    }
  };

  const handleOpenJob = (jobId: string) => {
    const job = jobs.find((item) => item.id === jobId) ?? null;
    if (job && !TERMINAL_STATUSES.has(job.status)) {
      void openJob(jobId, { running: true });
      return;
    }
    void openJob(jobId);
  };

  const handleOpenLatestJob = () => {
    const latest = [...jobs]
      .filter((job) => job.status === "completed")
      .sort((a, b) => b.created_at - a.created_at)[0];
    if (latest) void openJob(latest.id);
  };

  const handleNewJob = () => {
    setTranscript(null);
    setSelectedJobId(null);
    setExportOpen(false);
    setAudioPath(null);
    setAudioProbe(null);
    setTab("transcribe");
  };

  const handleChooseAnotherModel = () => {
    const sourcePath = transcript?.job.source_path ?? null;
    setTranscript(null);
    setSelectedJobId(null);
    setExportOpen(false);
    setTab("transcribe");
    if (sourcePath && sourcePath !== audioPath) {
      void probePath(sourcePath);
    }
  };

  const handleSegmentUpdated = useCallback((updated: TranscriptSegment) => {
    setTranscript((prev) =>
      prev
        ? { ...prev, segments: prev.segments.map((s) => (s.id === updated.id ? updated : s)) }
        : prev,
    );
  }, []);

  const handleRefreshModels = useCallback(() => {
    void refreshModels();
    void refreshModelUpdates();
  }, [refreshModels, refreshModelUpdates]);

  const handleRegisterCustomModel = async (spec: CustomModelSpec): Promise<boolean> => {
    try {
      const model = await api.registerCustomModel(spec);
      notify("success", `${model.name} is ready to select as an engine.`, "Custom model registered");
      await refreshModels();
      return true;
    } catch (error) {
      notify("error", errorMessage(error), "Could not register custom model");
      return false;
    }
  };

  const handleRegisterHfDownloadModel = async (
    spec: HfDownloadModelSpec,
  ): Promise<boolean> => {
    try {
      const model = await api.registerHfDownloadModel(spec);
      notify(
        "success",
        `${model.name} was added as Not installed.`,
        "Hugging Face model added",
      );
      await refreshModels();
      return true;
    } catch (error) {
      notify("error", errorMessage(error), "Could not add Hugging Face model");
      return false;
    }
  };

  const handleRemoveCustomModel = async (modelId: string): Promise<ModelActionResult> => {
    const target = models.find((model) => model.id === modelId);
    try {
      const removed = await api.removeCustomModel(modelId);
      if (!removed) {
        const message = "Model was not found in the database.";
        notify("error", message, "Could not remove custom model");
        return { ok: false, error: message };
      }
      notify(
        "success",
        target?.source_kind === "hf_download"
          ? "The registration and downloaded files were removed."
          : "The registration was removed; local files were not changed.",
        "Custom model removed",
      );
      await refreshModels();
      setModelChoice((current) => (current === modelId ? "mock" : current));
      return { ok: true };
    } catch (error) {
      const message = errorMessage(error);
      notify("error", message, "Could not remove custom model");
      return { ok: false, error: message };
    }
  };

  const handleUninstallModel = async (modelId: string): Promise<ModelActionResult> => {
    try {
      const result = await api.uninstallModel(modelId);
      notify(
        "success",
        `${result.model.name}: freed ${formatBytes(result.freed_bytes)}. Transcripts were kept.`,
        "Model uninstalled",
      );
      await refreshModels();
      setModelChoice((current) => (current === modelId ? "mock" : current));
      return { ok: true };
    } catch (error) {
      const message = errorMessage(error);
      notify("error", message, "Could not uninstall model");
      return { ok: false, error: message };
    }
  };

  const handleDownloadModel = async (modelId: string) => {
    if (installInProgress) return;
    setDownloading((prev) => ({ ...prev, [modelId]: true }));
    setDownloadProgress((prev) => {
      const next = { ...prev };
      delete next[modelId];
      return next;
    });
    try {
      await api.downloadModel(modelId);
    } catch (error) {
      setDownloading((prev) => {
        const next = { ...prev };
        delete next[modelId];
        return next;
      });
      notify("error", errorMessage(error), "Could not start model download");
    }
  };

  const handleCancelDownload = async (modelId: string) => {
    try {
      await api.cancelModelDownload(modelId);
    } catch (error) {
      notify("error", errorMessage(error), "Could not cancel download");
    }
  };

  const handleTab = (next: Tab) => {
    setTab(next);
    if (next === "jobs") void refreshJobs();
    if (next === "models") {
      void refreshModels();
      void refreshModelUpdates();
    }
  };

  const running = Boolean(activeJobId);
  const progressToShow: ProgressEvent | null = activeJobId
    ? (jobProgress[activeJobId] ?? null)
    : selectedJobId
      ? (jobProgress[selectedJobId] ?? null)
      : null;
  const runningPercent =
    activeJobId && progressToShow ? Math.round(progressToShow.percent) : null;

  const installedModels = models.filter((model) => model.installed).length;
  const activeModelIds = Object.values(activeModelJobs);
  const modelDownloadActive = Object.values(downloading).some(Boolean) || updatingModelId !== null;
  const activeWork = { transcriptionRunning: running || starting, modelDownloadActive };
  const installCheck = canInstallUpdate(appUpdates.state, activeWork);
  const installBlockedReason = canStartInstall(appUpdates.state) ? installCheck.reason : null;

  const toolNotice: ToolNotice | null = audioTools ? formatToolNotice(audioTools) : null;
  const badge = updateBadge(appUpdates.state);
  const availableLabel =
    appUpdates.state.phase === "available"
      ? formatVersion(appUpdates.state.availableVersion).replace(/^v/, "")
      : "";
  const updateBadgeLabel = badge.visible && availableLabel ? availableLabel : null;

  // Engine choices: installed models that can run now, plus unavailable ones with a reason.
  const selectableModels = selectableEngineModels(models);
  const installedOptions: InstalledEngineOption[] = selectableModels
    .filter((model) => model.installed && !missingBackendTool(model, backendTools))
    .map((model) => ({
      model,
      hint: engineHint(model.id, models, backendTools) || model.description || "",
    }));
  const unavailableOptions: UnavailableEngineOption[] = selectableModels
    .filter((model) => !model.installed || missingBackendTool(model, backendTools))
    .map((model) => {
      const missingTool = missingBackendTool(model, backendTools);
      const reason = !model.installed
        ? "Not installed. Download it in Models before running."
        : missingTool === "whisper-cli"
          ? "Cannot run: whisper-cli not detected. Install it in About & environment."
          : "Cannot run: llama-server not detected. Install it in About & environment.";
      return { model, reason };
    });
  const selectedModel = models.find((model) => model.id === modelChoice) ?? null;
  const selectedModelName =
    modelChoice === "mock"
      ? "MockTranscriber"
      : (selectedModel?.name ?? selectedModel?.id ?? "No model selected");
  const selectedUnavailable = unavailableOptions.find((item) => item.model.id === modelChoice);
  const startBlockedReason = selectedUnavailable
    ? selectedUnavailable.reason
    : modelChoice !== "mock" && !selectedModel
      ? "Choose a speech model to start."
      : null;

  // Running job context.
  const activeJob = activeJobId ? (jobs.find((job) => job.id === activeJobId) ?? null) : null;
  const runningFileName = activeJob?.source_path ?? audioPath ?? "Audio file";
  const runningModelId = activeJobId ? (activeModelJobs[activeJobId] ?? null) : null;
  const runningModel = runningModelId
    ? (models.find((model) => model.id === runningModelId) ?? null)
    : null;
  const runningModelName = runningModel ? runningModel.name : "MockTranscriber";
  const runningRuntimeText = modelRuntimeLabel(runningModel);

  // Failed run context.
  const failedTranscript =
    transcript && transcript.job.status === "failed" && transcript.segments.length === 0
      ? transcript
      : null;
  const failedModelId =
    failedTranscript?.runs.find((run) => run.id === failedTranscript.run_id)?.model_id ?? null;
  const failedModelName = failedModelId
    ? (models.find((model) => model.id === failedModelId)?.name ??
      (failedModelId === "mock" ? "MockTranscriber" : failedModelId))
    : null;
  const failedError =
    failedTranscript?.job.error ??
    (selectedJobId ? (jobProgress[selectedJobId]?.message ?? null) : null);

  const editorModelLabel = (() => {
    if (!transcript) return "MockTranscriber";
    const modelId = transcript.runs.find((run) => run.id === transcript.run_id)?.model_id ?? null;
    if (!modelId) return "MockTranscriber";
    return models.find((model) => model.id === modelId)?.name ?? modelId;
  })();

  const editorEditedCount = transcript
    ? transcript.segments.filter((segment) => segment.edited_text !== null).length
    : 0;

  const missingToolCount =
    (audioTools?.missing.length ?? 0) +
    (backendTools
      ? (backendTools.whisper_cli ? 0 : 1) + (backendTools.llama_server ? 0 : 1)
      : 0);

  const sidebarStatus: SidebarStatus = (() => {
    if (running) return { icon: "autorenew", text: "Job running locally", tone: "accent" };
    if (missingToolCount > 0) {
      return {
        icon: "warning",
        text: `${missingToolCount} external tool${missingToolCount === 1 ? "" : "s"} missing`,
        tone: "warn",
      };
    }
    if (appUpdates.state.phase === "available" || appUpdates.state.phase === "downloaded") {
      const version = formatVersion(appUpdates.state.availableVersion);
      return {
        icon: "system_update_alt",
        text: version ? `Update ${version} ready` : "Update ready",
        tone: "accent",
      };
    }
    if (installedModels === 0) {
      return { icon: "info", text: "No local model installed", tone: "warn" };
    }
    if (tab === "jobs" && jobs.length > 0) {
      return {
        icon: "verified_user",
        text: `Local SQLite · ${jobs.length} job${jobs.length === 1 ? "" : "s"}`,
        tone: "ok",
      };
    }
    if (appUpdates.state.phase === "up_to_date") {
      return { icon: "check_circle", text: "Offline · Up to date", tone: "ok" };
    }
    return { icon: "verified_user", text: "Local runtime · Offline", tone: "ok" };
  })();

  return (
    <div className="app-shell">
      <Sidebar
        tab={tab}
        onTab={handleTab}
        collapsed={sidebarCollapsed}
        onToggleCollapsed={toggleSidebar}
        runningPercent={runningPercent}
        updateBadgeLabel={updateBadgeLabel}
        status={sidebarStatus}
      />

      <div className="main-col">
        {tab === "transcribe" && (
          <>
            {failedTranscript ? (
              <FailedRun
                fileName={failedTranscript.job.source_path}
                error={failedError}
                modelName={failedModelName}
                theme={theme}
                onToggleTheme={toggleTheme}
                onChooseModel={handleChooseAnotherModel}
                onReturnToJobs={() => handleTab("jobs")}
              />
            ) : transcript ? (
              <TranscriptEditor
                transcript={transcript}
                modelLabel={editorModelLabel}
                theme={theme}
                onToggleTheme={toggleTheme}
                onSegmentUpdated={handleSegmentUpdated}
                notify={notify}
                onOpenExport={() => setExportOpen(true)}
                onNewJob={handleNewJob}
              />
            ) : activeJobId ? (
              <TranscribeRunning
                progress={progressToShow}
                fileName={runningFileName}
                probe={audioPath && basename(audioPath) === basename(runningFileName) ? audioProbe : null}
                modelName={runningModelName}
                modelRuntimeText={runningRuntimeText}
                startedAt={jobStartedAt}
                canCancel={true}
                theme={theme}
                onToggleTheme={toggleTheme}
                onCancel={() => void handleCancelJob()}
              />
            ) : (
              <TranscribeSetup
                filePath={audioPath}
                probe={audioProbe}
                probing={probing}
                installedOptions={installedOptions}
                unavailableOptions={unavailableOptions}
                modelChoice={modelChoice}
                selectedModelName={selectedModelName}
                starting={starting}
                installLocked={installInProgress}
                hasLatestJob={jobs.some((job) => job.status === "completed")}
                startBlockedReason={startBlockedReason}
                toolNotice={toolNotice}
                dragActive={dragActive}
                theme={theme}
                onToggleTheme={toggleTheme}
                onPick={() => void handlePickAudio()}
                onClear={() => {
                  setAudioPath(null);
                  setAudioProbe(null);
                }}
                onOpenLatestJob={handleOpenLatestJob}
                onModelChoice={setModelChoice}
                onStart={() => void handleStartJob()}
                onManageModels={() => handleTab("models")}
              />
            )}
          </>
        )}

        {tab === "jobs" && (
          <JobsHistory
            jobs={jobs}
            loading={jobsLoading}
            selectedJobId={selectedJobId}
            progress={jobProgress}
            theme={theme}
            onToggleTheme={toggleTheme}
            onOpenJob={handleOpenJob}
            onRefresh={() => void refreshJobs()}
          />
        )}

        {tab === "models" && (
          <ModelsView
            models={models}
            loading={modelsLoading}
            error={modelsError}
            updates={modelUpdates}
            progress={downloadProgress}
            downloading={downloading}
            activeModelIds={activeModelIds}
            backendTools={backendTools}
            updatingModelId={updatingModelId}
            installInProgress={installInProgress}
            theme={theme}
            onToggleTheme={toggleTheme}
            onUpdatingChange={setUpdatingModelId}
            onDownload={(modelId) => void handleDownloadModel(modelId)}
            onCancel={(modelId) => void handleCancelDownload(modelId)}
            onRefresh={handleRefreshModels}
            onRegisterCustom={handleRegisterCustomModel}
            onRegisterHfDownload={handleRegisterHfDownloadModel}
            onRemoveCustom={handleRemoveCustomModel}
            onUninstall={handleUninstallModel}
            notify={notify}
          />
        )}

        {tab === "updates" && (
          <UpdatesView
            state={appUpdates.state}
            installBlockedReason={installBlockedReason}
            lastCheckedAt={lastUpdateCheckedAt}
            theme={theme}
            onToggleTheme={toggleTheme}
            onCheck={() => void appUpdates.checkForUpdates()}
            onDownload={() => void appUpdates.downloadUpdate()}
            onInstall={() => void appUpdates.installUpdate(activeWork)}
            onRetry={() => void appUpdates.retry(activeWork)}
            onOpenReleasePage={() => void appUpdates.openReleasePage()}
          />
        )}

        {tab === "about" && (
          <AboutView
            info={info}
            audioTools={audioTools}
            backendTools={backendTools}
            toolsChecking={toolsChecking}
            updateState={appUpdates.state}
            installBlockedReason={installBlockedReason}
            theme={theme}
            onToggleTheme={toggleTheme}
            onRecheckTools={() => void refreshTools()}
            onCheckUpdates={() => void appUpdates.checkForUpdates()}
            onDownloadUpdate={() => void appUpdates.downloadUpdate()}
            onInstallUpdate={() => void appUpdates.installUpdate(activeWork)}
            onRetryUpdate={() => void appUpdates.retry(activeWork)}
            onOpenUpdates={() => handleTab("updates")}
          />
        )}

      </div>

      {exportOpen && transcript && transcript.run_id && (
        <ExportModal
          jobId={transcript.job.id}
          runId={transcript.run_id}
          segmentCount={transcript.segments.length}
          editedCount={editorEditedCount}
          fileName={basename(transcript.job.source_path)}
          onClose={() => setExportOpen(false)}
          onExported={(path) => notify("success", path, "Export saved")}
          notify={notify}
        />
      )}

      <Toast toast={toast} onDismiss={() => setToast(null)} />
    </div>
  );
}
