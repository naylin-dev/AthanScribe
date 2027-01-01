import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const read = async (path) =>
  (await readFile(new URL(`../${path}`, import.meta.url), "utf8")).replace(/\r\n/g, "\n");

const ciWorkflow = await read(".github/workflows/ci.yml");
const prepareHostAction = await read(".github/actions/prepare-ci-host/action.yml");
const developmentDocs = await read("docs/development.md");
const contributingDocs = await read("CONTRIBUTING.md");

function blockAt(lines, start) {
  const indent = lines[start].search(/\S/);
  const block = [lines[start]];
  for (let index = start + 1; index < lines.length; index += 1) {
    const line = lines[index];
    if (line.trim() && line.search(/\S/) <= indent) break;
    block.push(line);
  }
  return block.join("\n");
}

function jobBlock(workflow, jobId) {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line === `  ${jobId}:`);
  return start === -1 ? "" : blockAt(lines, start);
}

function stepContaining(job, needle) {
  const lines = job.split("\n");
  const hit = lines.findIndex((line) => line.includes(needle));
  if (hit === -1) return "";
  let start = hit;
  while (start >= 0 && !lines[start].trim().startsWith("- ")) start -= 1;
  return start < 0 ? "" : blockAt(lines, start);
}

const expectedMatrix = "os: [ubuntu-24.04, macos-latest, windows-latest]";
const linuxPackages = [
  "build-essential",
  "curl",
  "wget",
  "file",
  "libssl-dev",
  "libgtk-3-dev",
  "libwebkit2gtk-4.1-dev",
  "libayatana-appindicator3-dev",
  "librsvg2-dev",
  "patchelf",
  "libxdo-dev",
  "pkg-config",
  "ffmpeg",
  "jq",
  "python3",
];

function assertPrepareHostAction(action) {
  assert.match(action, /using:\s*composite/);
  assert.match(action, /actions\/setup-python@v5/);
  assert.match(action, /python-version:\s*"3\.12"/);

  const linuxStep = stepContaining(action, "runner.os == 'Linux'");
  assert.ok(linuxStep, "prepare-ci-host action must install Linux dependencies");
  assert.match(linuxStep, /apt-get install/);
  for (const pkg of linuxPackages) {
    assert.ok(linuxStep.includes(pkg), `Linux install must include ${pkg}`);
  }

  const macosStep = stepContaining(action, "runner.os == 'macOS'");
  assert.ok(macosStep, "prepare-ci-host action must prepare macOS tools");
  assert.match(macosStep, /command -v ffmpeg/);
  assert.match(macosStep, /brew install ffmpeg/);

  const windowsStep = stepContaining(action, "runner.os == 'Windows'");
  assert.ok(windowsStep, "prepare-ci-host action must prepare Windows tools");
  assert.match(windowsStep, /choco install ffmpeg jq/);
  assert.match(windowsStep, /Git\\bin/);
  assert.match(windowsStep, /chocolatey\\bin/);
  assert.match(windowsStep, /GITHUB_PATH/);
  assert.match(windowsStep, /python3\.exe/);
  assert.match(windowsStep, /Copy-Item/);

  const unixPreflight = stepContaining(action, "Preflight tools and native libraries (Unix)");
  assert.ok(unixPreflight, "prepare-ci-host action must run preflight on Unix");
  assert.match(unixPreflight, /shell:\s*bash/);
  assert.match(unixPreflight, /scripts\/preflight-ci-tools\.mjs/);
  const windowsPreflight = stepContaining(action, "Preflight tools and native libraries (Windows)");
  assert.ok(windowsPreflight, "prepare-ci-host action must run preflight on Windows");
  assert.match(windowsPreflight, /shell:\s*pwsh/);
  assert.match(windowsPreflight, /scripts\/preflight-ci-tools\.mjs/);

  const preflightIndex = action.indexOf("scripts/preflight-ci-tools.mjs");
  for (const marker of ["actions/setup-python@v5", "runner.os == 'Linux'", "runner.os == 'macOS'", "runner.os == 'Windows'"]) {
    assert.ok(
      action.indexOf(marker) < preflightIndex,
      `prepare-ci-host action must prepare the host before preflight (${marker})`,
    );
  }
}

function assertJobMatrix(job, label) {
  assert.ok(job.includes(expectedMatrix), `${label} must use the 3-OS matrix`);
  assert.match(job, /fail-fast:\s*false/, `${label} must not hide other OS results`);
  assert.match(job, /runs-on:\s*\$\{\{\s*matrix\.os\s*\}\}/);
  assert.match(job, /actions\/checkout@v7/);
  assert.match(job, /actions\/setup-node@v7/);
  assert.match(job, /node-version:\s*22/);
  assert.ok(
    job.includes("uses: ./.github/actions/prepare-ci-host"),
    `${label} must use the shared host preparation action`,
  );
}

test("prepare-ci-host action installs tools and native libraries before preflight", () => {
  assertPrepareHostAction(prepareHostAction);
});

test("CI workflow keeps least-privilege, concurrency, and SHA-256 checkout hygiene", () => {
  assert.match(ciWorkflow, /concurrency:\n\s+group: ci-\$\{\{\s*github\.ref\s*\}\}/);
  assert.match(ciWorkflow, /cancel-in-progress:\s*true/);
  assert.match(ciWorkflow, /permissions:\n\s+contents:\s*read/);
  assert.match(ciWorkflow, /CARGO_TERM_COLOR:\s*always/);
  assert.match(ciWorkflow, /SHA-256 git object format/);
  assert.match(ciWorkflow, /actions\/checkout@v7/);
  assert.match(ciWorkflow, /\.\/\.github\/actions\/verify-rust-version/);
  assert.equal(
    ciWorkflow.split("uses: ./.github/actions/prepare-ci-host").length - 1,
    2,
    "both the Rust and frontend jobs must use the shared preparation action",
  );
});

test("rust job runs the full workspace on Ubuntu, macOS, and Windows", () => {
  const job = jobBlock(ciWorkflow, "rust");
  assert.ok(job, "rust job must exist");
  assertJobMatrix(job, "rust job");

  const prepareIndex = job.indexOf("uses: ./.github/actions/prepare-ci-host");
  const checkIndex = job.indexOf("cargo check --workspace");
  assert.ok(prepareIndex < checkIndex, "host preparation must run before cargo commands");

  assert.match(job, /uses:\s*dtolnay\/rust-toolchain@stable/);
  assert.match(job, /components:\s*clippy/);
  assert.match(job, /uses:\s*\.\/\.github\/actions\/verify-rust-version/);
  assert.match(job, /cargo check --workspace/);
  assert.match(job, /cargo test --workspace/);
  assert.match(job, /cargo clippy --workspace --all-targets -- -D warnings/);
  assert.ok(!job.includes("cargo test -p athanscribe-core"));
});

test("frontend job runs install, tests, and build on Ubuntu, macOS, and Windows", () => {
  const job = jobBlock(ciWorkflow, "frontend");
  assert.ok(job, "frontend job must exist");
  assertJobMatrix(job, "frontend job");

  assert.match(job, /cache:\s*npm/);
  const prepareIndex = job.indexOf("uses: ./.github/actions/prepare-ci-host");
  const testIndex = job.indexOf("npm test");
  assert.ok(prepareIndex < testIndex, "host preparation must run before frontend tests");
  assert.match(job, /npm ci/);
  assert.match(job, /npm test/);
  assert.match(job, /npm run build/);
  assert.ok(!ciWorkflow.includes("ubuntu-22.04"), "CI must use Ubuntu 24.04");
});

test("platform-matrix documentation covers OSes, tools, qwen3 gating, and manual GUI policy", () => {
  for (const runner of ["ubuntu-24.04", "macos-latest", "windows-latest"]) {
    assert.ok(developmentDocs.includes(runner), `docs must name CI runner ${runner}`);
  }
  for (const tool of ["ffmpeg", "ffprobe", "python3", "bash", "jq"]) {
    assert.ok(developmentDocs.includes(tool), `docs must cover required tool ${tool}`);
  }
  assert.match(developmentDocs, /pkg-config --modversion/);
  assert.match(developmentDocs, /cargo test --workspace/);
  assert.match(developmentDocs, /npm test/);
  assert.match(developmentDocs, /preflight-ci-tools\.mjs/);
  const normalizedDocs = developmentDocs.replace(/[*`]/g, "").replace(/\s+/g, " ");
  assert.match(normalizedDocs, /qwen3/i);
  assert.match(normalizedDocs, /Unix-gated/i);
  assert.match(normalizedDocs, /not compiled[^.]*Windows/i);
  assert.match(normalizedDocs, /manual GUI/i);
  assert.match(normalizedDocs, /macOS manual GUI checklist/i);
  assert.match(normalizedDocs, /mandatory/i);
  assert.match(normalizedDocs, /Windows\/Linux manual GUI/i);
  assert.match(normalizedDocs, /outstanding limitations/i);
  assert.match(normalizedDocs, /never claimed passed/i);
  assert.match(contributingDocs, /cargo test --workspace/);
  assert.match(contributingDocs, /platform matrix/i);
});
