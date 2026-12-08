#!/usr/bin/env python3
"""E03 finite-batch Python worker. Protocol stdout is isolated from native logs."""
from array import array
import hashlib
from importlib.metadata import PackageNotFoundError, version
import json
import math
import os
from pathlib import Path
import struct
import sys
from time import perf_counter_ns
import unicodedata

sys.dont_write_bytecode = True
from artifacts import MODEL_SLUG, SHERPA_VERSION, model_identity

SAMPLE_RATE = 16000
MAX_HEADER = 64 * 1024
MAX_PCM = 64 * 1024 * 1024
MAX_ASR_SAMPLES = 60 * SAMPLE_RATE
VAD_FRAME = 512
VAD_THRESHOLD = 0.5
VAD_MIN_SILENCE = 0.25
VAD_MIN_SPEECH = 0.15
PCM = {"kind": "pcm", "sample_rate": SAMPLE_RATE, "channels": 1, "format": "f32le", "partial": True}
CAPABILITIES = [
    {"id": "zh-asr", "version": 1, "input": PCM,
     "output": {"kind": "annotations", "schema": "mff.text", "precision": "segment"},
     "parameters": {"threads": "integer"}, "resources": ["model_dir"], "mode": "finite-batch",
     "implementation": f"sherpa-onnx {SHERPA_VERSION}: {MODEL_SLUG} + Silero VAD (CPU)",
     "limitations": ["Mandarin, maximum 60 seconds of finite mono 16 kHz PCM per call",
                     "threads defaults to 2 (1-8)", "Silero VAD segment boundaries; no claimed character timing",
                     "no speech yields no annotations; not continuous, not real-time"]},
    {"id": "rms", "version": 1, "input": PCM,
     "output": {"kind": "annotations", "schema": "mff.rms", "precision": "window"},
     "parameters": {}, "resources": [], "mode": "finite-batch",
     "implementation": "Python stdlib math.fsum and sqrt",
     "limitations": ["one linear root-mean-square amplitude over the complete selected window"]},
    {"id": "text-stats", "version": 1, "input": {"kind": "information", "schema": "mff.text"},
     "output": {"kind": "information", "schema": "mff.stats"},
     "parameters": {"include_punctuation": "boolean"}, "resources": [], "mode": "finite-batch",
     "implementation": "Python stdlib Unicode categories",
     "limitations": ["counts Unicode code points, not graphemes; whitespace never counts",
                     "include_punctuation defaults to false"]},
]
BY_ID = {entry["id"]: entry for entry in CAPABILITIES}


class RequestError(Exception):
    def __init__(self, code, message):
        self.code = code
        super().__init__(message)


def require(condition, code, message):
    if not condition:
        raise RequestError(code, message)


def keys(value, expected):
    return isinstance(value, dict) and value.keys() == set(expected)


def unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "invalid_frame", "duplicate JSON object key")
    return obj


def reject_constant(value):
    raise RequestError("invalid_frame", f"non-finite JSON constant: {value}")


def finite_float(value):
    converted = float(value)
    require(math.isfinite(converted), "invalid_frame", "non-finite JSON number")
    return converted


def parse_frame(stream):
    prefix = stream.read(4)
    require(len(prefix) == 4, "invalid_frame", "missing u32 little-endian header length")
    (length,) = struct.unpack("<I", prefix)
    require(0 < length <= MAX_HEADER, "invalid_frame", "metadata size outside allowed bounds")
    data = stream.read(length)
    require(len(data) == length, "invalid_frame", "truncated metadata")
    try:
        request = json.loads(data.decode("utf-8"), object_pairs_hook=unique_object,
                             parse_constant=reject_constant, parse_float=finite_float)
    except (ValueError, RecursionError) as exc:
        raise RequestError("invalid_frame", "metadata is not valid UTF-8 JSON") from exc
    require(keys(request, ("protocol", "id", "version", "parameters", "resources", "input")),
            "invalid_request", "request contains unexpected or missing fields")
    require(type(request["protocol"]) is int and request["protocol"] == 1,
            "unsupported_protocol", "expected protocol 1")
    operation = request["id"]
    require(isinstance(operation, str) and operation in BY_ID and type(request["version"]) is int
            and request["version"] == 1, "unknown_operation", "unknown operation or version")
    desc = BY_ID[operation]
    params = request["parameters"]
    require(isinstance(params, dict) and params.keys() <= desc["parameters"].keys(),
            "invalid_parameters", "unexpected parameter keys")
    resources = request["resources"]
    require(keys(resources, desc["resources"]) and all(isinstance(p, str) and p and "\0" not in p
                                                       for p in resources.values()),
            "invalid_resources", "expected declared resource paths")
    source = request["input"]
    raw = b""
    if desc["input"]["kind"] == "pcm":
        require(keys(source, ("kind", "sample_rate", "channels", "format", "samples")) and
                source["kind"] == "pcm" and type(source["sample_rate"]) is int and
                source["sample_rate"] == SAMPLE_RATE and type(source["channels"]) is int and
                source["channels"] == 1 and source["format"] == "f32le", "invalid_input",
                "expected 16 kHz mono f32le PCM")
        sample_count = source["samples"]
        max_samples = MAX_ASR_SAMPLES if operation == "zh-asr" else MAX_PCM // 4
        require(type(sample_count) is int and 0 < sample_count <= max_samples,
                "invalid_input", "sample count outside operation limits")
        raw = stream.read(sample_count * 4)
        require(len(raw) == sample_count * 4, "invalid_frame", "PCM byte count does not match declared samples")
    else:
        require(keys(source, ("kind", "schema", "value")) and source["kind"] == "information" and
                source["schema"] == desc["input"]["schema"], "invalid_input", "information schema mismatch")
    require(not stream.read(1), "invalid_frame", "unexpected bytes after declared input")
    return request, raw


def decode_pcm(raw):
    pcm = array("f")
    pcm.frombytes(raw)
    if sys.byteorder != "little":
        pcm.byteswap()
    require(all(map(math.isfinite, pcm)), "invalid_input", "PCM samples must be finite")
    return pcm


def annotations(operation, value, spans):
    return {**BY_ID[operation]["output"], "value": value, "annotations": spans}


def span(start, end, value):
    return {"range": {"start": start, "end": end}, "value": value}


def model_span(start, length, available):
    """Map native VAD sample coordinates to the actual input, not the padded tail."""
    require(type(start) is int and type(length) is int and type(available) is int and
            start >= 0 and length > 0 and available > 0, "invalid_model_timing", "invalid VAD interval")
    return min(start, available), min(start + length, available)


def elapsed_ms(start):
    return (perf_counter_ns() - start) / 1e6


def rms(pcm):
    value = math.sqrt(math.fsum(sample * sample for sample in pcm) / len(pcm))
    return annotations("rms", value, [span(0, len(pcm), value)]), {}


def text_stats(source, params):
    include = params.get("include_punctuation", False)
    require(type(include) is bool, "invalid_parameters", "include_punctuation must be a boolean")
    value = source["value"]
    text = value.get("text") if isinstance(value, dict) else value
    require(isinstance(text, str), "invalid_input", "mff.text requires a string or an object with a string text")
    whitespace = sum(ch.isspace() for ch in text)
    punctuation = sum(unicodedata.category(ch).startswith("P") for ch in text)
    count = len(text) - whitespace - (0 if include else punctuation)
    return {**BY_ID["text-stats"]["output"], "value": {
        "characters": count, "punctuation": punctuation, "whitespace": whitespace, "code_points": len(text),
        "include_punctuation": include,
    }}, {"parameters": {"include_punctuation": include}}


def asr(pcm, params, resources):
    threads = params.get("threads", 2)
    require(type(threads) is int and 1 <= threads <= 8, "invalid_parameters", "threads must be an integer from 1 to 8")
    directory = Path(resources["model_dir"])
    verify_start = perf_counter_ns()
    try:
        resource_id = model_identity(directory)
    except (OSError, ValueError) as exc:
        raise RequestError("model_resource", f"could not verify ASR model files: {exc}") from exc
    verify_ms = elapsed_ms(verify_start)
    load_start = perf_counter_ns()
    try:
        for package in ("sherpa-onnx", "sherpa-onnx-core"):
            require(version(package) == SHERPA_VERSION, "model_runtime", f"{package} must be {SHERPA_VERSION}")
        import sherpa_onnx
    except (ImportError, PackageNotFoundError, OSError) as exc:
        raise RequestError("model_runtime", f"pinned sherpa-onnx runtime unavailable: {exc}") from exc
    recognizer = sherpa_onnx.OfflineRecognizer.from_paraformer(
        paraformer=str(directory / "model.int8.onnx"), tokens=str(directory / "tokens.txt"),
        num_threads=threads, sample_rate=SAMPLE_RATE, provider="cpu",
    )
    config = sherpa_onnx.VadModelConfig()
    config.silero_vad.model = str(directory / "silero_vad.onnx")
    config.silero_vad.threshold = VAD_THRESHOLD
    config.silero_vad.min_silence_duration = VAD_MIN_SILENCE
    config.silero_vad.min_speech_duration = VAD_MIN_SPEECH
    config.silero_vad.window_size = VAD_FRAME
    config.sample_rate = SAMPLE_RATE
    config.num_threads = 1
    config.provider = "cpu"
    require(config.validate(), "model_runtime", "Sherpa-ONNX rejected Silero VAD configuration")
    vad = sherpa_onnx.VoiceActivityDetector(config, buffer_size_in_seconds=62.0)
    load_ms = elapsed_ms(load_start)

    vad_start = perf_counter_ns()
    for offset in range(0, len(pcm), VAD_FRAME):
        samples = pcm[offset:offset + VAD_FRAME]
        samples.extend([0.0] * (VAD_FRAME - len(samples)))
        vad.accept_waveform(samples.tolist())
    vad.flush()
    segments = []
    while not vad.empty():
        native = vad.front
        unpadded = model_span(native.start, len(native.samples), len(pcm))
        if unpadded[0] < unpadded[1]:
            segments.append((*unpadded, native.start, native.start + len(native.samples)))
        vad.pop()
    vad_ms = elapsed_ms(vad_start)

    decode_start = perf_counter_ns()
    evidence, output_spans, texts = [], [], []
    for start, end, native_start, native_end in segments:
        stream = recognizer.create_stream()
        stream.accept_waveform(SAMPLE_RATE, pcm[start:end].tolist())
        recognizer.decode_stream(stream)
        result = stream.result
        raw = list(result.timestamps)
        text = result.text.strip()
        evidence.append({"vad_range": {"start": native_start, "end": native_end},
                         "asr_input_range": {"start": start, "end": end}, "asr_timestamps": raw,
                         "asr_tokens": list(result.tokens)})
        if text:
            texts.append(text)
            output_spans.append(span(start, end, text))
    decode_ms = elapsed_ms(decode_start)
    value = {"text": " ".join(texts), "timestamp_source": "sherpa-onnx/silero-vad",
             "timestamp_units": "samples", "timestamp_sample_rate": SAMPLE_RATE,
             "timestamp_frame_samples": VAD_FRAME,
             "raw_timestamps": evidence, "asr_timestamp_units": "seconds within each ASR input when available"}
    metrics = {"model": MODEL_SLUG, "runtime_version": SHERPA_VERSION, "model_verify_ms": verify_ms,
               "model_load_ms": load_ms, "vad_ms": vad_ms, "asr_decode_ms": decode_ms,
               "inference_ms": vad_ms + decode_ms, "resources": {"model_dir": resource_id},
               "parameters": {"threads": threads}}
    return annotations("zh-asr", value, output_spans), metrics


def run(stream):
    started = perf_counter_ns()
    request, raw = parse_frame(stream)
    operation = request["id"]
    receipt = {}
    if operation == "text-stats":
        output, metrics = text_stats(request["input"], request["parameters"])
    else:
        pcm = decode_pcm(raw)
        receipt = {"receipt": {"samples": len(pcm), "sha256": hashlib.sha256(raw).hexdigest()}}
        if operation == "rms":
            output, metrics = rms(pcm)
        else:
            output, metrics = asr(pcm, request["parameters"], request["resources"])
    return {"protocol": 1, "status": "ok", "output": output, **receipt,
            "metrics": {**metrics, "elapsed_ms": elapsed_ms(started)}}


def emit(response, output):
    print(json.dumps(response, ensure_ascii=True, allow_nan=False, separators=(",", ":")), file=output, flush=True)


def main():
    if sys.argv[1:] == ["describe"]:
        emit(CAPABILITIES, sys.stdout)
        return 0
    if sys.argv[1:] != ["run"]:
        print("usage: worker.py describe|run", file=sys.stderr)
        return 2
    # dup2 also redirects writes by C/C++ code and Python extension libraries.
    with os.fdopen(os.dup(1), "w", encoding="utf-8") as protocol:
        os.dup2(2, 1)
        try:
            emit(run(sys.stdin.buffer), protocol)
        except RequestError as exc:
            emit({"protocol": 1, "status": "error", "code": exc.code, "message": str(exc)}, protocol)
        except Exception:
            import traceback
            traceback.print_exc(file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
