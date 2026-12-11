#!/usr/bin/env python3
"""Generate deterministic PCM fixtures and verify the independent public clients."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import subprocess
import time

HERE = Path(__file__).resolve().parent
MODULE = importlib.util.spec_from_file_location("tom_client", HERE.parents[1] / "tools" / "tom-sdk.py")
CLIENT = importlib.util.module_from_spec(MODULE)
MODULE.loader.exec_module(CLIENT)
TOKENS = {key: f"synthetic-fixture-{key}-access" for key in ("editor", "reader", "observer")}
RATE = 48_000


def digest(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def wave(path, positions, width, frames, floating=False, channels=1):
    item_count = frames * channels
    size = item_count * width
    sample = (lambda v: struct.pack("<f", v)) if floating else (
        lambda v: int(v).to_bytes(width, "little", signed=True))
    block = b"".join(sample(v) for v in positions)
    head = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + size + size % 2, b"WAVE",
                       b"fmt ", 16, 3 if floating else 1, channels, RATE, RATE * channels * width,
                       width * channels, width * 8, b"data", size)
    with open(path, "wb") as out:
        out.write(head)
        batch = len(positions) * 4096
        for _ in range(item_count // batch):
            out.write(block * 4096)
        repeat, left = divmod(item_count % batch, len(positions))
        out.write(block * repeat + block[:left * width])
        if size % 2:
            out.write(b"\0")
    return {"container": digest(path), "frames": frames, "width": width, "pattern": block.hex()}


def prepare(base):
    resources = base / "resources"
    resources.mkdir(parents=True)
    records = {
        "s16": wave(resources / "s16.wav", [-32768, -1, 0, 1, 32767], 2, 5000),
        "s24": wave(resources / "s24.wav", [-8388608, -8388606, -2, 0, 2, 4, 8388604, 8388606], 3, RATE * 120),
        "s32": wave(resources / "s32.wav", [-2147483648, -123456789, 0, 1, 2147483645, 2147483647], 4, 5001),
        "f32": wave(resources / "f32.wav", [-0.0, 0.0, 0.125, -0.125, 0.9999999403953552,
                    -0.75, 2.75], 4, 123456, floating=True),
    }
    data = bytes.fromhex("0080ffffff7f")
    (resources / "external.pcm").write_bytes(data)
    records["external"] = {"container": digest(resources / "external.pcm"), "frames": 3, "width": 2, "pattern": data.hex()}
    records["external-negate"] = {**records["external"], "frames": 2, "pattern": struct.pack("<hh",1,-32767).hex()}
    for fmt in ("s24", "f32"):
        info = records[fmt]
        raw = bytes.fromhex(info["pattern"])
        if fmt == "s24":
            patterns = [(int.from_bytes(raw[i:i+3], "little", signed=True) // 2).to_bytes(3, "little", signed=True)
                        for i in range(0, len(raw), 3)]
        else:
            patterns = [struct.pack("<f", n / 2) for (n,) in struct.iter_unpack("<f", raw)]
        records[f"{fmt}-gain"] = {**info, "pattern": b"".join(patterns).hex()}
    (base / "fixtures.json").write_text(json.dumps(records, indent=2) + "\n")


class Server:
    def __init__(self, binary, base, *, outputs=None):
        self.socket = base / "sdk.sock"
        self.env = dict(os.environ, **{f"TOM_SDK_{key.upper()}": value for key, value in TOKENS.items()})
        self.log = open(base / "server.log", "ab")
        self.process = subprocess.Popen([binary, "sdk-serve", self.socket, base / "project",
                                         base / "resources", outputs if outputs is not None else base, base],
                                        env=self.env, stdout=self.log, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 30
        while not self.socket.exists():
            if self.process.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError(f"server failed, see {base / 'server.log'}")
            time.sleep(0.01)

    def call(self, op, role="editor", **fields):
        answer = CLIENT.call(self.socket, TOKENS[role], dict(op=op, **fields))
        if not answer["ok"]:
            raise RuntimeError(answer)
        return answer["result"]

    def close(self):
        try:
            self.call("stop")
            _, status, stats = os.wait4(self.process.pid, 0)
            self.process.returncode = os.waitstatus_to_exitcode(status)
            self.peak_rss = stats.ru_maxrss if os.uname().sysname == "Darwin" else stats.ru_maxrss * 1024
            assert self.process.returncode == 0
        finally:
            if self.process.poll() is None:
                self.process.kill()
                self.process.wait()
            self.log.close()


def compare_pattern(path, data, width, frames, limit=1024 * 1024):
    h = hashlib.sha256()
    total = width * frames
    block = data * max(1, limit // len(data))
    with open(path, "rb") as handle:
        while total:
            size = min(total, len(block))
            seen = handle.read(size)
            assert seen == block[:size], f"actual sample mismatch in {path}"
            h.update(seen)
            total -= len(seen)
        assert not handle.read(1), f"extra samples in {path}"
    return h.hexdigest()


def verify(binary, base):
    rust = json.loads((base / "rust.json").read_text())
    fixtures = json.loads((base / "fixtures.json").read_text())
    server = Server(binary, base)
    results = {}
    try:
        for label, details in rust.items():
            key = details["object"]
            params = fixtures[label]
            info = server.call("general_media_read", role="reader", key=key)
            audio = info["signal"]["audio"]
            assert int(audio["frames"]) == params["frames"]
            expected_type = "s16" if label.startswith("external") else label.split("-")[0]
            assert audio["format"] == {"sample": f"{expected_type}_le", "rate": RATE,
                                       "valid_bits": 8 * params["width"]}
            sha = compare_pattern(info["path"], bytes.fromhex(params["pattern"]),
                                  params["width"], params["frames"])
            assert sha == info["sha256"] == details["verified"]["sha256"]
            if "-gain" in label or "-negate" in label:
                origin = info["origin"]["computed"]
                assert origin["inputs"] == [rust[label.split("-")[0]]["object"]]
                assert origin["usage"] == details["usage"]
                previous = server.call("general_task", request=label)
                assert previous["state"] == "committed" and previous["completed"] == "0"
            else:
                assert info["origin"]["source"]["container_sha256"] == params["container"]
            results[label] = {"frames": audio["frames"], "format": audio["format"], "sha256": sha,
                              "origin": info["origin"], "rust_ms": details["ms"]}
        key = rust["s24-gain"]["object"]
        answer = CLIENT.call(server.socket, TOKENS["observer"], {"op": "general_media_read", "key": key})
        assert not answer["ok"] and answer["code"] == "denied"
        revision = server.call("revision")["revision"]
        again = server.call("general_commit", request="s24-gain", expected=revision)
        assert again == {"object": key, "revision": revision, "reused": True}
    finally:
        server.close()
    (base / "python.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"{len(results)} Rust/Python resources matched the fixtures, source evidence and committed results.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("step", choices=("prepare", "verify"))
    parser.add_argument("root", type=Path)
    parser.add_argument("--tom")
    args = parser.parse_args()
    if args.step == "prepare":
        prepare(args.root)
    else:
        verify(args.tom, args.root)


if __name__ == "__main__":
    main()
