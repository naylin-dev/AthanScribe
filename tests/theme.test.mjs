import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/theme.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
const {
  THEME_STORAGE_KEY,
  initialTheme,
  nextTheme,
  parseTheme,
  themeToggleLabel,
  themeToggleText,
} = await import(
  `data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`
);

test("stored theme values are validated and fall back to the OS preference", () => {
  assert.equal(THEME_STORAGE_KEY, "athanscribe.theme");
  assert.equal(parseTheme("light"), "light");
  assert.equal(parseTheme("dark"), "dark");
  assert.equal(parseTheme("sepia"), null);
  assert.equal(parseTheme(null), null);
  assert.equal(initialTheme("light", false), "light");
  assert.equal(initialTheme("dark", true), "dark");
  assert.equal(initialTheme(null, true), "light");
  assert.equal(initialTheme("invalid", false), "dark");
});

test("theme toggle alternates and describes its action", () => {
  assert.equal(nextTheme("dark"), "light");
  assert.equal(nextTheme("light"), "dark");
  assert.equal(themeToggleLabel("dark"), "Switch to light theme");
  assert.equal(themeToggleLabel("light"), "Switch to dark theme");
  assert.equal(themeToggleText("dark"), "Light");
  assert.equal(themeToggleText("light"), "Dark");
});
