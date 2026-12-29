# AthanScribe v0.1.1 — real-weight smoke test checklist

Run this manually before tagging `v0.1.1`. Versions stay at `0.1.0` until the
whole batch is ready; do not tag or publish from this checklist.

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

## 2. Qwen3-ASR — `llama-server`

- [ ] Inspect and download a Qwen3-ASR GGUF repository through **Models → Add
  custom model → Hugging Face** (one main quant + one `mmproj*.gguf`
  projector), or register a local main GGUF + projector with backend
  `Qwen3-ASR GGUF (llama.cpp)`. The installed `llama-server` must be on `PATH`
  (`brew install llama.cpp`) or `ATHANSCRIBE_LLAMA_SERVER` set.
- [ ] Transcribe a ≥ 2 s Burmese clip with the Qwen3-ASR model selected.
  While the job runs, confirm `llama-server` starts with the CPU-only defaults
  `-ngl 0 --no-mmproj-offload` (plus `-m <main.gguf> --mmproj <mmproj.gguf>
  --host 127.0.0.1 --port <ephemeral>`), e.g. with extra arguments empty:
  ```sh
  pgrep -fl llama-server
  ```
- [ ] Optional GPU offload: set extra arguments `-ngl 99 --mmproj-offload` on
  the model and confirm the flags are appended to the command line.
- [ ] Missing-tool error: launch with the binary hidden, e.g.
  `ATHANSCRIBE_LLAMA_SERVER=/nonexistent/llama-server npm run tauri dev`, and
  start a Qwen3-ASR job; confirm a clear actionable error names the missing
  tool and how to install or point to it (and the model card / engine hint
  warns before starting).

## 3. Python sidecar — `athanscribe_sidecar.py`

The bundled script lives at
`$HOME/Library/Application Support/org.athanscribe.app/sidecar/athanscribe_sidecar.py`.

- [ ] **Worker mode**, one real clip:
  - For an ONNX CTC model with a `vocab.json`, the sidecar needs
    `onnxruntime`, `numpy`, `soundfile` (`python3 -m pip install onnxruntime
    numpy soundfile`); for a whisper.cpp GGUF it needs `whisper-cli` on `PATH`
    or `ATHANSCRIBE_WHISPER_CLI`.
  - Start the app with `ATHANSCRIBE_PYTHON=python3` and transcribe the clip
    with a model that routes through the Python sidecar (for example a legacy
    `hf_repo` model, a `gguf` model, or an `onnx` model without a vocab file);
    confirm a transcript appears.
  - Direct protocol check (worker should print `{"ready": true}` and answer
    one JSON line per request):
    ```sh
    printf '{"chunk_index":0,"audio":"/tmp/athanscribe-smoke-clip.wav","start_ms":0,"end_ms":4000,"language":"my"}\n' \
      | python3 "$HOME/Library/Application Support/org.athanscribe.app/sidecar/athanscribe_sidecar.py" \
          --worker --backend onnx --model /path/to/freococo.onnx --vocab /path/to/vocab.json
    ```
- [ ] **Mid-job cancellation**: start a longer sidecar job, press **Cancel** in
  the app, and confirm the worker process is killed, the job is marked
  cancelled in **Jobs**, and no `athanscribe_sidecar` process remains
  (`pgrep -fl athanscribe_sidecar.py`).
- [ ] **`custom_sidecar` without `ATHANSCRIBE_SIDECAR_SCRIPT`**: register a
  custom model with backend `Custom sidecar script`, start a job with
  `ATHANSCRIBE_SIDECAR_SCRIPT` unset, and confirm the job fails before any
  sidecar process starts with the configuration error pointing to
  `ATHANSCRIBE_SIDECAR_SCRIPT`. Running the reference script directly with
  `--backend custom_sidecar` also exits with that hint (it has no
  `custom_sidecar` implementation).

## 4. Startup recovery

- [ ] **Interrupted `hf_download` model update/download**: start a Hugging Face
  model update or download, quit/crash the app mid-way, relaunch, and confirm
  on startup:
  - no stale `.{slug}-update-*` staging folders remain under the models
    folder;
  - a `.{slug}-old-*` backup is restored if the active folder no longer
    matches the database record;
  - the model card shows a consistent `Installed` / `Not installed` state and
    the app can download again.
- [ ] **Interrupted first-time catalog download**: kill the app during a
  catalog model download, relaunch, confirm the model stays `Not installed`,
  and download it again; it should complete to `Installed` with no leftover
  `.part` files blocking the retry:
  ```sh
  find "$HOME/Library/Application Support/org.athanscribe.app/models" -name '*.part'
  ```
- [ ] **Interrupted transcription job**: start a job, kill the app while it is
  running, relaunch, and confirm the job is reconciled to a terminal state
  (or surfaced with the interrupted-job message) instead of staying
  `running` forever; existing transcripts in **Jobs** remain readable.
- [ ] Inspect the data directory after relaunch:
  ```sh
  ls -la "$HOME/Library/Application Support/org.athanscribe.app/models"
  sqlite3 "$HOME/Library/Application Support/org.athanscribe.app/athanscribe.db" \
    "select id, source_kind, installed from models; select id, status from jobs order by created_at desc limit 5;"
  ```

## Sign-off

Record date, OS/arch, model files (name + size + SHA-256) and the clip used
for each backend; attach transcript/export outputs or note where they were
saved. Only after all four sections pass should the combined `v0.1.1` batch
bump the versions and cut a release.
