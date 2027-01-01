import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { discoverNodeTestFiles } from "../scripts/run-node-tests.mjs";

test("node test discovery includes supported test extensions and ignores helpers", async () => {
  const dir = await mkdtemp(path.join(tmpdir(), "athanscribe-node-tests-"));
  try {
    await Promise.all([
      writeFile(path.join(dir, "alpha.test.mjs"), ""),
      writeFile(path.join(dir, "beta.test.js"), ""),
      writeFile(path.join(dir, "gamma.test.cjs"), ""),
      writeFile(path.join(dir, "helper.mjs"), ""),
      writeFile(path.join(dir, "types.test.ts"), ""),
    ]);

    assert.deepEqual(
      discoverNodeTestFiles(dir).map((file) => path.basename(file)),
      ["alpha.test.mjs", "beta.test.js", "gamma.test.cjs"],
    );
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
