import { spawnSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  isPlainObject,
  isValidIsoDate,
  utcToday,
  validateEntryStringFields,
} from "./policy-common.mjs";

export const EXCEPTIONS_PATH = fileURLToPath(
  new URL("../ci/advisory-exceptions.json", import.meta.url),
);
export const ECOSYSTEMS = ["cargo", "npm"];
export const SCOPES = ["prod", "full"];
export const EXCEPTION_FIELDS = [
  "ecosystem",
  "id",
  "package",
  "scope",
  "reason",
  "owner",
  "expires",
];

const GHSA_PATTERN = /GHSA-[0-9a-z]{4}-[0-9a-z]{4}-[0-9a-z]{4}/i;
const STATUS_FIELDS = ["exitStatus", "signal", "spawnError"];
const MAX_BUFFER_BYTES = 64 * 1024 * 1024;

const USAGE = `Usage: node scripts/check-advisories.mjs [options] [-- <command> [args...]]

Options:
  --ecosystem <cargo|npm>   Audit ecosystem (required)
  --scope <prod|full>       Audit scope (required)
  --report <file>           Path to captured audit JSON report (required)
  --stderr <file>           Path to captured stderr file (required)
  --status <file>           Path to captured status JSON file (required)
  --exceptions <file>       Advisory exception JSON (default: ci/advisory-exceptions.json)
  --today <date>            UTC check date YYYY-MM-DD (default: current UTC date)
  --captured                Read report, stderr, and status files instead of running a command
  --help                    Show this help`;

function compareNames(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

function errorMessage(error) {
  return error instanceof Error ? error.message : String(error);
}

function truncateText(value, limit = 400) {
  const normalized = String(value).trim().replace(/\s+/g, " ");
  return normalized.length > limit ? `${normalized.slice(0, limit)}...` : normalized;
}

function formatErrorPayload(value) {
  if (typeof value === "string") return truncateText(value);
  try {
    return truncateText(JSON.stringify(value));
  } catch {
    return truncateText(String(value));
  }
}

function dedupeAdvisories(advisories) {
  const seen = new Set();
  const deduped = [];
  for (const advisory of advisories) {
    const key = `${advisory.id}\u0000${advisory.package}`;
    if (seen.has(key)) continue;
    seen.add(key);
    deduped.push(advisory);
  }
  return deduped;
}

export function validateExceptions(value, today) {
  const errors = [];
  if (!isValidIsoDate(today)) {
    errors.push(`check date must be YYYY-MM-DD: ${String(today)}`);
  }
  if (!Array.isArray(value)) {
    errors.push("exceptions must be a JSON array");
    return { exceptions: [], errors };
  }
  const exceptions = [];
  const seen = new Map();
  for (let index = 0; index < value.length; index += 1) {
    const item = value[index];
    const label = `exception ${index + 1}`;
    if (!isPlainObject(item)) {
      errors.push(`${label} must be an object`);
      continue;
    }
    const itemErrors = validateEntryStringFields(item, EXCEPTION_FIELDS, `${label} `);
    if (
      typeof item.ecosystem === "string" &&
      item.ecosystem.trim() &&
      !ECOSYSTEMS.includes(item.ecosystem)
    ) {
      itemErrors.push(`${label} invalid ecosystem \`${item.ecosystem}\``);
    }
    if (typeof item.scope === "string" && item.scope.trim() && !SCOPES.includes(item.scope)) {
      itemErrors.push(`${label} invalid scope \`${item.scope}\``);
    }
    if (
      typeof item.expires === "string" &&
      item.expires.trim() &&
      !isValidIsoDate(item.expires)
    ) {
      itemErrors.push(`${label} invalid expires date \`${item.expires}\``);
    }
    errors.push(...itemErrors);
    if (itemErrors.length > 0) continue;
    if (isValidIsoDate(today) && item.expires < today) {
      errors.push(`${label} expired on ${item.expires}: ${item.ecosystem} ${item.id} (${item.package})`);
    }
    const key = `${item.ecosystem}\u0000${item.id}\u0000${item.package}\u0000${item.scope}`;
    if (seen.has(key)) {
      errors.push(
        `${label} duplicates ${seen.get(key)} for ${item.ecosystem} ${item.id} (${item.package}, ${item.scope})`,
      );
    } else {
      seen.set(key, label);
    }
    exceptions.push({
      ecosystem: item.ecosystem,
      id: item.id,
      package: item.package,
      scope: item.scope,
      reason: item.reason,
      owner: item.owner,
      expires: item.expires,
    });
  }
  return { exceptions, errors };
}

export function parseCargoReport(value) {
  const errors = [];
  const advisories = [];
  if (!isPlainObject(value)) {
    return { advisories, errors: ["cargo report must be a JSON object"] };
  }
  if (!isPlainObject(value.vulnerabilities)) {
    errors.push("cargo report missing object field `vulnerabilities`");
    return { advisories, errors };
  }
  const list = value.vulnerabilities.list;
  if (!Array.isArray(list)) {
    errors.push("cargo report missing array field `vulnerabilities.list`");
    return { advisories, errors };
  }
  for (let index = 0; index < list.length; index += 1) {
    const item = list[index];
    const label = `advisory ${index + 1}`;
    if (!isPlainObject(item)) {
      errors.push(`${label} must be an object`);
      continue;
    }
    const { advisory: advisoryEntry, package: packageEntry } = item;
    let id;
    let packageName;
    if (!isPlainObject(advisoryEntry)) {
      errors.push(`${label} missing object field \`advisory\``);
    } else if (typeof advisoryEntry.id !== "string" || advisoryEntry.id.trim().length === 0) {
      errors.push(`${label} missing non-empty string field \`advisory.id\``);
    } else {
      id = advisoryEntry.id;
    }
    if (!isPlainObject(packageEntry)) {
      errors.push(`${label} missing object field \`package\``);
    } else if (typeof packageEntry.name !== "string" || packageEntry.name.trim().length === 0) {
      errors.push(`${label} missing non-empty string field \`package.name\``);
    } else {
      packageName = packageEntry.name;
    }
    if (id !== undefined && packageName !== undefined) {
      advisories.push({ id, package: packageName });
    }
  }
  return { advisories: dedupeAdvisories(advisories), errors };
}

export function parseNpmReport(value) {
  const errors = [];
  const advisories = [];
  if (!isPlainObject(value)) {
    return { advisories, errors: ["npm report must be a JSON object"] };
  }
  if (value.auditReportVersion !== 2) {
    errors.push(
      `npm report must have numeric field \`auditReportVersion\` equal to 2; got ${JSON.stringify(value.auditReportVersion)}`,
    );
    return { advisories, errors };
  }
  if (!isPlainObject(value.vulnerabilities)) {
    errors.push("npm report missing object field `vulnerabilities`");
    return { advisories, errors };
  }
  const packageNames = Object.keys(value.vulnerabilities).sort(compareNames);
  for (const packageName of packageNames) {
    const vulnerability = value.vulnerabilities[packageName];
    const label = `vulnerability \`${packageName}\``;
    if (!isPlainObject(vulnerability)) {
      errors.push(`${label} must be an object`);
      continue;
    }
    if (typeof vulnerability.name !== "string" || vulnerability.name.trim().length === 0) {
      errors.push(`${label} missing non-empty string field \`name\``);
    }
    if (!Array.isArray(vulnerability.via)) {
      errors.push(`${label} missing array field \`via\``);
      continue;
    }
    for (let index = 0; index < vulnerability.via.length; index += 1) {
      const via = vulnerability.via[index];
      const viaLabel = `${label} via entry ${index + 1}`;
      if (typeof via === "string") continue;
      if (!isPlainObject(via)) {
        errors.push(`${viaLabel} must be a string or object`);
        continue;
      }
      let advisoryName;
      if (typeof via.name !== "string" || via.name.trim().length === 0) {
        errors.push(`${viaLabel} missing non-empty string field \`name\``);
      } else {
        advisoryName = via.name;
      }
      let advisoryId;
      if (typeof via.url !== "string" || via.url.trim().length === 0) {
        errors.push(`${viaLabel} missing non-empty string field \`url\` with GHSA advisory id`);
      } else {
        const match = via.url.match(GHSA_PATTERN);
        if (!match) {
          errors.push(`${viaLabel} url does not contain a GHSA advisory id: \`${via.url}\``);
        } else {
          advisoryId = match[0].toUpperCase();
        }
      }
      if (advisoryId !== undefined && advisoryName !== undefined) {
        advisories.push({ id: advisoryId, package: advisoryName });
      }
    }
  }
  if (packageNames.length > 0 && advisories.length === 0 && errors.length === 0) {
    errors.push("npm report lists vulnerabilities but no advisory entries were parsed");
  }
  return { advisories: dedupeAdvisories(advisories), errors };
}

export function classifyAuditReport(input = {}) {
  const { ecosystem, scope } = input;
  const reportExists = input.reportExists !== false;
  const reportText = typeof input.reportText === "string" ? input.reportText : "";
  const stderr = typeof input.stderr === "string" ? input.stderr : "";
  const stderrText = stderr.trim();
  const exitStatus =
    typeof input.exitStatus === "number" && Number.isInteger(input.exitStatus)
      ? input.exitStatus
      : null;
  const signal = typeof input.signal === "string" && input.signal.length > 0 ? input.signal : null;
  const spawnError =
    input.spawnError === undefined || input.spawnError === null
      ? null
      : input.spawnError instanceof Error
        ? input.spawnError.message
        : String(input.spawnError);

  const invalidReport = (messages, advisories = []) => ({
    outcome: "invalid-report",
    advisories,
    errors: messages,
  });
  const toolFailure = (message) => ({
    outcome: "tool-failure",
    advisories: [],
    errors: [message],
  });

  if (!ECOSYSTEMS.includes(ecosystem)) {
    return invalidReport([`unknown ecosystem \`${String(ecosystem)}\``]);
  }
  if (!SCOPES.includes(scope)) {
    return invalidReport([`unknown scope \`${String(scope)}\``]);
  }
  if (spawnError !== null && spawnError.length > 0) {
    return toolFailure(`audit tool failed to start: ${truncateText(spawnError)}`);
  }
  if (signal !== null) {
    return toolFailure(`audit tool terminated by signal ${signal}`);
  }
  if (exitStatus === null) {
    return toolFailure("audit tool did not report an exit status");
  }
  if (exitStatus !== 0 && exitStatus !== 1) {
    return toolFailure(
      `audit tool exited with status ${exitStatus}; expected 0 (clean) or 1 (advisories)`,
    );
  }

  const reportPresent = reportExists && reportText.trim().length > 0;
  if (!reportPresent) {
    if (exitStatus !== 0 || stderrText.length > 0) {
      const stderrDetail = stderrText.length > 0 ? `; stderr: ${truncateText(stderrText)}` : "";
      return toolFailure(
        `audit tool produced no report (exit status ${exitStatus}${stderrDetail})`,
      );
    }
    return invalidReport(["audit report is missing or empty"]);
  }

  let parsed;
  try {
    parsed = JSON.parse(reportText);
  } catch (error) {
    if (stderrText.length > 0) {
      return toolFailure(
        `audit report is not valid JSON (${errorMessage(error)}) with stderr: ${truncateText(stderrText)}`,
      );
    }
    return invalidReport([`audit report is not valid JSON: ${errorMessage(error)}`]);
  }
  if (!isPlainObject(parsed)) {
    return invalidReport(["audit report must be a JSON object"]);
  }
  if (Object.hasOwn(parsed, "error") && parsed.error !== null) {
    return toolFailure(`audit tool reported an error payload: ${formatErrorPayload(parsed.error)}`);
  }

  const parseReport = ecosystem === "cargo" ? parseCargoReport : parseNpmReport;
  const report = parseReport(parsed);
  if (report.errors.length > 0) {
    return invalidReport(report.errors, report.advisories);
  }
  if (exitStatus === 0 && report.advisories.length > 0) {
    return invalidReport(
      [
        `exit status 0 contradicts report containing ${report.advisories.length} advisory/advisories`,
      ],
      report.advisories,
    );
  }
  if (exitStatus === 1 && report.advisories.length === 0) {
    return invalidReport(["exit status 1 contradicts report containing no advisories"]);
  }
  if (exitStatus === 0) {
    return { outcome: "clean", advisories: [], errors: [] };
  }
  return { outcome: "advisories", advisories: report.advisories, errors: [] };
}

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

function exceptionMatchesAdvisory(exception, advisory, ecosystem, reportScope) {
  if (exception.ecosystem !== ecosystem) return false;
  if (exception.id !== advisory.id) return false;
  if (exception.package !== advisory.package) return false;
  if (reportScope === "prod") return exception.scope === "prod";
  return exception.scope === "prod" || exception.scope === "full";
}

export async function runAdvisoryCheck(options = {}) {
  const write = options.write ?? ((line) => console.log(line));
  const writeError = options.writeError ?? ((line) => console.error(line));
  const fsOps = { readFile, writeFile, mkdir, ...(options.fsOps ?? {}) };
  const errors = [];
  const ecosystem = options.ecosystem;
  const scope = options.scope;
  const today = options.today ?? utcToday(options.now);
  const exceptionsPath = options.exceptionsPath ?? EXCEPTIONS_PATH;
  const reportPath = options.reportPath;
  const stderrPath = options.stderrPath;
  const statusPath = options.statusPath;
  const captured = options.captured === true;
  const command = options.command;
  const hasCommand =
    isPlainObject(command) &&
    typeof command.command === "string" &&
    command.command.trim().length > 0 &&
    (command.args === undefined ||
      (Array.isArray(command.args) && command.args.every((arg) => typeof arg === "string")));

  const ecosystemValid = ECOSYSTEMS.includes(ecosystem);
  if (!ecosystemValid) {
    errors.push(`ecosystem must be one of ${ECOSYSTEMS.join(", ")}; got ${String(ecosystem)}`);
  }
  const scopeValid = SCOPES.includes(scope);
  if (!scopeValid) {
    errors.push(`scope must be one of ${SCOPES.join(", ")}; got ${String(scope)}`);
  }
  if (!isValidIsoDate(today)) {
    errors.push(`check date must be YYYY-MM-DD: ${String(today)}`);
  }
  let pathsValid = true;
  for (const [label, value] of [
    ["report", reportPath],
    ["stderr", stderrPath],
    ["status", statusPath],
  ]) {
    if (typeof value !== "string" || value.trim().length === 0) {
      errors.push(`${label} path not configured`);
      pathsValid = false;
    }
  }
  if (captured && hasCommand) {
    errors.push("--captured and an audit command cannot be combined");
  }
  if (!captured && !hasCommand) {
    errors.push("either --captured or an audit command after -- is required");
  }
  const configValid =
    ecosystemValid &&
    scopeValid &&
    isValidIsoDate(today) &&
    pathsValid &&
    ((captured && !hasCommand) || (!captured && hasCommand));

  let exceptions = [];
  try {
    const raw = await fsOps.readFile(exceptionsPath, "utf8");
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (error) {
      errors.push(
        `exceptions ${exceptionsPath}: invalid JSON: ${errorMessage(error)}`,
      );
      parsed = undefined;
    }
    if (parsed !== undefined) {
      const validation = validateExceptions(parsed, today);
      exceptions = validation.exceptions;
      errors.push(...validation.errors.map((error) => `exceptions ${exceptionsPath}: ${error}`));
    }
  } catch (error) {
    errors.push(`exceptions ${exceptionsPath}: failed to read: ${errorMessage(error)}`);
  }

  let classification = { outcome: "invalid-report", advisories: [], errors: [] };
  if (configValid) {
    if (captured) {
      const readResult = await readCaptureFiles({
        reportPath,
        stderrPath,
        statusPath,
        fsOps,
      });
      errors.push(...readResult.errors);
      classification = classifyAuditReport({ ecosystem, scope, ...readResult.capture });
    } else {
      try {
        const capture = await captureAuditCommand({
          command: command.command,
          args: command.args ?? [],
          reportPath,
          stderrPath,
          statusPath,
          runner: options.commandRunner,
          fsOps,
        });
        classification = classifyAuditReport({ ecosystem, scope, ...capture });
      } catch (error) {
        errors.push(`failed to capture audit command: ${errorMessage(error)}`);
        classification = { outcome: "tool-failure", advisories: [], errors: [] };
      }
    }
  }
  errors.push(...classification.errors);

  const outcome = classification.outcome;
  const evaluated = outcome === "clean" || outcome === "advisories";
  const advisories = classification.advisories;
  let excepted = 0;
  let unexpected = 0;
  const details = [];
  if (evaluated) {
    for (const advisory of advisories) {
      const matched = exceptions.some((exception) =>
        exceptionMatchesAdvisory(exception, advisory, ecosystem, scope),
      );
      details.push({ ...advisory, excepted: matched });
      if (matched) {
        excepted += 1;
      } else {
        unexpected += 1;
        errors.push(
          `unmatched advisory: ${ecosystem} ${advisory.id} package=${advisory.package} scope=${scope}`,
        );
      }
    }
  }

  write(`[advisory-check] ecosystem: ${String(ecosystem ?? "")}`);
  write(`[advisory-check] scope: ${String(scope ?? "")}`);
  write(`[advisory-check] outcome: ${outcome}`);
  write(`[advisory-check] advisories: ${advisories.length}`);
  write(`[advisory-check] excepted: ${excepted}`);
  write(`[advisory-check] unexpected: ${unexpected}`);
  for (const detail of details) {
    const status = detail.excepted ? "excepted" : "unexpected";
    write(
      `[advisory-check] advisory ${status}: ${detail.id} package=${detail.package} scope=${scope}`,
    );
  }
  for (const error of errors) {
    writeError(`[advisory-check] error: ${error}`);
  }

  const exitCode = errors.length === 0 && evaluated && unexpected === 0 ? 0 : 1;
  return {
    exitCode,
    outcome,
    counts: { advisories: advisories.length, excepted, unexpected },
    advisories: details,
    errors,
  };
}

function parseArgs(argv) {
  const options = { commandArgs: [] };
  const valueFlags = new Map([
    ["--ecosystem", "ecosystem"],
    ["--scope", "scope"],
    ["--report", "reportPath"],
    ["--stderr", "stderrPath"],
    ["--status", "statusPath"],
    ["--exceptions", "exceptionsPath"],
    ["--today", "today"],
  ]);
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--") {
      options.commandArgs = argv.slice(index + 1);
      break;
    }
    if (argument === "--help") {
      options.help = true;
      continue;
    }
    if (argument === "--captured") {
      options.captured = true;
      continue;
    }
    const [flag, inlineValue] = argument.includes("=")
      ? [argument.slice(0, argument.indexOf("=")), argument.slice(argument.indexOf("=") + 1)]
      : [argument, undefined];
    if (!valueFlags.has(flag)) {
      throw new Error(`unknown argument: ${argument}`);
    }
    const value = inlineValue ?? argv[index + 1];
    if (inlineValue === undefined) index += 1;
    if (value === undefined || value.length === 0) {
      throw new Error(`${flag} requires a value`);
    }
    options[valueFlags.get(flag)] = value;
  }
  return options;
}

export async function main(argv = process.argv.slice(2), deps = {}) {
  const write = deps.write ?? ((line) => console.log(line));
  const writeError = deps.writeError ?? ((line) => console.error(line));
  let options;
  try {
    options = parseArgs(argv);
  } catch (error) {
    writeError(`[advisory-check] error: ${errorMessage(error)}`);
    return 1;
  }
  if (options.help) {
    write(USAGE);
    return 0;
  }
  const commandArgs = options.commandArgs ?? [];
  const command =
    commandArgs.length > 0 ? { command: commandArgs[0], args: commandArgs.slice(1) } : undefined;
  const result = await runAdvisoryCheck({
    ecosystem: options.ecosystem,
    scope: options.scope,
    reportPath: options.reportPath,
    stderrPath: options.stderrPath,
    statusPath: options.statusPath,
    exceptionsPath: options.exceptionsPath ?? deps.exceptionsPath,
    today: options.today,
    captured: options.captured === true,
    command,
    now: deps.now,
    commandRunner: deps.commandRunner,
    fsOps: deps.fsOps,
    write,
    writeError,
  });
  return result.exitCode;
}

const invokedPath = process.argv[1];
const isMain =
  invokedPath !== undefined &&
  import.meta.url === pathToFileURL(path.resolve(invokedPath)).href;

if (isMain) {
  main()
    .then((code) => {
      process.exitCode = code;
    })
    .catch((error) => {
      console.error(`[advisory-check] error: ${errorMessage(error)}`);
      process.exitCode = 1;
    });
}
