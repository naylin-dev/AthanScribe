/**
 * Contextual hints for optional model backend executables.
 *
 * `gguf` (whisper.cpp) models need `whisper-cli`; `qwen3_asr` (llama.cpp)
 * models need `llama-server`. Other backends have no extra tool requirement,
 * so they never show a hint. When the availability check has not completed
 * (`null`), no hint is shown.
 */
import type { BackendTools, ModelMetadata } from "./types";

export type BackendToolName = "whisper-cli" | "llama-server";

type ToolModel = Pick<ModelMetadata, "backend">;

/** External executable `model` needs at transcription time, if any. */
export function backendToolForModel(model: ToolModel | null): BackendToolName | null {
  if (!model) return null;
  switch (model.backend) {
    case "gguf":
      return "whisper-cli";
    case "qwen3_asr":
      return "llama-server";
    default:
      return null;
  }
}

function toolAvailable(tool: BackendToolName, tools: BackendTools): boolean {
  return tool === "whisper-cli" ? tools.whisper_cli : tools.llama_server;
}

/** Missing tool name for `model` when `tools` reports it absent. */
export function missingBackendTool(
  model: ToolModel | null,
  tools: BackendTools | null,
): BackendToolName | null {
  if (!model || !tools) return null;
  const tool = backendToolForModel(model);
  if (!tool) return null;
  return toolAvailable(tool, tools) ? null : tool;
}

/** Contextual pre-job hint for a model whose backend tool is missing. */
export function backendToolHint(
  model: ToolModel | null,
  tools: BackendTools | null,
): string | null {
  const missing = missingBackendTool(model, tools);
  if (!missing) return null;
  return missing === "whisper-cli"
    ? "Needs `whisper-cli` (`brew install whisper.cpp`)"
    : "Needs `llama-server` (`brew install llama.cpp`)";
}
