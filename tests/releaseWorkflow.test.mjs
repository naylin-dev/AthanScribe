import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import test from "node:test";

const read = async (path) =>
  (await readFile(new URL(`../${path}`, import.meta.url), "utf8")).replace(/\r\n/g, "\n");

const releaseWorkflow = await read(".github/workflows/release.yml");
const ciWorkflow = await read(".github/workflows/ci.yml");
const rustVersionAction = await read(".github/actions/verify-rust-version/action.yml");
const developmentDocs = await read("docs/development.md");
const tauriManifest = await read("src-tauri/Cargo.toml");
const coreManifest = await read("crates/athanscribe-core/Cargo.toml");

/** Extract the indented block that starts at `lines[start]`. */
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

/** Extract the top-level job with this id. */
function jobBlock(workflow, jobId) {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line === `  ${jobId}:`);
  return start === -1 ? "" : blockAt(lines, start);
}

/** Extract the step containing a given line, regardless of its step name. */
function stepContaining(workflow, needle) {
  const lines = workflow.split("\n");
  const hit = lines.findIndex((line) => line.includes(needle));
  if (hit === -1) return "";
  let start = hit;
  while (start >= 0 && !lines[start].trim().startsWith("- ")) {
    start -= 1;
  }
  return start < 0 ? "" : blockAt(lines, start);
}

/** Extract the `run: |` shell script of a workflow step. */
function runScriptOf(step) {
  const lines = step.split("\n");
  const start = lines.findIndex((line) => line.trim() === "run: |");
  if (start === -1) return "";
  const scriptLines = lines.slice(start + 1);
  const indents = scriptLines.filter((line) => line.trim()).map((line) => line.search(/\S/));
  if (indents.length === 0) return "";
  const indent = Math.min(...indents);
  return scriptLines.map((line) => (line.trim() ? line.slice(indent) : "")).join("\n");
}

const targetPreflightScript = runScriptOf(
  stepContaining(releaseWorkflow, "Verify release target commit"),
);
assert.ok(targetPreflightScript.includes("draft_json"), "preflight script must be extractable");

const STUB_GH = `#!/usr/bin/env node
const args = process.argv.slice(2);
const apiIndex = args.indexOf("api");
if (apiIndex === -1) {
  process.stderr.write("unsupported gh invocation\\n");
  process.exit(2);
}
const rest = args.slice(apiIndex + 1);
const url = rest[0] ?? "";
const jqExpr = rest.includes("--jq") ? rest[rest.indexOf("--jq") + 1] : null;
const fail = (message, code = 1) => {
  process.stderr.write(message + "\\n");
  process.exit(code);
};
const releaseRaw = process.env.STUB_RELEASE ?? "";
if (url.includes("/releases?") || url.includes("/releases/tags/")) {
  if (process.env.STUB_FAIL_LIST === "1") fail("gh: server error (HTTP 500)");
  if (!releaseRaw) {
    if (url.includes("/releases/tags/")) fail("gh: Not Found (HTTP 404)");
    process.stdout.write("[]\\n");
    process.exit(0);
  }
  const release = JSON.parse(releaseRaw);
  process.stdout.write(JSON.stringify(url.includes("/releases?") ? [release] : release) + "\\n");
  process.exit(0);
}
if (url.includes("/git/ref/tags/")) {
  if (!process.env.STUB_TAG_REF) fail("missing STUB_TAG_REF fixture");
  process.stdout.write(process.env.STUB_TAG_REF + "\\n");
  process.exit(0);
}
if (url.includes("/git/tags/")) {
  if (!process.env.STUB_ANNOTATED_TAG) fail("missing STUB_ANNOTATED_TAG fixture");
  process.stdout.write(process.env.STUB_ANNOTATED_TAG + "\\n");
  process.exit(0);
}
if (url.includes("/commits/")) {
  const sha = process.env.STUB_COMMIT_SHA ?? "";
  if (jqExpr === ".sha") {
    process.stdout.write(sha + "\\n");
  } else {
    process.stdout.write(JSON.stringify({ sha }) + "\\n");
  }
  process.exit(0);
}
fail("unexpected gh api url: " + url);
`;

async function runPreflight(envOverrides = {}) {
  const root = await mkdtemp(join(tmpdir(), "athanscribe-release-preflight-"));
  const binDir = join(root, "bin");
  const runnerTemp = join(root, "runner-temp");
  await mkdir(binDir);
  await mkdir(runnerTemp);
  const stubPath = join(binDir, "gh");
  const scriptPath = join(root, "preflight.sh");
  await writeFile(stubPath, STUB_GH);
  await writeFile(scriptPath, targetPreflightScript);
  await chmod(stubPath, 0o755);
  const env = {
    ...process.env,
    PATH: `${binDir}${delimiter}${process.env.PATH ?? ""}`,
    GH_TOKEN: "stub-token",
    GITHUB_REPOSITORY: "naylin-dev/AthanScribe",
    GITHUB_SHA: "1111111111111111111111111111111111111111",
    GITHUB_EVENT_NAME: "workflow_dispatch",
    RELEASE_TAG: "v1.2.3",
    RELEASE_NOTES: "Release notes",
    RUNNER_TEMP: runnerTemp,
    STUB_RELEASE: "",
    STUB_TAG_REF: "",
    STUB_ANNOTATED_TAG: "",
    STUB_COMMIT_SHA: "",
    STUB_FAIL_LIST: "",
    ...envOverrides,
  };
  try {
    const result = spawnSync("bash", ["preflight.sh"], {
      env,
      cwd: root,
      encoding: "utf8",
    });
    const stdout = result.stdout ?? "";
    const stderr = result.output ?? "";
    return { status: result.status, output: stdout + stderr };
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test("release workflow fails fast when updater signing secrets are missing", () => {
  const guard = jobBlock(releaseWorkflow, "check-signing-secrets");
  assert.ok(guard, "a preflight job must verify signing secrets");
  assert.match(guard, /secrets\.TAURI_SIGNING_PRIVATE_KEY\b/);
  assert.match(guard, /secrets\.TAURI_SIGNING_PRIVATE_KEY_PASSWORD\b/);
  assert.match(guard, /-z\s+"?\$TAURI_SIGNING_PRIVATE_KEY"?/);
  assert.match(guard, /-z\s+"?\$TAURI_SIGNING_PRIVATE_KEY_PASSWORD"?/);
  assert.equal(
    guard.match(/missing=1/g)?.length ?? 0,
    2,
    "each missing secret must mark the check as failed",
  );
  assert.match(guard, /::error::/);
  assert.match(guard, /exit/);

  const build = jobBlock(releaseWorkflow, "build-and-release");
  assert.match(build, /needs:\s*\[check-signing-secrets,\s*check-release-target\]/);
});

test("release workflow verifies the release target commit before uploading artifacts", () => {
  const job = jobBlock(releaseWorkflow, "check-release-target");
  assert.ok(job, "a check-release-target preflight job must exist");
  assert.match(job, /needs:\s*check-signing-secrets/);
  assert.match(job, /runs-on:\s*ubuntu-24\.04/);
  assert.match(job, /permissions:\s*\n\s*contents:\s*write/);
  assert.match(job, /GH_TOKEN:\s*\$\{\{\s*secrets\.GITHUB_TOKEN\s*\}\}/);
  assert.match(
    job,
    /RELEASE_TAG:\s*\$\{\{\s*github\.event_name == 'workflow_dispatch' && inputs\.tag \|\| github\.ref_name\s*\}\}/,
  );
  assert.match(
    job,
    /gh api "repos\/\$\{GITHUB_REPOSITORY\}\/releases\?per_page=100" --paginate/,
  );
  assert.match(job, /map\(select\(\.tag_name == env\.RELEASE_TAG\)\)/);
  assert.ok(!job.includes("HTTP 404"), "absent releases must be found via the list, not a 404");
  assert.ok(!job.includes("/releases/tags/"), "draft lookup must not use the tag endpoint");
  assert.match(job, /gh api "repos\/\$\{GITHUB_REPOSITORY\}\/git\/ref\/tags\/\$\{RELEASE_TAG\}"/);
  assert.match(job, /RUNNER_TEMP\/release-draft\.json/);
  assert.match(job, /\.draft/);
  assert.match(job, /\.target_commitish/);
  assert.match(job, /GITHUB_SHA/);
  assert.match(job, /::error::/);
  assert.match(job, /exit\s+1/);
  assert.match(job, /before its artifacts are replaced/);

  const build = jobBlock(releaseWorkflow, "build-and-release");
  assert.match(build, /needs:\s*\[check-signing-secrets,\s*check-release-target\]/);
  assert.ok(
    releaseWorkflow.indexOf("check-release-target:") <
      releaseWorkflow.indexOf("tauri-apps/tauri-action@v0"),
    "the release target check must run before tauri-action uploads artifacts",
  );
});

test("release workflow keeps draft notes consistent with updater manifest notes", () => {
  assert.match(releaseWorkflow, /^env:\n  RELEASE_NOTES:/m);
  const build = jobBlock(releaseWorkflow, "build-and-release");
  assert.ok(
    !/^\s+RELEASE_NOTES:/m.test(build),
    "RELEASE_NOTES must be shared at workflow level rather than the build job",
  );
  assert.match(build, /releaseBody:\s*\$\{\{\s*env\.RELEASE_NOTES\s*\}\}/);

  const job = jobBlock(releaseWorkflow, "check-release-target");
  assert.match(job, /\.body/);
  assert.match(job, /RELEASE_NOTES/);
  assert.match(job, /gsub\(/);
  assert.match(job, /notes input/);
  assert.match(job, /edit the draft body/);
  assert.match(job, /::error::/);
  assert.match(job, /exit\s+1/);

  const docsFlat = developmentDocs.replace(/\s+/g, " ");
  assert.ok(
    docsFlat.includes("only sets the draft release body when the draft is first created"),
    "release docs must explain that notes only applies when the draft is created",
  );
  assert.ok(
    docsFlat.includes("must match that draft's body"),
    "release docs must require matching notes on reruns",
  );
  assert.ok(
    docsFlat.includes("editing the GitHub draft alone does not change the manifest"),
    "release docs must keep the draft-edit warning",
  );
});

test("release workflow signs updater artifacts and keeps releases as drafts", () => {
  const build = jobBlock(releaseWorkflow, "build-and-release");
  const actionStep = stepContaining(build, "uses: tauri-apps/tauri-action@");
  assert.ok(actionStep, "the tauri-action step must exist");
  assert.match(
    actionStep,
    /TAURI_SIGNING_PRIVATE_KEY:\s*\$\{\{\s*secrets\.TAURI_SIGNING_PRIVATE_KEY\s*\}\}/,
  );
  assert.match(
    actionStep,
    /TAURI_SIGNING_PRIVATE_KEY_PASSWORD:\s*\$\{\{\s*secrets\.TAURI_SIGNING_PRIVATE_KEY_PASSWORD\s*\}\}/,
  );
  assert.match(actionStep, /releaseDraft:\s*true/);
  assert.match(actionStep, /includeUpdaterJson:\s*true/);
  assert.match(actionStep, /updaterJsonPreferNsis:\s*true/);
});

test("release workflow keeps its existing browser build targets", () => {
  const build = jobBlock(releaseWorkflow, "build-and-release");
  assert.match(releaseWorkflow, /workflow_dispatch:/);
  assert.match(releaseWorkflow, /tags:\s*\n\s*- "v\*"/);
  assert.match(releaseWorkflow, /contents: write/);
  assert.match(build, /platform: macos-latest/);
  assert.match(build, /args: --target aarch64-apple-darwin/);
  assert.match(build, /platform: windows-latest/);
  assert.match(build, /platform: ubuntu-24\.04/);
  assert.match(build, /tagName: /);
  assert.match(build, /releaseName: /);
  assert.match(build, /args: \$\{\{ matrix\.args \}\}/);
});

test("CI and release workflows verify a Rust toolchain of at least 1.94", () => {
  for (const [name, workflow] of [
    ["ci.yml", ciWorkflow],
    ["release.yml", releaseWorkflow],
  ]) {
    const refs = [...workflow.matchAll(/uses: dtolnay\/rust-toolchain@(\S+)/g)].map(
      (match) => match[1],
    );
    assert.ok(refs.length > 0, `${name} must install a Rust toolchain`);
    for (const ref of refs) {
      assert.ok(
        ref === "stable" || /^1\.(9[4-9]|[1-9][0-9]{2})/.test(ref) || ref === "master",
        `${name} uses Rust toolchain ${ref}, which may be older than 1.94`,
      );
    }
    if (refs.includes("master")) {
      assert.match(workflow, /toolchain: "?1\.(9[4-9]|[1-9][0-9]{2})/);
    }
    assert.match(
      workflow,
      /uses: \.\/\.github\/actions\/verify-rust-version/,
      `${name} must run the shared Rust version check`,
    );
    assert.ok(
      !workflow.includes("rustc --version"),
      `${name} must not duplicate the Rust version check inline`,
    );
  }
  assert.match(rustVersionAction, /using: composite/);
  const versionCheck = stepContaining(rustVersionAction, "rustc --version");
  assert.ok(versionCheck, "the shared Rust version action must assert the installed version");
  assert.match(versionCheck, /-lt 94/);
  assert.match(versionCheck, /::error::/);
  assert.match(versionCheck, /exit\s+1/);
});

test("manifests declare the 1.94 minimum Rust version", () => {
  for (const manifest of [tauriManifest, coreManifest]) {
    assert.match(manifest, /^rust-version = "1\.94"$/m);
  }
});

test("development docs explain how to release an update", () => {
  assert.match(developmentDocs, /^## Releasing updates$/m);
  for (const topic of [
    "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
    "latest.json",
    "/Applications",
    "AppImage",
    "plain text",
    "passphrase",
    "back up",
    "first updater-enabled release",
  ]) {
    assert.ok(
      developmentDocs.toLowerCase().includes(topic.toLowerCase()),
      `Releasing updates docs must cover ${topic}`,
    );
  }
});

const REPO_SHA = "1111111111111111111111111111111111111111";
const OTHER_SHA = "2222222222222222222222222222222222222222";
const TAG_OBJECT_SHA = "3333333333333333333333333333333333333333";

function draftFixture(overrides = {}) {
  return JSON.stringify({
    tag_name: "v1.2.3",
    draft: true,
    target_commitish: "main",
    body: "  Release notes  ",
    ...overrides,
  });
}

test("release preflight passes when no draft exists for the tag", async () => {
  const result = await runPreflight();
  assert.equal(result.status, 0, result.output);
});

test("release preflight passes for a matching draft and notes", async () => {
  const result = await runPreflight({
    STUB_RELEASE: draftFixture(),
    STUB_COMMIT_SHA: REPO_SHA,
  });
  assert.equal(result.status, 0, result.output);
});

test("release preflight fails when the existing draft targets another commit", async () => {
  const result = await runPreflight({
    STUB_RELEASE: draftFixture(),
    STUB_COMMIT_SHA: OTHER_SHA,
  });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /::error::Existing draft for v1\.2\.3 targets main \(2222/);
  assert.match(result.output, /must target the checked-out commit before its artifacts are replaced/);
});

test("release preflight fails when the draft body differs from RELEASE_NOTES", async () => {
  const result = await runPreflight({
    STUB_RELEASE: draftFixture({ body: "Old notes" }),
    STUB_COMMIT_SHA: REPO_SHA,
    RELEASE_NOTES: "Release notes",
  });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /::error::Existing draft for v1\.2\.3 has different release notes/);
  assert.match(result.output, /notes input/);
});

test("release preflight fails when the tag release is already published", async () => {
  const result = await runPreflight({
    STUB_RELEASE: draftFixture({ draft: false }),
    STUB_COMMIT_SHA: REPO_SHA,
  });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /::error::Release v1\.2\.3 is already published/);
});

test("release preflight fails clearly when listing releases fails", async () => {
  const result = await runPreflight({ STUB_FAIL_LIST: "1" });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /::error::Could not list releases/);
});

test("release preflight passes for a lightweight push tag at GITHUB_SHA", async () => {
  const result = await runPreflight({
    GITHUB_EVENT_NAME: "push",
    STUB_TAG_REF: JSON.stringify({ object: { type: "commit", sha: REPO_SHA } }),
  });
  assert.equal(result.status, 0, result.output);
});

test("release preflight passes for an annotated push tag at GITHUB_SHA", async () => {
  const result = await runPreflight({
    GITHUB_EVENT_NAME: "push",
    STUB_TAG_REF: JSON.stringify({ object: { type: "tag", sha: TAG_OBJECT_SHA } }),
    STUB_ANNOTATED_TAG: JSON.stringify({ object: { type: "commit", sha: REPO_SHA } }),
  });
  assert.equal(result.status, 0, result.output);
});

test("release preflight fails when the pushed tag points elsewhere", async () => {
  const result = await runPreflight({
    GITHUB_EVENT_NAME: "push",
    STUB_TAG_REF: JSON.stringify({ object: { type: "commit", sha: OTHER_SHA } }),
  });
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /::error::Tag v1\.2\.3 resolves to 2222/);
  assert.match(result.output, /not the pushed commit 1111/);
});
