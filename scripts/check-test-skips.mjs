import { mkdir, readdir, readFile, rm, stat } from "node:fs/promises";
import path from "node:path";
import process from "node:process";
import { fileURLToPath, pathToFileURL } from "node:url";

export const SKIP_LOG_ENV = "ATHANSCRIBE_TEST_SKIP_LOG";
export const ALLOWLIST_PATH = fileURLToPath(
  new URL("../ci/test-skip-allowlist.json", import.meta.url),
);
export const PLATFORMS = ["linux", "macos", "windows"];
export const LOG_FIELDS = ["test_id", "platform", "tool", "reason"];
export const ALLOWLIST_FIELDS = [...LOG_FIELDS, "owner", "expires"];

const USAGE = `Usage: node scripts/check-test-skips.mjs [options]

Options:
  --log-dir <dir>      Skip-log directory (default: $${SKIP_LOG_ENV})
  --allowlist <file>   Skip allowlist JSON (default: ci/test-skip-allowlist.json)
  --today <date>       UTC check date YYYY-MM-DD (default: current UTC date)
  --prepare-log        Remove and recreate the skip-log directory, then exit
  --clean-log          Remove the skip-log directory, then exit
  --help               Show this help`;

export function isValidIsoDate(value) {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const [year, month, day] = value.split("-").map(Number);
  const date = new Date(Date.UTC(year, month - 1, day));
  return (
    date.getUTCFullYear() === year &&
    date.getUTCMonth() === month - 1 &&
    date.getUTCDate() === day
  );
}

export function utcToday(now = new Date()) {
  return now.toISOString().slice(0, 10);
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function compareNames(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

export function validateAllowlist(value, today) {
  const errors = [];
  if (!isValidIsoDate(today)) {
    errors.push(`check date must be YYYY-MM-DD: ${String(today)}`);
  }
  if (!Array.isArray(value)) {
    errors.push("allowlist must be a JSON array");
    return { entries: [], errors };
  }
  const entries = [];
  const seen = new Map();
  for (let index = 0; index < value.length; index += 1) {
    const item = value[index];
    const label = `entry ${index + 1}`;
    if (!isPlainObject(item)) {
      errors.push(`${label} must be an object`);
      continue;
    }
    let valid = true;
    const keys = Object.keys(item);
    const missing = ALLOWLIST_FIELDS.filter((field) => !Object.hasOwn(item, field));
    const unknown = keys.filter((field) => !ALLOWLIST_FIELDS.includes(field));
    if (missing.length > 0) {
      errors.push(`${label} missing required field(s): ${missing.join(", ")}`);
      valid = false;
    }
    if (unknown.length > 0) {
      errors.push(`${label} has unknown field(s): ${unknown.join(", ")}`);
      valid = false;
    }
    for (const field of ALLOWLIST_FIELDS) {
      if (!Object.hasOwn(item, field)) continue;
      if (typeof item[field] !== "string" || item[field].trim().length === 0) {
        errors.push(`${label} field \`${field}\` must be a non-empty string`);
        valid = false;
      }
    }
    if (typeof item.platform === "string" && item.platform.trim() && !PLATFORMS.includes(item.platform)) {
      errors.push(`${label} has invalid platform \`${item.platform}\``);
      valid = false;
    }
    if (typeof item.expires === "string" && item.expires.trim() && !isValidIsoDate(item.expires)) {
      errors.push(`${label} has invalid expires date \`${item.expires}\``);
      valid = false;
    }
    if (!valid) continue;
    if (isValidIsoDate(today) && item.expires < today) {
      errors.push(`${label} expired on ${item.expires}: ${item.test_id} (${item.platform})`);
    }
    const key = `${item.test_id}\u0000${item.platform}\u0000${item.tool}`;
    if (seen.has(key)) {
      errors.push(`${label} duplicates ${seen.get(key)} for ${item.test_id} (${item.platform}, ${item.tool})`);
    } else {
      seen.set(key, label);
    }
    entries.push({
      test_id: item.test_id,
      platform: item.platform,
      tool: item.tool,
      reason: item.reason,
      owner: item.owner,
      expires: item.expires,
    });
  }
  return { entries, errors };
}

export function parseLogLine(rawLine, fileName, lineNumber) {
  if (rawLine.trim().length === 0) return { entries: [], errors: [] };
  const prefix = `${fileName}:${lineNumber}`;
  let value;
  try {
    value = JSON.parse(rawLine);
  } catch (error) {
    return {
      entries: [],
      errors: [`${prefix}: invalid JSON: ${error instanceof Error ? error.message : String(error)}`],
    };
  }
  if (!isPlainObject(value)) {
    return { entries: [], errors: [`${prefix}: entry must be an object`] };
  }
  const errors = [];
  const keys = Object.keys(value);
  const missing = LOG_FIELDS.filter((field) => !Object.hasOwn(value, field));
  const unknown = keys.filter((field) => !LOG_FIELDS.includes(field));
  if (missing.length > 0) errors.push(`${prefix}: missing required field(s): ${missing.join(", ")}`);
  if (unknown.length > 0) errors.push(`${prefix}: unknown field(s): ${unknown.join(", ")}`);
  let valid = errors.length === 0;
  for (const field of LOG_FIELDS) {
    if (!Object.hasOwn(value, field)) continue;
    if (typeof value[field] !== "string" || value[field].trim().length === 0) {
      errors.push(`${prefix}: field \`${field}\` must be a non-empty string`);
      valid = false;
    }
  }
  if (typeof value.platform === "string" && value.platform.trim() && !PLATFORMS.includes(value.platform)) {
    errors.push(`${prefix}: invalid platform \`${value.platform}\``);
    valid = false;
  }
  if (!valid) return { entries: [], errors };
  return {
    entries: [
      {
        test_id: value.test_id,
        platform: value.platform,
        tool: value.tool,
        reason: value.reason,
      },
    ],
    errors: [],
  };
}

export function aggregateEntries(entries) {
  const seen = new Set();
  const aggregated = [];
  for (const entry of entries) {
    const key = `${entry.test_id}\u0000${entry.platform}\u0000${entry.tool}\u0000${entry.reason}`;
    if (seen.has(key)) continue;
    seen.add(key);
    aggregated.push(entry);
  }
  return aggregated;
}

function allowlistKey(entry) {
  return `${entry.test_id}\u0000${entry.platform}\u0000${entry.tool}`;
}

export async function runSkipCheck(options = {}) {
  const env = options.env ?? process.env;
  const logDir = options.logDir ?? env[SKIP_LOG_ENV];
  const allowlistPath = options.allowlistPath ?? ALLOWLIST_PATH;
  const today = options.today ?? utcToday(options.now);
  const write = options.write ?? ((line) => console.log(line));
  const writeError = options.writeError ?? ((line) => console.error(line));
  const fsOps = options.fsOps ?? { readFile, readdir, stat };
  const errors = [];

  let allowlistEntries = [];
  try {
    const raw = await fsOps.readFile(allowlistPath, "utf8");
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (error) {
      errors.push(
        `allowlist ${allowlistPath}: invalid JSON: ${error instanceof Error ? error.message : String(error)}`,
      );
      parsed = undefined;
    }
    if (parsed !== undefined) {
      const validation = validateAllowlist(parsed, today);
      allowlistEntries = validation.entries;
      errors.push(...validation.errors.map((error) => `allowlist ${allowlistPath}: ${error}`));
    }
  } catch (error) {
    errors.push(
      `allowlist ${allowlistPath}: failed to read: ${error instanceof Error ? error.message : String(error)}`,
    );
  }

  const rawEntries = [];
  if (typeof logDir !== "string" || logDir.trim().length === 0) {
    errors.push(`skip log directory not configured; set ${SKIP_LOG_ENV} or pass --log-dir`);
  } else {
    let directoryExists = true;
    try {
      const info = await fsOps.stat(logDir);
      if (typeof info.isDirectory === "function" && !info.isDirectory()) {
        errors.push(`skip log path ${logDir}: not a directory`);
        directoryExists = false;
      }
    } catch (error) {
      if (error && error.code === "ENOENT") {
        directoryExists = false;
      } else {
        errors.push(
          `skip log path ${logDir}: ${error instanceof Error ? error.message : String(error)}`,
        );
        directoryExists = false;
      }
    }

    if (directoryExists) {
      let entriesList = [];
      try {
        entriesList = await fsOps.readdir(logDir, { withFileTypes: true });
      } catch (error) {
        errors.push(
          `skip log directory ${logDir}: failed to read: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
      const jsonlFiles = entriesList
        .filter((entry) => entry.name.endsWith(".jsonl"))
        .sort((left, right) => compareNames(left.name, right.name));
      for (const file of jsonlFiles) {
        if (typeof file.isDirectory === "function" && file.isDirectory()) {
          errors.push(`${file.name}: is a directory, expected a .jsonl file`);
          continue;
        }
        let content;
        try {
          content = await fsOps.readFile(path.join(logDir, file.name), "utf8");
        } catch (error) {
          errors.push(
            `${file.name}: failed to read: ${error instanceof Error ? error.message : String(error)}`,
          );
          continue;
        }
        const lines = content.split(/\r?\n/);
        for (let index = 0; index < lines.length; index += 1) {
          const parsed = parseLogLine(lines[index], file.name, index + 1);
          rawEntries.push(...parsed.entries);
          errors.push(...parsed.errors);
        }
      }
    }
  }

  const entries = aggregateEntries(rawEntries);
  const allowedKeys = new Set(allowlistEntries.map(allowlistKey));
  const details = entries.map((entry) => ({
    entry,
    allowlisted: allowedKeys.has(allowlistKey(entry)),
  }));
  const allowlisted = details.filter((detail) => detail.allowlisted).length;
  const unexpected = details.length - allowlisted;
  const platformCounts = Object.fromEntries(PLATFORMS.map((platform) => [platform, 0]));
  const toolCounts = new Map();
  for (const entry of entries) {
    platformCounts[entry.platform] = (platformCounts[entry.platform] ?? 0) + 1;
    toolCounts.set(entry.tool, (toolCounts.get(entry.tool) ?? 0) + 1);
  }

  write(`[skip-check] total skips: ${entries.length}`);
  write(`[skip-check] allowlisted: ${allowlisted}`);
  write(`[skip-check] unexpected: ${unexpected}`);
  for (const platform of PLATFORMS) {
    write(`[skip-check] platform ${platform}: ${platformCounts[platform] ?? 0}`);
  }
  for (const [tool, count] of [...toolCounts.entries()].sort(([left], [right]) => compareNames(left, right))) {
    write(`[skip-check] tool ${tool}: ${count}`);
  }
  for (const detail of details) {
    const status = detail.allowlisted ? "allowlisted" : "unexpected";
    write(
      `[skip-check] ${status}: ${detail.entry.test_id} [${detail.entry.platform}] (${detail.entry.tool}): ${detail.entry.reason}`,
    );
  }
  for (const error of errors) {
    writeError(`[skip-check] error: ${error}`);
  }

  const exitCode = errors.length === 0 && unexpected === 0 ? 0 : 1;
  return {
    exitCode,
    counts: {
      total: entries.length,
      allowlisted,
      unexpected,
      platforms: platformCounts,
      tools: Object.fromEntries(toolCounts),
    },
    entries,
    errors,
  };
}

export async function prepareSkipLogDir(logDir, fsOps = { rm, mkdir }) {
  if (typeof logDir !== "string" || logDir.trim().length === 0) {
    throw new Error(`skip log directory not configured; set ${SKIP_LOG_ENV} or pass --log-dir`);
  }
  await fsOps.rm(logDir, { recursive: true, force: true });
  await fsOps.mkdir(logDir, { recursive: true });
}

export async function cleanSkipLogDir(logDir, fsOps = { rm }) {
  if (typeof logDir !== "string" || logDir.trim().length === 0) {
    throw new Error(`skip log directory not configured; set ${SKIP_LOG_ENV} or pass --log-dir`);
  }
  await fsOps.rm(logDir, { recursive: true, force: true });
}

function parseArgs(argv) {
  const options = {};
  const valueFlags = new Map([
    ["--log-dir", "logDir"],
    ["--allowlist", "allowlistPath"],
    ["--today", "today"],
  ]);
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--help") {
      options.help = true;
      continue;
    }
    if (argument === "--prepare-log") {
      options.prepareLog = true;
      continue;
    }
    if (argument === "--clean-log") {
      options.cleanLog = true;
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
  if (options.prepareLog && options.cleanLog) {
    throw new Error("--prepare-log and --clean-log cannot be combined");
  }
  return options;
}

export async function main(argv = process.argv.slice(2), deps = {}) {
  const write = deps.write ?? ((line) => console.log(line));
  const writeError = deps.writeError ?? ((line) => console.error(line));
  const env = deps.env ?? process.env;
  let options;
  try {
    options = parseArgs(argv);
  } catch (error) {
    writeError(`[skip-check] error: ${error instanceof Error ? error.message : String(error)}`);
    return 1;
  }
  if (options.help) {
    write(USAGE);
    return 0;
  }
  const logDir = options.logDir ?? env[SKIP_LOG_ENV];
  if (options.prepareLog || options.cleanLog) {
    try {
      if (options.prepareLog) {
        await prepareSkipLogDir(logDir, deps.dirFsOps);
        write(`[skip-check] prepared skip log directory: ${logDir}`);
      } else {
        await cleanSkipLogDir(logDir, deps.dirFsOps);
        write(`[skip-check] cleaned skip log directory: ${logDir}`);
      }
      return 0;
    } catch (error) {
      writeError(`[skip-check] error: ${error instanceof Error ? error.message : String(error)}`);
      return 1;
    }
  }
  const result = await runSkipCheck({
    logDir,
    allowlistPath: options.allowlistPath ?? deps.allowlistPath,
    today: options.today,
    env,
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
      console.error(`[skip-check] error: ${error instanceof Error ? error.message : String(error)}`);
      process.exitCode = 1;
    });
}
