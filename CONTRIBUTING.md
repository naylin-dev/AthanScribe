# Contributing to AthanScribe

Thanks for helping build Burmese speech-to-text tooling. This guide covers what
you need to run the project, how to verify a change, and the rules that keep
the codebase and model catalog healthy.

## Prerequisites

- **Rust** 1.94 or newer (edition 2024 plus the `ort` ONNX Runtime wrapper and updater plugin's MSRV) and Cargo
- **Node.js 20+** (22 recommended) and npm
- **Bash and jq** on `PATH`: required by the extracted release-workflow
  preflight shell tests in `tests/releaseWorkflow.test.mjs` that run during
  `npm test`. Bash ships with macOS and Linux (use Git Bash on Windows); install
  jq with `brew install jq`, your Linux package manager, or from
  jqlang.github.io/jq
- **ffmpeg / ffprobe** on `PATH`: used by `athanscribe-core` for audio probing
  and transcoding to 16 kHz mono PCM WAV (`brew install ffmpeg`, your Linux
  package manager, or ffmpeg.org)
- **Tauri v2 OS dependencies**
  - macOS: Xcode Command Line Tools
  - Linux: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`,
    `librsvg2-dev`, `patchelf`, `libssl-dev`, `libxdo-dev`, `build-essential`
  - Windows: WebView2 (preinstalled on Windows 10/11) and the MSVC toolchain
- **Python 3.10+**: required for sidecar tests and the sidecar backends
  (`seamless`, `gguf`, Whisper ONNX without a vocab, custom sidecars); CI
  installs it on all three operating systems. ONNX CTC and TinyASR models run
  natively in Rust via `ort` and `tinyasr` without Python

## Repository layout

| Path | What lives there |
| --- | --- |
| `crates/athanscribe-core` | Shared library: models, SQLite persistence, audio preprocessing, Myanmar Unicode/Zawgyi handling, chunk merging, ASR trait/adapters, model catalog/downloader, exporters, pipeline |
| `crates/athanscribe-cli` | Small CLI (`probe <audio-file>`) |
| `src-tauri` | Tauri v2 desktop shell and typed IPC commands |
| `src` | React + TypeScript frontend (Vite) |

## Local verification

Run these before opening a pull request:

```sh
cargo check --workspace        # type-check every Rust crate
cargo test --workspace         # core and desktop app tests
npm ci && npm test && npm run build # frontend tests, TypeScript check + Vite production build
```

ffmpeg-dependent tests skip themselves when `ffprobe`/`ffmpeg` are missing and
Python-dependent sidecar checks skip when `python3` is missing, so install the
prerequisites above to exercise the full suite. CI installs or prepares
`ffmpeg`, `ffprobe`, `python3`, `bash`, `jq`, and the Linux Tauri/GTK/WebKit
packages on Ubuntu 24.04, macOS, and Windows, validates them with
`node scripts/preflight-ci-tools.mjs`, and runs these same workspace and
frontend checks on all three operating systems; see the
[CI and platform matrix](docs/development.md#ci-and-platform-matrix).

## Engineering rules

- **No `unwrap()`, `expect()` or `panic!` in library code.** Return explicit,
  actionable `CoreError` variants instead (tests may use them freely).
- **Never overwrite `raw_text`.** Model output is stored verbatim in
  `raw_text`; user corrections live in `edited_text` and are applied only via
  `update_segment_text` / `update_segment_edited_text`.
- **Canonical storage is Myanmar Unicode.** Zawgyi exists only as a display
  and export toggle (`convert_text`, `convert_myanmar_text`); never store Zawgyi
  in the database.
- **No model weights in Git.** `.gguf`, `.onnx`, `.bin` files are ignored; the
  downloader fetches them at runtime.
- Keep new dependencies minimal and justified; the native ONNX Runtime wrapper
  (`ort`, feature `onnx`, enabled by default), the pinned `tinyasr` git
  dependency (Apache-2.0, for the native TinyASR backend) and `flate2` (gzip
  decompression of TinyASR model files) are the ML/model runtime dependencies
  in core; keep Python/other runtimes optional.
- Match the existing formatting and error-message style; run `cargo fmt` and
  `cargo clippy --workspace` when you touch Rust code.

## Model catalog rules

Changes to `crates/athanscribe-core/src/models_manager/catalog.rs` must keep the
catalog trustworthy:

- Verify the upstream **download URL**, **size** and **SHA-256** against the
  actual release; record a checksum whenever upstream publishes one.
- Record the **exact license** string from upstream (for example
  `CC BY-NC 4.0` or `Apache-2.0`) and make the non-commercial flag explicit
  where it applies.
- Record dataset and third-party component attribution in the entry notes
  where upstream requires it (for example YODAS v3, CC BY 3.0, and Silero VAD,
  MIT, for `telegrammessenger/tinyasr-my`).
- Evaluate Burmese accuracy with **CER** (character error rate) on a
  representative Burmese test set before recommending a model, and note the
  tier (fast / balanced / high accuracy) honestly.
- Do not add unverified placeholder URLs or sizes to the active catalog; keep
  an entry out until its upstream release, file list, size and checksum are
  verified (test fixtures may use clearly labelled placeholders).

## Reporting bugs

When filing an issue, include:

- OS and architecture (for example macOS 15 arm64, Windows 11 x64, Ubuntu 22.04)
- AthanScribe version or commit hash (shown in the app header, or `git rev-parse HEAD`)
- Audio format and duration (container/codec, sample rate, channels, length)
- The full error message or log output shown by the app
- Whether ffmpeg/ffprobe and `python3` are installed and on `PATH`, and which
  transcription engine (MockTranscriber or an installed model) you selected
