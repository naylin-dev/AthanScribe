import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/appUpdates.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const {
  canCheckForUpdates,
  formatVersion,
  initialUpdateState,
  releaseNotesText,
  releasePageUrl,
  shouldRunLaunchCheck,
  statusCopy,
  updateBadge,
} = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);

const baseState = {
  phase: "idle",
  currentVersion: "1.4.2",
  availableVersion: null,
  notes: null,
  error: null,
};

test("initial state is unchecked and keeps the current version", () => {
  const state = initialUpdateState("1.4.2");
  assert.equal(state.phase, "idle");
  assert.equal(state.currentVersion, "1.4.2");
  assert.equal(state.availableVersion, null);
  assert.equal(state.notes, null);
  assert.equal(state.error, null);
  assert.equal(initialUpdateState(null).currentVersion, null);
});

test("version labels keep a single leading v", () => {
  assert.equal(formatVersion("1.4.2"), "v1.4.2");
  assert.equal(formatVersion("v1.5.0"), "v1.5.0");
  assert.equal(formatVersion(" 1.5.0 "), "v1.5.0");
  assert.equal(formatVersion(""), "");
  assert.equal(formatVersion(null), "");
});

test("badge only shows for an available update", () => {
  assert.deepEqual(updateBadge(baseState), { visible: false, label: "" });
  assert.deepEqual(updateBadge({ ...baseState, phase: "checking" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge({ ...baseState, phase: "up_to_date" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(updateBadge({ ...baseState, phase: "error" }), {
    visible: false,
    label: "",
  });
  assert.deepEqual(
    updateBadge({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    { visible: true, label: "Update available" },
  );
});

test("release page targets the tagged release when a version is known", () => {
  assert.equal(
    releasePageUrl("1.5.0"),
    "https://github.com/naylin-dev/AthanScribe/releases/tag/v1.5.0",
  );
  assert.equal(
    releasePageUrl("v1.5.0"),
    "https://github.com/naylin-dev/AthanScribe/releases/tag/v1.5.0",
  );
  assert.equal(
    releasePageUrl(null),
    "https://github.com/naylin-dev/AthanScribe/releases",
  );
  assert.equal(
    releasePageUrl(""),
    "https://github.com/naylin-dev/AthanScribe/releases",
  );
  assert.equal(
    releasePageUrl("   "),
    "https://github.com/naylin-dev/AthanScribe/releases",
  );
});

test("launch check is skipped in development builds", () => {
  assert.equal(shouldRunLaunchCheck(true), false);
  assert.equal(shouldRunLaunchCheck(false), true);
});

test("checking is blocked only while a check is in flight", () => {
  assert.equal(canCheckForUpdates(baseState), true);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "checking" }), false);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "up_to_date" }), true);
  assert.equal(canCheckForUpdates({ ...baseState, phase: "error" }), true);
  assert.equal(
    canCheckForUpdates({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    true,
  );
});

test("status copy describes each phase in plain language", () => {
  assert.deepEqual(statusCopy(baseState), {
    title: "Updates have not been checked yet",
    detail: "Check whether a newer version of AthanScribe is available. Nothing is downloaded automatically.",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "checking" }), {
    title: "Checking for updates…",
    detail: "You can close this dialog while the check finishes.",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "up_to_date" }), {
    title: "You’re up to date",
    detail: "AthanScribe v1.4.2 is the newest version available.",
  });
  assert.deepEqual(statusCopy({ ...baseState, currentVersion: null, phase: "up_to_date" }), {
    title: "You’re up to date",
    detail: "AthanScribe is on the newest version available.",
  });
  assert.deepEqual(
    statusCopy({ ...baseState, phase: "available", availableVersion: "1.5.0" }),
    {
      title: "Version 1.5.0 is available",
      detail: "A newer release of AthanScribe is ready to download.",
    },
  );
  assert.deepEqual(statusCopy({ ...baseState, phase: "error", error: "network unreachable" }), {
    title: "Update check failed",
    detail: "network unreachable",
  });
  assert.deepEqual(statusCopy({ ...baseState, phase: "error" }), {
    title: "Update check failed",
    detail: "Could not check for updates. Try again or download the release manually from the release page.",
  });
});

test("release notes fall back when a release has none", () => {
  assert.equal(releaseNotesText("  Faster decoding\n- Fixes  "), "Faster decoding\n- Fixes");
  assert.equal(releaseNotesText(""), "No release notes were provided for this release.");
  assert.equal(releaseNotesText(null), "No release notes were provided for this release.");
});
