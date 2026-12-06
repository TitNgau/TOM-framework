"""Small example helpers for the public local IPC client."""
from contextlib import contextmanager
from hashlib import sha256
import importlib.util
import json
import os
from pathlib import Path
from secrets import token_hex
import struct
import subprocess
from tempfile import TemporaryDirectory
import time
import wave

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("tom_ipc", ROOT / "tools/tom-sdk.py")
ipc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ipc)

RATE = 48_000
WHOLE = [[0, 1], [1, 1]]
SEGMENT = [[1, 4], [1, 2]]
PROMPT = ["example/transcript", 1]
TEXT = "Keep the marker section."
RELATION = "example/marker-map"
USE = "selection"


def new_output(argument):
    path = Path(argument).resolve()
    path.mkdir()
    return path


def write_audio(path, offset=0):
    """Generate synthetic PCM with a deliberately marked quarter-second."""
    values = [((i * 47) % 2039) - 1019 + (3000 if 12000 <= i < 24000 else 0) + offset
              for i in range(RATE)]
    pcm = struct.pack(f"<{len(values)}h", *values)
    with wave.open(str(path), "wb") as output:
        output.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        output.writeframes(pcm)
    return pcm


def hash_file(path):
    return sha256(path.read_bytes()).hexdigest()


class Client:
    def __init__(self, address, tokens):
        self.address = address
        self.tokens = tokens

    def call(self, op, *, role="editor", rejects=None, **fields):
        response = ipc.call(self.address, self.tokens[role], {"op": op, **fields})
        if rejects is not None:
            assert not response["ok"] and response["code"] == rejects, response
            return response
        if not response["ok"]:
            raise RuntimeError(f'{op}: {response["code"]}: {response["error"]}')
        return response["result"]

    def revision(self):
        return self.call("revision")["revision"]

    def edit(self, *edits):
        return self.call("edit", expected=self.revision(), edits=edits)

    def attach(self, key, file):
        return self.call("attach", expected=self.revision(), key=key, file=file,
                         member={"stream": 0, "channel": 0})


def prepare(app):
    app.mkdir()
    for name in ("resources", "outputs", "extensions"):
        (app / name).mkdir()


@contextmanager
def local_sdk(binary, app):
    """One independently owned authority with a short, private socket path."""
    project = app / "project"
    if not project.exists():
        subprocess.run([binary, "init", project], check=True, stdout=subprocess.DEVNULL)
    tokens = {role: token_hex(24) for role in ("editor", "reader", "observer")}
    env = dict(os.environ, **{f"TOM_SDK_{role.upper()}": token for role, token in tokens.items()})
    with TemporaryDirectory(prefix="tom-ipc-", dir="/tmp") as directory:
        path = Path(directory)
        address = path / "sdk.sock"
        argv = [binary, "sdk-serve", address, project, app / "resources", app / "outputs", app / "extensions"]
        with (path / "server.log").open("w+") as log:
            server = subprocess.Popen(argv, env=env, stdout=log, stderr=log)
            client = Client(address, tokens)
            try:
                limit = time.monotonic() + 10
                while not address.exists():
                    if time.monotonic() >= limit or server.poll() is not None:
                        log.seek(0)
                        raise RuntimeError(f"SDK server failed to start: {log.read()}")
                    time.sleep(0.01)
                yield client
                client.call("stop")
                if server.wait(timeout=10):
                    log.seek(0)
                    raise RuntimeError(f"SDK server failed to stop: {log.read()}")
            finally:
                if server.poll() is None:
                    server.terminate()
                    try:
                        server.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()


def add_use(key):
    return {"AddUse": {"id": USE, "usage": {"object": key, "source": WHOLE, "target": WHOLE}}}


def annotation(key):
    # This deliberately authored segment is a fixture, with no ASR claim.
    prompt = {"RegisterPrompt": {"key": PROMPT, "text": TEXT, "origin": {"Human": {"author": "example fixture"}}}}
    span = {"anchor": {"prompt": PROMPT, "unit": "Utf8Scalar", "start": 0, "end": len(TEXT)},
            "span": SEGMENT, "precision": "Segment"}
    relation = {"AddRelation": {"id": RELATION, "relation": {"from": {"Prompt": PROMPT},
                "to": {"Object": key}, "kind": {"Mapping": span}, "evidence": "authored synthetic fixture"}}}
    return prompt, relation


def render_segment(sdk, output, source_pcm):
    result = sdk.call("project_prompt", relation=RELATION, prompt=PROMPT, use=USE, precision="Segment")
    source_range = [[int(n) for n in timecode] for timecode in result["overlap"][0]]
    assert source_range == SEGMENT
    sdk.edit({"TrimUse": {"id": USE, "source": source_range}}, {"MoveUse": {"id": USE, "start": [0, 1]}})
    receipt = sdk.call("render", file=output.name, end=[1, 4], rate=RATE, fps=24, width=16, height=16,
                       audio=[[USE, 1000]], visual=[])["receipt"]
    decoded = subprocess.check_output(
        ["ffmpeg", "-v", "error", "-nostdin", "-i", output, "-map", "0:a:0",
         "-f", "s16le", "-c:a", "pcm_s16le", "pipe:1"],
    )
    assert decoded == source_pcm[24000:48000]
    return {"source_range": source_range, "verified_samples": len(decoded) // 2,
            "decoded_pcm_sha256": sha256(decoded).hexdigest(), "receipt": receipt}


def show_result(result):
    print(json.dumps(result, indent=2, ensure_ascii=False))
