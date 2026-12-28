/**
 * Runtime routing labels for models.
 *
 * Mirrors `native_onnx_vocab` from `build_transcriber` (`src-tauri/src/commands.rs`),
 * whose unit test pins the same shapes:
 * a local ONNX model (anything except a Hugging Face repo id) with a non-empty
 * `vocab_path` runs natively in-process through the ONNX CTC runner; every
 * other model — including a Hugging Face ONNX repo that does have a vocab file
 * — runs through the Python sidecar. Models and the Transcribe engine hint
 * both use these helpers so their labels cannot diverge again.
 */
import type { ModelMetadata } from "./types";

export type ModelRuntime = "mock" | "native-onnx-ctc" | "python-sidecar";

type RuntimeModel = Pick<ModelMetadata, "backend" | "source_kind" | "vocab_path">;

/** Whether the model records a usable vocabulary file path. */
function hasVocabFile(model: RuntimeModel): boolean {
  return (model.vocab_path ?? "").trim() !== "";
}

/** How `model` will actually execute at transcription time. */
export function modelRuntime(model: RuntimeModel | null): ModelRuntime {
  if (!model) return "mock";
  if (model.backend === "onnx" && model.source_kind !== "hf_repo" && hasVocabFile(model)) {
    return "native-onnx-ctc";
  }
  return "python-sidecar";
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
    default:
      return "Unknown backend";
  }
}

/** One-line hint under the Transcribe engine selector. */
export function engineHint(modelChoice: string, models: ReadonlyArray<ModelMetadata>): string {
  if (modelChoice === "mock") {
    return "Deterministic offline sample output — no model weights or runtime needed.";
  }
  const model = models.find((item) => item.id === modelChoice);
  if (!model) return "";
  if (modelRuntime(model) === "native-onnx-ctc") {
    return "Native ONNX CTC runner with vocab.json — runs locally without Python.";
  }
  if (model.backend === "onnx" && model.source_kind === "hf_repo") {
    return "Hugging Face ONNX repo — runs through the Python sidecar (python3 resolves and runs it).";
  }
  if (model.backend === "onnx") {
    return "ONNX model without a vocab file — runs through the Python sidecar.";
  }
  if (model.backend === "gguf") {
    return "Runs through the Python sidecar (python3 + whisper.cpp `whisper-cli`).";
  }
  return "Runs through the Python sidecar (python3 + backend packages).";
}
