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
- **Local and downloaded ONNX models with a vocabulary** run in Rust without
  Python. The default `onnx` feature of `athanscribe-core` enables the `ort`
  crate. On macOS, the binary links ONNX Runtime statically.
- **Qwen3-ASR GGUF models with a projector** run in Rust through llama.cpp's
  `llama-server` without Python (see
  [Hugging Face repository models](#hugging-face-repository-models)).
- **Optional backend CLIs**: `whisper-cli` from whisper.cpp for `gguf` models
  (`brew install whisper.cpp`) and `llama-server` from llama.cpp for Qwen3-ASR
  models (`brew install llama.cpp`). Only models using those backends need
  them; model cards and the Transcribe engine hint warn when the needed tool
  is missing, and starting a job still reports an actionable missing-tool
  error.
- **Python sidecar models** require `python3` on `PATH` and the packages
  listed below. This includes legacy Hugging Face repo (`hf_repo`) models
  (including ONNX ones with a vocabulary). `MockTranscriber` needs nothing.

## Appearance

AthanScribe ships two themes: the default dark **Inkwell Studio** palette and
the light **Warm Ivory** palette (warm archival paper surfaces with deep navy
ink, based on the warm-ivory design tokens). Use the **Light / Dark** button in
the header to switch. The explicit choice is saved locally under the
`athanscribe.theme` `localStorage` key; until you choose, the app follows the
operating system's `prefers-color-scheme` setting and updates live when it
changes.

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
- **Local ONNX models and downloaded ONNX + vocab pairs (`hf_download`)** —
  models with a nonempty `vocab_path` run in-process through the Rust `ort`
  ONNX Runtime runner (`OnnxCtcTranscriber`) with zero Python dependencies.
  It feeds normalized 16 kHz mono WAV chunks to the graph as f32
  `[1, samples]` and decodes CTC output (i64 syllable ids or f32 logits:
  collapse repeats, drop blank 0, look up in `vocab.json`, join with spaces;
  clips under 0.5 s return empty). This is the path used by
  `thura2/freococo-myanmar-asr-onnx`, local custom ONNX models registered
  with a vocabulary, and Hugging Face ONNX + vocab downloads. Legacy
  `hf_repo` registrations still run through the Python sidecar.
- **Qwen3-ASR GGUF models with a projector (`qwen3_asr`)** — run in Rust
  through llama.cpp's `llama-server` with no Python dependency. This covers
  local Qwen3-ASR custom models (main GGUF + projector GGUF on disk) and
  downloaded Qwen3-ASR repository pairs. `begin_job` starts
  `llama-server -m <main.gguf> --mmproj <mmproj.gguf> --host 127.0.0.1 --port <ephemeral>`
  once per job (CPU defaults: `-ngl 0 --no-mmproj-offload`; the model's
  `extra_args` are appended, so flags such as `-ngl 99 --mmproj-offload`
  enable GPU offload), waits for its `/health` endpoint, and
  POSTs each 16 kHz WAV chunk as multipart form data to its OpenAI-compatible
  `/v1/audio/transcriptions` endpoint. Non-empty `text` becomes one transcript
  segment with the chunk's start/end timestamps; empty text produces no
  segment and language is left to the model. Cancellation and per-chunk
  timeouts interrupt the request and kill and reap the server process. The
  binary comes from `ATHANSCRIBE_LLAMA_SERVER` or `llama-server` on `PATH`
  (`brew install llama.cpp`).
- **Other installed models** (Seamless, whisper.cpp GGUF, ONNX without a
  vocabulary, custom sidecars, and all legacy `hf_repo` registrations) — run
  the Python sidecar through `PythonSidecarTranscriber`. One long-lived
  worker per job (`python3 <sidecar>.py --worker ...`) loads the model once
  and transcribes every chunk over a line-delimited JSON protocol. The
  sidecar script is bundled via `include_str!` and written to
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

Python sidecar requirements by backend (skip this table for native ONNX CTC
and Qwen3-ASR llama.cpp models):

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
(whisper.cpp `whisper-cli` binary), `ATHANSCRIBE_LLAMA_SERVER` (llama.cpp
`llama-server` binary), `ATHANSCRIBE_SIDECAR_TIMEOUT_SECS` (per-chunk sidecar
timeout in seconds, default 600 — a hung sidecar is killed and reported as a
timeout error), `ATHANSCRIBE_QWEN3_TIMEOUT_SECS` (Qwen3-ASR startup and
per-chunk timeout in seconds, default 600 — a hung request kills and reaps
`llama-server` and reports the chunk and setting). The backend tool overrides
are also honoured by the availability hints. A cancel request kills the
running sidecar or `llama-server` child promptly; a native ONNX inference
call is blocking, so cancellation takes effect once the current chunk's
inference returns.

`LocalModelRunner` is a placeholder for future work. The desktop app selects
`OnnxCtcTranscriber` or `Qwen3AsrTranscriber` directly for local inference in
[`build_transcriber`](src-tauri/src/commands.rs).

### Bring-your-own (custom) models

The **Models** tab can register local bring-your-own models and keeps legacy
Hugging Face repo rows working:

- **Local model file** — point at a `.onnx`, `.gguf`, `.bin`, `.safetensors` …
  file on disk. For the `qwen3_asr` backend this must be a local main `.gguf`
  file paired with a projector file below.
- **Local model folder** — point at a directory of weights/config files.
- **Legacy Hugging Face repo (`hf_repo`)** — an `owner/repo` id resolved by the
  Python sidecar at transcription time (needs network/Hub access and the right
  Python packages). Seamless and Whisper-ONNX pass the id straight to
  `from_pretrained`; ONNX-CTC and GGUF download the model file at startup via
  `huggingface_hub` (use `owner/repo/<file>` when the repo holds several files,
  e.g. GGUF quants; else the only `.onnx`/`.gguf` file or the single `Q4_K_M`
  quant is used). The GGUF backend still runs whisper.cpp's `whisper-cli`, so
  its `.gguf` must be a whisper.cpp-compatible Whisper model — GGUF conversions
  of other architectures (for example Qwen3-ASR) cannot be transcribed by it.
  New Hugging Face additions should use the repo browser flow below instead,
  which downloads pinned files into app-owned storage.
- Optional **vocabulary file** (`vocab.json`) for ONNX, **projector file**
  (`mmproj*.gguf`, required for `qwen3_asr`), and **extra arguments** (parsed
  with quote support, e.g. `--beam 5 --hotwords 'my words'` for the sidecar or
  `-ngl 99` forwarded to `llama-server` for Qwen3-ASR).
- Backend: `onnx`, `gguf`, `qwen3_asr`, `seamless`, or `custom_sidecar`.

Custom models are stored in the SQLite `models` table with `source_kind`
(`catalog` / `local_file` / `local_dir` / `hf_repo` / `hf_download`),
`backend`, `model_path`, optional `vocab_path`, `projector_path` and
`extra_args`, appear in the Transcribe engine dropdown next to catalog models
and `MockTranscriber`, and can be removed without touching catalog rows. The
same checks apply as for catalog models: local paths (and the projector and
main GGUF pair for Qwen3-ASR) are validated at registration and re-checked
before a job starts.

## Hugging Face repository models

The **Models** tab can browse a public (or `HF_TOKEN`-accessible) Hugging Face
repository, pick the files that this version can run, and download them into
app-owned storage without Python or `huggingface_hub`.

### Browse, add and download

1. Open **Models → Add custom model**, choose **Hugging Face** as the source,
   enter `owner/repo` and select **Check repository**. (`HF_TOKEN` is sent as a
   bearer token for gated/private repositories when set; it is never logged.)
2. The inspection pins the repository's current default-branch revision and
   lists every file with its role (**Main weights**, **Projector**,
   **Vocabulary**, **Other**), size and enabled/disabled reason. GGUF headers
   are range-probed to read `general.architecture`; nothing is downloaded yet.
3. Suggested files are pre-selected (the preferred main quant plus paired
   vocabulary or projector). Checkboxes stay editable, with exactly one main
   file and the paired vocabulary or projector the backend needs; the backend
   runtime, display name and optional extra arguments are editable.
4. **Add model** stores the registration as **Not installed** pinned to that
   revision — no files are downloaded until you press **Download**. The card
   shows **Downloading** progress and supports cancel.
5. Downloading fetches every pinned file into the model's app-owned folder,
   records actual sizes and SHA-256 digests, and marks the model **Installed**.
   Before each job, installed files are re-verified (existence, size and
   recorded checksum) and the model runs through the runtime for its backend.

### Supported repository shapes in v1

- **whisper.cpp GGUF single file** (`gguf` backend) — one `.gguf` whose
  architecture is `whisper`. It runs through the Python sidecar and needs
  `whisper-cli` (`brew install whisper.cpp`, or `ATHANSCRIBE_WHISPER_CLI`).
- **Qwen3-ASR GGUF** (`qwen3_asr` backend) — GGUF files whose architecture is
  `qwen3vl` or `qwen3-asr` (for example Raj-Burmese GGUFs). Select **one main
  quant** plus **exactly one `mmproj*.gguf` projector** (for example
  `mmproj-f16.gguf` or `Model.mmproj-f16.gguf`). Defaults prefer
  `Q4_K_M` → `Q8_0` → `Q5_K_M` for the main file and `mmproj-f16` →
  `mmproj-Q8_0` for the projector; both remain editable. The downloaded pair
  runs locally through llama.cpp's `llama-server` with no Python (see
  [Local inference](#local-inference)); install it with
  `brew install llama.cpp` or set `ATHANSCRIBE_LLAMA_SERVER`. Repositories
  without a projector explain that Qwen3-ASR needs one.
- **ONNX CTC pair** (`onnx` backend) — one `.onnx` file plus its
  `vocab.json` (or single `vocab*.json`) pair. Both are downloaded and the
  model runs through the native ONNX CTC runner with no Python.
- **Unsupported in v1 with an explained disabled reason** — split GGUF shards
  (repositories with only split shards say so), Whisper-ONNX folder exports,
  multiple ONNX files, ONNX without a vocabulary, GGUF architectures other
  than `whisper`/Qwen3-ASR, standalone `mmproj` files without a Qwen3-ASR main
  model, and supporting files (`config.json`, `.safetensors`, `.bin`/`.pt`,
  etc.). A repository that cannot run yet shows a short reason.

### Update, re-pick, uninstall and remove

- Update checks compare each `hf_download` model's pinned revision with its
  repository's current HEAD; they run best-effort and silently on startup, tab
  switches and **Refresh**, and show an **Update available** chip plus an
  **Update** action on the card.
- **Update** verifies the latest revision still has every recorded filename,
  downloads them into a staging folder, swaps the app-owned folder so stale
  files are removed (including a stale projector on a Qwen3-ASR pair), and
  updates the pinned revision, sizes, checksums and paths. Failures or
  cancellations leave the old files and record intact.
- If an upstream file vanished, **Update** opens the repository browser
  prefilled with the model name and still-available files; **Replace model
  files** updates the same model in place after downloading the new selection.
- **Uninstall** deletes the downloaded files (both files of a Qwen3-ASR pair
  together) and keeps the pinned registration and `hf_download` record, so the
  model can be downloaded again later. **Remove** deletes the registration and
  its app-owned folder. Local files outside the app folder are kept, and
  existing transcripts and job history are kept, but runs no longer reference
  the removed model — the transcript editor shows `MockTranscriber` for them.
- Old **legacy `hf_repo` models still work**: they keep resolving through the
  Python sidecar / `huggingface_hub` exactly as before, while models added
  through this browser use `hf_download` with local downloaded paths.

### Database compatibility and downgrading

Schema changes are additive. On startup the app also reconciles interrupted
model replacements: stale `.hf-…-update-*` staging folders are removed and a
`.hf-…-old-*` backup is restored when the active folder no longer matches the
database record. This version's model list skips rows with unsupported future
`source_kind`/`backend` values with a warning instead of failing the whole
list. Older builds that predate `hf_download` and `qwen3_asr` cannot decode
those enum values and fail to load their entire model list, so before
downgrading to such a build either restore a pre-upgrade database snapshot or
remove every incompatible registration in the newer app — all downloaded
Hugging Face models and any local `qwen3_asr` models. Uninstalling model files
or merely backing up the current database does not make it readable by the
older build; a backup of the current database is only a recovery precaution.

### Tool requirements and hints

`gguf` models need `whisper-cli` (`brew install whisper.cpp`) and `qwen3_asr`
models need `llama-server` (`brew install llama.cpp`). The app checks both on
the process `PATH` (or via `ATHANSCRIBE_WHISPER_CLI` /
`ATHANSCRIBE_LLAMA_SERVER`) without executing them: model cards show a
contextual hint only for models whose backend needs the missing tool, and the
Transcribe engine hint repeats it for the selected model. Native ONNX, mock
and other models need neither tool and show no hint. There is no global
startup banner for these tools — the existing ffmpeg/ffprobe startup notice is
unchanged — and starting a job still fails with the actionable missing-tool
error naming the executable and how to install or point to it.

### Extra arguments

The optional **extra arguments** field accepts shell-like quoting. For
Qwen3-ASR models the parsed arguments are appended to the `llama-server`
command line, so GPU offload flags such as `-ngl 99` or `--ctx-size 4096`
work; for sidecar backends they are forwarded to the sidecar script.

Licenses for user-added Hugging Face models are stored as
`User-provided (check upstream license)` and shown on the card; check upstream
terms before commercial use.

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
