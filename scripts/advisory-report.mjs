import {
  errorMessage,
  isPlainObject,
  isValidIsoDate,
  validateEntryStringFields,
} from "./policy-common.mjs";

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

function compareNames(left, right) {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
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
    const expired = isValidIsoDate(today) && item.expires < today;
    if (expired) {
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
    if (expired) continue;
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
    if (stderrText.length > 0) {
      return toolFailure(
        `audit report has wrong top-level shape with stderr: ${truncateText(stderrText)}`,
      );
    }
    return invalidReport(["audit report must be a JSON object"]);
  }
  if (Object.hasOwn(parsed, "error") && parsed.error !== null) {
    return toolFailure(`audit tool reported an error payload: ${formatErrorPayload(parsed.error)}`);
  }

  const parseReport = ecosystem === "cargo" ? parseCargoReport : parseNpmReport;
  const report = parseReport(parsed);
  if (report.errors.length > 0) {
    if (stderrText.length > 0) {
      return toolFailure(
        `audit tool produced malformed report output with stderr: ${truncateText(stderrText)}; ${truncateText(report.errors.join("; "), 600)}`,
      );
    }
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

export function exceptionMatchesAdvisory(exception, advisory, ecosystem, reportScope) {
  if (exception.ecosystem !== ecosystem) return false;
  if (exception.id !== advisory.id) return false;
  if (exception.package !== advisory.package) return false;
  if (reportScope === "prod") return exception.scope === "prod";
  return exception.scope === "prod" || exception.scope === "full";
}
