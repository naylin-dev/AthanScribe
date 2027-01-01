import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import path from "node:path";
import process from "node:process";

const testsDir = path.resolve("tests");
const files = readdirSync(testsDir)
  .filter((name) => name.endsWith(".test.mjs"))
  .sort()
  .map((name) => path.join(testsDir, name));

if (files.length === 0) {
  console.error("No Node test files found under tests/");
  process.exitCode = 1;
} else {
  const result = spawnSync(process.execPath, ["--test", ...files], {
    stdio: "inherit",
    env: process.env,
  });
  process.exitCode = typeof result.status === "number" ? result.status : 1;
}
