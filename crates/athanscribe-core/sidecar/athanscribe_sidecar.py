#!/usr/bin/env python3
"""Reference AthanScribe sidecar transcriber.

AthanScribe's core never links ML runtimes. When a local model is selected the
desktop app runs this script through `python3`:

Worker mode (preferred; one process per job, model loaded once):

    python3 athanscribe_sidecar.py --worker \
        --backend seamless|onnx|gguf|custom_sidecar \
        --model /path/to/model [--vocab /path/to/vocab.json] [extra args...]

`--model` may also be a Hugging Face reference: `owner/repo` (or
`owner/repo/<file>` to choose one file). Seamless and Whisper-ONNX pass the
id to `from_pretrained`; ONNX-CTC and GGUF download the model file at startup
through `huggingface_hub` (strictly a local path is required when
`huggingface_hub` is not installed). GGUF still requires whisper.cpp's
`whisper-cli` and a whisper.cpp-compatible `.gguf` model.

stdout protocol, one JSON object per line (UTF-8, canonical Myanmar Unicode):

    startup: {"ready": true}
    parent -> worker (stdin):
        {"chunk_index": 0, "audio": "chunk.wav", "start_ms": 0,
         "end_ms": 60000, "language": "my"}
    worker -> parent (stdout), success:
        {"chunk_index": 0, "segments": [
            {"start_ms": 0, "end_ms": 4120, "text": "...", "speaker": null}
        ]}
    worker -> parent (stdout), per-chunk failure:
        {"chunk_index": 0, "error": "short actionable message"}

Responses carry the `chunk_index` they answer, and the parent correlates by it.
A startup failure (missing package, unloadable model) exits non-zero with a
message on stderr.

One-shot mode (legacy/custom scripts; one process per chunk):

    python3 athanscribe_sidecar.py \
        --backend seamless|onnx|gguf|custom_sidecar \
        --audio chunk.wav --start-ms 0 --end-ms 60000 --language my \
        --model /path/to/model [--vocab /path/to/vocab.json] [extra args...]

stdout: a single JSON object:

    {"segments": [
        {"start_ms": 0, "end_ms": 4120, "text": "...", "speaker": null}
    ]}

Timestamps are absolute on the job timeline (the chunk's start offset plus any
offset reported by the model). stderr is free-form; a non-zero exit code is
surfaced to the UI as a transcription error, so error messages should be short
and actionable.

Backends (optional third-party packages; install what you use)
--------------------------------------------------------------
- `seamless` (SeamlessM4T v2): requires `transformers`, `torch`,
  `soundfile`; downloads/loads the Hugging Face model directory given by
  `--model` (e.g. a local clone of `facebook/seamless-m4t-v2-large`).
- `onnx` (Whisper fine-tune exported to ONNX): requires `optimum`,
  `onnxruntime`, `transformers`; loads the ONNX directory given by
  `--model`.
- `gguf` (whisper.cpp GGUF): requires a `whisper-cli` binary (override with
  `ATHANSCRIBE_WHISPER_CLI`); runs it with `-oj` and parses its JSON output.
- `custom_sidecar` (a model folder's own PyTorch reference script, for example
  the upstream `freococo/myanmar_asr` folder): `--model` points at the folder
  or its weights file inside it; loads `transcribe.py`/`model.py` from that
  folder and needs `torch`, `torchaudio`, `numpy` and `safetensors` (its
  `requirements.txt`). `ATHANSCRIBE_SIDECAR_SCRIPT` overrides it with a
  user-supplied script speaking the JSON protocol.

If a backend's runtime is missing the script exits non-zero with a message
telling the user what to install; the desktop app shows that message.
"""

import argparse
import contextlib
import importlib.util
import inspect
import json
import os
import shutil
import subprocess
import sys
import tempfile


class BackendError(Exception):
    """A per-chunk failure with an actionable message for the user."""


def emit(segments):
    json.dump({"segments": segments}, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")


def emit_line(payload):
    json.dump(payload, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
    sys.stdout.flush()


def fail(message, code=2):
    sys.stderr.write(message.strip() + "\n")
    sys.exit(code)


def looks_like_hf_repo(reference):
    """True for a Hugging Face reference such as `owner/repo[/file]`.

    Existing local paths, absolute paths, Windows paths and bare filenames are
    never treated as hub references.
    """
    if not reference or os.path.exists(reference):
        return False
    if reference.startswith(("/", "./", "../", "~")) or "\\" in reference:
        return False
    parts = reference.split("/")
    if len(parts) < 2 or any(not part for part in parts):
        return False
    return all(":" not in part for part in parts[:2])


def hub_repo_and_file(reference):
    """Split `owner/repo[/path/to/file]` into (repo_id, explicit_file|None)."""
    parts = reference.split("/")
    if len(parts) == 2:
        return reference, None
    return "/".join(parts[:2]), "/".join(parts[2:])


def resolve_hub_model_file(reference, suffixes, preference, kind):
    """Download the model file of a Hugging Face repo reference.

    `owner/repo` picks the only matching file, or the one matching `preference`
    when the repo holds several; `owner/repo/<file>` chooses explicitly.
    """
    repo_id, filename = hub_repo_and_file(reference)
    try:
        from huggingface_hub import hf_hub_download, list_repo_files
    except ImportError:
        fail(
            f"The {kind} backend needs a local model file: `{reference}` is a Hugging Face "
            "repo reference. Install `huggingface_hub` (pip install huggingface_hub) so the "
            "sidecar can download it at startup, or register a downloaded local file instead."
        )
    try:
        if filename is None:
            candidates = [
                name
                for name in list_repo_files(repo_id)
                if name.lower().endswith(suffixes)
                and "mmproj" not in os.path.basename(name).lower()
            ]
            if not candidates:
                fail(
                    f"No {'/'.join(suffixes)} file found in Hugging Face repo `{repo_id}`. "
                    "If this is meant to be a local path, check that it exists."
                )
            if len(candidates) == 1:
                filename = candidates[0]
            else:
                preferred = [name for name in candidates if preference.lower() in name.lower()]
                if len(preferred) == 1:
                    filename = preferred[0]
                else:
                    shown = ", ".join(sorted(candidates)[:8])
                    fail(
                        f"Hugging Face repo `{repo_id}` has several model files ({shown}). "
                        f"Set the model path to `{repo_id}/<file>` to choose one."
                    )
        return hf_hub_download(repo_id=repo_id, filename=filename)
    except SystemExit:
        raise
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        fail(
            f"Could not download `{filename or reference}` from Hugging Face: {exc}. "
            "If this is meant to be a local path, check that it exists."
        )


def parse_args():
    parser = argparse.ArgumentParser(description="AthanScribe reference sidecar")
    parser.add_argument(
        "--backend",
        default="seamless",
        choices=["seamless", "onnx", "gguf", "custom_sidecar"],
    )
    parser.add_argument("--audio", default=None)
    parser.add_argument("--model", required=True)
    parser.add_argument("--vocab", default=None)
    parser.add_argument("--start-ms", type=int, default=0)
    parser.add_argument("--end-ms", type=int, default=0)
    parser.add_argument("--language", default="my")
    parser.add_argument(
        "--worker",
        action="store_true",
        help="Keep the model loaded and read JSON chunk requests from stdin.",
    )
    args, extra = parser.parse_known_args()
    args.extra_args = extra
    return args


def load_ctc_vocab(path):
    try:
        with open(path, encoding="utf-8") as handle:
            raw = json.load(handle)
    except OSError as exc:
        fail(f"Could not read vocab.json at `{path}`: {exc}")
    if isinstance(raw, dict):
        tokens = {int(value): key for key, value in raw.items()}
    elif isinstance(raw, list):
        tokens = {index: token for index, token in enumerate(raw)}
    else:
        fail(f"Unsupported vocab.json format in `{path}`; expected a mapping of token -> id")
    return tokens


def load_seamless(args):
    try:
        import torch
        import soundfile as sf
        from transformers import AutoModelForSpeechSeq2Seq, AutoProcessor
    except ImportError as exc:
        fail(
            "SeamlessM4T v2 backend needs the optional packages "
            "`transformers`, `torch` and `soundfile` "
            f"(pip install transformers torch soundfile): {exc}"
        )

    try:
        processor = AutoProcessor.from_pretrained(args.model)
        model = AutoModelForSpeechSeq2Seq.from_pretrained(args.model)
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        fail(f"Could not load SeamlessM4T v2 model from `{args.model}`: {exc}")

    def transcribe(chunk):
        try:
            audio, sample_rate = sf.read(chunk["audio"])
        except Exception as exc:  # noqa: BLE001 - surfaced to the UI
            raise BackendError(f"Could not read audio chunk `{chunk['audio']}`: {exc}") from exc
        if sample_rate != 16_000:
            raise BackendError(f"Expected 16 kHz mono audio, got {sample_rate} Hz")
        if getattr(audio, "ndim", 1) > 1:
            audio = audio.mean(axis=1)

        inputs = processor(audios=audio, sampling_rate=sample_rate, return_tensors="pt")
        with torch.no_grad():
            output = model.generate(**inputs, tgt_lang="mya", generate_speech=False)
        text = processor.decode(output[0].tolist()[0], skip_special_tokens=True)
        return [
            {
                "start_ms": chunk["start_ms"],
                "end_ms": chunk["end_ms"],
                "text": text.strip(),
                "speaker": None,
            }
        ]

    return transcribe


def load_onnx_ctc(args):
    """Greedy CTC decoding for ONNX exports with embedded log-mel features.

    Input: 16 kHz mono float32 samples in -1..1 with shape [1, samples].
    Output: per-frame syllable ids -> collapse repeats, drop blank 0, look up
    in vocab.json, join tokens with spaces.
    """
    try:
        import numpy as np
        import onnxruntime as ort
        import soundfile as sf
    except ImportError as exc:
        fail(
            "ONNX CTC backend needs the optional packages `onnxruntime`, `numpy` "
            f"and `soundfile` (pip install onnxruntime numpy soundfile): {exc}"
        )

    tokens = load_ctc_vocab(args.vocab)
    model_path = args.model
    if not os.path.exists(model_path):
        model_path = resolve_hub_model_file(
            args.model,
            suffixes=(".onnx",),
            preference="model.onnx",
            kind="ONNX CTC",
        )
    try:
        session = ort.InferenceSession(model_path, providers=["CPUExecutionProvider"])
        input_name = session.get_inputs()[0].name
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        fail(f"ONNX CTC inference failed with `{args.model}`: {exc}")

    def transcribe(chunk):
        try:
            audio, sample_rate = sf.read(chunk["audio"], dtype="float32")
        except Exception as exc:  # noqa: BLE001 - surfaced to the UI
            raise BackendError(f"Could not read audio chunk `{chunk['audio']}`: {exc}") from exc
        if sample_rate != 16_000:
            raise BackendError(f"Expected 16 kHz mono audio, got {sample_rate} Hz")
        if getattr(audio, "ndim", 1) > 1:
            audio = audio.mean(axis=1)
        if len(audio) < 8_000:  # upstream: clips under 0.5 s give an empty transcript
            return []

        try:
            logits = session.run(None, {input_name: audio.reshape(1, -1).astype(np.float32)})[0]
        except Exception as exc:  # noqa: BLE001 - surfaced to the UI
            raise BackendError(f"ONNX CTC inference failed with `{args.model}`: {exc}") from exc

        if logits.ndim == 3:
            logits = logits[0]
        ids = logits.argmax(axis=-1)

        pieces = []
        previous = -1
        for idx in ids.tolist():
            idx = int(idx)
            if idx != previous:
                if idx != 0:
                    token = str(tokens.get(idx, "")).strip()
                    if token and token not in ("<blank>", "<pad>", "<s>", "</s>"):
                        pieces.append(token)
                previous = idx
        text = " ".join(pieces)
        return [
            {
                "start_ms": chunk["start_ms"],
                "end_ms": chunk["end_ms"],
                "text": text,
                "speaker": None,
            }
        ]

    return transcribe


def load_onnx_whisper(args):
    try:
        from optimum.onnxruntime import ORTModelForSpeechSeq2Seq
        from transformers import AutoProcessor, pipeline
    except ImportError as exc:
        fail(
            "ONNX backend needs the optional packages `optimum`, `onnxruntime` "
            f"and `transformers` (pip install optimum[onnxruntime] transformers): {exc}"
        )

    try:
        processor = AutoProcessor.from_pretrained(args.model)
        model = ORTModelForSpeechSeq2Seq.from_pretrained(args.model)
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        fail(f"Could not load ONNX Whisper model from `{args.model}`: {exc}")

    asr = pipeline(
        "automatic-speech-recognition",
        model=model,
        tokenizer=processor.tokenizer,
        feature_extractor=processor.feature_extractor,
    )

    def transcribe(chunk):
        start_ms = chunk["start_ms"]
        end_ms = chunk["end_ms"]
        try:
            result = asr(chunk["audio"], return_timestamps=True)
        except Exception as exc:  # noqa: BLE001 - surfaced to the UI
            raise BackendError(f"ONNX Whisper inference failed: {exc}") from exc
        segments = []
        chunks = result.get("chunks") if isinstance(result, dict) else None
        if chunks:
            for entry in chunks:
                start, end = entry.get("timestamp") or (0, end_ms - start_ms)
                segments.append(
                    {
                        "start_ms": start_ms + int((start or 0) * 1000),
                        "end_ms": start_ms + int((end or 0) * 1000) if end else end_ms,
                        "text": (entry.get("text") or "").strip(),
                        "speaker": None,
                    }
                )
        else:
            segments.append(
                {
                    "start_ms": start_ms,
                    "end_ms": end_ms,
                    "text": (result.get("text") if isinstance(result, dict) else str(result)).strip(),
                    "speaker": None,
                }
            )
        return segments

    return transcribe


def load_gguf(args):
    override = (os.environ.get("ATHANSCRIBE_WHISPER_CLI") or "").strip()
    binary = override or shutil.which("whisper-cli")
    if not binary:
        fail(
            "GGUF backend needs `whisper-cli` from whisper.cpp on PATH "
            "(or set ATHANSCRIBE_WHISPER_CLI to its full path)."
        )
    model_path = args.model
    if not os.path.exists(model_path):
        model_path = resolve_hub_model_file(
            args.model,
            suffixes=(".gguf",),
            preference="Q4_K_M",
            kind="GGUF (whisper.cpp)",
        )

    def transcribe(chunk):
        with tempfile.TemporaryDirectory(prefix="athanscribe-gguf-") as tmp:
            prefix = os.path.join(tmp, "out")
            command = [
                binary,
                "-m",
                model_path,
                "-f",
                chunk["audio"],
                "-l",
                chunk["language"],
                "-oj",
                "-of",
                prefix,
                "-nt",
            ]
            proc = subprocess.run(command, capture_output=True, text=True)  # noqa: S603
            if proc.returncode != 0:
                raise BackendError(f"whisper-cli failed ({proc.returncode}): {proc.stderr.strip()}")
            json_path = prefix + ".json"
            if not os.path.exists(json_path):
                raise BackendError("whisper-cli produced no JSON output; is `--output-json` supported?")
            with open(json_path, encoding="utf-8") as handle:
                payload = json.load(handle)
        segments = []
        for entry in payload.get("transcription", []):
            offsets = entry.get("offsets") or {}
            start = int(offsets.get("from", 0))
            end = int(offsets.get("to", 0))
            segments.append(
                {
                    "start_ms": chunk["start_ms"] + start,
                    "end_ms": chunk["start_ms"] + end if end else chunk["end_ms"],
                    "text": (entry.get("text") or "").strip(),
                    "speaker": None,
                }
            )
        return segments

    return transcribe


def find_custom_asr_class(module):
    """Pick the transcription class exported by a model's transcribe.py."""
    preferred = getattr(module, "BurmeseASR", None)
    if isinstance(preferred, type) and callable(getattr(preferred, "transcribe", None)):
        return preferred
    for value in vars(module).values():
        if (
            isinstance(value, type)
            and value.__module__ == module.__name__
            and callable(getattr(value, "transcribe", None))
        ):
            return value
    return None


def load_custom_sidecar(args):
    """Run a model folder's own transcribe.py/model.py (PyTorch reference).

    Model folders such as the upstream `freococo/myanmar_asr` reference ship
    `transcribe.py` plus support files next to the weights; `--model` is the
    weights file inside that folder. The script's ASR class is loaded once
    with `model_dir=<folder>` on CPU and each chunk goes to its `transcribe`.
    """
    model_path = args.model
    model_dir = model_path if os.path.isdir(model_path) else os.path.dirname(model_path)
    if not model_dir:
        model_dir = "."
    script_path = os.path.join(model_dir, "transcribe.py")
    if not os.path.isfile(script_path):
        fail(
            "The custom_sidecar backend runs a model folder's own transcribe.py: "
            f"no transcribe.py found in `{model_dir}`. Point --model at the model "
            "folder or its weights file inside it, or set ATHANSCRIBE_SIDECAR_SCRIPT "
            "to a custom script that implements the AthanScribe JSON protocol."
        )
    if not os.path.isfile(os.path.join(model_dir, "model.py")):
        fail(
            f"transcribe.py in `{model_dir}` imports model.py, but no model.py was found there."
        )

    if model_dir not in sys.path:
        sys.path.insert(0, model_dir)
    spec = importlib.util.spec_from_file_location("athanscribe_custom_transcribe", script_path)
    if spec is None or spec.loader is None:
        fail(f"Could not load `{script_path}` as a Python module.")
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    try:
        with contextlib.redirect_stdout(sys.stderr):
            spec.loader.exec_module(module)
    except ImportError as exc:
        sys.modules.pop(spec.name, None)
        fail(
            "The custom_sidecar model needs its Python packages (`torch`, `torchaudio`, "
            f"`numpy` and `safetensors`; see `{os.path.join(model_dir, 'requirements.txt')}`): {exc}"
        )
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        sys.modules.pop(spec.name, None)
        fail(f"Could not load `{script_path}`: {exc}")

    asr_class = find_custom_asr_class(module)
    if asr_class is None:
        fail(
            f"`{script_path}` has no transcription class with a `transcribe(audio_path)` "
            "method; the custom_sidecar backend expects a model folder with an ASR class "
            "(for example BurmeseASR in freococo/myanmar_asr)."
        )

    parameters = inspect.signature(asr_class).parameters
    init_kwargs = {}
    if "model_dir" in parameters:
        init_kwargs["model_dir"] = model_dir
    if "device" in parameters:
        init_kwargs["device"] = "cpu"
    try:
        with contextlib.redirect_stdout(sys.stderr):
            asr = asr_class(**init_kwargs)
    except Exception as exc:  # noqa: BLE001 - surfaced to the UI
        fail(f"Could not load the custom_sidecar model from `{model_dir}`: {exc}")

    def transcribe(chunk):
        try:
            with contextlib.redirect_stdout(sys.stderr):
                text = asr.transcribe(chunk["audio"])
        except Exception as exc:  # noqa: BLE001 - surfaced to the UI
            raise BackendError(f"custom_sidecar transcription failed: {exc}") from exc
        text = (text or "").strip()
        if not text:
            return []
        return [
            {
                "start_ms": chunk["start_ms"],
                "end_ms": chunk["end_ms"],
                "text": text,
                "speaker": None,
            }
        ]

    return transcribe


def make_transcriber(args):
    """Load the selected backend once and return a per-chunk transcribe function."""
    if args.backend == "seamless":
        return load_seamless(args)
    if args.backend == "onnx":
        if args.vocab:
            return load_onnx_ctc(args)
        return load_onnx_whisper(args)
    if args.backend == "gguf":
        return load_gguf(args)
    if args.backend == "custom_sidecar":
        return load_custom_sidecar(args)
    fail(f"Unknown sidecar backend: {args.backend}")


def run_worker(args):
    transcribe = make_transcriber(args)
    emit_line({"ready": True})
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        chunk_index = None
        try:
            request = json.loads(raw)
            chunk_index = request.get("chunk_index")
            audio = request.get("audio")
            if not audio or not os.path.isfile(audio):
                raise BackendError(f"Audio chunk not found: {audio}")
            chunk = {
                "audio": audio,
                "start_ms": int(request.get("start_ms", 0)),
                "end_ms": int(request.get("end_ms", 0)),
                "language": request.get("language") or args.language,
            }
            segments = transcribe(chunk)
            emit_line({"chunk_index": chunk_index, "segments": segments})
        except Exception as exc:  # noqa: BLE001 - reported per chunk
            emit_line({"chunk_index": chunk_index, "error": str(exc)})


def main():
    # Always read and emit UTF-8 JSON regardless of the platform's default
    # locale (important on Windows consoles and minimal Linux runners; worker
    # request lines can carry non-ASCII audio paths).
    if hasattr(sys.stdin, "reconfigure"):
        sys.stdin.reconfigure(encoding="utf-8")
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    args = parse_args()
    if not os.path.exists(args.model) and not looks_like_hf_repo(args.model):
        fail(f"Model path not found: {args.model}")

    if args.worker:
        run_worker(args)
        return

    if not args.audio:
        fail("argument --audio is required unless --worker is given")
    if not os.path.isfile(args.audio):
        fail(f"Audio chunk not found: {args.audio}")

    transcribe = make_transcriber(args)
    chunk = {
        "audio": args.audio,
        "start_ms": args.start_ms,
        "end_ms": args.end_ms,
        "language": args.language,
    }
    try:
        segments = transcribe(chunk)
    except BackendError as exc:
        fail(str(exc))
    emit(segments)


if __name__ == "__main__":
    main()
