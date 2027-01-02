import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  captureAuditCommand,
  classifyAuditReport,
  parseCargoReport,
  parseNpmReport,
  readCaptureFiles,
  runAdvisoryCheck,
  validateExceptions,
} from "../scripts/check-advisories.mjs";

const SCRIPT_PATH = fileURLToPath(new URL("../scripts/check-advisories.mjs", import.meta.url));
const CHECKED_IN_EXCEPTIONS = fileURLToPath(
  new URL("../ci/advisory-exceptions.json", import.meta.url),
);
const TODAY = "2027-01-02";
const GHSA_A = "GHSA-AAAA-BBBB-CCCC";
const GHSA_B = "GHSA-1234-5678-9ABC";

function cargoItem(id, packageName = "openssl") {
  return {
    advisory: { id, package: packageName, title: "Test advisory" },
    package: { name: packageName, version: "1.2.3" },
  };
}

function cargoReport(items = []) {
  return {
    database: { "advisory-db": { commit: "abc123" } },
    lockfile: { "dependency-count": 1 },
    settings: {},
    vulnerabilities: { found: items.length > 0, count: items.length, list: items },
  };
}

function npmVia(id, packageName = "lodash") {
  return {
    source: 1000,
    name: packageName,
    dependency: packageName,
    title: "Test advisory",
    url: `https://github.com/advisories/${id}`,
    severity: "high",
    range: "<1.0.0",
  };
}

function npmVulnerability(name, via) {
  return {
    name,
    severity: "high",
    isDirect: true,
    via,
    effects: [],
    range: "<1.0.0",
    nodes: [`node_modules/${name}`],
    fixAvailable: true,
  };
}

function npmReport(vulnerabilities = {}) {
  return {
    auditReportVersion: 2,
    vulnerabilities,
    metadata: {
      dependencies: { prod: 1, dev: 1, total: 2 },
      vulnerabilities: { info: 0, low: 0, moderate: 0, high: 0, critical: 0, total: 0 },
    },
  };
}

function exceptionEntry(overrides = {}) {
  return {
    ecosystem: "cargo",
    id: "RUSTSEC-2026-0001",
    package: "openssl",
    scope: "prod",
    reason: "No fixed release yet",
    owner: "naylin-dev",
    expires: "2028-06-30",
    ...overrides,
  };
}

async function withTempDir(callback) {
  const directory = await mkdtemp(path.join(tmpdir(), "athanscribe-advisory-"));
  try {
    return await callback(directory);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

function capture() {
  const out = [];
  const err = [];
  return {
    out,
    err,
    write: (line) => out.push(line),
    writeError: (line) => err.push(line),
  };
}

async function writeCaptureFiles(directory, options = {}) {
  const reportPath = path.join(directory, "report.json");
  const stderrPath = path.join(directory, "stderr.txt");
  const statusPath = path.join(directory, "status.json");
  if (options.reportExists !== false) {
    const reportText =
      typeof options.reportText === "string"
        ? options.reportText
        : JSON.stringify(options.report ?? cargoReport());
    await writeFile(reportPath, reportText);
  }
  if (options.stderrExists !== false) {
    await writeFile(stderrPath, options.stderr ?? "");
  }
  if (options.statusExists !== false) {
    const statusText =
      options.statusText !== undefined
        ? options.statusText
        : `${JSON.stringify(
            {
              exitStatus: options.exitStatus ?? 0,
              signal: options.signal ?? null,
              spawnError: options.spawnError ?? null,
            },
            null,
            2,
          )}\n`;
    await writeFile(statusPath, statusText);
  }
  return { reportPath, stderrPath, statusPath };
}

async function writeExceptions(directory, exceptions) {
  const exceptionsPath = path.join(directory, "exceptions.json");
  await writeFile(exceptionsPath, JSON.stringify(exceptions));
  return exceptionsPath;
}

async function runCaptured(directory, captureOptions = {}, overrides = {}) {
  const paths = await writeCaptureFiles(directory, captureOptions);
  let exceptionsPath = overrides.exceptionsPath;
  if (!exceptionsPath) {
    exceptionsPath = await writeExceptions(directory, overrides.exceptions ?? []);
  }
  const output = capture();
  const result = await runAdvisoryCheck({
    ecosystem: overrides.ecosystem ?? "cargo",
    scope: overrides.scope ?? "prod",
    ...paths,
    exceptionsPath,
    today: overrides.today ?? TODAY,
    captured: true,
    write: output.write,
    writeError: output.writeError,
  });
  return { result, output, ...paths, exceptionsPath };
}

function runCli(args) {
  return spawnSync(process.execPath, [SCRIPT_PATH, ...args], { encoding: "utf8" });
}

function auditCliArgs(paths, options = {}) {
  const args = [];
  if (options.captured !== false) args.push("--captured");
  args.push(
    "--ecosystem",
    options.ecosystem ?? "cargo",
    "--scope",
    options.scope ?? "prod",
    "--report",
    paths.reportPath,
    "--stderr",
    paths.stderrPath,
    "--status",
    paths.statusPath,
    "--today",
    options.today ?? TODAY,
  );
  if (options.exceptionsPath) args.push("--exceptions", options.exceptionsPath);
  if (options.command) args.push("--", ...options.command);
  return args;
}

test("parseCargoReport extracts advisory id and package names and reports malformed entries", () => {
  const parsed = parseCargoReport(
    cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl"), cargoItem("RUSTSEC-2026-0002", "ring")]),
  );
  assert.deepEqual(parsed.errors, []);
  assert.deepEqual(parsed.advisories, [
    { id: "RUSTSEC-2026-0001", package: "openssl" },
    { id: "RUSTSEC-2026-0002", package: "ring" },
  ]);

  assert.match(parseCargoReport(null).errors.join("\n"), /must be a JSON object/);
  assert.match(parseCargoReport({}).errors.join("\n"), /vulnerabilities/);
  assert.match(
    parseCargoReport({ vulnerabilities: {} }).errors.join("\n"),
    /vulnerabilities\.list/,
  );

  const malformed = parseCargoReport({
    vulnerabilities: {
      list: [
        null,
        { advisory: {}, package: {} },
        { advisory: { id: " " }, package: { name: "ring" } },
        { advisory: { id: "RUSTSEC-2026-0003" }, package: { name: "" } },
        { advisory: "RUSTSEC-2026-0004", package: { name: "ring" } },
        cargoItem("RUSTSEC-2026-0005", "valid-package"),
      ],
    },
  });
  assert.deepEqual(malformed.advisories, [{ id: "RUSTSEC-2026-0005", package: "valid-package" }]);
  const errorText = malformed.errors.join("\n");
  assert.match(errorText, /advisory 1 must be an object/);
  assert.match(errorText, /advisory 2 missing non-empty string field `advisory\.id`/);
  assert.match(errorText, /advisory 2 missing non-empty string field `package\.name`/);
  assert.match(errorText, /advisory 3 missing non-empty string field `advisory\.id`/);
  assert.match(errorText, /advisory 4 missing non-empty string field `package\.name`/);
  assert.match(errorText, /advisory 5 missing object field `advisory`/);
});

test("parseNpmReport skips dependency references and extracts normalized GHSA ids", () => {
  const parsed = parseNpmReport(
    npmReport({
      minimist: npmVulnerability("minimist", [npmVia(GHSA_B.toLowerCase(), "minimist")]),
      lodash: npmVulnerability("lodash", ["inherited-dependency", npmVia(GHSA_A, "lodash")]),
    }),
  );
  assert.deepEqual(parsed.errors, []);
  assert.deepEqual(parsed.advisories, [
    { id: GHSA_A, package: "lodash" },
    { id: GHSA_B, package: "minimist" },
  ]);

  const invalidCases = [
    [null, /must be a JSON object/],
    [{ vulnerabilities: {} }, /auditReportVersion/],
    [{ auditReportVersion: 1, vulnerabilities: {} }, /auditReportVersion/],
    [{ auditReportVersion: "2", vulnerabilities: {} }, /auditReportVersion/],
    [{ auditReportVersion: 2 }, /vulnerabilities/],
    [{ auditReportVersion: 2, vulnerabilities: [] }, /vulnerabilities/],
    [{ auditReportVersion: 2, vulnerabilities: { lodash: null } }, /must be an object/],
    [
      { auditReportVersion: 2, vulnerabilities: { lodash: { via: [] } } },
      /vulnerability `lodash` missing non-empty string field `name`/,
    ],
    [
      { auditReportVersion: 2, vulnerabilities: { lodash: { name: "lodash" } } },
      /missing array field `via`/,
    ],
    [
      {
        auditReportVersion: 2,
        vulnerabilities: { lodash: npmVulnerability("lodash", [null]) },
      },
      /via entry 1 must be a string or object/,
    ],
    [
      {
        auditReportVersion: 2,
        vulnerabilities: { lodash: npmVulnerability("lodash", [{ url: `https://x/${GHSA_A}` }]) },
      },
      /missing non-empty string field `name`/,
    ],
    [
      {
        auditReportVersion: 2,
        vulnerabilities: { lodash: npmVulnerability("lodash", [{ name: "lodash" }]) },
      },
      /missing non-empty string field `url`/,
    ],
    [
      {
        auditReportVersion: 2,
        vulnerabilities: {
          lodash: npmVulnerability("lodash", [
            { name: "lodash", url: "https://example.test/no-advisory-id" },
          ]),
        },
      },
      /url does not contain a GHSA advisory id/,
    ],
    [
      {
        auditReportVersion: 2,
        vulnerabilities: { lodash: npmVulnerability("lodash", ["dependency-only"]) },
      },
      /no advisory entries were parsed/,
    ],
  ];
  for (const [value, pattern] of invalidCases) {
    const result = parseNpmReport(value);
    assert.ok(result.errors.length > 0, `expected parse error matching ${pattern}`);
    assert.match(result.errors.join("\n"), pattern);
  }
});

test("classifyAuditReport recognizes clean and advisory outcomes", () => {
  const clean = classifyAuditReport({
    ecosystem: "cargo",
    scope: "prod",
    reportText: JSON.stringify(cargoReport()),
    stderr: "",
    exitStatus: 0,
    signal: null,
    spawnError: null,
  });
  assert.deepEqual(clean, { outcome: "clean", advisories: [], errors: [] });

  const cargoAdvisories = classifyAuditReport({
    ecosystem: "cargo",
    scope: "full",
    reportText: JSON.stringify(cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")])),
    stderr: "",
    exitStatus: 1,
    signal: null,
    spawnError: null,
  });
  assert.equal(cargoAdvisories.outcome, "advisories");
  assert.deepEqual(cargoAdvisories.advisories, [
    { id: "RUSTSEC-2026-0001", package: "openssl" },
  ]);
  assert.deepEqual(cargoAdvisories.errors, []);

  const npmAdvisories = classifyAuditReport({
    ecosystem: "npm",
    scope: "prod",
    reportText: JSON.stringify(
      npmReport({
        lodash: npmVulnerability("lodash", ["dep", npmVia(GHSA_A.toLowerCase(), "lodash")]),
      }),
    ),
    stderr: "npm warn something",
    exitStatus: 1,
    signal: null,
    spawnError: null,
  });
  assert.equal(npmAdvisories.outcome, "advisories");
  assert.deepEqual(npmAdvisories.advisories, [{ id: GHSA_A, package: "lodash" }]);
  assert.deepEqual(npmAdvisories.errors, []);
});

test("classifyAuditReport fails closed with tool-failure for execution failures", () => {
  const cleanReport = JSON.stringify(cargoReport());
  const cases = [
    [
      "spawn error",
      {
        reportText: cleanReport,
        exitStatus: 0,
        spawnError: "spawn cargo-audit ENOENT",
      },
      /failed to start: spawn cargo-audit ENOENT/,
    ],
    [
      "signal",
      {
        reportText: cleanReport,
        exitStatus: null,
        signal: "SIGKILL",
      },
      /terminated by signal SIGKILL/,
    ],
    [
      "unexpected exit status",
      { reportText: cleanReport, exitStatus: 2 },
      /exited with status 2/,
    ],
    [
      "missing exit status",
      { reportText: cleanReport, exitStatus: null },
      /did not report an exit status/,
    ],
    [
      "top-level error payload",
      {
        reportText: JSON.stringify({ error: "database fetch failed" }),
        exitStatus: 0,
        stderr: "",
      },
      /error payload: database fetch failed/,
    ],
    [
      "missing report with stderr",
      {
        reportExists: false,
        reportText: "",
        exitStatus: 1,
        stderr: "error: no Cargo.lock found",
      },
      /produced no report/,
    ],
    [
      "empty report with non-zero status",
      { reportText: "", exitStatus: 1, stderr: "" },
      /produced no report/,
    ],
    [
      "invalid JSON with stderr",
      { reportText: "{broken", exitStatus: 1, stderr: "cargo audit failed" },
      /not valid JSON/,
    ],
  ];
  for (const [label, overrides, pattern] of cases) {
    const result = classifyAuditReport({
      ecosystem: "cargo",
      scope: "prod",
      reportExists: true,
      stderr: "",
      signal: null,
      spawnError: null,
      ...overrides,
    });
    assert.equal(result.outcome, "tool-failure", label);
    assert.ok(result.errors.length > 0, label);
    assert.match(result.errors.join("\n"), pattern, label);
  }
});

test("classifyAuditReport fails closed with invalid-report for missing, malformed, and inconsistent reports", () => {
  const cases = [
    [
      "missing file",
      { reportExists: false, reportText: "", exitStatus: 0, stderr: "" },
      /missing or empty/,
    ],
    [
      "zero-byte report",
      { reportText: "  \n", exitStatus: 0, stderr: "" },
      /missing or empty/,
    ],
    [
      "invalid JSON with clean status",
      { reportText: "{", exitStatus: 0, stderr: "" },
      /not valid JSON/,
    ],
    [
      "invalid JSON with advisory status",
      { reportText: "{", exitStatus: 1, stderr: "" },
      /not valid JSON/,
    ],
    [
      "non-object top-level array",
      { reportText: "[]", exitStatus: 0, stderr: "" },
      /must be a JSON object/,
    ],
    [
      "non-object top-level null",
      { reportText: "null", exitStatus: 0, stderr: "" },
      /must be a JSON object/,
    ],
    [
      "wrong cargo schema",
      { reportText: JSON.stringify({}), exitStatus: 0, stderr: "" },
      /vulnerabilities/,
    ],
    [
      "clean status with advisories",
      {
        reportText: JSON.stringify(cargoReport([cargoItem("RUSTSEC-2026-0001")])),
        exitStatus: 0,
        stderr: "",
      },
      /exit status 0 contradicts report containing 1 advisory/,
    ],
    [
      "advisory status with empty report",
      { reportText: JSON.stringify(cargoReport()), exitStatus: 1, stderr: "" },
      /exit status 1 contradicts report containing no advisories/,
    ],
  ];
  for (const [label, overrides, pattern] of cases) {
    const result = classifyAuditReport({
      ecosystem: "cargo",
      scope: "prod",
      reportExists: true,
      reportText: "",
      stderr: "",
      exitStatus: 0,
      signal: null,
      spawnError: null,
      ...overrides,
    });
    assert.equal(result.outcome, "invalid-report", label);
    assert.match(result.errors.join("\n"), pattern, label);
  }

  const malformedCargo = classifyAuditReport({
    ecosystem: "cargo",
    scope: "prod",
    reportText: JSON.stringify({
      vulnerabilities: {
        list: [cargoItem("RUSTSEC-2026-0001"), { advisory: {}, package: {} }],
      },
    }),
    stderr: "",
    exitStatus: 1,
    signal: null,
    spawnError: null,
  });
  assert.equal(malformedCargo.outcome, "invalid-report");
  assert.deepEqual(malformedCargo.advisories, [{ id: "RUSTSEC-2026-0001", package: "openssl" }]);
  assert.match(malformedCargo.errors.join("\n"), /advisory\.id/);

  const malformedNpm = classifyAuditReport({
    ecosystem: "npm",
    scope: "prod",
    reportText: JSON.stringify({ auditReportVersion: 1, vulnerabilities: {} }),
    stderr: "",
    exitStatus: 0,
    signal: null,
    spawnError: null,
  });
  assert.equal(malformedNpm.outcome, "invalid-report");
  assert.match(malformedNpm.errors.join("\n"), /auditReportVersion/);

  const malformedWithStderr = classifyAuditReport({
    ecosystem: "cargo",
    scope: "prod",
    reportText: JSON.stringify({}),
    stderr: "cargo audit warning/error",
    exitStatus: 1,
    signal: null,
    spawnError: null,
  });
  assert.equal(malformedWithStderr.outcome, "tool-failure");
  assert.match(malformedWithStderr.errors.join("\n"), /malformed report output with stderr/);

  const wrongShapeWithStderr = classifyAuditReport({
    ecosystem: "cargo",
    scope: "prod",
    reportText: "[]",
    stderr: "tool crashed",
    exitStatus: 1,
    signal: null,
    spawnError: null,
  });
  assert.equal(wrongShapeWithStderr.outcome, "tool-failure");
  assert.match(wrongShapeWithStderr.errors.join("\n"), /wrong top-level shape with stderr/);
});

test("validateExceptions enforces exact fields, dates, duplicates, and expiry boundaries", () => {
  const valid = exceptionEntry();
  assert.deepEqual(validateExceptions([valid], TODAY), { exceptions: [valid], errors: [] });
  assert.deepEqual(validateExceptions([], TODAY), { exceptions: [], errors: [] });
  assert.match(validateExceptions({}, TODAY).errors.join("\n"), /JSON array/);
  assert.match(validateExceptions([], "2027-02-30").errors.join("\n"), /YYYY-MM-DD/);
  assert.match(validateExceptions([null], TODAY).errors.join("\n"), /must be an object/);

  const invalidEntries = [
    [
      (() => {
        const entry = exceptionEntry();
        delete entry.owner;
        return entry;
      })(),
      /missing required field\(s\): owner/,
    ],
    [exceptionEntry({ reason: " " }), /field `reason` must be a non-empty string/],
    [exceptionEntry({ id: 42 }), /field `id` must be a non-empty string/],
    [exceptionEntry({ extra: "field" }), /unknown field\(s\): extra/],
    [exceptionEntry({ ecosystem: "pip" }), /invalid ecosystem `pip`/],
    [exceptionEntry({ scope: "dev" }), /invalid scope `dev`/],
    [exceptionEntry({ expires: "2027-02-30" }), /invalid expires date/],
    [exceptionEntry({ expires: "2027-1-2" }), /invalid expires date/],
    [exceptionEntry({ expires: 20280101 }), /field `expires` must be a non-empty string/],
  ];
  for (const [entry, pattern] of invalidEntries) {
    const result = validateExceptions([entry], TODAY);
    assert.ok(result.errors.length > 0, `expected error matching ${pattern}`);
    assert.match(result.errors.join("\n"), pattern);
  }

  const duplicates = validateExceptions([exceptionEntry(), exceptionEntry()], TODAY);
  assert.match(duplicates.errors.join("\n"), /duplicates exception 1/);
  assert.equal(duplicates.exceptions.length, 2);
  assert.deepEqual(duplicates.errors.length, 1);

  const differentScopes = validateExceptions(
    [exceptionEntry({ scope: "prod" }), exceptionEntry({ scope: "full" })],
    TODAY,
  );
  assert.deepEqual(differentScopes.errors, []);

  assert.deepEqual(validateExceptions([exceptionEntry({ expires: TODAY })], TODAY).errors, []);
  const expired = validateExceptions([exceptionEntry({ expires: "2027-01-01" })], TODAY);
  assert.match(expired.errors.join("\n"), /expired on 2027-01-01/);
  assert.equal(expired.exceptions.length, 0, "expired entries must not be used for matching");
});

test("runAdvisoryCheck passes clean reports and matched advisories with summary counts", async () => {
  await withTempDir(async (directory) => {
    const clean = await runCaptured(directory, { report: cargoReport(), exitStatus: 0 });
    assert.equal(clean.result.exitCode, 0);
    assert.equal(clean.result.outcome, "clean");
    assert.deepEqual(clean.result.counts, { advisories: 0, excepted: 0, unexpected: 0 });
    assert.deepEqual(clean.result.errors, []);
    const cleanText = clean.output.out.join("\n");
    assert.match(cleanText, /\[advisory-check\] ecosystem: cargo/);
    assert.match(cleanText, /\[advisory-check\] scope: prod/);
    assert.match(cleanText, /\[advisory-check\] outcome: clean/);
    assert.match(cleanText, /\[advisory-check\] advisories: 0/);
    assert.match(cleanText, /\[advisory-check\] excepted: 0/);
    assert.match(cleanText, /\[advisory-check\] unexpected: 0/);
    assert.equal(clean.output.err.length, 0);
  });

  await withTempDir(async (directory) => {
    const matched = await runCaptured(
      directory,
      {
        report: cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]),
        exitStatus: 1,
      },
      { exceptions: [exceptionEntry()] },
    );
    assert.equal(matched.result.exitCode, 0);
    assert.equal(matched.result.outcome, "advisories");
    assert.deepEqual(matched.result.counts, { advisories: 1, excepted: 1, unexpected: 0 });
    assert.match(
      matched.output.out.join("\n"),
      /\[advisory-check\] advisory excepted: RUSTSEC-2026-0001 package=openssl scope=prod/,
    );
    assert.equal(matched.output.err.length, 0);
  });

  await withTempDir(async (directory) => {
    const partial = await runCaptured(
      directory,
      {
        report: cargoReport([
          cargoItem("RUSTSEC-2026-0001", "openssl"),
          cargoItem("RUSTSEC-2026-0002", "ring"),
        ]),
        exitStatus: 1,
      },
      { exceptions: [exceptionEntry()] },
    );
    assert.equal(partial.result.exitCode, 1);
    assert.equal(partial.result.outcome, "advisories");
    assert.deepEqual(partial.result.counts, { advisories: 2, excepted: 1, unexpected: 1 });
    assert.deepEqual(partial.result.errors, [
      "unmatched advisory: cargo RUSTSEC-2026-0002 package=ring scope=prod",
    ]);
    assert.match(partial.output.out.join("\n"), /\[advisory-check\] unexpected: 1/);
    assert.match(partial.output.err.join("\n"), /RUSTSEC-2026-0002 package=ring scope=prod/);
  });
});

test("runAdvisoryCheck fails on expired or invalid exceptions even when the report is clean", async () => {
  await withTempDir(async (directory) => {
    const expired = await runCaptured(
      directory,
      { report: cargoReport(), exitStatus: 0 },
      { exceptions: [exceptionEntry({ expires: "2027-01-01" })] },
    );
    assert.equal(expired.result.exitCode, 1);
    assert.equal(expired.result.outcome, "clean");
    assert.match(expired.result.errors.join("\n"), /expired on 2027-01-01/);
    assert.match(expired.output.err.join("\n"), /expired on 2027-01-01/);
  });

  await withTempDir(async (directory) => {
    const exceptionsPath = path.join(directory, "bad-exceptions.json");
    await writeFile(exceptionsPath, "{not json");
    const invalid = await runCaptured(
      directory,
      { report: cargoReport(), exitStatus: 0 },
      { exceptionsPath },
    );
    assert.equal(invalid.result.exitCode, 1);
    assert.match(invalid.result.errors.join("\n"), /invalid JSON/);
  });

  await withTempDir(async (directory) => {
    const missingPath = path.join(directory, "missing-exceptions.json");
    const missing = await runCaptured(
      directory,
      { report: cargoReport(), exitStatus: 0 },
      { exceptionsPath: missingPath },
    );
    assert.equal(missing.result.exitCode, 1);
    assert.match(missing.result.errors.join("\n"), /failed to read/);
  });

  await withTempDir(async (directory) => {
    const expiredMatch = await runCaptured(
      directory,
      {
        report: cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]),
        exitStatus: 1,
      },
      { exceptions: [exceptionEntry({ expires: "2027-01-01" })] },
    );
    assert.equal(expiredMatch.result.exitCode, 1);
    assert.equal(expiredMatch.result.outcome, "advisories");
    assert.deepEqual(expiredMatch.result.counts, { advisories: 1, excepted: 0, unexpected: 1 });
    const errorText = expiredMatch.result.errors.join("\n");
    assert.match(errorText, /expired on 2027-01-01/);
    assert.match(
      errorText,
      /unmatched advisory: cargo RUSTSEC-2026-0001 package=openssl scope=prod/,
    );
  });
});

test("runAdvisoryCheck enforces exact scope, ecosystem, id, and package exception matching", async () => {
  const advisoryReport = cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]);
  const cases = [
    ["prod exception matches prod report", "prod", "prod", "cargo", true],
    ["prod exception matches full report", "full", "prod", "cargo", true],
    ["full exception matches full report", "full", "full", "cargo", true],
    ["full exception does not match prod report", "prod", "full", "cargo", false],
    ["id must match exactly", "prod", "prod", "cargo", false, { id: "RUSTSEC-2026-9999" }],
    ["package must match exactly", "prod", "prod", "cargo", false, { package: "ring" }],
    ["ecosystem must match exactly", "prod", "prod", "cargo", false, { ecosystem: "npm" }],
  ];
  for (const [label, reportScope, exceptionScope, ecosystem, shouldPass, overrides = {}] of cases) {
    await withTempDir(async (directory) => {
      const outcome = await runCaptured(
        directory,
        { report: advisoryReport, exitStatus: 1 },
        {
          scope: reportScope,
          ecosystem,
          exceptions: [exceptionEntry({ scope: exceptionScope, ...overrides })],
        },
      );
      assert.equal(outcome.result.exitCode, shouldPass ? 0 : 1, label);
      assert.equal(outcome.result.outcome, "advisories", label);
      assert.equal(outcome.result.counts.unexpected, shouldPass ? 0 : 1, label);
      if (!shouldPass) {
        assert.match(
          outcome.output.err.join("\n"),
          /unmatched advisory: cargo RUSTSEC-2026-0001 package=openssl scope=prod/,
          label,
        );
      }
    });
  }
});

test("runAdvisoryCheck validates configuration and cannot excuse tool failures with exceptions", async () => {
  await withTempDir(async (directory) => {
    const output = capture();
    const invalidEcosystem = await runAdvisoryCheck({
      ecosystem: "pip",
      scope: "prod",
      reportPath: path.join(directory, "report.json"),
      stderrPath: path.join(directory, "stderr.txt"),
      statusPath: path.join(directory, "status.json"),
      exceptionsPath: await writeExceptions(directory, []),
      today: TODAY,
      captured: true,
      write: output.write,
      writeError: output.writeError,
    });
    assert.equal(invalidEcosystem.exitCode, 1);
    assert.equal(invalidEcosystem.outcome, "invalid-report");
    assert.match(invalidEcosystem.errors.join("\n"), /ecosystem must be one of/);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      report: cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]),
      exitStatus: 1,
    });
    const exceptionsPath = await writeExceptions(directory, [exceptionEntry()]);
    const output = capture();
    let received;
    const result = await runAdvisoryCheck({
      ecosystem: "cargo",
      scope: "prod",
      ...paths,
      exceptionsPath,
      today: TODAY,
      command: { command: "cargo", args: ["audit", "--json"] },
      commandRunner: (command, args) => {
        received = { command, args };
        return {
          stdout: "",
          stderr: "error: failed to fetch advisory database",
          exitStatus: 1,
          signal: null,
          spawnError: null,
        };
      },
      write: output.write,
      writeError: output.writeError,
    });
    assert.deepEqual(received, { command: "cargo", args: ["audit", "--json"] });
    assert.equal(result.exitCode, 1);
    assert.equal(result.outcome, "tool-failure");
    assert.match(result.errors.join("\n"), /produced no report/);
    assert.match(output.out.join("\n"), /outcome: tool-failure/);
    const status = JSON.parse(await readFile(paths.statusPath, "utf8"));
    assert.equal(status.exitStatus, 1);
  });

  await withTempDir(async (directory) => {
    const malformedReport = {
      vulnerabilities: {
        list: [
          cargoItem("RUSTSEC-2026-0001", "openssl"),
          { advisory: {}, package: { name: "broken" } },
        ],
      },
    };
    const outcome = await runCaptured(
      directory,
      { report: malformedReport, exitStatus: 1 },
      { exceptions: [exceptionEntry()] },
    );
    assert.equal(outcome.result.exitCode, 1);
    assert.equal(outcome.result.outcome, "invalid-report");
    assert.deepEqual(outcome.result.counts, { advisories: 1, excepted: 0, unexpected: 0 });
    assert.match(outcome.result.errors.join("\n"), /advisory\.id/);
  });
});

test("captureAuditCommand writes report, stderr, and status files from an injected runner", async () => {
  await withTempDir(async (directory) => {
    const reportPath = path.join(directory, "capture", "cargo.json");
    const stderrPath = path.join(directory, "capture", "cargo.stderr");
    const statusPath = path.join(directory, "capture", "cargo.status.json");
    const stdout = JSON.stringify(cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]));
    let received;
    const captured = await captureAuditCommand({
      command: "cargo",
      args: ["audit", "--json"],
      reportPath,
      stderrPath,
      statusPath,
      runner: (command, args) => {
        received = { command, args };
        return { stdout, stderr: "warning text", exitStatus: 1, signal: null, spawnError: null };
      },
    });
    assert.deepEqual(received, { command: "cargo", args: ["audit", "--json"] });
    assert.equal(await readFile(reportPath, "utf8"), stdout);
    assert.equal(await readFile(stderrPath, "utf8"), "warning text");
    assert.deepEqual(JSON.parse(await readFile(statusPath, "utf8")), {
      exitStatus: 1,
      signal: null,
      spawnError: null,
    });
    assert.equal(captured.reportExists, true);
    assert.equal(captured.reportText, stdout);
    assert.equal(captured.stderr, "warning text");
    assert.equal(captured.exitStatus, 1);
    assert.equal(captured.signal, null);
    assert.equal(captured.spawnError, null);
  });

  await withTempDir(async (directory) => {
    const reportPath = path.join(directory, "report.json");
    const stderrPath = path.join(directory, "stderr.txt");
    const statusPath = path.join(directory, "status.json");
    const captured = await captureAuditCommand({
      command: "missing-audit-tool",
      reportPath,
      stderrPath,
      statusPath,
      runner: () => ({ error: new Error("spawn missing-audit-tool ENOENT") }),
    });
    assert.equal(captured.spawnError, "spawn missing-audit-tool ENOENT");
    assert.equal(captured.exitStatus, null);
    assert.deepEqual(JSON.parse(await readFile(statusPath, "utf8")), {
      exitStatus: null,
      signal: null,
      spawnError: "spawn missing-audit-tool ENOENT",
    });
  });

  await assert.rejects(() => captureAuditCommand({ command: "", reportPath: "a", stderrPath: "b", statusPath: "c" }), /not configured/);
  await assert.rejects(
    () =>
      captureAuditCommand({
        command: "cargo",
        args: ["audit", 1],
        reportPath: "a",
        stderrPath: "b",
        statusPath: "c",
      }),
    /array of strings/,
  );
});

test("readCaptureFiles reads valid captures and fails closed on missing or malformed status metadata", async () => {
  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      report: cargoReport(),
      exitStatus: 0,
      stderr: "",
    });
    const read = await readCaptureFiles(paths);
    assert.deepEqual(read.errors, []);
    assert.equal(read.capture.reportExists, true);
    assert.equal(read.capture.exitStatus, 0);
    assert.equal(read.capture.signal, null);
    assert.equal(read.capture.spawnError, null);
    assert.equal(read.capture.stderr, "");

    const missingReport = await readCaptureFiles({
      ...paths,
      reportPath: path.join(directory, "missing-report.json"),
    });
    assert.deepEqual(missingReport.errors, []);
    assert.equal(missingReport.capture.reportExists, false);
    assert.equal(missingReport.capture.reportText, "");
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, { statusExists: false });
    const read = await readCaptureFiles(paths);
    assert.match(read.errors.join("\n"), /status metadata .*missing/);
    assert.equal(read.capture.exitStatus, null);
    const outcome = await runCaptured(directory, { report: cargoReport(), statusExists: false });
    assert.equal(outcome.result.exitCode, 1);
    assert.equal(outcome.result.outcome, "tool-failure");
    assert.match(outcome.output.err.join("\n"), /status metadata .*missing/);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, { statusText: "{broken" });
    const read = await readCaptureFiles(paths);
    assert.match(read.errors.join("\n"), /invalid JSON/);
    assert.equal(read.capture.exitStatus, null);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      statusText: JSON.stringify({
        exitStatus: "0",
        signal: 1,
        spawnError: false,
        extra: true,
      }),
    });
    const read = await readCaptureFiles(paths);
    const errorText = read.errors.join("\n");
    assert.match(errorText, /unknown field\(s\): extra/);
    assert.match(errorText, /exitStatus must be an integer or null/);
    assert.match(errorText, /signal must be a string or null/);
    assert.match(errorText, /spawnError must be a string or null/);
    assert.equal(read.capture.exitStatus, null);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      statusText: JSON.stringify({ exitStatus: 0 }),
    });
    const read = await readCaptureFiles(paths);
    assert.match(read.errors.join("\n"), /missing field\(s\): signal, spawnError/);
    assert.equal(read.capture.exitStatus, 0);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory);
    const read = await readCaptureFiles({
      ...paths,
      fsOps: {
        readFile: async (filePath, encoding) => {
          if (filePath === paths.reportPath) {
            throw Object.assign(new Error("permission denied"), { code: "EACCES" });
          }
          return readFile(filePath, encoding);
        },
      },
    });
    assert.match(read.errors.join("\n"), /report .*failed to read: permission denied/);
    assert.equal(read.capture.reportExists, false);
  });
});

test("CLI prints usage and exits non-zero for usage, tool, report, and exception failures", async () => {
  const help = runCli(["--help"]);
  assert.equal(help.status, 0);
  assert.match(help.stdout, /Usage: node scripts\/check-advisories\.mjs/);
  assert.match(help.stdout, /--captured/);

  const unknown = runCli(["--bogus"]);
  assert.equal(unknown.status, 1);
  assert.match(unknown.stderr, /\[advisory-check\] error: unknown argument: --bogus/);

  const missingValue = runCli(["--ecosystem"]);
  assert.equal(missingValue.status, 1);
  assert.match(missingValue.stderr, /--ecosystem requires a value/);

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, { report: cargoReport(), exitStatus: 0 });
    const noMode = runCli(auditCliArgs(paths, { captured: false }));
    assert.equal(noMode.status, 1);
    assert.match(noMode.stderr, /either --captured or an audit command after --/);

    const conflicting = runCli(
      auditCliArgs(paths, { command: [process.execPath, "-e", ""] }),
    );
    assert.equal(conflicting.status, 1);
    assert.match(conflicting.stderr, /cannot be combined/);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, { report: cargoReport(), exitStatus: 0 });
    const clean = runCli(auditCliArgs(paths));
    assert.equal(clean.status, 0, clean.stderr);
    assert.match(clean.stdout, /\[advisory-check\] outcome: clean/);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      report: cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]),
      exitStatus: 1,
    });
    const exceptionsPath = await writeExceptions(directory, []);
    const unmatched = runCli(auditCliArgs(paths, { exceptionsPath }));
    assert.equal(unmatched.status, 1);
    assert.match(unmatched.stdout, /\[advisory-check\] outcome: advisories/);
    assert.match(
      unmatched.stderr,
      /unmatched advisory: cargo RUSTSEC-2026-0001 package=openssl scope=prod/,
    );
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      reportText: "{not json",
      exitStatus: 0,
    });
    const exceptionsPath = await writeExceptions(directory, []);
    const malformed = runCli(auditCliArgs(paths, { exceptionsPath }));
    assert.equal(malformed.status, 1);
    assert.match(malformed.stdout, /\[advisory-check\] outcome: invalid-report/);
    assert.match(malformed.stderr, /not valid JSON/);
  });

  await withTempDir(async (directory) => {
    const paths = await writeCaptureFiles(directory, {
      reportText: "",
      statusText: JSON.stringify({
        exitStatus: null,
        signal: null,
        spawnError: "spawn cargo-audit ENOENT",
      }),
    });
    const exceptionsPath = await writeExceptions(directory, []);
    const toolFailure = runCli(auditCliArgs(paths, { exceptionsPath }));
    assert.equal(toolFailure.status, 1);
    assert.match(toolFailure.stdout, /\[advisory-check\] outcome: tool-failure/);
    assert.match(toolFailure.stderr, /failed to start/);
  });
});

test("CLI run mode captures audit command output to files and exits with the filter result", async () => {
  await withTempDir(async (directory) => {
    const reportPath = path.join(directory, "cargo.json");
    const stderrPath = path.join(directory, "cargo.stderr");
    const statusPath = path.join(directory, "cargo.status.json");
    const exceptionsPath = await writeExceptions(directory, [exceptionEntry()]);
    const stdout = JSON.stringify(cargoReport([cargoItem("RUSTSEC-2026-0001", "openssl")]));
    const script = `process.stdout.write(${JSON.stringify(stdout)}); process.stderr.write("audit warning"); process.exit(1);`;
    const result = runCli(
      auditCliArgs(
        { reportPath, stderrPath, statusPath },
        { captured: false, exceptionsPath, command: [process.execPath, "-e", script] },
      ),
    );
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /\[advisory-check\] outcome: advisories/);
    assert.match(result.stdout, /\[advisory-check\] excepted: 1/);
    assert.equal(await readFile(reportPath, "utf8"), stdout);
    assert.equal(await readFile(stderrPath, "utf8"), "audit warning");
    assert.deepEqual(JSON.parse(await readFile(statusPath, "utf8")), {
      exitStatus: 1,
      signal: null,
      spawnError: null,
    });
  });

  await withTempDir(async (directory) => {
    const reportPath = path.join(directory, "cargo.json");
    const stderrPath = path.join(directory, "cargo.stderr");
    const statusPath = path.join(directory, "cargo.status.json");
    const exceptionsPath = await writeExceptions(directory, []);
    const result = runCli(
      auditCliArgs(
        { reportPath, stderrPath, statusPath },
        {
          captured: false,
          exceptionsPath,
          command: [process.execPath, "-e", "process.stderr.write('boom'); process.exit(2);"],
        },
      ),
    );
    assert.equal(result.status, 1);
    assert.match(result.stdout, /\[advisory-check\] outcome: tool-failure/);
    assert.match(result.stderr, /exited with status 2/);
    assert.equal(JSON.parse(await readFile(statusPath, "utf8")).exitStatus, 2);
  });
});

test("checked-in advisory exceptions file covers only owned, time-bounded current advisories", async () => {
  const raw = await readFile(CHECKED_IN_EXCEPTIONS, "utf8");
  const parsed = JSON.parse(raw);
  const validation = validateExceptions(parsed, TODAY);
  assert.deepEqual(validation.errors, []);
  assert.equal(validation.exceptions.length, 10);
  const expectedCargoAdvisories = new Map([
    ["RUSTSEC-2026-0752", "zbus"],
    ["RUSTSEC-2026-0548", "zip"],
    ["RUSTSEC-2026-0429", "zip"],
    ["RUSTSEC-2026-0367", "zip"],
    ["RUSTSEC-2026-0368", "zip"],
    ["RUSTSEC-2026-0546", "zip"],
    ["RUSTSEC-2026-0547", "zip"],
    ["RUSTSEC-2026-0369", "zip"],
    ["RUSTSEC-2026-0545", "zip"],
  ]);
  for (const entry of validation.exceptions) {
    assert.equal(entry.owner, "naylin-dev");
    assert.equal(entry.scope, "full");
    assert.ok(entry.expires > TODAY);
    assert.ok(entry.reason.trim().length > 0);
    if (entry.ecosystem === "cargo") {
      assert.equal(
        entry.package,
        expectedCargoAdvisories.get(entry.id),
        `unexpected cargo exception ${entry.id} (${entry.package})`,
      );
    } else {
      assert.equal(entry.ecosystem, "npm");
      assert.equal(entry.id, "GHSA-WP8C-JM64-5G84");
      assert.equal(entry.package, "parse5");
    }
  }
  for (const [id, packageName] of expectedCargoAdvisories) {
    assert.ok(
      validation.exceptions.some(
        (entry) => entry.ecosystem === "cargo" && entry.id === id && entry.package === packageName,
      ),
      `missing checked-in cargo exception for ${id} (${packageName})`,
    );
  }
  assert.ok(
    validation.exceptions.some(
      (entry) =>
        entry.ecosystem === "npm" &&
        entry.id === "GHSA-WP8C-JM64-5G84" &&
        entry.package === "parse5",
    ),
  );
});
