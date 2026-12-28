import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/backendTools.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const { backendToolHint, backendToolForModel, missingBackendTool } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const missingAll = { whisper_cli: false, llama_server: false };
const presentAll = { whisper_cli: true, llama_server: true };

test("backend tool requirements follow the model backend", () => {
  assert.equal(backendToolForModel({ backend: "gguf" }), "whisper-cli");
  assert.equal(backendToolForModel({ backend: "qwen3_asr" }), "llama-server");
  assert.equal(backendToolForModel({ backend: "onnx" }), null);
  assert.equal(backendToolForModel({ backend: "seamless" }), null);
  assert.equal(backendToolForModel({ backend: "custom_sidecar" }), null);
  assert.equal(backendToolForModel({ backend: null }), null);
  assert.equal(backendToolForModel(null), null);
});

test("missing tool hints appear only for models whose backend tool is absent", () => {
  assert.equal(missingBackendTool({ backend: "gguf" }, missingAll), "whisper-cli");
  assert.equal(missingBackendTool({ backend: "qwen3_asr" }, missingAll), "llama-server");
  assert.equal(missingBackendTool({ backend: "onnx" }, missingAll), null);
  assert.equal(missingBackendTool({ backend: "gguf" }, presentAll), null);
  assert.equal(missingBackendTool({ backend: "qwen3_asr" }, presentAll), null);
  assert.equal(missingBackendTool({ backend: "gguf" }, null), null);

  assert.equal(
    backendToolHint({ backend: "gguf" }, { whisper_cli: true, llama_server: false }),
    null,
  );
  assert.ok(
    backendToolHint({ backend: "gguf" }, missingAll)?.includes("brew install whisper.cpp"),
  );
  assert.ok(
    backendToolHint({ backend: "qwen3_asr" }, missingAll)?.includes("brew install llama.cpp"),
  );
  assert.equal(
    backendToolHint({ backend: "qwen3_asr" }, { whisper_cli: false, llama_server: true }),
    null,
  );
  assert.equal(backendToolHint({ backend: "onnx" }, missingAll), null);
  assert.equal(backendToolHint({ backend: "seamless" }, missingAll), null);
  assert.equal(backendToolHint({ backend: "custom_sidecar" }, missingAll), null);
  assert.equal(backendToolHint({ backend: null }, missingAll), null);
});
