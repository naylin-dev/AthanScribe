import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

const NODE_TEST_FILE = /\.test\.(?:[cm]?js)$/;

export function discoverNodeTestFiles(directory) {
  return readdirSync(directory)
    .filter((name) => NODE_TEST_FILE.test(name))
    .sort()
    .map((name) => path.join(directory, name));
}

export function runNodeTests(directory = path.resolve("tests")) {
  const files = discoverNodeTestFiles(directory);
  if (files.length === 0) {
    console.error(`No Node test files found under ${directory}`);
    return 1;
  }

  const result = spawnSync(process.execPath, ["--test", ...files], {
    stdio: "inherit",
    env: process.env,
  });
  return typeof result.status === "number" ? result.status : 1;
}

const invokedPath = process.argv[1];
const isMain =
  invokedPath !== undefined &&
  import.meta.url === pathToFileURL(path.resolve(invokedPath)).href;

if (isMain) {
  process.exitCode = runNodeTests();
}
