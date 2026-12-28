import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";

import type {
  AppInfo,
  AudioProbe,
  BackendTools,
  CustomModelSpec,
  Encoding,
  ExportFormat,
  ExportOptions,
  HfDownloadModelSpec,
  HfModelUpdateOutcome,
  HfModelUpdateState,
  HfRepoInspection,
  JobProgressPayload,
  JobTranscript,
  ModelDownloadFinishedPayload,
  ModelDownloadProgressPayload,
  ModelInstallInfo,
  ModelMetadata,
  ToolPreflight,
  TranscriptSegment,
  TranscriptionJob,
  UninstallResult,
} from "./types";

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  checkAudioTools: () => invoke<ToolPreflight>("check_audio_tools"),
  checkBackendTools: () => invoke<BackendTools>("check_backend_tools"),

  // Jobs & pipeline
  listJobs: () => invoke<TranscriptionJob[]>("list_jobs"),
  createAndStartJob: (sourcePath: string, modelId: string | null) =>
    invoke<TranscriptionJob>("create_and_start_job", { sourcePath, modelId }),
  cancelJob: (jobId: string) => invoke<boolean>("cancel_job", { jobId }),
  getJobTranscript: (jobId: string, runId: string | null = null) =>
    invoke<JobTranscript>("get_job_transcript", { jobId, runId }),

  // Transcript editing
  updateSegmentText: (segmentId: number, editedText: string | null) =>
    invoke<TranscriptSegment>("update_segment_text", { segmentId, editedText }),
  updateSegmentSpeaker: (segmentId: number, speaker: string | null) =>
    invoke<TranscriptSegment>("update_segment_speaker", { segmentId, speaker }),

  // Myanmar helpers
  convertMyanmarText: (text: string, encoding: Encoding) =>
    invoke<string>("convert_myanmar_text", { text, encoding }),
  convertMyanmarTexts: (texts: string[], encoding: Encoding) =>
    invoke<string[]>("convert_myanmar_texts", { texts, encoding }),
  detectMyanmarEncoding: (text: string) =>
    invoke<Encoding>("detect_myanmar_encoding", { text }),

  // Models
  listModels: () => invoke<ModelMetadata[]>("list_models"),
  inspectHfRepo: (repoId: string) =>
    invoke<HfRepoInspection>("inspect_hf_repo", { repoId }),
  registerHfDownloadModel: (spec: HfDownloadModelSpec) =>
    invoke<ModelMetadata>("register_hf_download_model", { spec }),
  checkModelUpdates: () => invoke<HfModelUpdateState[]>("check_model_updates"),
  updateHfDownloadModel: (modelId: string) =>
    invoke<HfModelUpdateOutcome>("update_hf_download_model", { modelId }),
  repickHfDownloadModel: (modelId: string, spec: HfDownloadModelSpec) =>
    invoke<HfModelUpdateOutcome>("repick_hf_download_model", { modelId, spec }),
  downloadModel: (modelId: string) => invoke<void>("download_model", { modelId }),
  cancelModelDownload: (modelId: string) => invoke<boolean>("cancel_model_download", { modelId }),
  registerCustomModel: (spec: CustomModelSpec) =>
    invoke<ModelMetadata>("register_custom_model", { spec }),
  removeCustomModel: (modelId: string) => invoke<boolean>("remove_custom_model", { modelId }),
  getModelInstallInfo: (modelId: string) =>
    invoke<ModelInstallInfo>("get_model_install_info", { modelId }),
  uninstallModel: (modelId: string) => invoke<UninstallResult>("uninstall_model", { modelId }),

  // Audio probe & export
  probeAudioFile: (path: string) => invoke<AudioProbe>("probe_audio_file", { path }),
  exportTranscript: (
    jobId: string,
    runId: string,
    format: ExportFormat,
    options: ExportOptions,
    outputPath: string,
  ) => invoke<string>("export_transcript", { jobId, runId, format, options, outputPath }),

  // Events
  onJobProgress: (handler: (payload: JobProgressPayload) => void): Promise<UnlistenFn> =>
    listen<JobProgressPayload>("job-progress", (event) => handler(event.payload)),
  onModelDownloadProgress: (
    handler: (payload: ModelDownloadProgressPayload) => void,
  ): Promise<UnlistenFn> =>
    listen<ModelDownloadProgressPayload>("model-download-progress", (event) =>
      handler(event.payload),
    ),
  onModelDownloadFinished: (
    handler: (payload: ModelDownloadFinishedPayload) => void,
  ): Promise<UnlistenFn> =>
    listen<ModelDownloadFinishedPayload>("model-download-finished", (event) =>
      handler(event.payload),
    ),

  // Native dialogs
  pickAudioFile: async (): Promise<string | null> => {
    const result = await open({
      multiple: false,
      directory: false,
      title: "Choose an audio file",
      filters: [
        {
          name: "Audio",
          extensions: ["wav", "mp3", "m4a", "flac", "ogg", "aac", "opus", "mp4", "webm"],
        },
      ],
    });
    if (Array.isArray(result)) {
      return result[0] ?? null;
    }
    return result ?? null;
  },
  pickSavePath: async (defaultName: string, format: ExportFormat): Promise<string | null> => {
    const result = await save({
      defaultPath: defaultName,
      filters: [{ name: format.toUpperCase(), extensions: [format] }],
    });
    return result ?? null;
  },
  pickModelFile: async (): Promise<string | null> => {
    const result = await open({
      multiple: false,
      directory: false,
      title: "Choose a local model file",
      filters: [
        {
          name: "Model weights",
          extensions: ["onnx", "gguf", "bin", "safetensors", "pt", "pth"],
        },
        { name: "All files", extensions: ["*"] },
      ],
    });
    return Array.isArray(result) ? (result[0] ?? null) : (result ?? null);
  },
  pickModelDirectory: async (): Promise<string | null> => {
    const result = await open({
      multiple: false,
      directory: true,
      title: "Choose a local model folder",
    });
    return Array.isArray(result) ? (result[0] ?? null) : (result ?? null);
  },
  pickProjectorFile: async (): Promise<string | null> => {
    const result = await open({
      multiple: false,
      directory: false,
      title: "Choose a projector file (mmproj GGUF)",
      filters: [
        { name: "GGUF projector", extensions: ["gguf"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    return Array.isArray(result) ? (result[0] ?? null) : (result ?? null);
  },
  pickVocabFile: async (): Promise<string | null> => {
    const result = await open({
      multiple: false,
      directory: false,
      title: "Choose a vocabulary / tokenizer file",
      filters: [
        { name: "Vocabulary files", extensions: ["json", "txt", "model"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    return Array.isArray(result) ? (result[0] ?? null) : (result ?? null);
  },
};

/** Extract a readable message from an IPC rejection. */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

/** Format milliseconds as `HH:MM:SS,mmm`. */
export function formatTimestamp(ms: number): string {
  const total = Math.max(0, Math.round(ms));
  const hours = Math.floor(total / 3_600_000);
  const minutes = Math.floor((total % 3_600_000) / 60_000);
  const seconds = Math.floor((total % 60_000) / 1_000);
  const millis = total % 1_000;
  const pad = (value: number, width: number) => String(value).padStart(width, "0");
  return `${pad(hours, 2)}:${pad(minutes, 2)}:${pad(seconds, 2)},${pad(millis, 3)}`;
}

/** Human-friendly duration such as `5m 40s` or `2h 3m`. */
export function formatDuration(ms: number | null): string {
  if (ms === null || ms <= 0) return "—";
  const totalSeconds = Math.round(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) return `${hours}h ${minutes}m`;
  if (minutes > 0) return `${minutes}m ${seconds}s`;
  return `${seconds}s`;
}

/** Human-friendly byte size. */
export function formatBytes(bytes: number | null): string {
  if (bytes === null || bytes <= 0) return "—";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${value} B` : `${value.toFixed(value >= 100 ? 0 : 1)} ${units[unit]}`;
}

/** Format an epoch-millisecond timestamp as `YYYY-MM-DD HH:mm` for job history. */
export function formatDateTime(epochMs: number): string {
  const date = new Date(epochMs);
  if (Number.isNaN(date.getTime())) return "—";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function basename(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

export function statusLabel(status: string): string {
  return status.charAt(0).toUpperCase() + status.slice(1);
}
