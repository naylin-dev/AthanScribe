// TypeScript mirrors of the Rust IPC payloads in `athanscribe-core` and
// `src-tauri/src/commands.rs`.

export type JobStatus =
  | "queued"
  | "preprocessing"
  | "transcribing"
  | "merging"
  | "completed"
  | "failed"
  | "cancelled";

export type RunStatus = "pending" | "running" | "completed" | "failed" | "cancelled";

export type ModelBackend =
  | "gguf"
  | "onnx"
  | "seamless"
  | "custom_sidecar"
  | "qwen3_asr"
  | "tiny_asr";

export type ModelSourceKind =
  | "catalog"
  | "local_file"
  | "local_dir"
  | "hf_repo"
  | "hf_download";

export type HfFileRole = "main" | "mmproj" | "vocab" | "other";

export type Encoding = "unicode" | "zawgyi";

export type PipelineStage =
  | "preprocessing"
  | "transcribing"
  | "merging"
  | "persisting"
  | "completed"
  | "failed"
  | "cancelled";

export type ExportFormat = "srt" | "txt" | "json" | "docx";

export interface AppInfo {
  name: string;
  version: string;
}

export interface ToolPreflight {
  missing: string[];
  message: string | null;
  guidance: string;
}

export interface BackendTools {
  whisper_cli: boolean;
  llama_server: boolean;
}

export interface TranscriptionJob {
  id: string;
  source_path: string;
  status: JobStatus;
  duration_ms: number | null;
  error: string | null;
  created_at: number;
  updated_at: number;
}

export interface TranscriptionRun {
  id: string;
  job_id: string;
  model_id: string | null;
  status: RunStatus;
  error: string | null;
  created_at: number;
  updated_at: number;
}

export interface TranscriptSegment {
  id: number;
  run_id: string;
  chunk_id: number | null;
  chunk_index: number;
  start_ms: number;
  end_ms: number;
  raw_text: string;
  edited_text: string | null;
  speaker: string | null;
  created_at: number;
  updated_at: number;
}

export interface ModelMetadata {
  id: string;
  name: string;
  language: string;
  version: string | null;
  source_kind: ModelSourceKind;
  model_path: string | null;
  vocab_path: string | null;
  projector_path: string | null;
  extra_args: string | null;
  description: string | null;
  backend: ModelBackend | null;
  license: string | null;
  size_bytes: number | null;
  sha256: string | null;
  installed: boolean;
  created_at: number;
  hf_repo: string | null;
  hf_revision: string | null;
  hf_files: HfModelFile[];
}

export interface HfModelFile {
  path: string;
  size_bytes: number;
  sha256: string | null;
  role: HfFileRole;
  backend?: ModelBackend | null;
}

export interface HfRepoFile {
  path: string;
  size_bytes: number;
  sha256: string | null;
  role: HfFileRole;
  backend: ModelBackend | null;
  enabled: boolean;
  disabled_reason: string | null;
}

export interface HfRepoSuggestions {
  name: string;
  language: string;
  backend: ModelBackend | null;
  main_file: string | null;
  mmproj_file: string | null;
  vocab_file: string | null;
  reason: string | null;
}

export interface HfRepoInspection {
  repo_id: string;
  revision_sha: string;
  files: HfRepoFile[];
  suggestions: HfRepoSuggestions;
}

export interface HfDownloadModelSpec {
  repo_id: string;
  revision: string;
  name: string;
  backend: ModelBackend;
  files: HfModelFile[];
  extra_args?: string | null;
  language?: string | null;
}

export interface HfModelUpdateState {
  model_id: string;
  pinned_revision: string;
  latest_sha: string;
  update_available: boolean;
}

export interface HfModelUpdateOutcome {
  needs_repick: boolean;
  model_id: string;
  repo_id: string;
  latest_sha: string;
  missing_files: string[];
  model: ModelMetadata | null;
}

export interface CustomModelSpec {
  name: string;
  backend: ModelBackend;
  source_kind: ModelSourceKind;
  model_path: string;
  vocab_path?: string | null;
  projector_path?: string | null;
  extra_args?: string | null;
  language?: string | null;
}

export interface ProgressEvent {
  stage: PipelineStage;
  current_chunk: number;
  total_chunks: number;
  percent: number;
  message: string | null;
}

export interface JobProgressPayload {
  job_id: string;
  run_id: string;
  event: ProgressEvent;
}

export interface DownloadProgress {
  downloaded_bytes: number;
  total_bytes: number | null;
}

export interface ModelDownloadProgressPayload {
  model_id: string;
  progress: DownloadProgress;
}

export interface ModelDownloadFinishedPayload {
  model_id: string;
  success: boolean;
  model: ModelMetadata | null;
  error: string | null;
}

export interface JobTranscript {
  job: TranscriptionJob;
  run_id: string | null;
  runs: TranscriptionRun[];
  segments: TranscriptSegment[];
}

export interface ModelInstallInfo {
  installed: boolean;
  deletable: boolean;
  directory: string | null;
  disk_bytes: number;
  in_use: boolean;
  busy_reason: string | null;
}

export interface UninstallResult {
  model: ModelMetadata;
  freed_bytes: number;
}

export interface ModelActionResult {
  ok: boolean;
  error?: string;
}

export interface AudioProbe {
  duration_ms: number;
  sample_rate: number;
  channels: number;
  format_name: string;
  codec_name: string | null;
  size_bytes: number | null;
}

export interface ExportOptions {
  encoding: Encoding;
  use_edited_text: boolean;
  cleanup_text: boolean;
  include_metadata: boolean;
  include_timestamps: boolean;
  include_speakers: boolean;
  max_line_chars: number;
  docx_font: string;
}

export function defaultExportOptions(): ExportOptions {
  return {
    encoding: "unicode",
    use_edited_text: true,
    cleanup_text: true,
    include_metadata: true,
    include_timestamps: true,
    include_speakers: true,
    max_line_chars: 42,
    docx_font: "Noto Sans Myanmar",
  };
}
