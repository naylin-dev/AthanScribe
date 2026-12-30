# Local inference

How AthanScribe runs Burmese speech-to-text on your machine: which engines
exist, what each one needs, and how to register your own models. For the model
catalog and Hugging Face repository downloads, see [Models](models.md). For
development setup, see [Development](development.md).

## Runtime requirements

- `ffmpeg` and `ffprobe` on `PATH`: used at runtime for audio probing and
  transcoding to 16 kHz mono PCM WAV. **The app does not bundle ffmpeg binaries
  yet**; install it with Homebrew (`brew install ffmpeg`), your package manager
  (Linux), or from ffmpeg.org (Windows). Without it, jobs fail with a clear
  "required tool `ffprobe` was not found on PATH" error.
- **Local and downloaded ONNX models with a vocabulary** run in Rust without
  Python. The default `onnx` feature of `athanscribe-core` enables the `ort`
  crate. On macOS, the binary links ONNX Runtime statically.
- **Qwen3-ASR GGUF models with a projector** run in Rust through llama.cpp's
  `llama-server` without Python (see [Engines](#engines)).
- **TinyASR models** run natively in Rust through the pinned `tinyasr` crate
  without Python. The curated `telegrammessenger/tinyasr-my` entry ships
  `my.tzf.gz` and its sibling `silero_vad.onnx.gz`; both are decompressed in
  memory and loaded in-process (see [Engines](#engines)).
- **Optional backend CLIs**: `whisper-cli` from whisper.cpp for `gguf` models
  (`brew install whisper.cpp`) and `llama-server` from llama.cpp for Qwen3-ASR
  models (`brew install llama.cpp`). Only models using those backends need
  them; model cards and the Transcribe engine hint warn when the needed tool
  is missing, and starting a job still reports an actionable missing-tool
  error.
- **Python sidecar models** require `python3` on `PATH` and the packages
  listed below. This includes legacy Hugging Face repo (`hf_repo`) models
  (including ONNX ones with a vocabulary). `MockTranscriber` needs nothing.

## Engines

`create_and_start_job` routes by the engine picked in the Transcribe tab:

- **MockTranscriber**: deterministic offline Burmese sample output for tests
  and UI work.
- **Local ONNX models and downloaded ONNX + vocab pairs (`hf_download`)**:
  models with a nonempty `vocab_path` run in-process through the Rust `ort`
  ONNX Runtime runner (`OnnxCtcTranscriber`) with zero Python dependencies.
  It feeds normalized 16 kHz mono WAV chunks to the graph as f32
  `[1, samples]` and decodes CTC output (i64 syllable ids or f32 logits:
  collapse repeats, drop blank 0, look up in `vocab.json`, join with spaces;
  clips under 0.5 s return empty). This is the path used by
  `thura2/freococo-myanmar-asr-onnx`, local custom ONNX models registered
  with a vocabulary, and Hugging Face ONNX + vocab downloads. Legacy
  `hf_repo` registrations still run through the Python sidecar.
- **Qwen3-ASR GGUF models with a projector (`qwen3_asr`)**: run in Rust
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
- **TinyASR models (`tiny_asr`)**: run in Rust in-process through the
  `tinyasr` crate with no Python dependency. The catalog entry
  `telegrammessenger/tinyasr-my` downloads `my.tzf.gz` plus its sibling
  `silero_vad.onnx.gz` into the model folder. Before a job the backend checks
  both the model file and the sibling Silero VAD file; `TinyAsrTranscriber`
  decompresses them with `flate2` gzip readers, loads `tinyasr::Models` with
  threads capped at `min(available_parallelism, 4)`, and runs the full-context
  `Transcription` pass (beam 4) over each normalized 16 kHz WAV chunk. Decoded
  words honor the `join` flag, empty pieces are dropped, and segment start/end
  times are offset to the job timeline and clamped to the chunk span. A failed
  language match (the language must be one the model names, for Burmese `my`)
  or corrupt model/gzip data is reported as an actionable error. Cancellation
  is checked before and after each chunk's blocking inference.
- **Other installed models** (Seamless, whisper.cpp GGUF, ONNX without a
  vocabulary, custom sidecars, and all legacy `hf_repo` registrations). Run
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

Python sidecar requirements by backend (skip this table for native ONNX CTC,
TinyASR and Qwen3-ASR llama.cpp models):

| Backend | Script mode | Needs |
| --- | --- | --- |
| `seamless` (Python sidecar) | SeamlessM4T v2 | `transformers`, `torch`, `soundfile` |
| `onnx` without `--vocab` | Whisper fine-tune ONNX | `optimum[onnxruntime]`, `transformers` |
| `onnx` with `--vocab` | CTC models (local models run natively; sidecar used for HF repo ids) | `onnxruntime`, `numpy`, `soundfile` |
| `gguf` (GGUF) | whisper.cpp | `whisper-cli` on `PATH` or `ATHANSCRIBE_WHISPER_CLI` |
| `custom_sidecar` | Model folder's `transcribe.py`/`model.py`, or your own script | `torch`, `torchaudio`, `numpy`, `safetensors` for a model folder, or `ATHANSCRIBE_SIDECAR_SCRIPT` implementing the JSON protocol |

**Python version compatibility:** the sidecar ONNX CTC path was smoke-tested
with **Python 3.12**, `numpy 2.6.0`, `onnxruntime 1.32.0` and `soundfile
0.14.0`. Newer system Pythons (for example **Python 3.15**) may not have
prebuilt `onnxruntime` wheels yet, so use a Python 3.12 virtual environment
for sidecar backends. Native `thura2/freococo-myanmar-asr-onnx` needs no
Python. It runs in-process in Rust via `ort` (`OnnxCtcTranscriber`).

The sidecar accepts optional `--vocab <path>` (vocabulary/tokenizer file) and
ignores unknown extra arguments, so custom wrappers and future flags stay
compatible. Custom scripts set through `ATHANSCRIBE_SIDECAR_SCRIPT` run the
one-shot protocol above (one process per chunk); the bundled reference script
is the one launched with `--worker`. The `custom_sidecar` backend can load a
model folder's own `transcribe.py`/`model.py` (for example an upstream
`freococo/myanmar_asr` folder) and run its ASR class on CPU, which needs
`torch`, `torchaudio`, `numpy` and `safetensors` installed for the sidecar's
Python. Point `ATHANSCRIBE_SIDECAR_SCRIPT` at a script of your own to replace
it for every custom-sidecar model (see the protocol above); user-registered
`custom_sidecar` models need that variable set (point it at the bundled script
to use this folder loader). The ONNX CTC path decodes
per-frame syllable ids greedily (collapse repeats, drop blank id 0, look up in
`vocab.json`, join syllables with spaces) and returns an empty transcript for
clips under 0.5 s, matching upstream.

Environment overrides: `ATHANSCRIBE_PYTHON` (interpreter, default `python3`),
`ATHANSCRIBE_SIDECAR_SCRIPT` (custom script path), `ATHANSCRIBE_WHISPER_CLI`
(whisper.cpp `whisper-cli` binary), `ATHANSCRIBE_LLAMA_SERVER` (llama.cpp
`llama-server` binary), `ATHANSCRIBE_SIDECAR_TIMEOUT_SECS` (per-chunk sidecar
timeout in seconds, default 600; a hung sidecar is killed and reported as a
timeout error), `ATHANSCRIBE_QWEN3_TIMEOUT_SECS` (Qwen3-ASR startup and
per-chunk timeout in seconds, default 600; a hung request kills and reaps
`llama-server` and reports the chunk and setting). The backend tool overrides
are also honoured by the availability hints. A cancel request kills the
running sidecar or `llama-server` child promptly; a native ONNX or TinyASR
inference call is blocking, so cancellation takes effect once the current
chunk's inference returns.

`LocalModelRunner` in `asr/runners.rs` is a documented stub kept for future
in-process work; the active native paths are `OnnxCtcTranscriber`,
`TinyAsrTranscriber` and `Qwen3AsrTranscriber`. The desktop app selects them
directly for local inference in [`build_transcriber`](../src-tauri/src/commands.rs).

## Bring-your-own (custom) models

The **Models** tab can register local bring-your-own models and keeps legacy
Hugging Face repo rows working:

- **Local model file**: point at a `.onnx`, `.gguf`, `.bin`, `.safetensors` …
  file on disk. For the `qwen3_asr` backend this must be a local main `.gguf`
  file paired with a projector file below.
- **Local model folder**: point at a directory of weights/config files.
- **Legacy Hugging Face repo (`hf_repo`)**: an `owner/repo` id resolved by the
  Python sidecar at transcription time (needs network/Hub access and the right
  Python packages). Seamless and Whisper-ONNX pass the id straight to
  `from_pretrained`; ONNX-CTC and GGUF download the model file at startup via
  `huggingface_hub` (use `owner/repo/<file>` when the repo holds several files,
  e.g. GGUF quants; else the only `.onnx`/`.gguf` file or the single `Q4_K_M`
  quant is used). The GGUF backend still runs whisper.cpp's `whisper-cli`, so
  its `.gguf` must be a whisper.cpp-compatible Whisper model. GGUF conversions
  of other architectures (for example Qwen3-ASR) cannot be transcribed by it.
  New Hugging Face additions should use the repo browser flow in
  [Models](models.md#hugging-face-repository-models) instead, which downloads
  pinned files into app-owned storage.
- Optional **vocabulary file** (`vocab.json`) for ONNX, **projector file**
  (`mmproj*.gguf`, required for `qwen3_asr`), and **extra arguments** (parsed
  with quote support, e.g. `--beam 5 --hotwords 'my words'` for the sidecar or
  `-ngl 99` forwarded to `llama-server` for Qwen3-ASR).
- Backend: `onnx`, `gguf`, `qwen3_asr`, `seamless`, or `custom_sidecar`.
  `tiny_asr` is catalog-only in v1; its custom model form does not record the
  sibling Silero VAD file yet.

Custom models are stored in the SQLite `models` table with `source_kind`
(`catalog` / `local_file` / `local_dir` / `hf_repo` / `hf_download`),
`backend`, `model_path`, optional `vocab_path`, `projector_path` and
`extra_args`, appear in the Transcribe engine dropdown next to catalog models
and `MockTranscriber`, and can be removed without touching catalog rows. The
same checks apply as for catalog models: local paths (and the projector and
main GGUF pair for Qwen3-ASR) are validated at registration and re-checked
before a job starts.

## Tool requirements and hints

`gguf` models need `whisper-cli` (`brew install whisper.cpp`) and `qwen3_asr`
models need `llama-server` (`brew install llama.cpp`). The app checks both on
the process `PATH` (or via `ATHANSCRIBE_WHISPER_CLI` /
`ATHANSCRIBE_LLAMA_SERVER`) without executing them: model cards show a
contextual hint only for models whose backend needs the missing tool, and the
Transcribe engine hint repeats it for the selected model. Native ONNX, TinyASR,
mock and other models need neither tool and show no hint. There is no global
startup banner for these tools. The existing ffmpeg/ffprobe startup notice is
unchanged, and starting a job still fails with the actionable missing-tool
error naming the executable and how to install or point to it.

## Extra arguments

The optional **extra arguments** field accepts shell-like quoting. For
Qwen3-ASR models the parsed arguments are appended to the `llama-server`
command line, so GPU offload flags such as `-ngl 99` or `--ctx-size 4096`
work; for sidecar backends they are forwarded to the sidecar script.
