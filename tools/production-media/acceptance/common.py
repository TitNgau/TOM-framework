"""Shared public IPC and fixture operations for the production acceptance."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools/production-media"))
sys.path.insert(0, str(ROOT / "examples/general-media"))
from accept import Server, digest
from extended import revision
from reference import profile_gpu


def record(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def await_ready(sdk, name, timeout=14400):
    begin = time.monotonic()
    queries = []
    while True:
        before = time.perf_counter()
        sdk.call("revision", role="observer")
        queries.append((time.perf_counter() - before) * 1000)
        state = sdk.call("production_task", request=name, role="observer")
        if state["state"] != "running":
            if state["state"] != "ready":
                raise RuntimeError((name, state))
            return state, time.monotonic() - begin, queries
        if time.monotonic() - begin >= timeout:
            sdk.call("production_cancel", request=name)
            raise TimeoutError(name)
        time.sleep(.04)


def commit(sdk, name):
    return sdk.call("production_commit", request=name, expected=revision(sdk))


def bind(sdk, name, relative=None, channel=None, stream=0, decode=False):
    started = time.perf_counter()
    sdk.call("production_bind", request=name, spec={
        "file": relative or name, "source": {"member": {"stream": stream, "channel": channel},
                                            "decode_index": decode},
    })
    _, _, control = await_ready(sdk, name)
    key = commit(sdk, name)["object"]
    return key, time.perf_counter() - started, control


def setup(binary, root, fixtures):
    root.mkdir(mode=0o700)
    resources = root / "resources"
    resources.mkdir()
    for name, path in fixtures.items():
        if sys.platform == "darwin":
            subprocess.run(["cp", "-c", path, resources / name], check=True)
        else:
            import shutil
            shutil.copyfile(path, resources / name)
    subprocess.run([binary, "init", root / "project"], stdout=subprocess.DEVNULL, check=True)


def p95(values):
    import math
    return sorted(values)[math.ceil(.95 * len(values)) - 1]


def independent_rgb(path, frame, height, width, rate):
    # Start at a preceding whole second (the fixtures have a two-second GOP).
    seconds = frame // (2 * rate) * 2
    relative = frame - seconds * rate
    argv = ["ffmpeg", "-v", "error", "-ss", str(seconds), "-i", str(path),
            "-vf", f"select=eq(n\\,{relative}),scale=in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24",
            "-frames:v", "1", "-an", "-c:v", "rawvideo", "-threads:v", "1",
            "-f", "rawvideo", "-"]
    data = subprocess.check_output(argv)
    assert len(data) == height * width * 3
    import hashlib
    return hashlib.sha256(data).hexdigest()


def output_storage(output, stage_root=None, scratch_root=None):
    from stat import S_ISREG

    locations = [(output, "output")]
    if stage_root is not None:
        locations.extend((path, "staged") for path in stage_root.glob(".tom-stream-*/output"))
    if scratch_root is not None:
        locations.extend((path, "staged") for path in scratch_root.rglob("*"))
    samples = []
    identities = set()
    for path, role in locations:
        try:
            info = path.stat()
        except FileNotFoundError:
            continue
        identity = (info.st_dev, info.st_ino)
        if not S_ISREG(info.st_mode) or identity in identities:
            continue
        identities.add(identity)
        samples.append(dict(name=path.as_posix(),role=role,
                            logical=info.st_size,allocated=info.st_blocks*512))
    return dict(files=samples,logical=sum(item["logical"] for item in samples),
                allocated=sum(item["allocated"] for item in samples))
