# AthanScribe

မင်္ဂလာပါ — သင့်အသံကို စာသားအဖြစ်၊ သင့်စက်ပေါ်မှာတင်။

[![CI](https://github.com/naylin-dev/AthanScribe/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/naylin-dev/AthanScribe/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/release-v0.1.0-blue?style=flat-square)](https://github.com/naylin-dev/AthanScribe/releases/tag/v0.1.0)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue?style=flat-square)](LICENSE)
[![Rust 1.92+](https://img.shields.io/badge/rust-1.92%2B-orange?style=flat-square)](docs/development.md)
[![Node 20+](https://img.shields.io/badge/node-20%2B-5FA04E?style=flat-square)](docs/development.md)
[![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?style=flat-square)](docs/development.md)
![Platforms](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey?style=flat-square)

![AthanScribe — Burmese speech-to-text on your device](.github/social-preview.png)

AthanScribe is a privacy-first Burmese speech-to-text desktop app built with
Tauri v2, Rust and React. It transcribes audio with local ASR models, lets you
browse and download Hugging Face repositories into app-owned storage, and edits
and exports Myanmar transcripts without an account.

## Highlights

- **Local inference without Python** for ONNX CTC models with a vocabulary
  (native `ort` runtime) and Qwen3-ASR GGUF pairs (llama.cpp `llama-server`).
- **Optional Python sidecar** for SeamlessM4T v2, whisper.cpp GGUF, Whisper
  ONNX, legacy `hf_repo` models and custom scripts.
- **Hugging Face repository browser** — inspect a repository, pick the files
  the backend needs, pin the revision, download with SHA-256 verification, and
  get update checks and in-place model replacement.
- **Bring-your-own models** — register local files or folders with an optional
  vocabulary, projector and extra arguments.
- **Myanmar-first transcripts** — canonical Myanmar Unicode is stored, Zawgyi
  is available as a display and export toggle, and segments can be edited with
  speaker labels.
- **Export** to SRT, TXT, JSON and DOCX.
- **On-device data** — recordings are processed locally with `ffmpeg`/`ffprobe`
  and transcripts and job history live in a local SQLite database. The app
  only reaches the network for model catalog and Hugging Face downloads.
- **Two themes** — dark **Inkwell Studio** and light **Warm Ivory**, switchable
  from the header.

## Installation

### Download a build

v0.1.0 bundles are published on the
[Releases](https://github.com/naylin-dev/AthanScribe/releases/tag/v0.1.0) page:
macOS `.dmg` (Apple Silicon), Windows `.msi`/`.exe`, and Linux
`.AppImage`/`.deb` (plus `.rpm`).

- **Unsigned builds**: installers are not code-signed or notarized yet, so
  macOS Gatekeeper and Windows SmartScreen may warn before first launch.
- **macOS builds are Apple Silicon only**: the pinned `ort-sys` release ships
  no prebuilt `x86_64-apple-darwin` ONNX Runtime binaries, so no Intel `.dmg`
  is produced yet.
- **ffmpeg and ffprobe are not bundled** — install them separately and make
  sure they are on `PATH` (`brew install ffmpeg`, your Linux package manager,
  or ffmpeg.org); without them jobs fail with a missing-tool error.

### Build from source

Requires Rust 1.92+, Node 20+ (22 recommended), Tauri v2 OS dependencies, and
`ffmpeg`/`ffprobe` on `PATH`.

```sh
npm ci
npm run tauri dev      # launch the desktop app
npm run tauri build    # produce a bundle for the current platform
```

See [Development](docs/development.md) for requirements per OS and all
verification commands.

## Models and inference

Backends, runtime requirements, custom models, environment overrides and the
sidecar protocols are documented in [Local inference](docs/inference.md). The
curated catalog, Hugging Face repository flow, downgrade notes and model
licenses are documented in [Models](docs/models.md).

Short version: native ONNX CTC covers local and downloaded ONNX + vocabulary
models; Qwen3-ASR GGUF pairs need `llama-server` (`brew install llama.cpp`);
whisper.cpp GGUF needs `whisper-cli` (`brew install whisper.cpp`); Seamless,
Whisper ONNX and legacy `hf_repo` models need `python3` with the packages
listed in [Local inference](docs/inference.md#runtime-requirements).
Downloaded model weights keep their own upstream licenses (some are
non-commercial) — check them before redistribution or commercial use.

## Appearance

AthanScribe ships two themes: the default dark **Inkwell Studio** palette and
the light **Warm Ivory** palette (warm archival paper surfaces with deep navy
ink). Use the **Light / Dark** button in the header to switch. The explicit
choice is saved locally under the `athanscribe.theme` `localStorage` key; until
you choose, the app follows the operating system's `prefers-color-scheme`
setting and updates live when it changes.

## Documentation

| Document | Contents |
| --- | --- |
| [docs/inference.md](docs/inference.md) | Engines, runtime requirements, sidecar protocols, custom models, tool hints, extra arguments |
| [docs/models.md](docs/models.md) | Hugging Face repository browser, supported repository shapes, updates and removal, database compatibility, model catalog and licenses |
| [docs/development.md](docs/development.md) | Repository layout, OS requirements, development commands, GitHub Actions and packaging notes |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Engineering rules, model catalog rules, local verification and bug reporting |
| [Bug report template](.github/ISSUE_TEMPLATE/bug_report.md) | Information to include when filing an issue |

## License

Copyright (C) 2026 Nay Lin Tun.

AthanScribe's source code is licensed under the **GNU Affero General Public
License v3.0 or later (`AGPL-3.0-or-later`)** — see [LICENSE](LICENSE). The
AGPL's network-use clause requires modified versions and network-hosted forks
(including proprietary hosted versions) to publish their source code under the
same license.

Downloaded ASR model weights are **not** covered by the AGPL: they remain
governed separately by their own upstream licenses (for example `CC BY-NC 4.0`
for the OmniASR GGUF and SeamlessM4T v2 tiers, and `Apache-2.0` for the Whisper
fine-tune). Review those terms before use, redistribution or commercial
deployment.
