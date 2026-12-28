import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/toolPreflight.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const { formatToolNotice } = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("no notice when every required tool is present", () => {
  assert.equal(
    formatToolNotice({ missing: [], message: null, guidance: "brew install ffmpeg" }),
    null,
  );
});

test("notice names the exact missing executable and keeps the backend error", () => {
  const notice = formatToolNotice({
    missing: ["ffprobe"],
    message: "required tool `ffprobe` was not found on PATH; install ffmpeg",
    guidance: "Install both tools with Homebrew: brew install ffmpeg",
  });
  assert.ok(notice);
  assert.equal(notice.title, "Missing audio tool: ffprobe");
  assert.ok(notice.detail.includes("required tool `ffprobe` was not found on PATH"));
  assert.ok(notice.detail.includes("brew install ffmpeg"));
});

test("notice lists both missing tools and tolerates empty guidance", () => {
  const notice = formatToolNotice({
    missing: ["ffprobe", "ffmpeg"],
    message: "required tool `ffprobe` was not found on PATH; required tool `ffmpeg` was not found on PATH",
    guidance: "   ",
  });
  assert.ok(notice);
  assert.equal(notice.title, "Missing audio tools: ffprobe, ffmpeg");
  assert.equal(
    notice.detail,
    "required tool `ffprobe` was not found on PATH; required tool `ffmpeg` was not found on PATH",
  );
});
