import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const read = (path) => readFile(new URL(`../${path}`, import.meta.url), "utf8");

const releaseWorkflow = await read(".github/workflows/release.yml");
const ciWorkflow = await read(".github/workflows/ci.yml");
const developmentDocs = await read("docs/development.md");
const tauriManifest = await read("src-tauri/Cargo.toml");
const coreManifest = await read("crates/athanscribe-core/Cargo.toml");

/** Extract the indented block for a top-level YAML job. */
function jobBlock(workflow, jobId) {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line === `  ${jobId}:`);
  if (start === -1) return "";
  const block = [lines[start]];
  for (let index = start + 1; index < lines.length; index += 1) {
    const line = lines[index];
    if (line.trim() && !line.startsWith("    ")) break;
    block.push(line);
  }
  return block.join("\n");
}

function stepBlock(workflow, stepName) {
  const lines = workflow.split("\n");
  const start = lines.findIndex((line) => line.trim() === `- name: ${stepName}`);
  if (start === -1) return "";
  const indent = lines[start].search(/\S/);
  const block = [lines[start]];
  for (let index = start + 1; index < lines.length; index += 1) {
    const line = lines[index];
    if (line.trim() && line.search(/\S/) <= indent) break;
    block.push(line);
  }
  return block.join("\n");
}

test("release workflow fails fast when updater signing secrets are missing", () => {
  const guard = jobBlock(releaseWorkflow, "check-signing-secrets");
  assert.ok(guard, "a preflight job must verify signing secrets");
  assert.match(guard, /secrets\.TAURI_SIGNING_PRIVATE_KEY\b/);
  assert.match(guard, /secrets\.TAURI_SIGNING_PRIVATE_KEY_PASSWORD\b/);
  assert.match(guard, /\[ -z "\$TAURI_SIGNING_PRIVATE_KEY" \]/);
  assert.match(guard, /\[ -z "\$TAURI_SIGNING_PRIVATE_KEY_PASSWORD" \]/);
  assert.match(guard, /exit "\$missing"/);
  assert.match(guard, /::error::/);

  const build = jobBlock(releaseWorkflow, "build-and-release");
  assert.match(build, /needs:\s*check-signing-secrets/);
});

test("release workflow signs updater artifacts and keeps releases as drafts", () => {
  const build = jobBlock(releaseWorkflow, "build-and-release");
  const actionStep = stepBlock(build, "Build and attach bundles to a draft GitHub Release");
  assert.ok(actionStep, "the tauri-action step must exist");
  assert.match(actionStep, /uses: tauri-apps\/tauri-action@/);
  assert.match(actionStep, /TAURI_SIGNING_PRIVATE_KEY: \$\{\{ secrets\.TAURI_SIGNING_PRIVATE_KEY \}\}/);
  assert.match(
    actionStep,
    /TAURI_SIGNING_PRIVATE_KEY_PASSWORD: \$\{\{ secrets\.TAURI_SIGNING_PRIVATE_KEY_PASSWORD \}\}/,
  );
  assert.match(actionStep, /releaseDraft: true/);
  assert.match(actionStep, /includeUpdaterJson: true/);
  assert.match(actionStep, /updaterJsonPreferNsis: true/);
  assert.ok(!/releaseDraft:\s*false/.test(build), "releases must stay drafts");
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

test("CI and release workflows use a Rust toolchain of at least 1.94", () => {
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
  }
});

test("manifests declare the 1.94 minimum Rust version", () => {
  for (const manifest of [tauriManifest, coreManifest]) {
    assert.match(manifest, /^rust-version = "1\.94"$/m);
  }
});

test("development docs explain how to release an update", () => {
  const docs = developmentDocs;
  assert.match(docs, /^## Releasing updates$/m);
  for (const topic of [
    "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
    "latest.json",
    "/Applications",
    "AppImage",
    "Draft",
    "plain text",
    "passphrase",
    "back up",
  ]) {
    assert.ok(
      docs.toLowerCase().includes(topic.toLowerCase()),
      `Releasing updates docs must cover ${topic}`,
    );
  }
  assert.match(docs, /first updater-enabled release/i);
});
