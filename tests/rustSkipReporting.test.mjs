import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const SOURCE_ROOT = fileURLToPath(new URL("../crates/athanscribe-core/src/", import.meta.url));
const SKIP_MACRO_CALL =
  /(?<!\$)crate::(?:skip_test_if_missing_tools|skip_test_if_missing_tool|record_optional_test_skip|skip_optional_test)!/;
const LEGACY_SKIP_PRINT = /eprintln!\("skipping/;

async function listRustFiles(directory) {
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const fullPath = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      files.push(...(await listRustFiles(fullPath)));
    } else if (entry.name.endsWith(".rs")) {
      files.push(fullPath);
    }
  }
  return files.sort();
}

test("every skip macro call names its enclosing test function and no legacy skip prints remain", async () => {
  const files = await listRustFiles(SOURCE_ROOT);
  let checked = 0;

  for (const file of files) {
    const text = (await readFile(file, "utf8")).replace(/\r\n/g, "\n");
    const relative = path.relative(SOURCE_ROOT, file);
    assert.ok(
      !LEGACY_SKIP_PRINT.test(text),
      `${relative} still contains an ad-hoc eprintln skip branch`,
    );

    const lines = text.split("\n");
    let enclosingFunction = null;
    for (let index = 0; index < lines.length; index += 1) {
      const line = lines[index];
      const functionMatch = line.match(
        /^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)/,
      );
      if (functionMatch) {
        enclosingFunction = functionMatch[1];
      }
      if (!SKIP_MACRO_CALL.test(line)) {
        continue;
      }

      let snippet = line;
      let cursor = index;
      while (
        !/!\s*\(\s*[A-Za-z_]/.test(snippet) &&
        cursor + 1 < lines.length &&
        cursor - index < 8
      ) {
        cursor += 1;
        snippet += `\n${lines[cursor]}`;
      }
      assert.ok(
        SKIP_MACRO_CALL.test(snippet),
        `${relative}:${index + 1} has a malformed skip macro invocation`,
      );
      const identifierMatch = snippet.match(/!\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)/);
      assert.ok(
        identifierMatch,
        `${relative}:${index + 1} has a malformed skip macro invocation`,
      );
      assert.equal(
        identifierMatch[1],
        enclosingFunction,
        `${relative}:${index + 1} skip macro must name its enclosing function`,
      );
      checked += 1;
    }
  }

  assert.ok(checked >= 33, `expected the migrated skip call sites to be audited, found ${checked}`);
});
