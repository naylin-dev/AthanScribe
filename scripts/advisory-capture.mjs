import { spawnSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";

import { errorMessage, isPlainObject } from "./policy-common.mjs";

const STATUS_FIELDS = ["exitStatus", "signal", "spawnError"];
const MAX_BUFFER_BYTES = 64 * 1024 * 1024;

function normalizeCommandResult(result = {}) {
  const text = (value) => {
    if (typeof value === "string") return value;
    if (Buffer.isBuffer(value)) return value.toString("utf8");
    return "";
  };
  const rawExit = Object.hasOwn(result, "exitStatus") ? result.exitStatus : result.status;
  const exitStatus =
    typeof rawExit === "number" && Number.isInteger(rawExit) ? rawExit : null;
  const signal =
    typeof result.signal === "string" && result.signal.length > 0 ? result.signal : null;
  let spawnError = null;
  if (result.spawnError instanceof Error) spawnError = result.spawnError.message;
  else if (typeof result.spawnError === "string" && result.spawnError.length > 0) {
    spawnError = result.spawnError;
  } else if (result.error instanceof Error) spawnError = result.error.message;
  else if (typeof result.error === "string" && result.error.length > 0) {
    spawnError = result.error;
  }
  return {
    stdout: text(result.stdout),
    stderr: text(result.stderr),
    exitStatus,
    signal,
    spawnError,
  };
}

function defaultCommandRunner(command, args) {
  const result = spawnSync(command, args, {
    encoding: "utf8",
    maxBuffer: MAX_BUFFER_BYTES,
    windowsHide: true,
  });
  return normalizeCommandResult(result);
}

function validateCapturePaths({ reportPath, stderrPath, statusPath }) {
  for (const [label, value] of [
    ["report", reportPath],
    ["stderr", stderrPath],
    ["status", statusPath],
  ]) {
    if (typeof value !== "string" || value.trim().length === 0) {
      throw new Error(`${label} path not configured`);
    }
  }
}

export async function captureAuditCommand(options = {}) {
  const {
    command,
    args = [],
    reportPath,
    stderrPath,
    statusPath,
    runner = defaultCommandRunner,
    fsOps = { mkdir, writeFile },
  } = options;
  if (typeof command !== "string" || command.trim().length === 0) {
    throw new Error("audit command not configured");
  }
  if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) {
    throw new Error("audit command arguments must be an array of strings");
  }
  validateCapturePaths({ reportPath, stderrPath, statusPath });
  const captured = normalizeCommandResult(await runner(command, args));
  const mkdirFn = typeof fsOps.mkdir === "function" ? fsOps.mkdir : mkdir;
  const writeFileFn = typeof fsOps.writeFile === "function" ? fsOps.writeFile : writeFile;
  for (const filePath of [reportPath, stderrPath, statusPath]) {
    await mkdirFn(path.dirname(filePath), { recursive: true });
  }
  await writeFileFn(reportPath, captured.stdout, "utf8");
  await writeFileFn(stderrPath, captured.stderr, "utf8");
  const statusPayload = {
    exitStatus: captured.exitStatus,
    signal: captured.signal,
    spawnError: captured.spawnError,
  };
  await writeFileFn(statusPath, `${JSON.stringify(statusPayload, null, 2)}\n`, "utf8");
  return {
    reportText: captured.stdout,
    reportExists: true,
    stderr: captured.stderr,
    exitStatus: captured.exitStatus,
    signal: captured.signal,
    spawnError: captured.spawnError,
  };
}

function parseStatusMetadata(raw, statusPath) {
  const errors = [];
  let value;
  try {
    value = JSON.parse(raw);
  } catch (error) {
    return {
      status: { exitStatus: null, signal: null, spawnError: null },
      errors: [`status metadata ${statusPath}: invalid JSON: ${errorMessage(error)}`],
    };
  }
  if (!isPlainObject(value)) {
    return {
      status: { exitStatus: null, signal: null, spawnError: null },
      errors: [`status metadata ${statusPath}: must be a JSON object`],
    };
  }
  const missing = STATUS_FIELDS.filter((field) => !Object.hasOwn(value, field));
  const unknown = Object.keys(value).filter((field) => !STATUS_FIELDS.includes(field));
  if (missing.length > 0) {
    errors.push(`status metadata ${statusPath}: missing field(s): ${missing.join(", ")}`);
  }
  if (unknown.length > 0) {
    errors.push(`status metadata ${statusPath}: unknown field(s): ${unknown.join(", ")}`);
  }
  let exitStatus = null;
  if (Object.hasOwn(value, "exitStatus")) {
    if (
      value.exitStatus === null ||
      (typeof value.exitStatus === "number" && Number.isInteger(value.exitStatus))
    ) {
      exitStatus = value.exitStatus;
    } else {
      errors.push(`status metadata ${statusPath}: exitStatus must be an integer or null`);
    }
  }
  let signal = null;
  if (Object.hasOwn(value, "signal")) {
    if (value.signal === null || typeof value.signal === "string") {
      signal = value.signal;
    } else {
      errors.push(`status metadata ${statusPath}: signal must be a string or null`);
    }
  }
  let spawnError = null;
  if (Object.hasOwn(value, "spawnError")) {
    if (value.spawnError === null || typeof value.spawnError === "string") {
      spawnError = value.spawnError;
    } else {
      errors.push(`status metadata ${statusPath}: spawnError must be a string or null`);
    }
  }
  return { status: { exitStatus, signal, spawnError }, errors };
}

export async function readCaptureFiles(options = {}) {
  const { reportPath, stderrPath, statusPath, fsOps = {} } = options;
  const readFileFn = typeof fsOps.readFile === "function" ? fsOps.readFile : readFile;
  validateCapturePaths({ reportPath, stderrPath, statusPath });
  const errors = [];

  let reportText = "";
  let reportExists = true;
  try {
    reportText = await readFileFn(reportPath, "utf8");
  } catch (error) {
    reportExists = false;
    reportText = "";
    if (!error || error.code !== "ENOENT") {
      errors.push(`report ${reportPath}: failed to read: ${errorMessage(error)}`);
    }
  }

  let stderr = "";
  try {
    stderr = await readFileFn(stderrPath, "utf8");
  } catch (error) {
    if (!error || error.code !== "ENOENT") {
      errors.push(`stderr ${stderrPath}: failed to read: ${errorMessage(error)}`);
    }
  }

  let status = { exitStatus: null, signal: null, spawnError: null };
  try {
    const rawStatus = await readFileFn(statusPath, "utf8");
    const parsed = parseStatusMetadata(rawStatus, statusPath);
    status = parsed.status;
    errors.push(...parsed.errors);
  } catch (error) {
    if (error && error.code === "ENOENT") {
      errors.push(`status metadata ${statusPath}: missing`);
    } else {
      errors.push(`status metadata ${statusPath}: failed to read: ${errorMessage(error)}`);
    }
  }

  return {
    capture: {
      reportText,
      reportExists,
      stderr,
      exitStatus: status.exitStatus,
      signal: status.signal,
      spawnError: status.spawnError,
    },
    errors,
  };
}
