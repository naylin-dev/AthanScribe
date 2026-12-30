/**
 * Runtime routing labels for models.
 *
 * Mirrors `native_onnx_vocab` from `build_transcriber` (`src-tauri/src/commands.rs`),
 * whose unit test pins the same shapes:
 * an ONNX model with a non-empty `vocab_path` runs natively in-process through
 * the ONNX CTC runner for every source kind except the legacy `hf_repo` kind
 * (which is resolved by the Python sidecar); `qwen3_asr` models run locally
 * through llama.cpp (`llama-server`); `tiny_asr` models run natively through
 * the in-process TinyASR runner with their sibling Silero VAD graph; every
 * other model runs through the Python sidecar. Models and the Transcribe
 * engine hint both use these helpers so their labels cannot diverge again.
 */
import { backendToolHint } from "./backendTools";
import type { BackendTools, ModelMetadata, ModelSourceKind } from "./types";

export type ModelRuntime =
  | "mock"
  | "native-onnx-ctc"
  | "native-tinyasr"
  | "llama-cpp"
  | "python-sidecar";

type RuntimeModel = Pick<ModelMetadata, "backend" | "source_kind" | "vocab_path">;

/** Whether the model records a usable vocabulary file path. */
function hasVocabFile(model: RuntimeModel): boolean {
  return (model.vocab_path ?? "").trim() !== "";
}

/** How `model` will actually execute at transcription time. */
export function modelRuntime(model: RuntimeModel | null): ModelRuntime {
  if (!model) return "mock";
  if (model.backend === "qwen3_asr") {
    return "llama-cpp";
  }
  if (model.backend === "tiny_asr") {
    return "native-tinyasr";
  }
  if (model.backend === "onnx" && model.source_kind !== "hf_repo" && hasVocabFile(model)) {
    return "native-onnx-ctc";
  }
  return "python-sidecar";
}

/** Source chip shown on model cards in the Models tab. */
export function modelSourceLabel(kind: ModelSourceKind): string {
  switch (kind) {
    case "catalog":
      return "Catalog";
    case "local_file":
      return "Local file";
    case "local_dir":
      return "Local folder";
    case "hf_repo":
      return "Hugging Face repo (legacy)";
    case "hf_download":
      return "Hugging Face download";
  }
}

/**
 * Models offered by the Transcribe engine selector: installed models plus
 * added Hugging Face downloads, which stay selectable while Not installed so
 * starting a job reports the existing "not installed yet" message.
 */
export function selectableEngineModels(models: ReadonlyArray<ModelMetadata>): ModelMetadata[] {
  return models.filter((model) => model.installed || model.source_kind === "hf_download");
}

/** Short runtime chip shown on model cards in the Models tab. */
export function modelRuntimeLabel(model: RuntimeModel | null): string {
  if (!model) return "Mock transcriber";
  switch (model.backend) {
    case "onnx":
      if (modelRuntime(model) === "native-onnx-ctc") {
        return "ONNX · native (no Python)";
      }
      if (model.source_kind === "hf_repo") {
        return hasVocabFile(model)
          ? "ONNX · Python sidecar (Hugging Face repo + vocab.json)"
          : "ONNX · Python sidecar (Hugging Face repo, no vocab.json)";
      }
      return "ONNX · Python sidecar (no vocab.json)";
    case "gguf":
      return "GGUF · Python sidecar (whisper.cpp)";
    case "seamless":
      return "Seamless · Python sidecar";
    case "custom_sidecar":
      return "Custom sidecar";
    case "qwen3_asr":
      return "Qwen3-ASR GGUF · llama.cpp (no Python)";
    case "tiny_asr":
      return "TinyASR · native (no Python)";
    default:
      return "Unknown backend";
  }
}

/** One-line hint under the Transcribe engine selector. */
export function engineHint(
  modelChoice: string,
  models: ReadonlyArray<ModelMetadata>,
  tools: BackendTools | null = null,
): string {
  if (modelChoice === "mock") {
    return "Deterministic offline sample output; no model weights or runtime needed.";
  }
  const model = models.find((item) => item.id === modelChoice);
  if (!model) return "";
  const hint = runtimeHint(model);
  const toolHint = backendToolHint(model, tools);
  return toolHint ? `${hint} ${toolHint}` : hint;
}

function runtimeHint(model: ModelMetadata): string {
  if (modelRuntime(model) === "llama-cpp") {
    return "Runs locally through llama.cpp `llama-server` with its projector; no Python needed.";
  }
  if (modelRuntime(model) === "native-onnx-ctc") {
    return "Native ONNX CTC runner with vocab.json; runs locally without Python.";
  }
  if (modelRuntime(model) === "native-tinyasr") {
    return "Native TinyASR runner with its sibling Silero VAD graph; runs locally without Python.";
  }
  if (model.backend === "onnx" && model.source_kind === "hf_repo") {
    return "Hugging Face ONNX repo; runs through the Python sidecar (python3 resolves and runs it).";
  }
  if (model.backend === "onnx") {
    return "ONNX model without a vocab file; runs through the Python sidecar.";
  }
  if (model.backend === "gguf") {
    return "Runs through the Python sidecar (python3 + whisper.cpp `whisper-cli`).";
  }
  if (model.backend === "custom_sidecar") {
    if (model.source_kind === "catalog") {
      return "Runs the model folder's own transcribe.py through the bundled Python sidecar (python3 + PyTorch packages).";
    }
    return "Runs through the Python sidecar with a custom script; set ATHANSCRIBE_SIDECAR_SCRIPT to a script implementing the JSON protocol.";
  }
  return "Runs through the Python sidecar (python3 + backend packages).";
}
