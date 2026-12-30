import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/hfRepoForm.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const {
  buildHfDownloadSpec,
  hfRoleLabel,
  hfSelectionReason,
  selectedHfFiles,
  selectionForPaths,
  suggestedHfSelection,
  toggleHfFile,
} = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const ggufInspection = {
  repo_id: "owner/whisper-model",
  revision_sha: "abc123def456",
  files: [
    {
      path: "model-q4_k_m.gguf",
      size_bytes: 2000,
      sha256: null,
      role: "main",
      backend: "gguf",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "model-q8_0.gguf",
      size_bytes: 3000,
      sha256: "b".repeat(64),
      role: "main",
      backend: "gguf",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "qwen-Q4_K_M.gguf",
      size_bytes: 4000,
      sha256: null,
      role: "main",
      backend: "qwen3_asr",
      enabled: false,
      disabled_reason: "Qwen3-ASR runtime not available yet",
    },
    {
      path: "mmproj-f16.gguf",
      size_bytes: 500,
      sha256: null,
      role: "mmproj",
      backend: "qwen3_asr",
      enabled: false,
      disabled_reason: "Standalone mmproj files are not supported for whisper.cpp yet",
    },
    {
      path: "config.json",
      size_bytes: 10,
      sha256: null,
      role: "other",
      backend: null,
      enabled: false,
      disabled_reason: "Supporting file (not used by this version)",
    },
  ],
  suggestions: {
    name: "whisper-model",
    language: "my",
    backend: "gguf",
    main_file: "model-q4_k_m.gguf",
    mmproj_file: null,
    vocab_file: null,
    reason: "whisper.cpp GGUF model",
  },
};

const onnxInspection = {
  repo_id: "owner/onnx-model",
  revision_sha: "rev-onnx",
  files: [
    {
      path: "freococo.onnx",
      size_bytes: 78000,
      sha256: "c".repeat(64),
      role: "main",
      backend: "onnx",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "vocab.json",
      size_bytes: 6000,
      sha256: null,
      role: "vocab",
      backend: "onnx",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "vocab_alt.json",
      size_bytes: 5000,
      sha256: null,
      role: "vocab",
      backend: "onnx",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "config.json",
      size_bytes: 100,
      sha256: null,
      role: "other",
      backend: null,
      enabled: false,
      disabled_reason: "Supporting file (not used by this version)",
    },
  ],
  suggestions: {
    name: "onnx-model",
    language: "my",
    backend: "onnx",
    main_file: "freococo.onnx",
    mmproj_file: null,
    vocab_file: null,
    reason: "ONNX CTC model with vocab.json",
  },
};

test("suggested selection only includes enabled suggested files", () => {
  assert.deepEqual(suggestedHfSelection(ggufInspection), ["model-q4_k_m.gguf"]);
  assert.deepEqual(suggestedHfSelection(onnxInspection), ["freococo.onnx"]);
  assert.deepEqual(
    suggestedHfSelection({
      ...onnxInspection,
      suggestions: { ...onnxInspection.suggestions, vocab_file: "vocab.json" },
    }),
    ["freococo.onnx", "vocab.json"],
  );
  assert.deepEqual(
    suggestedHfSelection({
      ...ggufInspection,
      suggestions: { ...ggufInspection.suggestions, main_file: "qwen-Q4_K_M.gguf" },
    }),
    [],
    "disabled suggestion is not selected",
  );
});

test("selectionForPaths keeps matching enabled files one per role for re-picks", () => {
  assert.deepEqual(
    selectionForPaths(onnxInspection, ["freococo.onnx", "vocab_alt.json", "config.json"]),
    ["freococo.onnx", "vocab_alt.json"],
  );
  assert.deepEqual(
    selectionForPaths(onnxInspection, ["vocab.json", "vocab_alt.json"]),
    ["vocab.json"],
  );
  assert.deepEqual(
    selectionForPaths(ggufInspection, ["qwen-Q4_K_M.gguf", "model-q8_0.gguf"]),
    ["model-q8_0.gguf"],
  );
  assert.deepEqual(selectionForPaths(ggufInspection, ["missing.gguf"]), []);
});

test("toggling keeps one file per role and ignores disabled or supporting files", () => {
  let selection = ["model-q4_k_m.gguf"];
  selection = toggleHfFile(selection, ggufInspection.files[1], ggufInspection.files);
  assert.deepEqual(selection, ["model-q8_0.gguf"]);

  selection = toggleHfFile(selection, ggufInspection.files[2], ggufInspection.files);
  assert.deepEqual(selection, ["model-q8_0.gguf"], "disabled file ignored");

  selection = toggleHfFile(selection, ggufInspection.files[4], ggufInspection.files);
  assert.deepEqual(selection, ["model-q8_0.gguf"], "supporting file ignored");

  selection = toggleHfFile(selection, ggufInspection.files[1], ggufInspection.files);
  assert.deepEqual(selection, []);

  let vocabSelection = toggleHfFile([], onnxInspection.files[1], onnxInspection.files);
  assert.deepEqual(vocabSelection, ["vocab.json"]);
  vocabSelection = toggleHfFile(vocabSelection, onnxInspection.files[2], onnxInspection.files);
  assert.deepEqual(vocabSelection, ["vocab_alt.json"], "vocab choice stays editable");
  assert.deepEqual(
    selectedHfFiles(onnxInspection, ["config.json", "vocab_alt.json"]).map((f) => f.path),
    ["vocab_alt.json"],
  );
});

test("role labels and selection rules explain missing or wrong choices", () => {
  assert.equal(hfRoleLabel("main"), "Main weights");
  assert.equal(hfRoleLabel("mmproj"), "Projector");
  assert.equal(hfRoleLabel("vocab"), "Vocabulary");
  assert.equal(hfRoleLabel("other"), "Other");

  assert.equal(hfSelectionReason(ggufInspection, "gguf", ["model-q4_k_m.gguf"]), null);
  assert.match(
    hfSelectionReason(ggufInspection, "gguf", []) ?? "",
    /Select one GGUF/,
  );
  const withVocab = {
    ...ggufInspection,
    files: [
      ...ggufInspection.files,
      {
        path: "vocab.json",
        size_bytes: 10,
        sha256: null,
        role: "vocab",
        backend: "onnx",
        enabled: true,
        disabled_reason: null,
      },
    ],
  };
  assert.match(
    hfSelectionReason(withVocab, "gguf", ["model-q4_k_m.gguf", "vocab.json"]) ?? "",
    /single \.gguf/,
  );
  assert.equal(
    hfSelectionReason(onnxInspection, "onnx", ["freococo.onnx", "vocab.json"]),
    null,
  );
  assert.match(
    hfSelectionReason(onnxInspection, "onnx", ["freococo.onnx"]) ?? "",
    /vocab\.json/,
  );
  assert.match(
    hfSelectionReason(ggufInspection, "seamless", ["model-q4_k_m.gguf"]) ?? "",
    /GGUF, ONNX/,
  );
});

const qwenInspection = {
  repo_id: "owner/Raj-0.6B-v2-GGUF",
  revision_sha: "rev-qwen",
  files: [
    {
      path: "Raj-0.6B-v2-Q4_K_M.gguf",
      size_bytes: 3000,
      sha256: null,
      role: "main",
      backend: "qwen3_asr",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "Raj-0.6B-v2-Q8_0.gguf",
      size_bytes: 4000,
      sha256: null,
      role: "main",
      backend: "qwen3_asr",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "mmproj-f16.gguf",
      size_bytes: 500,
      sha256: null,
      role: "mmproj",
      backend: "qwen3_asr",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "mmproj-Q8_0.gguf",
      size_bytes: 400,
      sha256: null,
      role: "mmproj",
      backend: "qwen3_asr",
      enabled: true,
      disabled_reason: null,
    },
    {
      path: "config.json",
      size_bytes: 10,
      sha256: null,
      role: "other",
      backend: null,
      enabled: false,
      disabled_reason: "Supporting file (not used by this version)",
    },
  ],
  suggestions: {
    name: "Raj-0.6B-v2-GGUF",
    language: "my",
    backend: "qwen3_asr",
    main_file: "Raj-0.6B-v2-Q4_K_M.gguf",
    mmproj_file: "mmproj-f16.gguf",
    vocab_file: null,
    reason: "Qwen3-ASR GGUF model with projector (llama.cpp)",
  },
};

test("Qwen3-ASR suggestions select one main and one projector and stay editable", () => {
  assert.deepEqual(suggestedHfSelection(qwenInspection), [
    "Raj-0.6B-v2-Q4_K_M.gguf",
    "mmproj-f16.gguf",
  ]);

  let selection = suggestedHfSelection(qwenInspection);
  selection = toggleHfFile(selection, qwenInspection.files[1], qwenInspection.files);
  assert.deepEqual(selection, ["mmproj-f16.gguf", "Raj-0.6B-v2-Q8_0.gguf"]);
  selection = toggleHfFile(selection, qwenInspection.files[3], qwenInspection.files);
  assert.deepEqual(selection, ["Raj-0.6B-v2-Q8_0.gguf", "mmproj-Q8_0.gguf"]);

  assert.equal(
    hfSelectionReason(qwenInspection, "qwen3_asr", [
      "Raj-0.6B-v2-Q4_K_M.gguf",
      "mmproj-f16.gguf",
    ]),
    null,
  );
  assert.match(
    hfSelectionReason(qwenInspection, "qwen3_asr", ["Raj-0.6B-v2-Q4_K_M.gguf"]) ?? "",
    /projector/,
  );
  assert.match(
    hfSelectionReason(qwenInspection, "qwen3_asr", [
      "Raj-0.6B-v2-Q4_K_M.gguf",
      "mmproj-f16.gguf",
      "mmproj-Q8_0.gguf",
    ]) ?? "",
    /exactly one/,
  );
  assert.match(
    hfSelectionReason(qwenInspection, "qwen3_asr", ["mmproj-f16.gguf"]) ?? "",
    /Select one GGUF/,
  );
  assert.match(
    hfSelectionReason(qwenInspection, "gguf", ["Raj-0.6B-v2-Q4_K_M.gguf"]) ?? "",
    /Qwen3-ASR backend/,
    "a Qwen3-ASR main file is not accepted by whisper.cpp",
  );
  assert.match(
    hfSelectionReason(qwenInspection, "gguf", [
      "Raj-0.6B-v2-Q4_K_M.gguf",
      "mmproj-f16.gguf",
    ]) ?? "",
    /single \.gguf/,
  );

  const build = buildHfDownloadSpec({
    inspection: qwenInspection,
    selection: ["Raj-0.6B-v2-Q4_K_M.gguf", "mmproj-f16.gguf"],
    name: "Raj Burmese Qwen3",
    backend: "qwen3_asr",
  });
  assert.equal(build.ok, true);
  assert.equal(build.spec.backend, "qwen3_asr");
  assert.deepEqual(
    build.spec.files.map((file) => [file.path, file.role]),
    [
      ["Raj-0.6B-v2-Q4_K_M.gguf", "main"],
      ["mmproj-f16.gguf", "mmproj"],
    ],
  );

  const missingProjector = buildHfDownloadSpec({
    inspection: qwenInspection,
    selection: ["Raj-0.6B-v2-Q4_K_M.gguf"],
    name: "Raj Burmese Qwen3",
    backend: "qwen3_asr",
  });
  assert.equal(missingProjector.ok, false);
  assert.match(missingProjector.reason ?? "", /projector/);
});

test("TinyASR is explained as catalog-only for Hugging Face selections", () => {
  const reason = hfSelectionReason(onnxInspection, "tiny_asr", ["freococo.onnx"]);
  assert.match(reason ?? "", /TinyASR/);
  assert.match(reason ?? "", /catalog-only/);

  const tinyTaggedInspection = {
    ...onnxInspection,
    files: [
      {
        path: "model.gguf",
        size_bytes: 100,
        sha256: null,
        role: "main",
        backend: "tiny_asr",
        enabled: true,
        disabled_reason: null,
      },
    ],
  };
  assert.match(
    hfSelectionReason(tinyTaggedInspection, "gguf", ["model.gguf"]) ?? "",
    /TinyASR backend/,
  );
});

test("buildHfDownloadSpec pins repo revision and selected files", () => {
  const ggufBuild = buildHfDownloadSpec({
    inspection: ggufInspection,
    selection: ["model-q8_0.gguf"],
    name: "  My Whisper  ",
    backend: "gguf",
    extraArgs: "  --threads 4  ",
    language: null,
  });
  assert.equal(ggufBuild.ok, true);
  assert.deepEqual(ggufBuild.spec, {
    repo_id: "owner/whisper-model",
    revision: "abc123def456",
    name: "My Whisper",
    backend: "gguf",
    files: [
      {
        path: "model-q8_0.gguf",
        size_bytes: 3000,
        sha256: "b".repeat(64),
        role: "main",
        backend: "gguf",
      },
    ],
    extra_args: "--threads 4",
    language: "my",
  });

  const onnxBuild = buildHfDownloadSpec({
    inspection: onnxInspection,
    selection: ["freococo.onnx", "vocab_alt.json"],
    name: "Burmese ONNX",
    backend: "onnx",
  });
  assert.equal(onnxBuild.ok, true);
  assert.equal(onnxBuild.spec.repo_id, "owner/onnx-model");
  assert.equal(onnxBuild.spec.revision, "rev-onnx");
  assert.equal(onnxBuild.spec.files.length, 2);
  assert.deepEqual(
    onnxBuild.spec.files.map((file) => [file.path, file.role]),
    [
      ["freococo.onnx", "main"],
      ["vocab_alt.json", "vocab"],
    ],
  );
  assert.equal(onnxBuild.spec.extra_args, null);

  const missingVocab = buildHfDownloadSpec({
    inspection: onnxInspection,
    selection: ["freococo.onnx"],
    name: "Burmese ONNX",
    backend: "onnx",
  });
  assert.equal(missingVocab.ok, false);
  assert.equal(missingVocab.spec, null);
  assert.match(missingVocab.reason ?? "", /vocab\.json/);

  const missingName = buildHfDownloadSpec({
    inspection: ggufInspection,
    selection: ["model-q4_k_m.gguf"],
    name: "  ",
    backend: "gguf",
  });
  assert.equal(missingName.ok, false);
  assert.match(missingName.reason ?? "", /display name/);
});
