#!/usr/bin/env python3
"""Trusted local Mandarin analysis adapter. Configure TOM_E03_LOCAL."""
from array import array
from hashlib import file_digest
import json
import os
from pathlib import Path
import sys
from time import perf_counter

sys.dont_write_bytecode = True


def resources():
    root = Path(os.environ["TOM_E03_LOCAL"]).resolve(strict=True)
    sys.path.insert(0, str(root / "python"))
    import artifacts

    tools = root / ".e03-tools"
    model = tools / "models" / artifacts.MODEL_SLUG
    identity = artifacts.model_identity(model)
    files = []
    for name in ("model.int8.onnx", "tokens.txt", "silero_vad.onnx"):
        with (model / name).open("rb") as handle:
            files.append({"name": name, "sha256": file_digest(handle, "sha256").hexdigest()})
    return root, tools, model, f"{artifacts.MODEL_SLUG}@{identity}", files


def main():
    args = sys.argv[1:]
    if args == ["run"] and "TOM_F4_ASR_CHILD" not in os.environ:
        interpreter = Path(os.environ["TOM_E03_LOCAL"]).resolve() / ".e03-tools/venv/bin/python"
        env = dict(os.environ, TOM_F4_ASR_CHILD="1")
        os.execve(interpreter, [str(interpreter), str(Path(__file__).resolve()), "run"], env)
    started = perf_counter()
    _, _, model, identity, files = resources()
    if args == ["describe"]:
        print(json.dumps({
            "id": "tom.zh-asr", "version": "1", "implementation": "1",
            "kind": "intelligence", "format": "s16le-mono", "max_samples": 65536,
            "analysis": {"rate": 16000, "precision": "Segment", "context": "mandarin-finite-mono",
                         "model": identity, "resources": files},
        }))
        return
    if args != ["run"]:
        raise ValueError("expected describe or run")
    received = perf_counter()
    request = json.load(sys.stdin)
    if request["rate"] != 16000 or request["parameters"].keys() - {"threads"} or not 0 < len(request["samples"]) <= 65536:
        raise ValueError("expected bounded Mandarin 16 kHz PCM and supported parameters")
    pcm = array("f", (sample / 32768.0 for sample in request["samples"]))
    parsed = perf_counter()
    with os.fdopen(os.dup(1), "w", encoding="utf-8") as output:
        os.dup2(2, 1)
        import worker

        analysis, metrics = worker.asr(pcm, request["parameters"], {"model_dir": str(model)})
        actual = f'{metrics["model"]}@{metrics["resources"]["model_dir"]}'
        if actual != identity:
            raise ValueError("analysis resource replaced")
        segments = [{"start": r["range"]["start"], "end": r["range"]["end"], "text": r["value"]}
                    for r in analysis["annotations"]]
        json.dump({"model": identity, "text": analysis["value"]["text"], "segments":segments,
                   "metrics": {"adapter_resource_ms": (received-started)*1000, "adapter_decode_ms": (parsed-received)*1000,
                               **metrics}}, output, ensure_ascii=False, allow_nan=False)
        output.write("\n")


if __name__ == "__main__":
    main()
