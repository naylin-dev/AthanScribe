import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";

import { captureAuditCommand, readCaptureFiles } from "./advisory-capture.mjs";
import {
  ECOSYSTEMS,
  EXCEPTION_FIELDS,
  SCOPES,
  classifyAuditReport,
  exceptionMatchesAdvisory,
  parseCargoReport,
  parseNpmReport,
  validateExceptions,
} from "./advisory-report.mjs";
import {
  errorMessage,
  isPlainObject,
  isValidIsoDate,
  utcToday,
} from "./policy-common.mjs";

export {
  ECOSYSTEMS,
  EXCEPTION_FIELDS,
  SCOPES,
  captureAuditCommand,
  classifyAuditReport,
  parseCargoReport,
  parseNpmReport,
  readCaptureFiles,
  validateExceptions,
};

export const EXCEPTIONS_PATH = fileURLToPath(
  new URL("../ci/advisory-exceptions.json", import.meta.url),
);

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
      errors.push(`exceptions ${exceptionsPath}: invalid JSON: ${errorMessage(error)}`);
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
