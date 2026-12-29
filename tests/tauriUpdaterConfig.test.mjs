import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const config = JSON.parse(
  await readFile(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
);
const capability = JSON.parse(
  await readFile(new URL("../src-tauri/capabilities/default.json", import.meta.url), "utf8"),
);

const updater = config.plugins?.updater ?? {};
const permissions = capability.permissions ?? [];

function permissionEntry(identifier) {
  return permissions.find(
    (entry) => entry === identifier || (entry && entry.identifier === identifier),
  );
}

test("bundle produces updater artifacts", () => {
  assert.equal(config.bundle?.createUpdaterArtifacts, true);
});

test("updater points at the repository's latest.json with a committed public key", () => {
  assert.ok(
    Array.isArray(updater.endpoints) &&
      updater.endpoints.includes(
        "https://github.com/naylin-dev/AthanScribe/releases/latest/download/latest.json",
      ),
    "endpoint must be the repository latest.json",
  );
  assert.equal(updater.endpoints.length, 1);
  assert.equal(typeof updater.pubkey, "string");
  assert.ok(updater.pubkey.trim().length > 0, "updater public key must be present");
  const decoded = Buffer.from(updater.pubkey.trim(), "base64").toString("utf8");
  assert.ok(
    decoded.includes("minisign public key"),
    "updater public key must be the minisign public key block from the Tauri signer",
  );
});

test("windows installs passively", () => {
  assert.equal(updater.windows?.installMode, "passive");
});

test("capabilities grant updater, relaunch and a scoped release-page opener", () => {
  assert.ok(permissionEntry("updater:default"), "updater:default must be granted");
  assert.ok(permissionEntry("process:allow-restart"), "process:allow-restart must be granted");

  const opener = permissionEntry("opener:allow-open-url");
  assert.ok(opener && typeof opener === "object", "opener:allow-open-url must carry a scope");
  const urls = opener.allow.map((entry) => entry.url);
  assert.ok(
    urls.includes("https://github.com/naylin-dev/AthanScribe/releases"),
    "the releases page itself must be openable when no version is known",
  );
  assert.ok(
    urls.includes("https://github.com/naylin-dev/AthanScribe/releases/**"),
    "tagged release pages must be openable",
  );
  assert.ok(
    urls.every((url) => url.startsWith("https://github.com/naylin-dev/AthanScribe/releases")),
    "opener scope must stay limited to the repository releases pages",
  );
});
