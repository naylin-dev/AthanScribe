import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

// Compile this dependency-free TS helper with the project's existing compiler,
// so the test also runs on the Node 20 minimum without another test dependency.
const source = await readFile(new URL("../src/exportPath.ts", import.meta.url), "utf8");
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2020 },
});
assert.ok(
  !ts.createSourceFile("exportPath.js", outputText, ts.ScriptTarget.ES2020, true, ts.ScriptKind.JS)
    .statements.some((statement) => ts.isImportDeclaration(statement) || ts.isExportDeclaration(statement) && statement.moduleSpecifier),
  "exportPath.ts must stay free of runtime imports for the data URL test",
);
const { hasExportFilename, normalizeExportPath } = await import(`data:text/javascript;base64,${Buffer.from(outputText).toString("base64")}`);

const cases = [
  ["known suffix", "foo.srt", "docx", "foo.docx"],
  ["unknown suffix", "foo.bar", "docx", "foo.bar.docx"],
  ["dotted directory", "folder.v1/foo.srt", "docx", "folder.v1/foo.docx"],
  ["known-looking directory", "folder.srt/foo", "txt", "folder.srt/foo.txt"],
  ["Windows path", "C:\\folder.v1\\foo.JSON", "srt", "C:\\folder.v1\\foo.srt"],
  ["multiple dots", "foo.bar.txt", "json", "foo.bar.json"],
  ["matching format", "foo.txt", "txt", "foo.txt"],
  ["matching uppercase format", "foo.DOCX", "docx", "foo.DOCX"],
  ["no suffix", "foo", "json", "foo.json"],
  ["dotfile basename", ".srt", "docx", ".srt.docx"],
  ["trailing dot", "foo.", "docx", "foo.docx"],
  ["multiple trailing dots", "foo...", "docx", "foo.docx"],
  ["empty path", "", "srt", ""],
  ["directory-only path", "/dir/", "srt", "/dir/"],
  ["Windows directory-only path", "C:\\dir\\", "srt", "C:\\dir\\"],
  ["leading space in basename", "/folder/ foo.srt", "docx", "/folder/ foo.docx"],
];

for (const [name, path, format, expected] of cases) {
  test(name, () => assert.equal(normalizeExportPath(path, format), expected));
}

test("require an actual destination basename", () => {
  for (const path of ["", "/dir/", "C:\\dir\\", "/dir/.", "/dir/.."]) {
    assert.equal(hasExportFilename(path), false, path);
  }
  assert.equal(hasExportFilename("/dir/.srt"), true);
});
