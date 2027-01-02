# Development

How to set up, run and verify AthanScribe from source. For the rules that keep
changes healthy and the model catalog trustworthy, see
[CONTRIBUTING](../CONTRIBUTING.md).

## Repository layout

- `crates/athanscribe-core`: core library for models, SQLite persistence, audio
  preprocessing (`ffprobe`/`ffmpeg`), Myanmar Unicode/Zawgyi handling, chunk
  merging, pluggable ASR (mock, native ONNX CTC, Python sidecar), model
  catalog/downloader, exporters and the pipeline orchestrator
- `crates/athanscribe-core/sidecar/athanscribe_sidecar.py`: reference Python
  sidecar script bundled into the app data directory on startup
- `crates/athanscribe-cli`: command-line binary (`probe <audio-file>`)
- `src-tauri`: Tauri v2 desktop app (`org.athanscribe.app`) and IPC commands
- `src`: React + TypeScript frontend (Vite)

## Requirements

- Rust 1.94+ (edition 2024; the native ONNX Runtime wrapper requires 1.92 and
  the updater plugin requires 1.94) and Cargo
- Node 20+ (22 recommended) and npm
- Bash and `jq` on `PATH`: required by the extracted release-workflow preflight
  shell tests in `tests/releaseWorkflow.test.mjs` that run during `npm test`.
  Bash ships with macOS and Linux (use Git Bash on Windows); install jq with
  `brew install jq`, your Linux package manager, or from
  jqlang.github.io/jq
- Tauri v2 OS dependencies:
  - macOS: Xcode Command Line Tools
  - Linux: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`,
    `librsvg2-dev`, `patchelf`, `libssl-dev`, `libxdo-dev`, `build-essential`
  - Windows: WebView2 (preinstalled on Windows 10/11) and the MSVC toolchain
- `ffmpeg` and `ffprobe` on `PATH`: required at runtime for audio probing and
  transcoding (see [Runtime requirements](inference.md#runtime-requirements))
- Python 3.10+: required for sidecar tests and the sidecar backends (installed
  by CI on all three operating systems); native ONNX CTC and Qwen3-ASR
  llama.cpp models run without Python

## Development commands

```sh
npm install
npm run tauri dev        # launch the desktop app
npm run build            # build the frontend into dist/
npm test                 # run Node and UI test suites
cargo check --workspace  # type-check all Rust crates
cargo test --workspace   # run core and desktop app tests
cargo run -p athanscribe-cli
node scripts/preflight-ci-tools.mjs # validate required test tools/native libraries
```

See [Frontend testing](testing.md) for the DOM test stack, test commands, and Tauri/layout mock seams.

Before opening a pull request, run the local verification commands in
[CONTRIBUTING](../CONTRIBUTING.md#local-verification).

For local packaging, use `npm run tauri build -- --no-sign`: the base Tauri
configuration creates updater artifacts, so a plain `npm run tauri build`
requires `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
(see [Releasing updates](#releasing-updates)). Release builds keep signing
mandatory through the preflight secret check.

## GitHub Actions

- `.github/workflows/ci.yml`: on push/PR, runs two independent 3-OS matrix jobs
  (Ubuntu 24.04, macOS, Windows) for the Rust workspace and the frontend, plus a
  separate Ubuntu 24.04 dependency audit job (see
  [Dependency audit policy](#dependency-audit-policy)). Each
  OS installs or prepares `ffmpeg`, `ffprobe`, `python3`, `bash`, `jq`, and the
  Linux Tauri v2/GTK/WebKit native development packages (`pkg-config
  --modversion webkit2gtk-4.1` and `gtk+-3.0` validated), then runs
  `node scripts/preflight-ci-tools.mjs` and fails fast if any prerequisite is
  missing. The Rust job runs `cargo check --workspace`, `cargo test --workspace`
  (including desktop app crate tests), and `cargo clippy --workspace
  --all-targets -- -D warnings`; the frontend job runs `npm ci`, `npm test`,
  and `npm run build`.
- `.github/workflows/release.yml`: on tag push (`v*`) or manual dispatch,
  first verifies the updater signing secrets with a fail-fast preflight job,
  then builds Tauri v2 bundles with `tauri-apps/tauri-action` for macOS Apple
  Silicon (`.dmg`/app, arm64), Windows (`.msi`/`.exe`) and Linux
  (`.AppImage`/`.deb`). Signed updater artifacts and the `latest.json` index
  are attached to a **draft** GitHub Release; publishing the draft is what
  makes the update endpoint live. No Intel macOS build is produced: the
  pinned `ort-sys` release has no prebuilt `x86_64-apple-darwin` ONNX Runtime
  binaries. See [Releasing updates](#releasing-updates).

Packaging assumptions and follow-ups:

- **Signing/notarization**: bundles are unsigned by default. Updater artifacts
  are signed separately with the updater keypair (see
  [Releasing updates](#releasing-updates)). Set
  `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`,
  `APPLE_ID`, `APPLE_PASSWORD` and `APPLE_TEAM_ID` secrets for notarized macOS
  builds, and a Windows code-signing certificate for signed MSI/EXE installers.
- **ffmpeg bundling**: release bundles do not ship `ffmpeg`/`ffprobe`; end users
  must install them, or a later milestone can bundle static binaries as Tauri
  sidecars/resources.
- **Python sidecar**: the released app ships the script but not Python or the
  ML packages; local model inference requires the user's environment described
  in [Local inference](inference.md).

## CI and platform matrix

| OS | GitHub runner | Required tools and native dependencies |
| --- | --- | --- |
| Linux | `ubuntu-24.04` | `ffmpeg`/`ffprobe`, `python3`, `bash`, `jq`; Tauri v2 packages: `build-essential`, `curl`, `wget`, `file`, `libssl-dev`, `libgtk-3-dev`, `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, `libxdo-dev`, `pkg-config`; preflight also validates `pkg-config --modversion webkit2gtk-4.1` and `gtk+-3.0` |
| macOS | `macos-latest` | Xcode Command Line Tools, `ffmpeg`/`ffprobe` (installed via Homebrew when missing), `python3`, `bash`, `jq` |
| Windows | `windows-latest` | MSVC toolchain and WebView2, `ffmpeg`/`ffprobe` and `jq` (Chocolatey), Git Bash (`bash`) and `jq` on `PATH`, working `python3` command via `setup-python` plus a `python3.exe` shim when needed |

Every OS runs the same checks through `node scripts/preflight-ci-tools.mjs`
before the test steps; missing or failing tools/native libraries stop the job
with platform-specific installation hints. Both the Rust and frontend jobs run
their full command sets on all three operating systems:

- Rust: `cargo check --workspace`, `cargo test --workspace` (including
  `src-tauri` tests), and `cargo clippy --workspace --all-targets -- -D warnings`.
- Frontend: `npm ci`, `npm test`, and `npm run build`.

Platform limitations and evidence policy:

- **qwen3 ASR tests are Unix-gated** (`#[cfg(all(test, unix))]`); they are
  **not compiled or tested on Windows**, so no Windows qwen3 coverage is
  claimed. Sidecar tests run on all three OSes when `python3` is available.
- **Manual GUI evidence:** a macOS manual GUI checklist is a **mandatory** gate
  for applicable PRs and milestone closure. **Windows/Linux manual GUI** checks
  are documented **outstanding limitations** and are **never claimed passed**;
  they do not block closure. Three-OS automated CI (and any required platform
  evidence from separate spikes) remain hard gates, and platform/test results
  are only claimed when CI actually executed them.

## Test skip policy

Rust tests record structured skips through the test-only support helper:

- `ATHANSCRIBE_TEST_SKIP_LOG` names a per-run skip-log directory. Each test
  binary writes its own per-binary `<binary>-<pid>.jsonl` file with exact
  `test_id`, `platform`, `tool`, and `reason` fields; canonical `test_id` values
  are repository-relative forward-slash paths plus exact module and test names.
  When the variable is unset locally, skips print a message and create no files.
- `ATHANSCRIBE_REQUIRE_TEST_TOOLS=1` makes missing required `ffmpeg`,
  `ffprobe`, or `python3` fail the test with tool and test id instead of
  skipping. Optional skips (opt-in ONNX model env vars, symlink capability)
  still log entries under strict mode.
- The Rust CI matrix jobs create a fresh skip-log directory per run, attempt,
  and OS under `runner.temp`, set both environment variables for
  `cargo test --workspace`, clean the directory before tests with
  `node scripts/check-test-skips.mjs --prepare-log`, run
  `node scripts/check-test-skips.mjs` with `if: always()` after the workspace
  tests/clippy, and remove the directory with `--clean-log` in an always-run
  cleanup step.

The skip checker aggregates top-level `*.jsonl` files in sorted filename order,
ignores blank lines, deduplicates identical valid entries, prints total,
allowlisted, unexpected, per-platform, and per-tool counts plus per-entry
details, and fails closed on malformed JSON/objects/fields with `file:line`
diagnostics, unreadable `.jsonl` files or directories, and non-directory log
targets. A missing or empty log directory means zero skips while allowlist
validation still runs.

`ci/test-skip-allowlist.json` is a JSON array whose entries require exact
non-empty `test_id`, `platform`, `tool`, `reason`, `owner`, and `expires`
(`YYYY-MM-DD`) fields. Matching is exact on `test_id`, `platform`, and `tool`
with no wildcards; entries must be reviewed and renewed by their owner before
expiry. Missing/empty/wrong/unknown fields, invalid platforms/dates, duplicate
`test_id`/`platform`/`tool` entries, and expired entries are rejected; expiry
uses an injectable UTC check date and expired entries fail even when the test
did not skip. The initial allowlist covers only the opt-in ONNX model skips on
all three operating systems.

Local reproduction:

```sh
node scripts/check-test-skips.mjs --log-dir /tmp/athanscribe-skips --prepare-log
ATHANSCRIBE_TEST_SKIP_LOG=/tmp/athanscribe-skips ATHANSCRIBE_REQUIRE_TEST_TOOLS=1 cargo test --workspace
node scripts/check-test-skips.mjs --log-dir /tmp/athanscribe-skips --allowlist ci/test-skip-allowlist.json
node scripts/check-test-skips.mjs --log-dir /tmp/athanscribe-skips --today 2027-01-02
node scripts/check-test-skips.mjs --log-dir /tmp/athanscribe-skips --clean-log
```

On Windows PowerShell set the variables with
`$env:ATHANSCRIBE_TEST_SKIP_LOG=...` and
`$env:ATHANSCRIBE_REQUIRE_TEST_TOOLS=1`, then run the same commands.

## Dependency audit policy

CI runs dependency vulnerability audits in a separate `audit` job on Ubuntu
24.04 for every push and pull request. The job is independent of the three-OS
test matrix and has read-only `contents: read` permissions. It runs three audits
and fails closed when any audit finds an unlisted advisory, the audit tool
fails, or its report is invalid:

- Cargo: `cargo audit --json` (scope `full`)
- npm production: `npm audit --omit=dev --json` (scope `prod`)
- npm full: `npm audit --json` (scope `full`)

`cargo-audit` is installed at the exact pinned version recorded in
`.github/workflows/ci.yml`:
`cargo install --locked cargo-audit --version 0.23.0`. Upgrading is a deliberate
change: bump the exact `--version` in the workflow and this document after
reviewing the `cargo-audit` release notes and running the Cargo audit locally;
keep `--locked` and never float to `latest` or an unpinned install. Tool
upgrades are reviewed separately from runtime dependency changes.

Each audit runs through `node scripts/check-advisories.mjs`, which spawns the
pinned command, captures stdout JSON, stderr, exit status, signal, and spawn
error to per-run files under `runner.temp` (`$AUDIT_DIR`), and decides pass or
fail. Advisory-id extraction is deterministic: Cargo reports read
`vulnerabilities.list[].advisory.id` with `package.name`, while npm reports
require `auditReportVersion` `2`, skip string `via` dependency references, and
extract each object `via` entry's GHSA id from its `url` normalized to uppercase
with the package from `via.name`. The filter classifies four outcomes:

- `clean`: valid schema, empty advisory list, and the tool's clean exit status
  `0`; passes after still validating every exception's schema and expiry.
- `advisories`: valid schema, one or more valid parsed advisories, and exit
  status `1`; passes only when every advisory matches a valid, unexpired
  exception. Otherwise it fails and lists each unmatched advisory id, package,
  and scope.
- `tool-failure`: spawn error, signal termination, an exit status outside the
  documented `0`/`1`, an explicit top-level error payload, or missing,
  unparseable, or structurally invalid report output accompanied by stderr (or
  missing/empty output with non-zero status). Exceptions cannot excuse tool
  failures.
- `invalid-report`: missing or zero-byte report with clean status and empty
  stderr, invalid JSON, wrong top-level shape or schema version, missing
  required report fields, malformed advisory entries (missing id/package/name
  or wrong types), or status/report inconsistency (exit `0` with advisories or
  exit `1` with none), when no stderr error indicates a tool failure. Only valid
  parsed advisories are evaluated; malformed entries are never ignored or
  matched.

`ci/advisory-exceptions.json` is a checked-in JSON array of exception objects.
Each entry requires exact non-empty fields `ecosystem` (`cargo` or `npm`), `id`
(`RUSTSEC-...` for Cargo or normalized uppercase `GHSA-...` extracted from an
npm advisory URL), `package`, `scope` (`prod` or `full`), `reason`, `owner`, and
`expires` (ISO date `YYYY-MM-DD`). Missing, empty, wrong, unknown, invalid, or
duplicate entries fail CI. Each advisory is owned by the named `owner`, who must
review and renew it before `expires`; expired exceptions fail CI even when no
matching advisory appears and are not used to match advisories. Matching is
exact on `ecosystem`, `id`, `package`, and `scope` with no wildcards or blanket
entries: a `prod` exception matches
production advisories in both `prod` and `full` reports, while a `full`
exception covers only full/dev-only advisories in `full` reports. The checked-in
file covers only the current owned, time-bounded exceptions for the existing
Cargo `zbus`/`zip` advisories and the dev-only npm `parse5` advisory; add an
exception only for a current advisory with an owner and a time-bounded expiry.
Unlisted or expired advisories fail CI.

Local reproduction (pass `--today YYYY-MM-DD` to exercise expiry checks, and use
`--captured` to re-filter files without rerunning an audit):

```sh
cargo install --locked cargo-audit --version 0.23.0
mkdir -p /tmp/athanscribe-audit
node scripts/check-advisories.mjs --ecosystem cargo --scope full --report /tmp/athanscribe-audit/cargo.json --stderr /tmp/athanscribe-audit/cargo.stderr --status /tmp/athanscribe-audit/cargo.status.json --exceptions ci/advisory-exceptions.json -- cargo audit --json
node scripts/check-advisories.mjs --ecosystem npm --scope prod --report /tmp/athanscribe-audit/npm-prod.json --stderr /tmp/athanscribe-audit/npm-prod.stderr --status /tmp/athanscribe-audit/npm-prod.status.json --exceptions ci/advisory-exceptions.json -- npm audit --omit=dev --json
node scripts/check-advisories.mjs --ecosystem npm --scope full --report /tmp/athanscribe-audit/npm-full.json --stderr /tmp/athanscribe-audit/npm-full.stderr --status /tmp/athanscribe-audit/npm-full.status.json --exceptions ci/advisory-exceptions.json -- npm audit --json
node scripts/check-advisories.mjs --captured --ecosystem cargo --scope full --report /tmp/athanscribe-audit/cargo.json --stderr /tmp/athanscribe-audit/cargo.stderr --status /tmp/athanscribe-audit/cargo.status.json --exceptions ci/advisory-exceptions.json --today 2027-01-02
node scripts/check-advisories.mjs --help
```

## Releasing updates

AthanScribe updates itself with Tauri's updater plugin. Installed apps fetch
`https://github.com/naylin-dev/AthanScribe/releases/latest/download/latest.json`
and verify every downloaded artifact against the minisign public key committed
in `src-tauri/tauri.conf.json`.

### Signing secrets and backups

The updater keypair is stored outside the repository:

- Private key: `~/.tauri/athanscribe-updater.key` (passphrase-protected; never
  commit it).
- Public key: the matching public key block is committed as `plugins.updater.pubkey`
  in `src-tauri/tauri.conf.json`.
- Passphrase: chosen when the key was created once with
  `npm run tauri signer generate -- -w ~/.tauri/athanscribe-updater.key`.
  Running this command again creates a different keypair: its public key does
  not match `plugins.updater.pubkey`, so installed apps reject updates signed
  with it. Rotating to a new keypair requires the old key to sign the release
  that introduces the new public key (see below).

Add two repository secrets in **Settings → Secrets and variables → Actions**:

- `TAURI_SIGNING_PRIVATE_KEY`: the full contents of
  `~/.tauri/athanscribe-updater.key`.
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: that key's passphrase.

The release workflow fails before building when either secret is missing.
Back up both the private key file and its passphrase somewhere safe (password
manager plus an offline copy): if either is lost, you can no longer publish
updates to already-installed copies. Rotating to a new keypair requires the old
key to sign the release that introduces the new public key.

### Cutting a release

1. Bump the version everywhere it is recorded: `package.json`,
   `package-lock.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
   `crates/athanscribe-core/Cargo.toml`, `crates/athanscribe-cli/Cargo.toml`,
   the `version()` constant and its test in `crates/athanscribe-core/src/lib.rs`,
   `Cargo.lock`, the release badge and download paragraph in `README.md`, and
   the manual-dispatch default tag in `.github/workflows/release.yml`.
2. Commit the bump, then either run the Release workflow manually with the tag
   and the plain-text `notes` input, or push a tag (`git tag vX.Y.Z && git push
   origin vX.Y.Z`), which uses the default body. `notes` only sets the draft
   release body when the draft is first created; on a rerun against an existing
   draft it must match that draft's body (outer whitespace ignored), or edit the
   draft body to match before rerunning, otherwise the preflight check refuses
   to replace the artifacts.
3. Wait for the macOS arm64, Windows and Linux builds. They attach the signed
   updater artifacts (`.app.tar.gz`, `.AppImage`, NSIS `setup.exe`, each with a
   `.sig`) and a `latest.json` index to a **draft** GitHub Release. The workflow
   never publishes the release itself.
4. Review the draft's assets, then publish the draft. Only after publishing does
   `releases/latest/download/latest.json` resolve, which is when users start
   receiving the update. The in-app panel reads its release notes from the
   `notes` field of `latest.json`, which is filled from the release body when
   the workflow runs: set the `notes` input before a manual run, or update
   `latest.json`'s `notes` field and replace that asset if you edit the draft's
   release notes afterwards (editing the GitHub draft alone does not change the
   manifest).
5. Keep release notes plain text friendly: the update panel shows them as
   plain text with line breaks preserved, so short paragraphs and `-` bullets
   work best. Avoid Markdown tables, images, badges and raw HTML.

### Platform behavior and caveats

- **First updater-enabled release:** 0.1.1 and earlier have no updater in them,
  so existing users must install the first updater-enabled release (for example
  0.1.2) manually once. Every release after that updates itself.
- **Windows:** the updater config sets `installMode: "passive"` for Windows
  installs, and `latest.json` prefers the NSIS `setup.exe`
  (`updaterJsonPreferNsis`); the MSI stays available for manual installs. The
  installer is not code-signed yet, so SmartScreen may warn.
- **macOS:** bundles are unsigned. In-place replacement works for an app
  installed in `/Applications`; launching from `Downloads` or a mounted `.dmg`
  (read-only or quarantined locations) can hit Gatekeeper or permission errors.
  Local end-to-end testing should copy the app into `/Applications` and run it
  from there. Intel macOS builds are not produced.
- **Linux:** in-app updates assume a standard direct AppImage launch. Extracted
  builds and third-party wrappers are not covered, and `.deb` users keep
  updating through their package manager.
