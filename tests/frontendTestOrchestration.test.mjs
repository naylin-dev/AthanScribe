import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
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

test("default runner maps real child exit codes and still runs the second suite", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "athanscribe-test-runner-"));
  const logPath = path.join(dir, "calls.log");
  const stubPath = path.join(dir, "npm-stub.mjs");
  const previousExecPath = process.env.npm_execpath;
  const previousLog = process.env.ATHANSCRIBE_TEST_RUNNER_LOG;

  try {
    await writeFile(
      stubPath,
      [
        'import { appendFileSync } from "node:fs";',
        'const [command, script] = process.argv.slice(2);',
        'appendFileSync(process.env.ATHANSCRIBE_TEST_RUNNER_LOG, `${command}:${script}\\n`);',
        'process.exit(script === "fail-script" ? 3 : 0);',
        "",
      ].join("\n"),
    );
    process.env.npm_execpath = stubPath;
    process.env.ATHANSCRIBE_TEST_RUNNER_LOG = logPath;

    const result = runSuites([
      { name: "first", npmScript: "fail-script" },
      { name: "second", npmScript: "pass-script" },
    ]);

    assert.equal(result.exitCode, 1);
    assert.deepEqual(
      result.results.map((entry) => entry.status),
      [3, 0],
    );
    assert.equal(
      await readFile(logPath, "utf8"),
      "run:fail-script\nrun:pass-script\n",
    );
  } finally {
    if (previousExecPath === undefined) delete process.env.npm_execpath;
    else process.env.npm_execpath = previousExecPath;
    if (previousLog === undefined) delete process.env.ATHANSCRIBE_TEST_RUNNER_LOG;
    else process.env.ATHANSCRIBE_TEST_RUNNER_LOG = previousLog;
    await rm(dir, { recursive: true, force: true });
  }
});
