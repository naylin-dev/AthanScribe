import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const read = (path) => readFile(new URL(`../${path}`, import.meta.url), "utf8");

const ciWorkflow = await read(".github/workflows/ci.yml");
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

function assertHostPreparation(job, label) {
  assert.ok(job.includes(expectedMatrix), `${label} must use the 3-OS matrix`);
  assert.match(job, /fail-fast:\s*false/, `${label} must not hide other OS results`);
  assert.match(job, /runs-on:\s*\$\{\{\s*matrix\.os\s*\}\}/);
  assert.match(job, /actions\/checkout@v7/);
  assert.match(job, /actions\/setup-node@v7/);
  assert.match(job, /node-version:\s*22/);
  assert.match(job, /actions\/setup-python@v5/);
  assert.match(job, /python-version:\s*"3\.12"/);

  const linuxStep = stepContaining(job, "runner.os == 'Linux'");
  assert.ok(linuxStep, `${label} must install Linux dependencies`);
  assert.match(linuxStep, /apt-get install/);
  for (const pkg of linuxPackages) {
    assert.ok(linuxStep.includes(pkg), `${label} Linux install must include ${pkg}`);
  }

  const macosStep = stepContaining(job, "runner.os == 'macOS'");
  assert.ok(macosStep, `${label} must prepare macOS tools`);
  assert.match(macosStep, /command -v ffmpeg/);
  assert.match(macosStep, /brew install ffmpeg/);

  const windowsStep = stepContaining(job, "runner.os == 'Windows'");
  assert.ok(windowsStep, `${label} must prepare Windows tools`);
  assert.match(windowsStep, /choco install ffmpeg jq/);
  assert.match(windowsStep, /Git\\bin/);
  assert.match(windowsStep, /chocolatey\\bin/);
  assert.match(windowsStep, /GITHUB_PATH/);
  assert.match(windowsStep, /python3\.exe/);
  assert.match(windowsStep, /Copy-Item/);

  const preflightStep = stepContaining(job, "scripts/preflight-ci-tools.mjs");
  assert.ok(preflightStep, `${label} must run preflight validation`);
  const preflightIndex = job.indexOf("scripts/preflight-ci-tools.mjs");
  for (const marker of ["runner.os == 'Linux'", "runner.os == 'macOS'", "runner.os == 'Windows'"]) {
    assert.ok(
      job.indexOf(marker) < preflightIndex,
      `${label} must prepare the host before preflight (${marker})`,
    );
  }
}

test("CI workflow keeps least-privilege, concurrency, and SHA-256 checkout hygiene", () => {
  assert.match(ciWorkflow, /concurrency:\n\s+group: ci-\$\{\{\s*github\.ref\s*\}\}/);
  assert.match(ciWorkflow, /cancel-in-progress:\s*true/);
  assert.match(ciWorkflow, /permissions:\n\s+contents:\s*read/);
  assert.match(ciWorkflow, /CARGO_TERM_COLOR:\s*always/);
  assert.match(ciWorkflow, /SHA-256 git object format/);
  assert.match(ciWorkflow, /actions\/checkout@v7/);
  assert.match(ciWorkflow, /\.\/\.github\/actions\/verify-rust-version/);
});

test("rust job runs the full workspace on Ubuntu, macOS, and Windows", () => {
  const job = jobBlock(ciWorkflow, "rust");
  assert.ok(job, "rust job must exist");
  assertHostPreparation(job, "rust job");

  const preflightIndex = job.indexOf("scripts/preflight-ci-tools.mjs");
  const checkIndex = job.indexOf("cargo check --workspace");
  assert.ok(preflightIndex < checkIndex, "preflight must run before cargo commands");

  assert.match(job, /uses:\s*dtolnay\/rust-toolchain@stable/);
  assert.match(job, /components:\s*clippy/);
  assert.match(job, /cargo check --workspace/);
  assert.match(job, /cargo test --workspace/);
  assert.match(job, /cargo clippy --workspace --all-targets -- -D warnings/);
  assert.ok(!job.includes("cargo test -p athanscribe-core"));
});

test("frontend job runs install, tests, and build on Ubuntu, macOS, and Windows", () => {
  const job = jobBlock(ciWorkflow, "frontend");
  assert.ok(job, "frontend job must exist");
  assertHostPreparation(job, "frontend job");

  assert.match(job, /cache:\s*npm/);
  const preflightIndex = job.indexOf("scripts/preflight-ci-tools.mjs");
  const testIndex = job.indexOf("npm test");
  assert.ok(preflightIndex < testIndex, "preflight must run before frontend tests");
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
  const normalizedDocs = developmentDocs.replace(/\s+/g, " ");
  assert.match(normalizedDocs, /qwen3/i);
  assert.match(normalizedDocs, /Unix-gated/i);
  assert.match(normalizedDocs, /not compiled[^.]*Windows/i);
  assert.match(normalizedDocs, /manual GUI/i);
  assert.match(normalizedDocs, /macOS manual GUI checklist is a \*\*mandatory\*\* gate/i);
  assert.match(normalizedDocs, /Windows\/Linux manual GUI\*\* checks are documented \*\*outstanding limitations\*\*/i);
  assert.match(normalizedDocs, /never claimed passed/i);
  assert.match(contributingDocs, /cargo test --workspace/);
  assert.match(contributingDocs, /platform matrix/i);
});
