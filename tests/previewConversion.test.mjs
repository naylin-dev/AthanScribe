import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/previewConversion.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const { basePreviewText, convertPreviewMap, mapConvertedTexts, previewConversionKey } =
  await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);

const segments = [
  { id: 1, raw_text: "မင်္ဂလာပါ", edited_text: null, speaker: "SPEAKER_1" },
  { id: 2, raw_text: "ကျွန်တော်", edited_text: "ကျွန်တော်ခင်ဗျာ", speaker: null },
];

test("base preview text prefers the edit unless raw output is requested", () => {
  assert.equal(basePreviewText(segments[1], false), "ကျွန်တော်ခင်ဗျာ");
  assert.equal(basePreviewText(segments[1], true), "ကျွန်တော်");
});

test("speaker-only changes keep the conversion key identical", () => {
  const before = previewConversionKey(segments, false);
  const withNewSpeaker = segments.map((segment) => ({ ...segment, speaker: "SPEAKER_2" }));
  assert.equal(previewConversionKey(withNewSpeaker, false), before);
});

test("text, raw mode or segment list changes produce a new key", () => {
  const before = previewConversionKey(segments, false);
  const edited = segments.map((segment, index) =>
    index === 0 ? { ...segment, edited_text: "ပြင်ဆင်" } : segment,
  );
  assert.notEqual(previewConversionKey(edited, false), before);
  assert.notEqual(previewConversionKey(segments, true), before);
  assert.notEqual(previewConversionKey(segments.slice(0, 1), false), before);
});

test("bulk results map back by segment id and mismatches fall back", () => {
  const ids = segments.map((segment) => segment.id);
  assert.deepEqual(mapConvertedTexts(ids, ["A", "B"]), { 1: "A", 2: "B" });
  assert.deepEqual(mapConvertedTexts(ids, ["A"]), {});
});

test("conversion keys cannot collide on control characters in text", () => {
  const twoSegments = [
    { id: 1, raw_text: "x", edited_text: null },
    { id: 2, raw_text: "y", edited_text: null },
  ];
  const oneSegment = [{ id: 1, raw_text: "x\u00002\u0001y", edited_text: null }];
  assert.notEqual(
    previewConversionKey(twoSegments, false),
    previewConversionKey(oneSegment, false),
  );
});

test("convertPreviewMap makes one ordered call and maps results by id", async () => {
  const calls = [];
  const map = await convertPreviewMap(
    [7, 9],
    ["first", "second"],
    async (texts) => {
      calls.push(texts);
      return texts.map((text) => `zawgyi:${text}`);
    },
  );
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0], ["first", "second"]);
  assert.deepEqual(map, { 7: "zawgyi:first", 9: "zawgyi:second" });
});

test("convertPreviewMap falls back to an empty map when conversion fails", async () => {
  const rejected = await convertPreviewMap([1], ["text"], async () => {
    throw new Error("backend unavailable");
  });
  assert.deepEqual(rejected, {});

  const mismatched = await convertPreviewMap([1, 2], ["a", "b"], async () => ["only-one"]);
  assert.deepEqual(mismatched, {});
});
