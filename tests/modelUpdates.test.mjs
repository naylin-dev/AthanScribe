import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/modelUpdates.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const { canRunUpdate, shouldReopenRepoBrowser, updateBadge, updateStatesById } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

const upToDate = {
  model_id: "hf-1",
  pinned_revision: "rev-1",
  latest_sha: "rev-1",
  update_available: false,
};
const available = {
  model_id: "hf-2",
  pinned_revision: "rev-1",
  latest_sha: "rev-2",
  update_available: true,
};

test("update states map by model id", () => {
  assert.deepEqual(updateStatesById([upToDate, available]), {
    "hf-1": upToDate,
    "hf-2": available,
  });
  assert.deepEqual(updateStatesById([]), {});
});

test("badge only shows for models with an available update", () => {
  assert.deepEqual(updateBadge(available), { visible: true, label: "Update available" });
  assert.deepEqual(updateBadge(upToDate), { visible: false, label: "" });
  assert.deepEqual(updateBadge(null), { visible: false, label: "" });
  assert.deepEqual(updateBadge(undefined), { visible: false, label: "" });
});

test("update action decisions respect up-to-date, busy and in-progress states", () => {
  assert.deepEqual(canRunUpdate(available, null, false), { allowed: true, reason: null });
  assert.equal(canRunUpdate(upToDate, null, false).allowed, false);
  assert.equal(canRunUpdate(null, null, false).allowed, false);
  const busy = canRunUpdate(available, "A transcription job is using this model", false);
  assert.equal(busy.allowed, false);
  assert.match(busy.reason ?? "", /transcription job/);
  const inProgress = canRunUpdate(available, null, true);
  assert.equal(inProgress.allowed, false);
  assert.match(inProgress.reason ?? "", /already in progress/);
});

test("repick decision only opens the repo browser for vanished recorded files", () => {
  const baseOutcome = {
    needs_repick: false,
    model_id: "hf-2",
    repo_id: "owner/repo",
    latest_sha: "rev-2",
    missing_files: [],
    model: null,
  };
  assert.equal(shouldReopenRepoBrowser(baseOutcome), false);
  assert.equal(
    shouldReopenRepoBrowser({
      ...baseOutcome,
      needs_repick: true,
      missing_files: ["vocab.json"],
    }),
    true,
  );
  assert.equal(
    shouldReopenRepoBrowser({ ...baseOutcome, needs_repick: true, missing_files: [] }),
    false,
  );
});
