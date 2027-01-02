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

test("rust job enforces structured skip logs with the allowlist policy", () => {
  const job = jobBlock(ciWorkflow, "rust");
  assert.ok(job, "rust job must exist");
  const skipLogEnv =
    /ATHANSCRIBE_TEST_SKIP_LOG:\s*\$\{\{\s*runner\.temp\s*\}\}\/athanscribe-test-skips-\$\{\{\s*github\.run_id\s*\}\}-\$\{\{\s*github\.run_attempt\s*\}\}-\$\{\{\s*matrix\.os\s*\}\}/;
  const preamble = job.slice(0, job.indexOf("    steps:"));
  assert.ok(
    !preamble.includes("runner.temp"),
    "runner.temp must be used in step-level env, not job-level env",
  );
  assert.ok(!preamble.includes("ATHANSCRIBE_TEST_SKIP_LOG"), "skip log env must be step-level");

  const prepareStep = stepContaining(job, "Prepare skip log directory");
  assert.ok(prepareStep, "rust job must prepare a clean skip log directory");
  assert.match(prepareStep, /node scripts\/check-test-skips\.mjs --prepare-log/);
  assert.match(prepareStep, skipLogEnv);

  const testStep = stepContaining(job, "name: Test workspace");
  assert.ok(testStep, "rust job must run workspace tests");
  assert.match(testStep, skipLogEnv);
  assert.match(testStep, /ATHANSCRIBE_REQUIRE_TEST_TOOLS:\s*["']1["']/);

  const checkStep = stepContaining(job, "Check test skips");
  assert.ok(checkStep, "rust job must check test skips");
  assert.match(checkStep, /if:\s*always\(\)/);
  assert.match(checkStep, /run:\s*node scripts\/check-test-skips\.mjs\s*$/m);
  assert.match(checkStep, skipLogEnv);
  assert.ok(!checkStep.includes("--prepare-log"));
  assert.ok(!checkStep.includes("--clean-log"));

  const cleanupStep = stepContaining(job, "Remove skip log directory");
  assert.ok(cleanupStep, "rust job must clean the skip log directory");
  assert.match(cleanupStep, /if:\s*always\(\)/);
  assert.match(cleanupStep, /node scripts\/check-test-skips\.mjs --clean-log/);
  assert.match(cleanupStep, skipLogEnv);

  const prepareIndex = job.indexOf("Prepare skip log directory");
  const testIndex = job.indexOf("name: Test workspace");
  const checkIndex = job.indexOf("name: Check test skips");
  const cleanupIndex = job.indexOf("name: Remove skip log directory");
  assert.ok(prepareIndex < testIndex, "skip log prep must run before tests");
  assert.ok(testIndex < checkIndex, "skip checker must run after tests");
  assert.ok(checkIndex < cleanupIndex, "skip log cleanup must run after checking");
});

test("skip policy documentation covers logging, allowlist, cleanup, and local commands", () => {
  const normalizedDocs = developmentDocs.replace(/[*`]/g, "").replace(/\s+/g, " ");
  for (const topic of [
    "ATHANSCRIBE_TEST_SKIP_LOG",
    "ATHANSCRIBE_REQUIRE_TEST_TOOLS",
    "ci/test-skip-allowlist.json",
    "--prepare-log",
    "--clean-log",
    "owner",
    "expires",
    "per-binary",
    "malformed",
    "deduplicat",
  ]) {
    assert.ok(normalizedDocs.includes(topic), `skip policy docs must cover ${topic}`);
  }
  assert.match(normalizedDocs, /test skip policy/i);
  assert.match(normalizedDocs, /node scripts\/check-test-skips\.mjs/);
  assert.match(normalizedDocs, /local reproduction/i);
});

test("audit job runs pinned Cargo and npm audits on Ubuntu 24.04 with read-only permissions", () => {
  const job = jobBlock(ciWorkflow, "audit");
  assert.ok(job, "audit job must exist");
  assert.match(job, /runs-on:\s*ubuntu-24\.04/);
  assert.match(job, /permissions:\s*\n\s*contents:\s*read/);
  assert.ok(!job.includes("matrix"), "audit job must be independent of the test matrix");
  assert.ok(!job.includes("strategy:"), "audit job must not define a matrix strategy");

  const preamble = job.slice(0, job.indexOf("    steps:"));
  assert.ok(
    !preamble.includes("runner.temp"),
    "runner.temp must be used in step-level env, not job-level env",
  );
  assert.ok(!preamble.includes("AUDIT_DIR"), "audit capture env must be step-level");

  assert.match(job, /actions\/checkout@v7/);
  assert.match(job, /actions\/setup-node@v7/);
  assert.match(job, /node-version:\s*22/);
  assert.match(job, /uses:\s*dtolnay\/rust-toolchain@stable/);
  assert.match(job, /uses:\s*\.\/\.github\/actions\/verify-rust-version/);

  const installStep = stepContaining(job, "Install pinned cargo-audit");
  assert.ok(installStep, "audit job must install cargo-audit");
  assert.match(installStep, /cargo install --locked cargo-audit --version 0\.23\.0/);
  assert.equal(
    job.match(/cargo install[^\n]*cargo-audit/g)?.length,
    1,
    "cargo-audit must be installed by one pinned command",
  );

  const auditDirEnv =
    /AUDIT_DIR:\s*\$\{\{\s*runner\.temp\s*\}\}\/athanscribe-audit-\$\{\{\s*github\.run_id\s*\}\}-\$\{\{\s*github\.run_attempt\s*\}\}/;
  const steps = [
    {
      name: "Audit Cargo dependencies",
      lines: ["--ecosystem cargo", "--scope full"],
      report: "cargo",
      command: "cargo audit --json",
    },
    {
      name: "Audit npm production dependencies",
      lines: ["--ecosystem npm", "--scope prod"],
      report: "npm-prod",
      command: "npm audit --omit=dev --json",
    },
    {
      name: "Audit npm dependencies (full)",
      lines: ["--ecosystem npm", "--scope full"],
      report: "npm-full",
      command: "npm audit --json",
    },
  ];
  for (const spec of steps) {
    const step = stepContaining(job, `name: ${spec.name}`);
    assert.ok(step, `audit job must include step ${spec.name}`);
    assert.match(step, auditDirEnv);
    assert.match(step, /if:\s*\$\{\{\s*!cancelled\(\)\s*\}\}/);
    const runLine =
      step
        .split("\n")
        .map((line) => line.trim())
        .find((line) => line.startsWith("run:")) ?? "";
    assert.ok(runLine.includes("node scripts/check-advisories.mjs"));
    for (const option of spec.lines) {
      assert.ok(runLine.includes(option), `${spec.name} must include ${option}`);
    }
    assert.ok(runLine.includes(`--report "$AUDIT_DIR/${spec.report}.json"`));
    assert.ok(runLine.includes(`--stderr "$AUDIT_DIR/${spec.report}.stderr"`));
    assert.ok(runLine.includes(`--status "$AUDIT_DIR/${spec.report}.status.json"`));
    assert.ok(runLine.includes("--exceptions ci/advisory-exceptions.json"));
    assert.ok(
      runLine.endsWith(`-- ${spec.command}`),
      `${spec.name} must run ${spec.command} through the captured filter`,
    );
  }
  assert.equal(
    job.split("node scripts/check-advisories.mjs").length - 1,
    3,
    "audit job must route all three audits through the filter",
  );
  const installIndex = job.indexOf("cargo install --locked cargo-audit --version 0.23.0");
  for (const spec of steps) {
    assert.ok(
      installIndex < job.indexOf(`name: ${spec.name}`),
      "the pinned cargo-audit install must precede every audit step",
    );
  }
});

test("dependency audit policy documentation covers the job, pin, outcomes, exceptions, and local commands", () => {
  assert.match(developmentDocs, /^## Dependency audit policy$/m);
  const normalizedDocs = developmentDocs.replace(/[*`]/g, "").replace(/\s+/g, " ");
  for (const topic of [
    "ci/advisory-exceptions.json",
    "cargo-audit",
    "0.23.0",
    "cargo audit --json",
    "npm audit --omit=dev --json",
    "npm audit --json",
    "node scripts/check-advisories.mjs",
    "runner.temp",
    "clean",
    "advisories",
    "tool-failure",
    "invalid-report",
    "expired",
    "owner",
    "renew",
    "read-only",
    "Ubuntu 24.04",
    "RUSTSEC",
    "GHSA",
  ]) {
    assert.ok(
      normalizedDocs.toLowerCase().includes(topic.toLowerCase()),
      `dependency audit docs must cover ${topic}`,
    );
  }
  assert.match(normalizedDocs, /pinned/i);
  assert.match(normalizedDocs, /upgrade/i);
  assert.match(normalizedDocs, /fails? closed/i);
  assert.match(normalizedDocs, /local reproduction/i);
  assert.match(normalizedDocs, /--today/);
  assert.match(normalizedDocs, /--captured/);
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
