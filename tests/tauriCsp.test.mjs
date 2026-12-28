import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const raw = await readFile(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8");
const config = JSON.parse(raw);
const security = config.app?.security ?? {};

function directives(policy) {
  const parsed = {};
  for (const part of (policy ?? "").split(";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const [name, ...sources] = trimmed.split(/\s+/);
    parsed[name] = sources;
  }
  return parsed;
}

const production = directives(security.csp);
const development = directives(security.devCsp);

test("production CSP is set and restrictive", () => {
  assert.equal(typeof security.csp, "string");
  assert.deepEqual(production["default-src"], ["'self'"]);
  assert.deepEqual(production["script-src"], ["'self'"]);
  assert.ok(!security.csp.includes("unsafe-eval"), "no unsafe-eval in production CSP");
  assert.deepEqual(production["style-src"], ["'self'", "'unsafe-inline'"], "inline style is the progress bar width only");
  assert.deepEqual(production["font-src"], ["'self'"]);
  assert.deepEqual(production["img-src"], ["'self'"]);
  assert.deepEqual(production["connect-src"], ["ipc:", "http://ipc.localhost"]);
  assert.deepEqual(production["object-src"], ["'none'"]);
  assert.deepEqual(production["base-uri"], ["'self'"]);
});

test("production CSP allows no remote origins", () => {
  const origins = (security.csp.match(/https?:\/\/[^\s;]+/g) ?? []).filter(
    (origin) => origin !== "http://ipc.localhost",
  );
  assert.deepEqual(origins, []);
});

test("development CSP allows the Vite dev server and its HMR socket", () => {
  assert.ok(development["script-src"].includes("'unsafe-inline'"), "React refresh preamble is inline in dev");
  assert.ok(development["connect-src"].includes("ipc:"));
  assert.ok(development["connect-src"].includes("ws://localhost:1420"));
});
