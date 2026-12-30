# Models

AthanScribe's curated model catalog, how Hugging Face repositories are
inspected and downloaded, and the licenses that apply. For how each backend
runs, see [Local inference](inference.md). For the model catalog rules
contributors follow, see [CONTRIBUTING](../CONTRIBUTING.md#model-catalog-rules).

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
   revision. No files are downloaded until you press **Download**. The card
   shows **Downloading** progress and supports cancel.
5. Downloading fetches every pinned file into the model's app-owned folder,
   records actual sizes and SHA-256 digests, and marks the model **Installed**.
   Before each job, installed files are re-verified (existence, size and
   recorded checksum) and the model runs through the runtime for its backend.

### Supported repository shapes in v1

- **whisper.cpp GGUF single file** (`gguf` backend): one `.gguf` whose
  architecture is `whisper`. It runs through the Python sidecar and needs
  `whisper-cli` (`brew install whisper.cpp`, or `ATHANSCRIBE_WHISPER_CLI`).
- **Qwen3-ASR GGUF** (`qwen3_asr` backend): GGUF files whose architecture is
  `qwen3vl` or `qwen3-asr` (for example Raj-Burmese GGUFs). Select **one main
  quant** plus **exactly one `mmproj*.gguf` projector** (for example
  `mmproj-f16.gguf` or `Model.mmproj-f16.gguf`). Defaults prefer
  `Q4_K_M` → `Q8_0` → `Q5_K_M` for the main file and `mmproj-f16` →
  `mmproj-Q8_0` for the projector; both remain editable. The downloaded pair
  runs locally through llama.cpp's `llama-server` with no Python (see
  [Local inference](inference.md#engines)); install it with
  `brew install llama.cpp` or set `ATHANSCRIBE_LLAMA_SERVER`. Repositories
  without a projector explain that Qwen3-ASR needs one.
- **ONNX CTC pair** (`onnx` backend): one `.onnx` file plus its
  `vocab.json` (or single `vocab*.json`) pair. Both are downloaded and the
  model runs through the native ONNX CTC runner with no Python.
- **TinyASR (`tiny_asr`)**: catalog-only in v1. The curated
  `telegrammessenger/tinyasr-my` entry pairs `my.tzf.gz` (35,838,550 B) with
  its sibling `silero_vad.onnx.gz` (1,936,861 B); both are downloaded into the
  model's app-owned folder, decompressed in memory and run natively without
  Python. The Hugging Face browser backend selector does not offer `tiny_asr`
  yet because its upload form does not record the sibling VAD file.
- **Unsupported in v1 with an explained disabled reason**: split GGUF shards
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
  the removed model. The transcript editor shows `MockTranscriber` for them.
- Old **legacy `hf_repo` models still work**: they keep resolving through the
  Python sidecar / `huggingface_hub` exactly as before, while models added
  through this browser use `hf_download` with local downloaded paths.

Licenses for user-added Hugging Face models are stored as
`User-provided (check upstream license)` and shown on the card; check upstream
terms before commercial use.

### Database compatibility and downgrading

Schema changes are additive. On startup the app also reconciles interrupted
model replacements: stale `.hf-…-update-*` staging folders are removed and a
`.hf-…-old-*` backup is restored when the active folder no longer matches the
database record. This version's model list skips rows with unsupported future
`source_kind`/`backend` values with a warning instead of failing the whole
list. Older builds (including early pre-`0.1.0` builds) that predate
`hf_download`, `qwen3_asr` and `tiny_asr` cannot decode those enum values and
fail to load their entire model list. Before downgrading to such a build, back
up `athanscribe.db` and restore a pre-upgrade database snapshot. Removing
incompatible registrations in the newer app covers downloaded Hugging Face
(`hf_download`) models and local `qwen3_asr` models, but it is not enough for
the TinyASR catalog row: `telegrammessenger/tinyasr-my` is re-inserted on
startup, catalog rows cannot be removed from the app, and uninstalling only
keeps the row, so a build that cannot decode `tiny_asr` needs the snapshot
fallback. Alternatively, with the app closed, open the database in `sqlite3`,
enable foreign keys on that connection, and delete the catalog row so the
schema's `ON DELETE SET NULL` clears any TinyASR `runs.model_id` references:

```sql
PRAGMA foreign_keys = ON;
DELETE FROM models WHERE id = 'telegrammessenger/tinyasr-my';
```

Without `PRAGMA foreign_keys = ON;` the deletion leaves dangling
`runs.model_id` references. Uninstalling model files or merely backing up the
current database does not make it readable by the older build; a backup of
`athanscribe.db` is a recovery precaution, not a downgrade fix.

## Model catalog & licenses

The catalog in `crates/athanscribe-core/src/models_manager/catalog.rs` lists
**verified** entries checked against upstream releases (exact file sizes and
SHA-256). Unverified placeholder tiers (OmniASR GGUF, Whisper Small ONNX and
SeamlessM4T v2) are not in the active catalog as of the v0.1.1 batch, so no
dead download links are shown; add a real Hugging Face repository through the
browser or register local weights to use those backends. Checksums are `None`
where upstream publishes none, but every install computes and stores the
actual SHA-256.

| Model id | Tier / notes | Backend | License |
| --- | --- | --- | --- |
| `thura2/freococo-myanmar-asr-onnx` | Verified ONNX export of `freococo/myanmar_asr` (same weights; identical transcripts on 65 upstream test clips): `freococo.onnx` (78,115,082 B, sha256 `07f445eb…a3c`) + `vocab.json` (60,989 B, sha256 `5154e188…e8e`); greedy CTC syllable output; clips < 0.5 s return empty | ONNX + `--vocab` | Apache-2.0 |
| `telegrammessenger/tinyasr-my` | Verified TinyASR Burmese INT4 Zipformer2 transducer with word timestamps, punctuation and built-in Silero VAD: `my.tzf.gz` (35,838,550 B, sha256 `d0deec7b…7ce`) + `silero_vad.onnx.gz` (1,936,861 B, sha256 `4f4fd094…13`); trained primarily on YODAS v3 (ESPnet, CC BY 3.0); Silero VAD is MIT | `tiny_asr` (native `tinyasr` crate) | Apache-2.0 |

The ONNX export is the catalogued Freococo path and runs natively in-process
(no Python needed). The multi-file PyTorch reference (`freococo/myanmar_asr`)
is not catalogued because it needs Python sidecar packages (`torch`,
`torchaudio`, `numpy`, `safetensors`); register it manually if you need it.
The TinyASR entry also runs natively in-process with no Python; both files are
decompressed in memory and loaded once with the model's sibling
`silero_vad.onnx.gz`.

Native ML dependencies are ONNX Runtime (via the `ort` crate, MIT OR
Apache-2.0), compiled into the binary on macOS, and `tinyasr` (Apache-2.0,
pinned to a git revision) with `flate2` (MIT OR Apache-2.0) for gzip
decompression. Release packaging for Windows/Linux should verify that any ONNX
Runtime shared library produced by `ort`'s `copy-dylibs` feature is included in
the bundle.

Non-commercial license notes are shown in the Models tab and on each model
card. Re-check upstream licenses before redistribution or commercial use.
