import { spawnSync } from "node:child_process";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

export const defaultSuites = [
  { name: "node", npmScript: "test:node" },
  { name: "ui", npmScript: "test:ui" },
];

export function defaultRunSuite(suite) {
  const npmExecPath = process.env.npm_execpath;
  let command;
  let args;
  let shell = false;

  if (npmExecPath) {
    command = process.execPath;
    args = [npmExecPath, "run", suite.npmScript];
  } else if (process.platform === "win32") {
    command = "npm.cmd";
    args = ["run", suite.npmScript];
    shell = true;
  } else {
    command = "npm";
    args = ["run", suite.npmScript];
  }

  const result = spawnSync(command, args, {
    stdio: "inherit",
    env: process.env,
    shell,
  });
  return {
    status: result.status,
    signal: result.signal,
    error: result.error,
  };
}

export function runSuites(suites, runSuite = defaultRunSuite) {
  const results = [];

  for (const suite of suites) {
    let outcome;
    try {
      outcome = runSuite(suite);
    } catch (error) {
      outcome = { status: 1, error: error instanceof Error ? error : new Error(String(error)) };
    }

    const status = typeof outcome.status === "number" ? outcome.status : null;
    const failed =
      outcome.error !== undefined ||
      (outcome.signal !== undefined && outcome.signal !== null) ||
      status !== 0;
    results.push({
      name: suite.name,
      status,
      failed,
      error: outcome.error,
      signal: outcome.signal,
    });
  }

  return {
    results,
    exitCode: results.some((result) => result.failed) ? 1 : 0,
  };
}

const invokedPath = process.argv[1];
const isMain =
  invokedPath !== undefined &&
  import.meta.url === pathToFileURL(path.resolve(invokedPath)).href;

if (isMain) {
  const { results, exitCode } = runSuites(defaultSuites);
  for (const result of results) {
    console.error(
      `[frontend-tests] ${result.name}: ${result.failed ? `FAILED (status=${String(result.status)})` : "passed"}`,
    );
  }
  process.exitCode = exitCode;
}
