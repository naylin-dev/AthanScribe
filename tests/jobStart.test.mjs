import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/jobStart.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const { resolveStartOutcome } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("marks an active job with its model and initial progress stage", () => {
  const outcome = resolveStartOutcome({
    jobId: "job-1",
    modelId: "model-a",
    finishedJobIds: new Set(),
  });
  assert.deepEqual(outcome, {
    kind: "active",
    jobId: "job-1",
    modelId: "model-a",
    startStage: "preprocessing",
  });
});

test("mock jobs stay active without a model to track", () => {
  const outcome = resolveStartOutcome({
    jobId: "job-2",
    modelId: null,
    finishedJobIds: new Set(["other-job"]),
  });
  assert.deepEqual(outcome, {
    kind: "active",
    jobId: "job-2",
    modelId: null,
    startStage: "preprocessing",
  });
});

test("fast failure event before createAndStartJob resolves keeps the rail unlocked", () => {
  const finishedJobIds = new Set();
  // The terminal event handler runs first and records the job id.
  finishedJobIds.add("job-fast");
  // Then the awaiting handleStartJob continuation resolves with the same id.
  const outcome = resolveStartOutcome({ jobId: "job-fast", modelId: null, finishedJobIds });
  assert.deepEqual(outcome, { kind: "finished", jobId: "job-fast" });
});

test("a finished model job is reported finished even when a model was requested", () => {
  const outcome = resolveStartOutcome({
    jobId: "job-3",
    modelId: "model-b",
    finishedJobIds: new Set(["job-3"]),
  });
  assert.deepEqual(outcome, { kind: "finished", jobId: "job-3" });
});

test("a terminal status read back after the await finishes the job without an event", () => {
  for (const status of ["completed", "failed", "cancelled"]) {
    const outcome = resolveStartOutcome({
      jobId: "job-4",
      modelId: "model-a",
      finishedJobIds: new Set(),
      jobStatus: status,
    });
    assert.deepEqual(outcome, { kind: "finished", jobId: "job-4" }, status);
  }
});

test("a non-terminal status read back after the await keeps the job active", () => {
  for (const status of ["queued", "preprocessing", "transcribing", "merging"]) {
    const outcome = resolveStartOutcome({
      jobId: "job-5",
      modelId: null,
      finishedJobIds: new Set(),
      jobStatus: status,
    });
    assert.deepEqual(
      outcome,
      { kind: "active", jobId: "job-5", modelId: null, startStage: "preprocessing" },
      status,
    );
  }
});
