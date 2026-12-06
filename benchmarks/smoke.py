"""Clean-source public SDK round trip, without a physical media device."""
import importlib.util
import json
import os
from pathlib import Path
import secrets
import struct
import subprocess
import sys
import time
import wave

binary = Path(sys.argv[1])
root = Path(sys.argv[2]) / "clean-sdk"
root.mkdir(mode=0o700)
for name in ("input", "output", "extensions"):
    (root / name).mkdir()
token = secrets.token_urlsafe(24)
env = dict(os.environ, TOM_SDK_EDITOR=token, TOM_SDK_READER=secrets.token_urlsafe(24),
           TOM_SDK_OBSERVER=secrets.token_urlsafe(24))
source = root / "input/sine.wav"
values = [((i % 257) - 128) * 16 for i in range(512)]
with wave.open(str(source), "wb") as wav:
    wav.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
    wav.writeframes(struct.pack("<512h", *values))
subprocess.run([binary, "init", root/"project"], check=True, stdout=subprocess.DEVNULL)
socket = root/"s"
process = subprocess.Popen([binary, "sdk-serve", socket, root/"project", root/"input",
                            root/"output", root/"extensions"], env=env, stdout=subprocess.DEVNULL)
client = Path(sys.argv[3]) if len(sys.argv) > 3 else Path(__file__).resolve().parents[1]/"tools/tom-sdk.py"
spec = importlib.util.spec_from_file_location("sdk", client)
sdk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sdk)

def call(op, **req):
    answer = sdk.call(socket, token, {"op": op, **req})
    assert answer["ok"], answer
    return answer["result"]

try:
    limit = time.monotonic() + 10
    while not socket.exists():
        assert process.poll() is None and limit > time.monotonic()
        time.sleep(.02)
    before = call("revision")["revision"]
    retained = call("attach", key=["example:audio", 1], file=source.name,
                    member={"stream": 0, "channel": 0}, expected=before)
    actual = call("samples", key=["example:audio", 1], start=10, end=138)
    assert actual["rate"] == 48000 and actual["samples"] == values[10:138]
    assert call("query", kind="object", key=["example:audio", 1])["audio"] is not None
    assert call("revision")["revision"] == retained["revision"]
    call("save")
    call("stop")
    assert process.wait(timeout=10) == 0
    print(json.dumps({"status":"pass","PCM_samples_verified":len(actual["samples"]),
                      "device_opened":False,"transport":"public JSON v1"}))
finally:
    if process.poll() is None:
        process.kill()
        process.wait()
