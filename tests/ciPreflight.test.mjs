import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  main,
  normalizePlatform,
  runPreflight,
} from "../scripts/preflight-ci-tools.mjs";

const SCRIPT_PATH = fileURLToPath(new URL("../scripts/preflight-ci-tools.mjs", import.meta.url));

const TOOL_VERSIONS = {
  ffmpeg: "ffmpeg version 6.1.1",
  ffprobe: "ffprobe version 6.1.1",
  python3: "Python 3.12.4",
  bash: "GNU bash, version 5.2.21",
  jq: "jq-1.7.1",
  "pkg-config --modversion webkit2gtk-4.1": "4.1.1",
  "pkg-config --modversion gtk+-3.0": "3.24.41",
};

const REQUIRED_TOOLS = ["ffmpeg", "ffprobe", "python3", "bash", "jq"];

function makeRunner(overrides = {}) {
  const calls = [];
  const runCommand = (command, args) => {
    calls.push({ command, args: [...args] });
    const key = `${command} ${args.join(" ")}`;
    const override = overrides[key] ?? overrides[command];
    if (override !== undefined) {
      return typeof override === "function"
        ? override(args)
        : { status: 0, stdout: "", stderr: "", ...override };
    }
    return { status: 0, stdout: TOOL_VERSIONS[key] ?? TOOL_VERSIONS[command] ?? "1.0", stderr: "" };
  };
  return { calls, runCommand };
}

function capture() {
  const out = [];
  const err = [];
  return { out, err, lines: [...out, ...err], write: (line) => out.push(line), writeError: (line) => err.push(line) };
}

function missingTool(tool) {
  const error = new Error(`spawnSync ${tool} ENOENT`);
  error.code = "ENOENT";
  return { status: null, stdout: "", stderr: "", error };
}

test("reports every required tool version and Linux native library when present", () => {
  const runner = makeRunner();
  const output = capture();
  const result = runPreflight({
    platform: "linux",
    runCommand: runner.runCommand,
    write: output.write,
    writeError: output.writeError,
  });

  assert.equal(result.exitCode, 0);
  assert.deepEqual(result.failures, []);
  assert.deepEqual(
    runner.calls.map((call) => `${call.command} ${call.args.join(" ")}`),
    [
      "ffmpeg -version",
      "ffprobe -version",
      "python3 --version",
      "bash --version",
      "jq --version",
      "pkg-config --modversion webkit2gtk-4.1",
      "pkg-config --modversion gtk+-3.0",
    ],
  );
  for (const [key, version] of Object.entries(TOOL_VERSIONS)) {
    assert.ok(
      output.out.some((line) => line.includes(version)),
      `expected output to include ${key} version ${version}`,
    );
  }
  assert.ok(output.out.some((line) => line.includes("webkit2gtk-4.1: 4.1.1")));
  assert.ok(output.out.some((line) => line.includes("gtk+-3.0: 3.24.41")));
  assert.ok(output.out.some((line) => line.includes("all required tools and native libraries")));
  assert.equal(output.err.length, 0);
});

test("checks only tools on macOS and Windows and normalizes runner platform names", () => {
  assert.equal(normalizePlatform("darwin"), "macos");
  assert.equal(normalizePlatform("win32"), "windows");
  assert.equal(normalizePlatform("linux"), "linux");

  for (const platform of ["macos", "windows"]) {
    const runner = makeRunner();
    const output = capture();
    const result = runPreflight({
      platform,
      runCommand: runner.runCommand,
      write: output.write,
      writeError: output.writeError,
    });

    assert.equal(result.exitCode, 0);
    assert.ok(runner.calls.every((call) => call.command !== "pkg-config"));
    assert.equal(runner.calls.length, REQUIRED_TOOLS.length);
  }
});

test("fails for each missing required tool with an actionable platform hint", () => {
  for (const tool of REQUIRED_TOOLS) {
    const runner = makeRunner({ [tool]: missingTool(tool) });
    const output = capture();
    const result = runPreflight({
      platform: "linux",
      runCommand: runner.runCommand,
      write: output.write,
      writeError: output.writeError,
    });

    assert.equal(result.exitCode, 1, `${tool} missing must exit non-zero`);
    assert.equal(result.failures.length, 1);
    assert.equal(result.failures[0].label, tool);
    const errors = output.err.join("\n");
    assert.ok(errors.includes(`missing or failing prerequisite: ${tool}`));
    assert.ok(errors.includes("ENOENT"));
    assert.match(errors, /apt-get/);
    assert.equal(
      runner.calls.filter((call) => call.command === tool).length,
      1,
      "all prerequisites are checked even when one fails",
    );
  }
});

test("prints platform-specific guidance on macOS and Windows when tools are missing", () => {
  const cases = [
    { platform: "macos", pattern: /brew/ },
    { platform: "windows", pattern: /choco|Git Bash|python3/ },
  ];
  for (const { platform, pattern } of cases) {
    const runner = makeRunner({ jq: missingTool("jq") });
    const output = capture();
    const result = runPreflight({
      platform,
      runCommand: runner.runCommand,
      write: output.write,
      writeError: output.writeError,
    });
    assert.equal(result.exitCode, 1);
    assert.match(output.err.join("\n"), pattern);
  }
});

test("reports multiple missing tools together before exiting", () => {
  const runner = makeRunner({
    ffmpeg: missingTool("ffmpeg"),
    jq: missingTool("jq"),
  });
  const output = capture();
  const result = runPreflight({
    platform: "linux",
    runCommand: runner.runCommand,
    write: output.write,
    writeError: output.writeError,
  });

  assert.equal(result.exitCode, 1);
  assert.deepEqual(
    result.failures.map((failure) => failure.label),
    ["ffmpeg", "jq"],
  );
  const errors = output.err.join("\n");
  assert.ok(errors.includes("ffmpeg"));
  assert.ok(errors.includes("jq"));
});

test("fails when a tool exits non-zero or produces no version output", () => {
  const failing = makeRunner({
    ffmpeg: { status: 1, stdout: "", stderr: "boom" },
  });
  const output = capture();
  const result = runPreflight({
    platform: "linux",
    runCommand: failing.runCommand,
    write: output.write,
    writeError: output.writeError,
  });
  assert.equal(result.exitCode, 1);
  assert.match(output.err.join("\n"), /ffmpeg.*exited with status 1/);

  const silent = makeRunner({ jq: { status: 0, stdout: "", stderr: "" } });
  const silentOutput = capture();
  const silentResult = runPreflight({
    platform: "linux",
    runCommand: silent.runCommand,
    write: silentOutput.write,
    writeError: silentOutput.writeError,
  });
  assert.equal(silentResult.exitCode, 1);
  assert.match(silentOutput.err.join("\n"), /jq.*produced no version output/);
});

test("accepts version output written to stderr", () => {
  const runner = makeRunner({
    python3: { status: 0, stdout: "", stderr: "Python 3.12.4" },
  });
  const output = capture();
  const result = runPreflight({
    platform: "linux",
    runCommand: runner.runCommand,
    write: output.write,
    writeError: output.writeError,
  });

  assert.equal(result.exitCode, 0);
  assert.ok(output.out.some((line) => line.includes("python3: Python 3.12.4")));
});

test("fails when a Linux native library is missing from pkg-config", () => {
  const libraries = [
    { name: "webkit2gtk-4.1", package: "libwebkit2gtk-4.1-dev" },
    { name: "gtk+-3.0", package: "libgtk-3-dev" },
  ];
  for (const library of libraries) {
    const runner = makeRunner({
      [`pkg-config --modversion ${library.name}`]: {
        status: 1,
        stdout: "",
        stderr: `No package '${library.name}' found`,
      },
    });
    const output = capture();
    const result = runPreflight({
      platform: "linux",
      runCommand: runner.runCommand,
      write: output.write,
      writeError: output.writeError,
    });

    assert.equal(result.exitCode, 1);
    assert.equal(result.failures.length, 1);
    assert.equal(result.failures[0].label, library.name);
    const errors = output.err.join("\n");
    assert.ok(errors.includes(`missing or failing prerequisite: ${library.name}`));
    assert.ok(errors.includes(library.package));
    assert.ok(
      runner.calls.some((call) => call.command === "ffmpeg"),
      "tools are still validated",
    );
  }
});

test("names pkg-config itself in the hint when Linux native checks cannot run", () => {
  const runner = makeRunner({ "pkg-config": missingTool("pkg-config") });
  const output = capture();
  const result = runPreflight({
    platform: "linux",
    runCommand: runner.runCommand,
    write: output.write,
    writeError: output.writeError,
  });

  assert.equal(result.exitCode, 1);
  assert.equal(result.failures.length, 2);
  assert.ok(result.failures.every((failure) => failure.detail.includes("ENOENT")));
  const errors = output.err.join("\n");
  assert.match(errors, /pkg-config ENOENT/);
  assert.match(errors, /apt-get install -y pkg-config/);
});

test("main returns the process exit code for passing and failing preflights", () => {
  const passing = capture();
  assert.equal(
    main([], {
      platform: "linux",
      runCommand: makeRunner().runCommand,
      write: passing.write,
      writeError: passing.writeError,
    }),
    0,
  );

  const failing = capture();
  assert.equal(
    main([], {
      platform: "linux",
      runCommand: makeRunner({ bash: missingTool("bash") }).runCommand,
      write: failing.write,
      writeError: failing.writeError,
    }),
    1,
  );
  assert.ok(failing.err.some((line) => line.includes("bash")));
});

test("CLI help and missing-tool runs set real process exit codes", async () => {
  const help = spawnSync(process.execPath, [SCRIPT_PATH, "--help"], {
    encoding: "utf8",
    env: process.env,
  });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /Usage: node scripts\/preflight-ci-tools\.mjs/);

  const emptyDir = await mkdtemp(path.join(tmpdir(), "athanscribe-preflight-cli-"));
  try {
    const env = { ...process.env };
    for (const key of Object.keys(env)) {
      if (key.toLowerCase() === "path") delete env[key];
    }
    env.PATH = emptyDir;
    const result = spawnSync(process.execPath, [SCRIPT_PATH], {
      encoding: "utf8",
      env,
      cwd: emptyDir,
    });
    assert.equal(result.status, 1, "missing tools must exit with status 1");
    assert.match(result.stderr, /missing or failing prerequisite/);
  } finally {
    await rm(emptyDir, { recursive: true, force: true });
  }
});
