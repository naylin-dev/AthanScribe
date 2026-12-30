import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const compilerOptions = { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 };
const backendSource = await readFile(
  new URL("../src/backendTools.ts", import.meta.url),
  "utf8",
);
const backendOutput = ts.transpileModule(backendSource, { compilerOptions }).outputText;
const backendUrl = `data:text/javascript;base64,${Buffer.from(backendOutput).toString("base64")}`;
const source = (
  await readFile(new URL("../src/modelRuntime.ts", import.meta.url), "utf8")
).replace("./backendTools", backendUrl);
const { outputText } = ts.transpileModule(source, { compilerOptions });
const {
  engineHint,
  modelRuntime,
  modelRuntimeLabel,
  modelSourceLabel,
  selectableEngineModels,
} = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const model = (overrides) => ({
  id: "model-1",
  name: "Test model",
  language: "my",
  version: null,
  source_kind: "local_file",
  model_path: "/models/model.onnx",
  vocab_path: "/models/vocab.json",
  extra_args: null,
  description: null,
  backend: "onnx",
  license: null,
  size_bytes: null,
  sha256: null,
  installed: true,
  created_at: 0,
  ...overrides,
});

const localOnnxWithVocab = model({});
const localDirOnnxWithVocab = model({ id: "model-2", source_kind: "local_dir" });
const localOnnxNoVocab = model({ id: "model-3", vocab_path: null });
const localOnnxBlankVocab = model({ id: "model-4", vocab_path: "   " });
const hfOnnxWithVocab = model({
  id: "model-5",
  source_kind: "hf_repo",
  model_path: "owner/repo",
});
const hfOnnxNoVocab = model({
  id: "model-6",
  source_kind: "hf_repo",
  model_path: "owner/repo",
  vocab_path: null,
});
const gguf = model({
  id: "model-7",
  backend: "gguf",
  model_path: "/models/model.gguf",
  vocab_path: null,
});
const hfDownloadOnnxWithVocab = model({
  id: "model-10",
  source_kind: "hf_download",
  model_path: "/models/hf-1/model.onnx",
  vocab_path: "/models/hf-1/vocab.json",
});
const hfDownloadOnnxNoVocab = model({
  id: "model-11",
  source_kind: "hf_download",
  model_path: "/models/hf-2/model.onnx",
  vocab_path: null,
});
const hfDownloadGguf = model({
  id: "model-12",
  source_kind: "hf_download",
  backend: "gguf",
  model_path: "/models/hf-3/model.gguf",
  vocab_path: null,
});
const qwen3Asr = model({
  id: "model-13",
  backend: "qwen3_asr",
  source_kind: "local_file",
  model_path: "/models/model.gguf",
  projector_path: "/models/mmproj.gguf",
  vocab_path: null,
});
const tinyAsr = model({
  id: "model-14",
  backend: "tiny_asr",
  source_kind: "catalog",
  model_path: "/models/telegrammessenger-tinyasr-my/my.tzf.gz",
  vocab_path: null,
});
const seamless = model({ id: "model-8", backend: "seamless", vocab_path: null });
const custom = model({ id: "model-9", backend: "custom_sidecar", vocab_path: null });
const customCatalog = model({
  id: "model-15",
  backend: "custom_sidecar",
  source_kind: "catalog",
  vocab_path: null,
});

const shapes = [
  localOnnxWithVocab,
  localDirOnnxWithVocab,
  localOnnxNoVocab,
  localOnnxBlankVocab,
  hfOnnxWithVocab,
  hfOnnxNoVocab,
  gguf,
  seamless,
  custom,
  hfDownloadOnnxWithVocab,
  hfDownloadOnnxNoVocab,
  hfDownloadGguf,
  qwen3Asr,
  tinyAsr,
  customCatalog,
];

test("routing matches build_transcriber", () => {
  assert.equal(modelRuntime(null), "mock");
  assert.equal(modelRuntime(localOnnxWithVocab), "native-onnx-ctc");
  assert.equal(modelRuntime(localDirOnnxWithVocab), "native-onnx-ctc");
  assert.equal(modelRuntime(localOnnxNoVocab), "python-sidecar");
  assert.equal(modelRuntime(localOnnxBlankVocab), "python-sidecar");
  assert.equal(modelRuntime(hfOnnxWithVocab), "python-sidecar");
  assert.equal(modelRuntime(hfOnnxNoVocab), "python-sidecar");
  assert.equal(modelRuntime(hfDownloadOnnxWithVocab), "native-onnx-ctc");
  assert.equal(modelRuntime(hfDownloadOnnxNoVocab), "python-sidecar");
  assert.equal(modelRuntime(hfDownloadGguf), "python-sidecar");
  assert.equal(modelRuntime(qwen3Asr), "llama-cpp");
  assert.equal(modelRuntime(tinyAsr), "native-tinyasr");
  assert.equal(modelRuntime(gguf), "python-sidecar");
  assert.equal(modelRuntime(seamless), "python-sidecar");
  assert.equal(modelRuntime(custom), "python-sidecar");
});

test("labels never claim native for a model that runs through the sidecar", () => {
  for (const shape of shapes) {
    const runtime = modelRuntime(shape);
    const label = modelRuntimeLabel(shape);
    if (
      runtime === "native-onnx-ctc" ||
      runtime === "native-tinyasr" ||
      runtime === "llama-cpp"
    ) {
      assert.ok(label.includes("no Python"), label);
      assert.ok(!label.includes("sidecar"), label);
      if (runtime === "llama-cpp") {
        assert.ok(label.includes("llama.cpp"), label);
      } else {
        assert.ok(label.includes("native"), label);
      }
    } else {
      assert.ok(
        label.includes("sidecar") || label.includes("Python"),
        `sidecar runtime but label is \`${label}\``,
      );
      assert.ok(!label.includes("no Python"), label);
    }
  }
});

test("Hugging Face ONNX repo with a vocab file is labelled as the Python sidecar", () => {
  assert.equal(
    modelRuntimeLabel(hfOnnxWithVocab),
    "ONNX · Python sidecar (Hugging Face repo + vocab.json)",
  );
  assert.equal(modelRuntimeLabel(localOnnxWithVocab), "ONNX · native (no Python)");
  assert.equal(modelRuntimeLabel(localOnnxNoVocab), "ONNX · Python sidecar (no vocab.json)");
  assert.equal(modelRuntimeLabel(tinyAsr), "TinyASR · native (no Python)");
  assert.equal(modelRuntimeLabel(null), "Mock transcriber");
});

test("engine hint agrees with the runtime for both ONNX shapes", () => {
  const models = shapes;

  const nativeHint = engineHint("model-1", models);
  assert.ok(nativeHint.includes("Native ONNX CTC"), nativeHint);
  assert.ok(nativeHint.includes("without Python"), nativeHint);

  const hfHint = engineHint("model-5", models);
  assert.ok(hfHint.includes("Hugging Face"), hfHint);
  assert.ok(hfHint.includes("Python sidecar"), hfHint);
  assert.ok(!hfHint.includes("without Python"), hfHint);

  const noVocabHint = engineHint("model-3", models);
  assert.ok(noVocabHint.includes("Python sidecar"), noVocabHint);
  assert.ok(noVocabHint.includes("without a vocab file"), noVocabHint);

  const ggufHint = engineHint("model-7", models);
  assert.ok(ggufHint.includes("Python sidecar"), ggufHint);
  assert.ok(ggufHint.includes("whisper-cli"), ggufHint);

  const hfDownloadHint = engineHint("model-10", models);
  assert.ok(hfDownloadHint.includes("Native ONNX CTC"), hfDownloadHint);
  assert.ok(hfDownloadHint.includes("without Python"), hfDownloadHint);

  const qwen3Hint = engineHint("model-13", models);
  assert.ok(qwen3Hint.includes("llama.cpp"), qwen3Hint);
  assert.ok(qwen3Hint.includes("llama-server"), qwen3Hint);
  assert.ok(qwen3Hint.includes("no Python"), qwen3Hint);

  const tinyHint = engineHint("model-14", models);
  assert.ok(tinyHint.includes("TinyASR"), tinyHint);
  assert.ok(tinyHint.includes("Silero VAD"), tinyHint);
  assert.ok(tinyHint.includes("without Python"), tinyHint);
  assert.ok(!tinyHint.includes("sidecar"), tinyHint);

  assert.ok(engineHint("mock", models).includes("Deterministic offline"));
  assert.equal(engineHint("missing-id", models), "");
});

test("custom sidecar hint distinguishes the catalog loader from a script override", () => {
  const localHint = engineHint("model-9", shapes);
  assert.ok(localHint.includes("ATHANSCRIBE_SIDECAR_SCRIPT"), localHint);
  assert.ok(!localHint.includes("transcribe.py"), localHint);

  const catalogHint = engineHint("model-15", shapes);
  assert.ok(catalogHint.includes("transcribe.py"), catalogHint);
  assert.ok(catalogHint.includes("bundled"), catalogHint);
  assert.ok(!catalogHint.includes("ATHANSCRIBE_SIDECAR_SCRIPT"), catalogHint);
});

test("engine hint repeats a missing backend tool for the selected model only", () => {
  const models = shapes;
  const missingAll = { whisper_cli: false, llama_server: false };
  const presentAll = { whisper_cli: true, llama_server: true };

  const ggufMissing = engineHint("model-7", models, missingAll);
  assert.ok(ggufMissing.includes("whisper-cli"), ggufMissing);
  assert.ok(ggufMissing.includes("brew install whisper.cpp"), ggufMissing);
  assert.equal(engineHint("model-7", models, presentAll), engineHint("model-7", models));

  const qwenMissing = engineHint("model-13", models, missingAll);
  assert.ok(qwenMissing.includes("llama-server"), qwenMissing);
  assert.ok(qwenMissing.includes("brew install llama.cpp"), qwenMissing);
  assert.equal(
    engineHint("model-13", models, { whisper_cli: false, llama_server: true }),
    engineHint("model-13", models),
  );

  for (const id of ["model-1", "model-5", "model-8", "model-9", "model-14", "mock"]) {
    const hint = engineHint(id, models, missingAll);
    assert.ok(!hint.includes("brew install"), `${id}: ${hint}`);
  }
});

test("source labels distinguish downloaded repository models from legacy hf_repo rows", () => {
  assert.equal(modelSourceLabel("catalog"), "Catalog");
  assert.equal(modelSourceLabel("local_file"), "Local file");
  assert.equal(modelSourceLabel("local_dir"), "Local folder");
  assert.equal(modelSourceLabel("hf_download"), "Hugging Face download");
  assert.equal(modelSourceLabel("hf_repo"), "Hugging Face repo (legacy)");
  assert.equal(
    modelRuntimeLabel(hfDownloadOnnxWithVocab),
    "ONNX · native (no Python)",
  );
  assert.equal(
    modelRuntimeLabel(hfDownloadGguf),
    "GGUF · Python sidecar (whisper.cpp)",
  );
  assert.equal(
    modelRuntimeLabel(qwen3Asr),
    "Qwen3-ASR GGUF · llama.cpp (no Python)",
  );
});

test("engine selector includes not-installed repo downloads but hides other uninstalled models", () => {
  const uninstalledCatalog = model({
    id: "catalog-uninstalled",
    installed: false,
    source_kind: "catalog",
  });
  const uninstalledDownload = model({
    id: "hf-download-uninstalled",
    installed: false,
    source_kind: "hf_download",
    backend: "gguf",
    vocab_path: null,
  });
  const installedLocal = model({ id: "local-installed", installed: true });
  const ids = selectableEngineModels([
    uninstalledCatalog,
    uninstalledDownload,
    installedLocal,
  ]).map((item) => item.id);
  assert.deepEqual(ids, ["hf-download-uninstalled", "local-installed"]);
});
