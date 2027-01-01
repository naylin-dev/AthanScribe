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
  (Ubuntu 24.04, macOS, Windows) for the Rust workspace and the frontend. Each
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
