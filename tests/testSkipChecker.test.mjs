import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  parseLogLine,
  runSkipCheck,
  validateAllowlist,
} from "../scripts/check-test-skips.mjs";

const SCRIPT_PATH = fileURLToPath(new URL("../scripts/check-test-skips.mjs", import.meta.url));
const CHECKED_IN_ALLOWLIST = fileURLToPath(
  new URL("../ci/test-skip-allowlist.json", import.meta.url),
);
const TODAY = "2027-01-02";

function allowEntry(overrides = {}) {
  return {
    test_id: "crates/athanscribe-core/src/example.rs::athanscribe_core::example::tests::skips",
    platform: "linux",
    tool: "onnx-model",
    reason: "opt-in model not available",
    owner: "naylin-dev",
    expires: "2028-06-30",
    ...overrides,
  };
}

function logEntry(overrides = {}) {
  const { owner, expires, ...entry } = allowEntry();
  return { ...entry, ...overrides };
}

async function withTempDir(callback) {
  const directory = await mkdtemp(path.join(tmpdir(), "athanscribe-skip-check-"));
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

function fakeFile(name, content) {
  return { name, content };
}

function createFsOps({ files = [], allowlistText, statResult, readdirError, readFileError } = {}) {
  return {
    stat: async () => {
      if (statResult instanceof Error) throw statResult;
      return statResult ?? { isDirectory: () => true };
    },
    readdir: async () => {
      if (readdirError) throw readdirError;
      return files.map((file) => ({
        name: file.name,
        isDirectory: () => Boolean(file.directory),
      }));
    },
    readFile: async (filePath) => {
      if (filePath === "allowlist.json" || filePath.includes("allowlist")) {
        if (allowlistText instanceof Error) throw allowlistText;
        return allowlistText ?? JSON.stringify([allowEntry()]);
      }
      if (readFileError && readFileError.names?.includes(path.basename(filePath))) {
        throw readFileError.error;
      }
      const file = files.find((candidate) => candidate.name === path.basename(filePath));
      if (!file) throw Object.assign(new Error("not found"), { code: "ENOENT" });
      return file.content;
    },
  };
}

function cliArgs(extra = []) {
  return ["--allowlist", "ALLOWLIST", "--today", TODAY, ...extra];
}

function runCli(args, options = {}) {
  const resolved = args.map((arg) => (arg === "ALLOWLIST" ? options.allowlist ?? "missing.json" : arg));
  return spawnSync(process.execPath, [SCRIPT_PATH, ...resolved], {
    encoding: "utf8",
    env: { ...process.env, ...options.env },
  });
}

test("aggregates sorted JSONL files, deduplicates entries, and prints counts/details", async () => {
  await withTempDir(async (directory) => {
    const logDir = path.join(directory, "logs");
    const allowlistPath = path.join(directory, "allowlist.json");
    await mkdir(logDir);
    const duplicate = logEntry({ reason: "from a" });
    const fromA = logEntry({ reason: "from a" });
    const fromB = logEntry({ test_id: "test-b", tool: "symlink", reason: "from b" });
    await writeFile(path.join(logDir, "b.jsonl"), `${JSON.stringify(fromB)}\n`);
    await writeFile(
      path.join(logDir, "a.jsonl"),
      `${JSON.stringify(fromA)}\n\n${JSON.stringify(duplicate)}\n`,
    );
    await writeFile(
      allowlistPath,
      JSON.stringify([
        allowEntry({ reason: "allowlist reason differs still matches" }),
        allowEntry({ test_id: "test-b", tool: "symlink" }),
      ]),
    );

    const output = capture();
    const result = await runSkipCheck({
      logDir,
      allowlistPath,
      today: TODAY,
      write: output.write,
      writeError: output.writeError,
    });

    assert.equal(result.exitCode, 0);
    assert.deepEqual(result.counts, {
      total: 2,
      allowlisted: 2,
      unexpected: 0,
      platforms: { linux: 2, macos: 0, windows: 0 },
      tools: { "onnx-model": 1, symlink: 1 },
    });
    assert.deepEqual(
      result.entries.map((entry) => entry.reason),
      ["from a", "from b"],
      "entries follow sorted filenames and line order without duplicate entries",
    );
    const text = output.out.join("\n");
    assert.match(text, /\[skip-check\] total skips: 2/);
    assert.match(text, /\[skip-check\] allowlisted: 2/);
    assert.match(text, /\[skip-check\] unexpected: 0/);
    assert.match(text, /\[skip-check\] platform linux: 2/);
    assert.match(text, /\[skip-check\] platform macos: 0/);
    assert.match(text, /\[skip-check\] platform windows: 0/);
    assert.match(text, /\[skip-check\] tool onnx-model: 1/);
    assert.match(text, /\[skip-check\] tool symlink: 1/);
    assert.match(text, /\[skip-check\] allowlisted: test-b \[linux\] \(symlink\): from b/);
    assert.equal(output.err.length, 0);
  });
});

test("missing or empty log directories are zero skips while allowlist still validates", async () => {
  await withTempDir(async (directory) => {
    const allowlistPath = path.join(directory, "allowlist.json");
    await writeFile(allowlistPath, JSON.stringify([allowEntry()]));
    const missingDir = path.join(directory, "missing");
    const emptyDir = path.join(directory, "empty");
    await mkdir(emptyDir);

    for (const logDir of [missingDir, emptyDir]) {
      const output = capture();
      const result = await runSkipCheck({
        logDir,
        allowlistPath,
        today: TODAY,
        write: output.write,
        writeError: output.writeError,
      });
      assert.equal(result.exitCode, 0);
      assert.equal(result.counts.total, 0);
      assert.match(output.out.join("\n"), /total skips: 0/);
      assert.equal(output.err.length, 0);
    }

    await writeFile(allowlistPath, JSON.stringify([allowEntry({ expires: "2027-01-01" })]));
    const expired = capture();
    const expiredResult = await runSkipCheck({
      logDir: missingDir,
      allowlistPath,
      today: TODAY,
      write: expired.write,
      writeError: expired.writeError,
    });
    assert.equal(expiredResult.exitCode, 1);
    assert.match(expired.err.join("\n"), /expired on 2027-01-01/);
  });
});

test("unexpected skips fail closed and matching is exact on test_id, platform, and tool", async () => {
  await withTempDir(async (directory) => {
    const logDir = path.join(directory, "logs");
    const allowlistPath = path.join(directory, "allowlist.json");
    await mkdir(logDir);
    await writeFile(
      path.join(logDir, "a.jsonl"),
      [
        JSON.stringify(logEntry()),
        JSON.stringify(logEntry({ platform: "macos" })),
        JSON.stringify(logEntry({ tool: "symlink" })),
        JSON.stringify(logEntry({ test_id: "different-test" })),
      ].join("\n"),
    );
    await writeFile(allowlistPath, JSON.stringify([allowEntry()]));

    const output = capture();
    const result = await runSkipCheck({
      logDir,
      allowlistPath,
      today: TODAY,
      write: output.write,
      writeError: output.writeError,
    });
    assert.equal(result.exitCode, 1);
    assert.equal(result.counts.allowlisted, 1);
    assert.equal(result.counts.unexpected, 3);
    const text = output.out.join("\n");
    assert.match(text, /unexpected: 3/);
    assert.match(text, /\[skip-check\] unexpected: .*\[macos\]/);
    assert.match(text, /\[skip-check\] unexpected: .*\(symlink\)/);
    assert.match(text, /\[skip-check\] unexpected: different-test/);
  });
});

test("malformed log lines and fields fail with file and line information", async () => {
  assert.deepEqual(parseLogLine("", "x.jsonl", 1), { entries: [], errors: [] });
  const invalidJson = parseLogLine("{bad", "x.jsonl", 2);
  assert.match(invalidJson.errors[0], /^x\.jsonl:2: invalid JSON/);
  const nonObject = parseLogLine("[]", "x.jsonl", 3);
  assert.match(nonObject.errors[0], /^x\.jsonl:3: entry must be an object/);
  const missing = parseLogLine(JSON.stringify({ test_id: "t", platform: "linux", tool: "x" }), "x.jsonl", 4);
  assert.match(missing.errors[0], /^x\.jsonl:4: missing required field\(s\): reason/);
  const empty = parseLogLine(
    JSON.stringify({ test_id: "", platform: "linux", tool: "x", reason: "r" }),
    "x.jsonl",
    5,
  );
  assert.match(empty.errors[0], /^x\.jsonl:5: field `test_id` must be a non-empty string/);
  const wrongType = parseLogLine(
    JSON.stringify({ test_id: "t", platform: "linux", tool: 7, reason: "r" }),
    "x.jsonl",
    6,
  );
  assert.match(wrongType.errors[0], /^x\.jsonl:6: field `tool` must be a non-empty string/);
  const badPlatform = parseLogLine(
    JSON.stringify({ test_id: "t", platform: "plan9", tool: "x", reason: "r" }),
    "x.jsonl",
    7,
  );
  assert.match(badPlatform.errors[0], /^x\.jsonl:7: invalid platform/);

  await withTempDir(async (directory) => {
    const logDir = path.join(directory, "logs");
    const allowlistPath = path.join(directory, "allowlist.json");
    await mkdir(logDir);
    await writeFile(allowlistPath, JSON.stringify([allowEntry()]));
    await writeFile(
      path.join(logDir, "bad.jsonl"),
      [
        JSON.stringify(logEntry()),
        "{not json",
        "",
        JSON.stringify({ test_id: "only" }),
      ].join("\n"),
    );
    const output = capture();
    const result = await runSkipCheck({
      logDir,
      allowlistPath,
      today: TODAY,
      write: output.write,
      writeError: output.writeError,
    });
    assert.equal(result.exitCode, 1);
    assert.equal(result.counts.total, 1);
    const errors = output.err.join("\n");
    assert.match(errors, /bad\.jsonl:2: invalid JSON/);
    assert.match(errors, /bad\.jsonl:4: missing required field/);
  });
});

test("unreadable, non-directory, and invalid .jsonl log targets fail closed", async () => {
  const allowlistText = JSON.stringify([allowEntry()]);
  const base = {
    logDir: "/logs",
    allowlistPath: "allowlist.json",
    today: TODAY,
  };

  const unreadableFile = capture();
  const unreadableResult = await runSkipCheck({
    ...base,
    fsOps: createFsOps({
      allowlistText,
      files: [fakeFile("secret.jsonl", "")],
      readFileError: {
        names: ["secret.jsonl"],
        error: Object.assign(new Error("permission denied"), { code: "EACCES" }),
      },
    }),
    write: unreadableFile.write,
    writeError: unreadableFile.writeError,
  });
  assert.equal(unreadableResult.exitCode, 1);
  assert.match(unreadableFile.err.join("\n"), /secret\.jsonl: failed to read: permission denied/);

  const notDirectory = capture();
  const notDirectoryResult = await runSkipCheck({
    ...base,
    fsOps: createFsOps({ allowlistText, statResult: { isDirectory: () => false } }),
    write: notDirectory.write,
    writeError: notDirectory.writeError,
  });
  assert.equal(notDirectoryResult.exitCode, 1);
  assert.match(notDirectory.err.join("\n"), /not a directory/);

  const unreadableDir = capture();
  const unreadableDirResult = await runSkipCheck({
    ...base,
    fsOps: createFsOps({
      allowlistText,
      readdirError: Object.assign(new Error("cannot list"), { code: "EACCES" }),
    }),
    write: unreadableDir.write,
    writeError: unreadableDir.writeError,
  });
  assert.equal(unreadableDirResult.exitCode, 1);
  assert.match(unreadableDir.err.join("\n"), /failed to read: cannot list/);

  const directoryEntry = capture();
  const directoryEntryResult = await runSkipCheck({
    ...base,
    fsOps: createFsOps({
      allowlistText,
      files: [{ name: "dir.jsonl", directory: true }],
    }),
    write: directoryEntry.write,
    writeError: directoryEntry.writeError,
  });
  assert.equal(directoryEntryResult.exitCode, 1);
  assert.match(directoryEntry.err.join("\n"), /dir\.jsonl: is a directory/);

  const noLogDir = capture();
  const noLogDirResult = await runSkipCheck({
    allowlistPath: "allowlist.json",
    today: TODAY,
    env: {},
    fsOps: createFsOps({ allowlistText }),
    write: noLogDir.write,
    writeError: noLogDir.writeError,
  });
  assert.equal(noLogDirResult.exitCode, 1);
  assert.match(noLogDir.err.join("\n"), /skip log directory not configured/);
});

test("allowlist schema, duplicates, expiry boundaries, and invalid dates are validated", () => {
  assert.deepEqual(validateAllowlist([allowEntry()], TODAY).errors, []);
  assert.deepEqual(validateAllowlist([allowEntry({ expires: TODAY })], TODAY).errors, []);
  assert.deepEqual(validateAllowlist([allowEntry({ expires: "2027-01-03" })], TODAY).errors, []);
  assert.match(
    validateAllowlist([allowEntry({ expires: "2027-01-01" })], TODAY).errors.join("\n"),
    /expired on 2027-01-01/,
  );
  assert.match(
    validateAllowlist([allowEntry({ expires: "2027-02-30" })], TODAY).errors.join("\n"),
    /invalid expires date/,
  );
  assert.match(
    validateAllowlist([allowEntry({ missing: "x", extra: "y" })], TODAY).errors.join("\n"),
    /unknown field\(s\): missing, extra/,
  );
  assert.match(
    validateAllowlist([{ ...allowEntry(), owner: "" }], TODAY).errors.join("\n"),
    /`owner` must be a non-empty string/,
  );
  assert.match(
    validateAllowlist([allowEntry({ platform: "plan9" })], TODAY).errors.join("\n"),
    /invalid platform/,
  );
  assert.deepEqual(validateAllowlist([allowEntry({ test_id: "other" })], TODAY).errors, []);
  assert.match(
    validateAllowlist([allowEntry(), allowEntry()], TODAY).errors.join("\n"),
    /duplicates entry 1/,
  );
  assert.match(
    validateAllowlist([allowEntry()], "2027-13-01").errors.join("\n"),
    /check date must be YYYY-MM-DD/,
  );
  const missingField = allowEntry();
  delete missingField.reason;
  assert.match(
    validateAllowlist([missingField], TODAY).errors.join("\n"),
    /missing required field\(s\): reason/,
  );
  assert.match(validateAllowlist({}, TODAY).errors.join("\n"), /must be a JSON array/);
});

test("CLI exits with expected codes and prints summaries and errors", async () => {
  await withTempDir(async (directory) => {
    const logDir = path.join(directory, "logs");
    const allowlistPath = path.join(directory, "allowlist.json");
    await mkdir(logDir);
    await writeFile(allowlistPath, JSON.stringify([allowEntry()]));
    await writeFile(path.join(logDir, "a.jsonl"), `${JSON.stringify(logEntry())}\n`);

    const passing = runCli(cliArgs(["--log-dir", logDir]), { allowlist: allowlistPath });
    assert.equal(passing.status, 0, passing.stderr);
    assert.match(passing.stdout, /\[skip-check\] total skips: 1/);
    assert.match(passing.stdout, /\[skip-check\] allowlisted: 1/);
    assert.match(passing.stdout, /\[skip-check\] allowlisted: .*example\.rs/);

    await writeFile(path.join(logDir, "a.jsonl"), `${JSON.stringify(logEntry({ platform: "windows" }))}\n`);
    const unexpected = runCli(cliArgs(["--log-dir", logDir]), { allowlist: allowlistPath });
    assert.equal(unexpected.status, 1);
    assert.match(unexpected.stdout, /\[skip-check\] unexpected: 1/);

    await writeFile(allowlistPath, JSON.stringify([allowEntry({ expires: "2027-01-01" })]));
    const expired = runCli(cliArgs(["--log-dir", logDir]), { allowlist: allowlistPath });
    assert.equal(expired.status, 1);
    assert.match(expired.stderr, /\[skip-check\] error: .*expired on 2027-01-01/);

    const missingAllowlist = runCli(
      ["--allowlist", "ALLOWLIST", "--log-dir", logDir, "--today", TODAY],
      { allowlist: path.join(directory, "missing-allowlist.json") },
    );
    assert.equal(missingAllowlist.status, 1);
    assert.match(missingAllowlist.stderr, /\[skip-check\] error: .*failed to read/);
  });
});

test("CLI prepare and clean remove stale logs and directory visibility", async () => {
  await withTempDir(async (directory) => {
    const logDir = path.join(directory, "skip-logs");
    await mkdir(logDir);
    await writeFile(path.join(logDir, "stale.jsonl"), "stale");

    const prepared = runCli(["--prepare-log", "--log-dir", logDir]);
    assert.equal(prepared.status, 0, prepared.stderr);
    assert.match(prepared.stdout, /\[skip-check\] prepared skip log directory/);
    const preparedEntries = await readFile(path.join(logDir, "stale.jsonl"), "utf8").catch(() => null);
    assert.equal(preparedEntries, null, "prepare must clear previous log files");

    await writeFile(path.join(logDir, "fresh.jsonl"), "{}\n");
    const cleaned = runCli(["--clean-log", "--log-dir", logDir]);
    assert.equal(cleaned.status, 0, cleaned.stderr);
    assert.match(cleaned.stdout, /\[skip-check\] cleaned skip log directory/);
    await assert.rejects(() => readFile(path.join(logDir, "fresh.jsonl")));

    const cleanedAgain = runCli(["--clean-log", "--log-dir", logDir]);
    assert.equal(cleanedAgain.status, 0, "cleanup must be idempotent for a missing directory");

    await mkdir(logDir, { recursive: true });
    await writeFile(path.join(logDir, "old.jsonl"), "old");
    const reprepared = runCli(["--prepare-log", "--log-dir", logDir]);
    assert.equal(reprepared.status, 0, reprepared.stderr);
    await assert.rejects(() => readFile(path.join(logDir, "old.jsonl")));

    const missingConfig = runCli(["--prepare-log"]);
    assert.equal(missingConfig.status, 1);
    assert.match(missingConfig.stderr, /skip log directory not configured/);
  });
});

test("checked-in skip allowlist validates and contains only expected ONNX skips", async () => {
  const raw = await readFile(CHECKED_IN_ALLOWLIST, "utf8");
  const parsed = JSON.parse(raw);
  const validation = validateAllowlist(parsed, TODAY);
  assert.deepEqual(validation.errors, []);
  assert.equal(validation.entries.length, 6);
  const expectedTestIds = new Set([
    "crates/athanscribe-core/src/asr/onnx.rs::athanscribe_core::asr::onnx::tests::real_freococo_model_runs_when_configured",
    "crates/athanscribe-core/src/asr/onnx.rs::athanscribe_core::asr::onnx::tests::short_clip_returns_empty_transcript_without_inference",
  ]);
  for (const entry of validation.entries) {
    assert.ok(expectedTestIds.has(entry.test_id), `unexpected allowlisted test ${entry.test_id}`);
    assert.ok(["linux", "macos", "windows"].includes(entry.platform));
    assert.equal(entry.tool, "onnx-model");
    assert.equal(entry.owner, "naylin-dev");
    assert.ok(entry.expires > TODAY);
  }
  for (const platform of ["linux", "macos", "windows"]) {
    for (const testId of expectedTestIds) {
      assert.ok(
        validation.entries.some(
          (entry) => entry.test_id === testId && entry.platform === platform,
        ),
        `missing allowlist entry for ${testId} on ${platform}`,
      );
    }
  }
});
