# AthanScribe

Burmese speech-to-text desktop app (Tauri v2 + Rust workspace).

## Structure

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

- Rust 1.92+ (edition 2024; the native ONNX Runtime wrapper requires 1.92),
  Node 20+ (22 recommended)
- `ffmpeg` and `ffprobe` on `PATH` — used at runtime for audio probing and
  transcoding to 16 kHz mono PCM WAV. **The app does not bundle ffmpeg binaries
  yet**; install it with Homebrew (`brew install ffmpeg`), your package manager
  (Linux), or from ffmpeg.org (Windows). Without it, jobs fail with a clear
  "required tool `ffprobe` was not found on PATH" error.
- **Local ONNX files with a vocabulary** run in Rust without Python.
  The default `onnx` feature of `athanscribe-core` enables the `ort` crate.
  On macOS, the binary links ONNX Runtime statically.
- **Python sidecar models** require `python3` on `PATH` and the packages
  listed below. This includes ONNX models registered by Hugging Face repo
  ID, even if you also supply a vocabulary.
  `MockTranscriber` needs nothing.

## Development

```sh
npm install
npm run tauri dev        # launch the desktop app
npm run build            # build the frontend into dist/
cargo check --workspace  # type-check all Rust crates
cargo test -p athanscribe-core
cargo run -p athanscribe-cli
```

## Local inference

`create_and_start_job` routes by the engine picked in the Transcribe tab:

- **MockTranscriber** — deterministic offline Burmese sample output for tests
  and UI work.
- **Local ONNX file with a nonempty `vocab_path`** — runs in-process through
  the Rust `ort` ONNX Runtime runner (`OnnxCtcTranscriber`) with zero Python
  dependencies. It feeds normalized 16 kHz mono WAV chunks to the graph as
  f32 `[1, samples]` and decodes CTC output (i64 syllable ids or f32 logits:
  collapse repeats, drop blank 0, look up in `vocab.json`, join with spaces;
  clips under 0.5 s return empty). This is the path used by
  `thura2/freococo-myanmar-asr-onnx` and by custom ONNX models registered
  with a vocabulary file.
- **Other installed models** (Seamless, GGUF, ONNX without a vocabulary,
  custom sidecars, and all `hf_repo` registrations) — run the Python sidecar
  through `PythonSidecarTranscriber`. One long-lived worker per job
  (`python3 <sidecar>.py --worker ...`) loads the model once and transcribes
  every chunk over a line-delimited JSON protocol. The sidecar script is
  bundled via `include_str!` and written to
  `<app-data>/sidecar/athanscribe_sidecar.py` at startup.

Before starting a job the backend verifies the model is marked installed, its
file exists on disk and (when a SHA-256 was recorded) that its checksum still
matches; failures surface as actionable messages in the UI
(`model file ... is missing`, `checksum mismatch`, `required tool python3 ...`,
or the sidecar's stderr such as a missing Python package).

Worker protocol (bundled reference script): the worker is started once per job
with `--worker --backend <gguf|onnx|seamless> --model <path> [--vocab <path>]`
and must print `{"ready": true}` on stdout after loading the model. The app
then writes one request per chunk to stdin:
`{"chunk_index":0,"audio":"chunk.wav","start_ms":0,"end_ms":60000,"language":"my"}`,
and the worker answers with one line per chunk:
`{"chunk_index":0,"segments":[{"start_ms":..,"end_ms":..,"text":"..","speaker":null}]}`
or `{"chunk_index":0,"error":"short message"}`. Responses are correlated by
`chunk_index`, timestamps are absolute on the job timeline and text is
canonical Myanmar Unicode. A non-zero exit (or missing ready line) fails the
job with the worker's stderr. Cancellation kills the worker, and a chunk that
exceeds `ATHANSCRIBE_SIDECAR_TIMEOUT_SECS` is reported as a timeout naming the
chunk.

One-shot protocol (custom scripts via `ATHANSCRIBE_SIDECAR_SCRIPT`; also
supported by the reference script when `--worker` is omitted): the sidecar
receives
`--backend <gguf|onnx|seamless> --audio <chunk.wav> --start-ms <ms> --end-ms <ms> --language my --model <path>`
once per chunk and must print
`{"segments":[{"start_ms":..,"end_ms":..,"text":"..","speaker":null}]}`
on stdout. Non-zero exit codes fail the chunk with the stderr text.

Python sidecar requirements by backend (skip this table for native ONNX CTC):

| Backend | Script mode | Needs |
| --- | --- | --- |
| `seamless` (Python sidecar) | SeamlessM4T v2 | `transformers`, `torch`, `soundfile` |
| `onnx` without `--vocab` | Whisper fine-tune ONNX | `optimum[onnxruntime]`, `transformers` |
| `onnx` with `--vocab` | CTC models (local models run natively; sidecar used for HF repo ids) | `onnxruntime`, `numpy`, `soundfile` |
| `gguf` (GGUF) | whisper.cpp | `whisper-cli` on `PATH` or `ATHANSCRIBE_WHISPER_CLI` |
| `custom_sidecar` | Your own script | `ATHANSCRIBE_SIDECAR_SCRIPT` implementing the JSON protocol |

The sidecar accepts optional `--vocab <path>` (vocabulary/tokenizer file) and
ignores unknown extra arguments, so custom wrappers and future flags stay
compatible. Custom scripts set through `ATHANSCRIBE_SIDECAR_SCRIPT` run the
one-shot protocol above (one process per chunk); the bundled reference script
is the one launched with `--worker`. The
`custom_sidecar` backend has no built-in implementation in the
reference script: point `ATHANSCRIBE_SIDECAR_SCRIPT` at a script of your own
(see the protocol above) or the job fails with a clear configuration
error. The ONNX CTC path decodes per-frame syllable ids greedily (collapse
repeats, drop blank id 0, look up in `vocab.json`, join syllables with spaces)
and returns an empty transcript for clips under 0.5 s, matching upstream.

Environment overrides: `ATHANSCRIBE_PYTHON` (interpreter, default `python3`),
`ATHANSCRIBE_SIDECAR_SCRIPT` (custom script path), `ATHANSCRIBE_WHISPER_CLI`
(whisper.cpp binary), `ATHANSCRIBE_SIDECAR_TIMEOUT_SECS` (per-chunk sidecar
timeout in seconds, default 600 — a hung sidecar is killed and reported as a
timeout error). A cancel request kills the running sidecar child promptly; a
native ONNX inference call is blocking, so cancellation takes effect once the
current chunk's inference returns.

`LocalModelRunner` is a placeholder for future work. The desktop app selects
`OnnxCtcTranscriber` directly for native inference in
[`build_transcriber`](src-tauri/src/commands.rs).

### Bring-your-own (custom) models

The **Models** tab can register any local or Hugging Face ASR model:

- **Local model file** — point at a `.onnx`, `.gguf`, `.bin`, `.safetensors` …
  file on disk.
- **Local model folder** — point at a directory of weights/config files.
- **Hugging Face repo** — an `owner/repo` id resolved by the backend runtime at
  transcription time (needs network/Hub access and the right Python packages).
  Seamless and Whisper-ONNX pass the id straight to `from_pretrained`; ONNX-CTC
  and GGUF download the model file at startup via `huggingface_hub` (use
  `owner/repo/<file>` when the repo holds several files, e.g. GGUF quants; else
  the only `.onnx`/`.gguf` file or the single `Q4_K_M` quant is used). The GGUF
  backend still runs whisper.cpp's `whisper-cli`, so its `.gguf` must be a
  whisper.cpp-compatible Whisper model — GGUF conversions of other
  architectures (for example Qwen3-ASR) cannot be transcribed by it.
- Optional **vocabulary file** (`vocab.json`) and **extra sidecar arguments**
  (parsed with quote support, e.g. `--beam 5 --hotwords 'my words'`).
- Backend: `onnx`, `gguf`, `seamless`, or `custom_sidecar`.

Custom models are stored in the SQLite `models` table with `source_kind`
(`catalog` / `local_file` / `local_dir` / `hf_repo`), `backend`,
`model_path`, optional `vocab_path` and `extra_args`, appear in the Transcribe
engine dropdown next to catalog models and `MockTranscriber`, and can be
removed without touching catalog rows. The same checks apply as for catalog
models: local paths are validated at registration and re-checked (with the
sidecar runtime) before a job starts.

## Model catalog & licenses

The catalog in `crates/athanscribe-core/src/models_manager.rs` lists five
curated entries. Two are **verified** against upstream releases (exact file
sizes and SHA-256); the other three are **placeholders** — their URLs, sizes and
file names should be verified against upstream before relying on them (pull
requests welcome). Checksums are `None` where upstream publishes none, but
every install computes and stores the actual SHA-256.

| Model id | Tier / notes | Backend | License |
| --- | --- | --- | --- |
| `thura2/freococo-myanmar-asr-onnx` | Verified: `freococo.onnx` (78,115,082 B, sha256 `07f445eb…a3c`) + `vocab.json` (60,989 B, sha256 `5154e188…e8e`); greedy CTC syllable output; clips < 0.5 s return empty | ONNX + `--vocab` | Apache-2.0 |
| `freococo/myanmar_asr` | Verified multi-file PyTorch reference (weights, configs, vocab, `transcribe.py`/`model.py`); no upstream single-file sha256 | custom sidecar | Apache-2.0 |
| `omniasr-burmese-gguf` | Fast (placeholder URL/size) | GGUF (whisper.cpp) | CC BY-NC 4.0 (non-commercial) |
| `whisper-small-myanmar-onnx` | Balanced (placeholder URL/size) | ONNX | Apache-2.0 |
| `seamless-m4t-v2-large` | High accuracy research (placeholder URL/size) | Seamless sidecar | CC BY-NC 4.0 (non-commercial) |

`freococo/myanmar_asr` ships no single-file checksum upstream, so its file
`sha256` values are `None` (not fabricated); the installer still hashes what
it downloads and re-verifies installed files before a run. The ONNX export is
the runnable CPU path today and runs natively in-process (no Python needed);
the PyTorch reference needs a custom sidecar wrapper (`ATHANSCRIBE_SIDECAR_SCRIPT`).

ONNX Runtime (via the `ort` crate, MIT OR Apache-2.0) is the only native ML
dependency; it is compiled into the binary on macOS. Release packaging for
Windows/Linux should verify that any ONNX Runtime shared library produced by
`ort`'s `copy-dylibs` feature is included in the bundle.

Non-commercial license notes are shown in the Models tab and on each model
card. Re-check upstream licenses before redistribution or commercial use.

## GitHub Actions

- `.github/workflows/ci.yml` — on push/PR: installs Linux Tauri v2 + ffmpeg
  dependencies, runs `cargo check --workspace`, `cargo test -p athanscribe-core`
  and `npm ci && npm run build`.
- `.github/workflows/release.yml` — on tag push (`v*`) or manual dispatch:
  builds Tauri v2 bundles with `tauri-apps/tauri-action` for macOS (`.dmg`/app,
  arm64 + x86_64), Windows (`.msi`/`.exe`) and Linux (`.AppImage`/`.deb`), and
  attaches them to a **draft** GitHub Release.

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
  above.

## License

Copyright (C) 2026 Nay Lin Tun.

AthanScribe's source code is licensed under the **GNU Affero General Public
License v3.0 or later (`AGPL-3.0-or-later`)** — see [LICENSE](LICENSE). The
AGPL's network-use clause requires modified versions and network-hosted forks
(including proprietary hosted versions) to publish their source code under the
same license, which prevents closed-source forks and proprietary hosted
versions.

Downloaded ASR model weights are **not** covered by the AGPL: they remain
governed separately by their own upstream licenses (for example `CC BY-NC 4.0`
for the OmniASR GGUF and SeamlessM4T v2 tiers, and `Apache-2.0` for the Whisper
fine-tune). Review those terms before use, redistribution or commercial
deployment.
