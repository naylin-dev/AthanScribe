import assert from "node:assert/strict";
import test from "node:test";

import { runSuites } from "../scripts/run-frontend-tests.mjs";

const suites = [
  { name: "node", npmScript: "test:node" },
  { name: "ui", npmScript: "test:ui" },
];

function runWithStatuses(statuses) {
  const calls = [];
  const result = runSuites(suites, (suite) => {
    calls.push(suite.name);
    return { status: statuses[suite.name] };
  });
  return { calls, result };
}

test("orchestrator runs both suites when node fails and exits non-zero", () => {
  const { calls, result } = runWithStatuses({ node: 1, ui: 0 });
  assert.deepEqual(calls, ["node", "ui"]);
  assert.equal(result.results.length, 2);
  assert.equal(result.exitCode, 1);
});

test("orchestrator runs both suites when ui fails and exits non-zero", () => {
  const { calls, result } = runWithStatuses({ node: 0, ui: 2 });
  assert.deepEqual(calls, ["node", "ui"]);
  assert.equal(result.results.length, 2);
  assert.equal(result.exitCode, 1);
});

test("orchestrator exits non-zero when both suites fail", () => {
  const { calls, result } = runWithStatuses({ node: 1, ui: 1 });
  assert.deepEqual(calls, ["node", "ui"]);
  assert.equal(result.exitCode, 1);
});

test("orchestrator exits zero when both suites pass", () => {
  const { calls, result } = runWithStatuses({ node: 0, ui: 0 });
  assert.deepEqual(calls, ["node", "ui"]);
  assert.equal(result.exitCode, 0);
});

test("orchestrator continues to the second suite if the first runner throws", () => {
  const calls = [];
  const result = runSuites(suites, (suite) => {
    calls.push(suite.name);
    if (suite.name === "node") throw new Error("runner failed");
    return { status: 0 };
  });
  assert.deepEqual(calls, ["node", "ui"]);
  assert.equal(result.exitCode, 1);
});
