# Development

How to set up, run and verify AthanScribe from source. For the rules that keep
changes healthy and the model catalog trustworthy, see
[CONTRIBUTING](../CONTRIBUTING.md).

## Repository layout

- `crates/athanscribe-core` — core library: models, SQLite persistence, audio
  preprocessing (`ffprobe`/`ffmpeg`), Myanmar Unicode/Zawgyi handling, chunk
  merging, pluggable ASR (mock, native ONNX CTC, Python sidecar), model
  catalog/downloader, exporters and the pipeline orchestrator
- `crates/athanscribe-core/sidecar/athanscribe_sidecar.py` — reference Python
  sidecar script bundled into the app data directory on startup
- `crates/athanscribe-cli` — command-line binary (`probe <audio-file>`)
- `src-tauri` — Tauri v2 desktop app (`org.athanscribe.app`) and IPC commands
- `src` — React + TypeScript frontend (Vite)

## Requirements

- Rust 1.94+ (edition 2024; the native ONNX Runtime wrapper requires 1.92 and
  the updater plugin requires 1.94) and Cargo
- Node 20+ (22 recommended) and npm
- Tauri v2 OS dependencies:
  - macOS: Xcode Command Line Tools
  - Linux: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`,
    `librsvg2-dev`, `patchelf`, `libssl-dev`, `libxdo-dev`, `build-essential`
  - Windows: WebView2 (preinstalled on Windows 10/11) and the MSVC toolchain
- `ffmpeg` and `ffprobe` on `PATH` — required at runtime for audio probing and
  transcoding (see [Runtime requirements](inference.md#runtime-requirements))
- Python 3.10+ (optional) — only the sidecar backends need it; native ONNX CTC
  and Qwen3-ASR llama.cpp models run without Python

## Development commands

```sh
npm install
npm run tauri dev        # launch the desktop app
npm run build            # build the frontend into dist/
cargo check --workspace  # type-check all Rust crates
cargo test -p athanscribe-core
cargo run -p athanscribe-cli
```

Before opening a pull request, run the local verification commands in
[CONTRIBUTING](../CONTRIBUTING.md#local-verification).

## GitHub Actions

- `.github/workflows/ci.yml` — on push/PR: installs Linux Tauri v2 + ffmpeg
  dependencies, runs `cargo check --workspace`, `cargo test -p athanscribe-core`
  and `npm ci && npm run build`.
- `.github/workflows/release.yml` — on tag push (`v*`) or manual dispatch:
  builds Tauri v2 bundles with `tauri-apps/tauri-action` for macOS Apple
  Silicon (`.dmg`/app, arm64), Windows (`.msi`/`.exe`) and Linux
  (`.AppImage`/`.deb`), and attaches them to a **draft** GitHub Release.
  No Intel macOS build is produced: the pinned `ort-sys` release has no
  prebuilt `x86_64-apple-darwin` ONNX Runtime binaries.

Packaging assumptions and follow-ups:

- **Signing/notarization**: bundles are unsigned by default. Set
  `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`,
  `APPLE_ID`, `APPLE_PASSWORD` and `APPLE_TEAM_ID` secrets for notarized macOS
  builds, and a Windows code-signing certificate for signed MSI/EXE installers.
- **ffmpeg bundling**: release bundles do not ship `ffmpeg`/`ffprobe`; end users
  must install them, or a later milestone can bundle static binaries as Tauri
  sidecars/resources.
- **Python sidecar**: the released app ships the script but not Python or the
  ML packages; local model inference requires the user's environment described
  in [Local inference](inference.md).
