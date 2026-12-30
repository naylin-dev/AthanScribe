import type {
  HfDownloadModelSpec,
  HfModelFile,
  HfRepoFile,
  HfRepoInspection,
  ModelBackend,
} from "./types";

/** Human-readable backend label used in selection errors. */
function backendLabel(backend: ModelBackend): string {
  switch (backend) {
    case "gguf":
      return "whisper.cpp GGUF";
    case "qwen3_asr":
      return "Qwen3-ASR";
    case "onnx":
      return "ONNX CTC";
    case "seamless":
      return "Seamless";
    case "custom_sidecar":
      return "Custom sidecar";
    case "tiny_asr":
      return "TinyASR";
  }
}

function backendMismatch(
  file: HfRepoFile,
  backend: ModelBackend,
  role: string,
): string | null {
  if (!file.backend || file.backend === backend) return null;
  return `The selected ${role} \`${file.path}\` runs with the ${backendLabel(file.backend)} backend, not ${backendLabel(backend)}.`;
}

/** Human-readable role label for a repository file row. */
export function hfRoleLabel(role: HfRepoFile["role"]): string {
  switch (role) {
    case "main":
      return "Main weights";
    case "mmproj":
      return "Projector";
    case "vocab":
      return "Vocabulary";
    default:
      return "Other";
  }
}

/** Selection suggested by an inspection result (only enabled suggested files). */
export function suggestedHfSelection(inspection: HfRepoInspection): string[] {
  const enabled = new Set(
    inspection.files.filter((file) => file.enabled).map((file) => file.path),
  );
  const selected: string[] = [];
  for (const path of [
    inspection.suggestions.main_file,
    inspection.suggestions.mmproj_file,
    inspection.suggestions.vocab_file,
  ]) {
    if (path && enabled.has(path) && !selected.includes(path)) {
      selected.push(path);
    }
  }
  return selected;
}

/**
 * Select enabled files matching `paths` (one per role), for re-picking a
 * repository after an upstream file vanished.
 */
export function selectionForPaths(
  inspection: HfRepoInspection,
  paths: readonly string[],
): string[] {
  const wanted = new Set(paths);
  const roles = new Set<string>();
  const selected: string[] = [];
  for (const file of inspection.files) {
    if (!file.enabled || file.role === "other" || !wanted.has(file.path) || roles.has(file.role)) {
      continue;
    }
    roles.add(file.role);
    selected.push(file.path);
  }
  return selected;
}

/**
 * Toggle a repository file in the selection. Disabled files and supporting
 * files cannot be selected; each role (main / projector / vocabulary) keeps at
 * most one selected file so switching quants or vocabularies replaces it.
 */
export function toggleHfFile(
  selection: readonly string[],
  file: HfRepoFile,
  files: readonly HfRepoFile[],
): string[] {
  if (!file.enabled || file.role === "other") {
    return [...selection];
  }
  if (selection.includes(file.path)) {
    return selection.filter((path) => path !== file.path);
  }
  const sameRole = new Set(
    files.filter((item) => item.role === file.role).map((item) => item.path),
  );
  return [...selection.filter((path) => !sameRole.has(path)), file.path];
}

/** Selected files in repository order, ignoring disabled or unknown paths. */
export function selectedHfFiles(
  inspection: HfRepoInspection,
  selection: readonly string[],
): HfRepoFile[] {
  const chosen = new Set(selection);
  return inspection.files.filter((file) => file.enabled && chosen.has(file.path));
}

/**
 * Explain why the current selection cannot be added, or `null` when it can.
 *
 * Mirrors the validation in `register_hf_download_model` in
 * `crates/athanscribe-core/src/models_manager/hf_download.rs`; keep both in sync.
 */
export function hfSelectionReason(
  inspection: HfRepoInspection,
  backend: ModelBackend,
  selection: readonly string[],
): string | null {
  const files = selectedHfFiles(inspection, selection);
  if (files.some((file) => file.role === "other")) {
    return "Supporting files cannot be selected.";
  }
  const mains = files.filter((file) => file.role === "main");
  const vocabs = files.filter((file) => file.role === "vocab");
  const mmprojs = files.filter((file) => file.role === "mmproj");
  if (backend === "gguf") {
    if (mains.length !== 1) {
      return "Select one GGUF main file.";
    }
    if (!mains[0].path.toLowerCase().endsWith(".gguf")) {
      return "The main file must be a .gguf file for whisper.cpp.";
    }
    if (vocabs.length > 0 || mmprojs.length > 0) {
      return "whisper.cpp GGUF models use a single .gguf file in this version.";
    }
    return backendMismatch(mains[0], backend, "main file");
  }
  if (backend === "qwen3_asr") {
    if (mains.length !== 1) {
      return "Select one GGUF main file.";
    }
    if (!mains[0].path.toLowerCase().endsWith(".gguf")) {
      return "The main file must be a .gguf file for Qwen3-ASR.";
    }
    if (mmprojs.length !== 1) {
      return "Qwen3-ASR models need exactly one mmproj projector .gguf file.";
    }
    if (!mmprojs[0].path.toLowerCase().endsWith(".gguf")) {
      return "The projector file must be a .gguf file.";
    }
    if (vocabs.length > 0) {
      return "Qwen3-ASR models do not use a vocab.json file.";
    }
    return (
      backendMismatch(mains[0], backend, "main file") ??
      backendMismatch(mmprojs[0], backend, "projector")
    );
  }
  if (backend === "tiny_asr") {
    return "TinyASR models are catalog-only in this version; Hugging Face downloads support the GGUF, ONNX and Qwen3-ASR backends.";
  }
  if (backend === "onnx") {
    if (mains.length !== 1) {
      return "Select one ONNX main file.";
    }
    if (!mains[0].path.toLowerCase().endsWith(".onnx")) {
      return "The main file must be a .onnx file for the ONNX backend.";
    }
    if (vocabs.length !== 1) {
      return "ONNX models need one paired vocab.json file.";
    }
    if (mmprojs.length > 0) {
      return "ONNX models do not use a projector file.";
    }
    return (
      backendMismatch(mains[0], backend, "main file") ??
      backendMismatch(vocabs[0], backend, "vocabulary")
    );
  }
  return "Hugging Face downloads support the GGUF, ONNX and Qwen3-ASR backends in this version.";
}

export interface HfDownloadDraft {
  inspection: HfRepoInspection;
  selection: readonly string[];
  name: string;
  backend: ModelBackend;
  extraArgs?: string | null;
  language?: string | null;
}

export interface HfDownloadBuild {
  ok: boolean;
  spec: HfDownloadModelSpec | null;
  reason: string | null;
}

/** Build the pinned add-model payload, or explain what is missing. */
export function buildHfDownloadSpec(draft: HfDownloadDraft): HfDownloadBuild {
  const name = draft.name.trim();
  if (!name) {
    return { ok: false, spec: null, reason: "Enter a display name." };
  }
  const reason = hfSelectionReason(draft.inspection, draft.backend, draft.selection);
  if (reason) {
    return { ok: false, spec: null, reason };
  }
  const files: HfModelFile[] = selectedHfFiles(draft.inspection, draft.selection).map(
    (file) => ({
      path: file.path,
      size_bytes: file.size_bytes,
      sha256: file.sha256,
      role: file.role,
      backend: file.backend,
    }),
  );
  const extraArgs = (draft.extraArgs ?? "").trim();
  return {
    ok: true,
    reason: null,
    spec: {
      repo_id: draft.inspection.repo_id,
      revision: draft.inspection.revision_sha,
      name,
      backend: draft.backend,
      files,
      extra_args: extraArgs ? extraArgs : null,
      language: draft.language ?? "my",
    },
  };
}
