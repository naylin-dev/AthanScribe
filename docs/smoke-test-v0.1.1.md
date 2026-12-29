# AthanScribe v0.1.1 — real-weight smoke test checklist

Run this manually before tagging `v0.1.1`. Version manifests are bumped to
`0.1.1` for the v0.1.1 batch; do not tag or publish from this checklist.

Prerequisites: `ffmpeg` and `ffprobe` on `PATH`; the app's data directory
(`$HOME/Library/Application Support/org.athanscribe.app` on macOS) or the
equivalent app-data path on Windows/Linux; one real Burmese audio clip of at
least 2 s (16 kHz mono PCM WAV is the normalized form used by the runners).

Paths below use macOS; substitute your platform's app-data path.

## 1. Native ONNX CTC — `thura2/freococo-myanmar-asr-onnx`

Automated + recorded on this Mac (2026-12-29, macOS arm64, Apple Silicon):

- [x] Model files already installed in app-owned storage:
  `.../models/thura2-freococo-myanmar-asr-onnx/freococo.onnx` (78,115,082 B)
  and `.../vocab.json` (60,989 B).
- [x] SHA-256 matches the verified catalog digests:
  - `freococo.onnx` → `07f445eb6fd7b558e3d59accd8bdbd579f4af13ef15cd2efb8d271eca0209a3c`
  - `vocab.json` → `5154e188dec1e665f0d6411f003ba91bbdf62757f45c5188f39d018e058a4e8e`
- [x] Real 4.0 s Burmese clip (first 4 s of an existing job's audio) converted
  with `ffmpeg` to 16 kHz mono `pcm_s16le` WAV and transcribed through
  `OnnxCtcTranscriber`:
  - Test: `cargo test -p athanscribe-core real_freococo_model_runs_when_configured -- --nocapture`
  - Result: `test asr::onnx::tests::real_freococo_model_runs_when_configured ... ok`,
    finished in **4.08 s** for model load + 4 s clip inference (13 s total
    including a 7.76 s compile).
  - Actual unedited Rust Debug output:
    ```text
    freococo native transcript: "ခ ရ\u{102e}း သ\u{103d}ား တယ\u{103a} ဖ ရ\u{1030}း ပ\u{103d}\u{1032} ဖ\u{102e} ဆ\u{102d}\u{102f} တာ ဟော\u{1037} န\u{102e} က\u{102d}\u{102f} လေ\u{1037} လာ တ\u{1032}\u{1037} ပ ညာ ရပ\u{103a} တစ\u{103a} ခ\u{102f}"
    ```

Repeatable commands:

```sh
MODEL="$HOME/Library/Application Support/org.athanscribe.app/models/thura2-freococo-myanmar-asr-onnx/freococo.onnx"
VOCAB="$HOME/Library/Application Support/org.athanscribe.app/models/thura2-freococo-myanmar-asr-onnx/vocab.json"
shasum -a 256 "$MODEL" "$VOCAB"

# Replace the input with your real Burmese clip (>= 2 s, speech).
ffmpeg -y -i /path/to/burmese-clip.m4a -ss 0 -t 4 -ar 16000 -ac 1 -c:a pcm_s16le /tmp/athanscribe-smoke-clip.wav
ATHANSCRIBE_TEST_ONNX_MODEL="$MODEL" \
ATHANSCRIBE_TEST_ONNX_VOCAB="$VOCAB" \
ATHANSCRIBE_TEST_ONNX_AUDIO=/tmp/athanscribe-smoke-clip.wav \
cargo test -p athanscribe-core real_freococo_model_runs_when_configured -- --nocapture
```

Manual UI checks still to run (unchecked):

- [ ] Fresh download from **Models** tab for `thura2/freococo-myanmar-asr-onnx`
  succeeds (SHA-256 is verified internally; a mismatch fails the install with
  a checksum error) and the card shows the app-owned paths. Delete the model
  folder or use a clean data dir to test a fresh download; do not delete the
  only copy of the model while offline. `Download` → `Downloading` →
  `Installed`.
- [ ] **Transcribe**: pick a ≥ 2 s Burmese clip, select
  `Freococo Myanmar ASR (ONNX, verified)`, start the job and confirm a
  completed transcript appears (native ONNX path, no Python).
- [ ] **Edit a segment**: change one word, save, confirm the card shows
  `Edited`; click `View raw text` and confirm `raw_text` is unchanged; click
  `Reset to raw` and confirm the original returns.
- [ ] **Unicode ↔ Zawgyi**: toggle `Zawgyi` in the toolbar and confirm the
  preview changes and becomes read-only; switch back to `Unicode` to edit.
- [ ] **Export**: open `Export…` and save SRT, TXT, JSON and DOCX for the same
  transcript; confirm each file opens (DOCX lists Noto Sans MM as its font
  option). Quick checks:
  ```sh
  ls -l ~/Desktop/transcript.*
  head -n 12 ~/Desktop/transcript.srt
  python3 -m json.tool ~/Desktop/transcript.json > /dev/null && echo "json ok"
  ```
  Core-level export check recorded on this Mac (2026-12-29): the real stored
  transcript of job `94274d0c-1080-4182-b6e6-d1e45e4500f7` (run
  `abe47af9-dd5f-424d-a594-1e192e8efbb1`, 20.544 s, `raw_text` 892 chars) was
  exported through `export_to_file` for all four formats, plus a Zawgyi SRT:
  - SRT: starts `1` / `00:00:00,000 --> 00:00:20,544`, lines wrapped at 42 chars.
  - TXT: header carries Job/Run/Model ID/Duration/Encoding, then
    `[00:00:00,000 --> 00:00:20,544] Speaker 1: …`.
  - JSON: `python3 -m json.tool` passes; segment keeps `raw_text` unchanged
    (`display_text == raw_text`, `edited_text: null`, `speaker: "Speaker 1"`).
  - DOCX: valid zip (24,557 B) with `word/document.xml` containing the
    transcript text, job/run metadata and `Noto Sans Myanmar` font slots.
  - Zawgyi SRT differs byte-wise from the Unicode SRT while preserving length
    and cue timing.
  The GUI `Export…` dialog itself was not clicked; that remains unchecked.

## 2. Qwen3-ASR — `llama-server`

Environment on this Mac (2026-12-29): `llama-server` is installed
(`/opt/homebrew/bin/llama-server`, version 1.2.0 build 13368, commit
7b923e60b1), but no local Qwen3 GGUF + `mmproj` projector is present in the
app models folder (only `thura2-freococo-myanmar-asr-onnx`), so the real-model
clip run is left for you.

- [x] **CPU-only defaults** verified by automated test:
  `cargo test -p athanscribe-core llama_server_waits_for_health_and_forwards_command_arguments -- --nocapture`
  → passed in 0.81 s; asserts the spawned command line contains `-ngl 0` and
  `--no-mmproj-offload`, placed before extra user arguments.
- [x] **Missing-binary error** verified by automated test:
  `cargo test -p athanscribe-core qwen3_asr_startup_failure_reports_stderr_and_missing_binary_is_actionable -- --nocapture`
  → passed in 0.87 s; the error names `llama-server`, `brew install
  llama.cpp` and `ATHANSCRIBE_LLAMA_SERVER`, and asserts the crashed-server
  stderr path too. For the UI hint, launch with
  `ATHANSCRIBE_LLAMA_SERVER=/nonexistent/llama-server npm run tauri dev` and
  start a Qwen3-ASR job; the missing tool should be reported before job start.
- [ ] Inspect and download a Qwen3-ASR GGUF repository through **Models → Add
  custom model → Hugging Face** (one main quant + one `mmproj*.gguf`
  projector), or register a local main GGUF + projector with backend
  `Qwen3-ASR GGUF (llama.cpp)`, then transcribe a ≥ 2 s Burmese clip with the
  Qwen3-ASR model selected. While the job runs, confirm `llama-server` starts
  with the CPU-only defaults (plus `-m <main.gguf> --mmproj <mmproj.gguf>
  --host 127.0.0.1 --port <ephemeral>`), e.g. with extra arguments empty:
  ```sh
  pgrep -fl llama-server
  ```
- [ ] Optional GPU offload: set extra arguments `-ngl 99 --mmproj-offload` on
  the model and confirm the flags are appended to the command line.

## 3. Python sidecar — `athanscribe_sidecar.py`

The bundled script lives at
`$HOME/Library/Application Support/org.athanscribe.app/sidecar/athanscribe_sidecar.py`.

Environment on this Mac (2026-12-29): the system `python3` is 3.15 without
`onnxruntime`/`numpy`/`soundfile`, and onnxruntime has no 3.15 wheel yet; the
worker check ran with a temporary Python 3.12 venv
(`/tmp/athanscribe-sidecar-venv`: numpy 2.6.0, onnxruntime 1.32.0, soundfile
0.14.0). `whisper-cli` is not installed, so the `gguf` sidecar path was not
run.

- [x] **Worker mode**, one real clip (`/tmp/athanscribe-smoke-clip.wav`, 4.0 s
  16 kHz mono PCM, from an existing Burmese job):
  ```sh
  printf '{"chunk_index":0,"audio":"/tmp/athanscribe-smoke-clip.wav","start_ms":0,"end_ms":4000,"language":"my"}\n' \
    | /tmp/athanscribe-sidecar-venv/bin/python crates/athanscribe-core/sidecar/athanscribe_sidecar.py \
        --worker --backend onnx \
        --model "$HOME/Library/Application Support/org.athanscribe.app/models/thura2-freococo-myanmar-asr-onnx/freococo.onnx" \
        --vocab "$HOME/Library/Application Support/org.athanscribe.app/models/thura2-freococo-myanmar-asr-onnx/vocab.json"
  ```
  Exit 0 in **0.905 s** total (Python startup + model load + inference);
  stdout:
  ```json
  {"ready": true}
  {"chunk_index": 0, "segments": [{"start_ms": 0, "end_ms": 4000, "text": "ကိုး", "speaker": null}]}
  ```
  Direct protocol check with the app's bundled script in your environment:
  ```sh
  printf '{"chunk_index":0,"audio":"/tmp/athanscribe-smoke-clip.wav","start_ms":0,"end_ms":4000,"language":"my"}\n' \
    | python3 "$HOME/Library/Application Support/org.athanscribe.app/sidecar/athanscribe_sidecar.py" \
        --worker --backend onnx --model /path/to/freococo.onnx --vocab /path/to/vocab.json
  ```
  For an ONNX CTC model with a `vocab.json`, the sidecar needs `onnxruntime`,
  `numpy`, `soundfile`; for a whisper.cpp GGUF it needs `whisper-cli` on
  `PATH` or `ATHANSCRIBE_WHISPER_CLI`. To exercise the app's sidecar route
  with a real clip, start the app with `ATHANSCRIBE_PYTHON=<venv
  python>` and transcribe with a model that routes through the Python sidecar
  (a legacy `hf_repo` model, a `gguf` model, or an `onnx` model without a
  vocab file); confirm a transcript appears.
- [x] **Mid-job cancellation** verified by automated tests (the GUI Cancel
  button was not clicked manually):
  - `cargo test -p athanscribe-core sidecar_worker_cancellation_kills_process_promptly -- --nocapture`
    → passed in 0.07 s: cancels mid-chunk, returns `Cancelled`, worker process
    is gone.
  - `cargo test -p athanscribe-core pipeline_sidecar_worker_cancel_marks_job_cancelled_and_reaps_worker -- --nocapture`
    → passed in 0.45 s: real Python worker + `run_pipeline` with external
    cancel token; job and run are persisted as `Cancelled`, no segments are
    written, and the worker PID is no longer alive.
- [x] **`custom_sidecar` without `ATHANSCRIBE_SIDECAR_SCRIPT`** verified:
  - Direct reference script check (valid existing model file so it reaches
    backend selection): exit code 2, stderr:
    `The reference sidecar has no built-in implementation for --backend custom_sidecar. Point ATHANSCRIBE_SIDECAR_SCRIPT at your own script that implements the AthanScribe JSON protocol.`
  - App path: `cargo test -p athanscribe --lib custom_sidecar_without_script_reports_actionable_error -- --nocapture`
    → passed in 0.01 s; `build_transcriber` fails before launching the sidecar
    with an error containing `custom_sidecar`, `ATHANSCRIBE_SIDECAR_SCRIPT`,
    and the single-spaced `configured; set ATHANSCRIBE_SIDECAR_SCRIPT` hint.
    The double-space typo in that message was fixed in `src-tauri/src/commands.rs`.

## 4. Startup recovery

- [x] **Stale catalog rows pruned on startup** verified by automated tests:
  - `cargo test -p athanscribe --lib initialize_prunes_stale_catalog_rows_and_keeps_user_models -- --nocapture`
    → passed in 0.01 s: seeds stale `omniasr-burmese-gguf` catalog row,
    installed catalog row, custom `local_file` row and `hf_download` row;
    `AppState::initialize` removes only the stale uninstalled catalog row.
  - `cargo test -p athanscribe-core register_catalog_prunes_stale_uninstalled_catalog_rows -- --nocapture`
    → passed: same guarantees at the `register_catalog` level including an
    uninstalled `hf_download` row.
- [x] **Interrupted jobs / work dirs on restart** verified by automated tests:
  - `cargo test -p athanscribe --lib state::tests -- --nocapture` → 5 passed
    in 0.03 s:
    `initialize_reconciles_jobs_left_running_by_a_previous_process` (statuses
    and `INTERRUPTED_JOB_MESSAGE`, completed job untouched, idempotent second
    start), `initialize_removes_stale_job_work_dirs`, startup prune, lock
    handling and model ops.
- [x] **Interrupted model generations** verified by automated tests:
  - `cargo test -p athanscribe-core reconcile_model_generations -- --nocapture`
    → 3 passed in 0.05 s: stale `.update` staging removed, `.old` backup
    restored when the active folder no longer matches, matching active folder
    kept, partial uncommitted download removed.
- [ ] **Interrupted `hf_download` model update/download (GUI)**: start a Hugging
  Face model update or download, quit/crash the app mid-way, relaunch, and
  confirm on startup:
  - no stale `.{slug}-update-*` staging folders remain under the models
    folder;
  - a `.{slug}-old-*` backup is restored if the active folder no longer
    matches the database record;
  - the model card shows a consistent `Installed` / `Not installed` state and
    the app can download again.
- [ ] **Interrupted first-time catalog download (GUI)**: kill the app during a
  catalog model download, relaunch, confirm the model stays `Not installed`,
  and download it again; it should complete to `Installed` with no leftover
  `.part` files blocking the retry:
  ```sh
  find "$HOME/Library/Application Support/org.athanscribe.app/models" -name '*.part'
  ```
- [x] Inspect the data directory after relaunch (recorded on this Mac,
  2026-12-29 14:58, after launching a `0.1.1` build over the existing data
  directory):
  ```sh
  ls -la "$HOME/Library/Application Support/org.athanscribe.app/models"
  sqlite3 "$HOME/Library/Application Support/org.athanscribe.app/athanscribe.db" \
    "select id, source_kind, installed from models; select id, status from jobs order by created_at desc limit 5;"
  ```
  - Models folder holds only `thura2-freococo-myanmar-asr-onnx/`
    (`freococo.onnx`, `vocab.json`); `find … -name '*.part'` returns nothing.
  - `models` rows after startup: `thura2/freococo-myanmar-asr-onnx|catalog|1`,
    `freococo/myanmar_asr|catalog|0`,
    `hf-be884c26-7d2b-4371-8866-6360cf6fbb54|hf_download|0`. The stale
    `omniasr-burmese-gguf`, `whisper-small-myanmar-onnx` and
    `seamless-m4t-v2-large` catalog rows present in this database before the
    upgrade were pruned on startup, while the uninstalled catalog row and the
    uninstalled `hf_download` row were kept.
  - Latest jobs shown: `completed`, `cancelled`, `completed`, `failed`,
    `failed` (no job left in a running state).

## Sign-off

Record date, OS/arch, model files (name + size + SHA-256) and the clip used
for each backend; attach transcript/export outputs or note where they were
saved. The manifest version bump to `0.1.1` is already done; only after all
four sections pass should the combined `v0.1.1` batch be tagged and released.
