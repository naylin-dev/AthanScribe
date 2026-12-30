import { useCallback, useEffect, useRef, useState } from "react";

import { api, basename, errorMessage, formatBytes } from "./api";
import logo from "./assets/logo.png";
import AudioDropzone from "./components/AudioDropzone";
import ExportModal from "./components/ExportModal";
import Icon from "./components/Icon";
import JobProgressBar from "./components/JobProgressBar";
import JobsHistory from "./components/JobsHistory";
import ModelsView from "./components/ModelsView";
import Toast, { type ToastData } from "./components/Toast";
import TranscriptEditor from "./components/TranscriptEditor";
import UpdatePanel from "./components/UpdatePanel";
import { canInstallUpdate, canStartInstall, updateBadge } from "./appUpdates";
import { useAppUpdates } from "./useAppUpdates";
import { resolveStartOutcome } from "./jobStart";
import { updateStatesById } from "./modelUpdates";
import {
  nextTheme,
  parseTheme,
  THEME_STORAGE_KEY,
  themeToggleLabel,
  themeToggleText,
  type Theme,
} from "./theme";
import { formatToolNotice } from "./toolPreflight";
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

type Tab = "workspace" | "jobs" | "models";

const TERMINAL_STAGES: PipelineStage[] = ["completed", "failed", "cancelled"];

function isTerminal(stage: PipelineStage): boolean {
  return TERMINAL_STAGES.includes(stage);
}

function WorkspacePlaceholder({
  running,
  progress,
  fileName,
}: {
  running: boolean;
  progress: ProgressEvent | null;
  fileName: string | null;
}) {
  return (
    <>
      <header className="workspace-head">
        <div>
          <h1>Transcript workspace</h1>
          <p className="workspace-sub">
            Segments appear automatically once chunk merging and persistence finish.
          </p>
        </div>
        <button type="button" className="btn btn-secondary workspace-export-disabled" disabled>
          <Icon name="upload" size={15} />
          Export…
        </button>
      </header>

      <div className="workspace-placeholder">
        <div className="placeholder-hero">
          <span className="placeholder-icon">
            <Icon name={running ? "waveform" : "fileAudio"} size={26} />
          </span>
          <h2>{running ? "Transcribing audio locally…" : "No transcript open yet"}</h2>
          <p>
            {running ? (
              <>
                Processing{" "}
                <strong className="mono">{fileName ? basename(fileName) : "audio file"}</strong>{" "}
                on-device
                {progress && progress.total_chunks > 0
                  ? `, chunk ${Math.min(progress.current_chunk, progress.total_chunks)} of ${progress.total_chunks} (${progress.percent}%)`
                  : ""}
                . You can cancel at any time, or browse completed transcripts in Jobs history while
                this runs.
              </>
            ) : (
              <>
                Choose an audio file and start transcription from the Audio source panel, or open an
                existing job from Jobs history to review and edit its transcript here.
              </>
            )}
          </p>
        </div>

        <div className="placeholder-info-grid">
          <div className="placeholder-info-card">
            <span className="placeholder-info-icon">
              <Icon name="fileAudio" size={17} />
            </span>
            <div>
              <h3>Audio probing state</h3>
              <p>
                When a new file is picked, AthanScribe displays <strong>Probing duration…</strong>{" "}
                before enabling Start transcription. Missing probes or unsupported formats show a
                clear message instead of failing silently.
              </p>
            </div>
          </div>
          <div className="placeholder-info-card placeholder-info-ruby">
            <span className="placeholder-info-icon">
              <Icon name="alertTriangle" size={17} />
            </span>
            <div>
              <h3>Sidecar error handling</h3>
              <p>
                Missing model weights, checksum mismatches, or missing Python sidecars surface
                inline with clear recovery guidance. ONNX CTC models with a vocab file run natively
                without Python.
              </p>
            </div>
          </div>
        </div>
      </div>
    </>
  );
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
  const [audioTools, setAudioTools] = useState<ToolPreflight | null>(null);
  const [backendTools, setBackendTools] = useState<BackendTools | null>(null);
  const [tab, setTab] = useState<Tab>("workspace");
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
  const [modelChoice, setModelChoice] = useState("mock");
  const [starting, setStarting] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [updatesOpen, setUpdatesOpen] = useState(false);

  const notify = useCallback(
    (kind: ToastData["kind"], message: string, title?: string) => {
      setToast({ kind, message, title });
    },
    [],
  );

  const appUpdates = useAppUpdates(info?.version ?? null, notify);
  const updatePillBadge = updateBadge(appUpdates.state);
  const installInProgress = appUpdates.state.phase === "installing";

  useEffect(() => {
    void appUpdates.runLaunchCheck();
  }, [appUpdates.runLaunchCheck]);

  useEffect(() => {
    selectedJobIdRef.current = selectedJobId;
  }, [selectedJobId]);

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

  const openJob = useCallback(
    async (jobId: string) => {
      try {
        const data = await api.getJobTranscript(jobId);
        setTranscript(data);
        setSelectedJobId(jobId);
        setTab("workspace");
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
    void (async () => {
      try {
        setAudioTools(await api.checkAudioTools());
      } catch {
        // Preflight is a non-blocking notice; a failed check stays silent.
      }
    })();
    void (async () => {
      try {
        setBackendTools(await api.checkBackendTools());
      } catch {
        // Backend tool hints are best-effort; a failed check stays silent.
      }
    })();
    void refreshJobs();
    void refreshModels();
    void refreshModelUpdates();
  }, [notify, refreshJobs, refreshModels, refreshModelUpdates]);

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
            if (!isTerminal(stage)) return;

            clearActiveJob(payload.job_id);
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

  const handlePickAudio = async () => {
    try {
      const path = await api.pickAudioFile();
      if (!path) return;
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
      setTab("workspace");
      if (outcome.kind === "active") {
        const activeModelId = outcome.modelId;
        setActiveJobId(outcome.jobId);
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

  const progressToShow: ProgressEvent | null = activeJobId
    ? (jobProgress[activeJobId] ?? null)
    : selectedJobId
      ? (jobProgress[selectedJobId] ?? null)
      : null;

  const toolNotice = audioTools ? formatToolNotice(audioTools) : null;
  const installedModels = models.filter((model) => model.installed).length;
  const activeModelIds = Object.values(activeModelJobs);
  const running = Boolean(activeJobId);
  const modelDownloadActive = Object.values(downloading).some(Boolean) || updatingModelId !== null;
  const activeWork = { transcriptionRunning: running || starting, modelDownloadActive };
  const installCheck = canInstallUpdate(appUpdates.state, activeWork);
  const installBlockedReason = canStartInstall(appUpdates.state) ? installCheck.reason : null;

  return (
    <div className="app-shell">
      <header className="app-header">
        <div className="brand-block">
          <img className="brand-logo" src={logo} alt="AthanScribe logo" />
          <div className="brand-text">
            <span className="brand-name">AthanScribe</span>
            {info && (
              <button
                type="button"
                className="version-pill mono"
                onClick={() => setUpdatesOpen(true)}
                aria-label={
                  updatePillBadge.visible
                    ? `Version ${info.version}: update available, open software updates`
                    : `Version ${info.version}: open software updates`
                }
                title={updatePillBadge.label || "Check for updates"}
              >
                v{info.version}
                {updatePillBadge.visible && (
                  <span className="version-pill-dot" aria-hidden="true" />
                )}
              </button>
            )}
          </div>
        </div>

        <nav className="nav-pills" role="tablist" aria-label="Primary navigation">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "workspace"}
            className={`nav-pill ${tab === "workspace" ? "active" : ""}`}
            onClick={() => setTab("workspace")}
          >
            <Icon name="waveform" size={16} />
            Transcribe
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "jobs"}
            className={`nav-pill ${tab === "jobs" ? "active" : ""}`}
            onClick={() => {
              setTab("jobs");
              void refreshJobs();
            }}
          >
            <Icon name="history" size={16} />
            Jobs
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "models"}
            className={`nav-pill ${tab === "models" ? "active" : ""}`}
            onClick={() => {
              setTab("models");
              void refreshModels();
              void refreshModelUpdates();
            }}
          >
            <Icon name="cube" size={16} />
            Models
          </button>
        </nav>

        <div className="header-actions">
          <button
            type="button"
            className="theme-toggle"
            onClick={toggleTheme}
            aria-label={themeToggleLabel(theme)}
            title={themeToggleLabel(theme)}
          >
            <Icon name={theme === "dark" ? "sun" : "moon"} size={14} />
            <span>{themeToggleText(theme)}</span>
          </button>
          <div className="header-status">
            <Icon name="lock" size={14} className="header-status-icon" />
            <span>Offline · Local SQLite</span>
          </div>
        </div>
      </header>

      <main className="app-main">
        {toolNotice && (
          <div className="tool-notice" role="status">
            <Icon name="alertTriangle" size={16} />
            <div className="tool-notice-body">
              <strong>{toolNotice.title}</strong>
              <p>{toolNotice.detail}</p>
            </div>
          </div>
        )}
        {tab === "workspace" && (
          <div className="workspace-grid">
            <aside className="rail">
              <AudioDropzone
                filePath={audioPath}
                probe={audioProbe}
                probing={probing}
                models={models}
                modelChoice={modelChoice}
                backendTools={backendTools}
                starting={starting}
                locked={running}
                installLocked={installInProgress}
                onPick={() => void handlePickAudio()}
                onClear={() => {
                  setAudioPath(null);
                  setAudioProbe(null);
                }}
                onModelChoice={setModelChoice}
                onStart={() => void handleStartJob()}
              />

              {progressToShow && (
                <JobProgressBar
                  progress={progressToShow}
                  canCancel={Boolean(activeJobId)}
                  onCancel={() => void handleCancelJob()}
                />
              )}
            </aside>

            <section className="workspace-main">
              {transcript ? (
                <TranscriptEditor
                  transcript={transcript}
                  onSegmentUpdated={handleSegmentUpdated}
                  notify={notify}
                  onOpenExport={() => setExportOpen(true)}
                />
              ) : (
                <WorkspacePlaceholder
                  running={running}
                  progress={progressToShow}
                  fileName={audioPath}
                />
              )}
            </section>
          </div>
        )}

        {tab === "jobs" && (
          <div className="page">
            <JobsHistory
              jobs={jobs}
              loading={jobsLoading}
              onOpenJob={(jobId) => void openJob(jobId)}
              onRefresh={() => void refreshJobs()}
            />
          </div>
        )}

        {tab === "models" && (
          <div className="page">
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
          </div>
        )}
      </main>

      {exportOpen && transcript && transcript.run_id && (
        <ExportModal
          jobId={transcript.job.id}
          runId={transcript.run_id}
          segmentCount={transcript.segments.length}
          fileName={basename(transcript.job.source_path)}
          onClose={() => setExportOpen(false)}
          onExported={(path) => notify("success", path, "Export saved")}
          notify={notify}
        />
      )}

      {updatesOpen && (
        <UpdatePanel
          state={appUpdates.state}
          installBlockedReason={installBlockedReason}
          onClose={() => setUpdatesOpen(false)}
          onCheck={() => void appUpdates.checkForUpdates()}
          onDownload={() => void appUpdates.downloadUpdate()}
          onInstall={() => void appUpdates.installUpdate(activeWork)}
          onRetry={() => void appUpdates.retry(activeWork)}
          onOpenReleasePage={() => void appUpdates.openReleasePage()}
        />
      )}

      <Toast toast={toast} onDismiss={() => setToast(null)} />

      <footer className="app-footer">
        <span className="footer-burmese">မင်္ဂလာပါ · AthanScribe</span>
        <span className="footer-meta">
          {installedModels} model{installedModels === 1 ? "" : "s"} installed · Local data stored on
          this device
        </span>
      </footer>
    </div>
  );
}
