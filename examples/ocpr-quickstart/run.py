#!/usr/bin/env python3
"""Local OCPR walkthrough. Generates inputs and uses the 1.0 public CLI and IPC."""
import argparse
from contextlib import contextmanager
from hashlib import sha256
import importlib.util
import json
import os
from pathlib import Path
import secrets
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import wave
import zlib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "tools/tom-exchange"))
import tom_text_exchange as exchange

spec = importlib.util.spec_from_file_location("tom_sdk", ROOT / "tools/tom-sdk.py")
sdk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sdk)
TEXT = "hello media"
FORMAT = {"AudioMonoF32": {"rate": 48000}}
SIGNAL = [.5, -.25, .25]


def cli(binary, *args):
    result = subprocess.check_output([str(binary), *map(str, args)], text=True)
    return json.loads(result)


def reference(value, issuer="0000000000000000000000000000000a"):
    return f"{issuer}:{value:032x}@1"


@contextmanager
def host(binary, project, resources, outputs):
    with tempfile.TemporaryDirectory(prefix="tom-quickstart-", dir="/tmp") as work:
        sock = Path(work) / "s"
        token = secrets.token_hex(24)
        process = subprocess.Popen([binary, "sdk-serve", sock, project, resources, outputs, resources],
                                   env={**os.environ, "TOM_SDK_EDITOR": token,
                                        "TOM_SDK_READER": secrets.token_hex(24),
                                        "TOM_SDK_OBSERVER": secrets.token_hex(24)})

        def call(op, denied=None, **fields):
            reply = sdk.call(sock, token, {"op": op, **fields})
            if denied:
                assert not reply["ok"] and reply["code"] == denied, reply
                return reply
            assert reply["ok"], reply
            return reply["result"]

        deadline = time.monotonic() + 10
        try:
            while not sock.exists():
                assert process.poll() is None and time.monotonic() < deadline
                time.sleep(.01)
            yield call
            call("stop")
            assert process.wait(timeout=10) == 0
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()


def create_media(folder):
    samples = struct.pack("<480h", *([4096, -4096, 8192, -8192] * 120))
    audio = folder / "tone.wav"
    with wave.open(str(audio), "wb") as wav:
        wav.setparams((1, 2, 48000, 480, "NONE", "uncompressed"))
        wav.writeframes(samples)

    def chunk(name, payload):
        body = name + payload
        return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))

    image = folder / "plate.png"
    image.write_bytes(b"\x89PNG\r\n\x1a\n" +
                      chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)) +
                      chunk(b"IDAT", zlib.compress(bytes((0, 40, 80, 160)))) + chunk(b"IEND", b""))
    return audio, image, samples


def create_document(folder, audio, samples, text, audio_ref):
    doc = folder / "transcript.tom"
    rows = [
        dict(kind="text", id="text", ref=text, encoding="utf-8", scalars=str(len(TEXT)),
             bytes=str(len(TEXT.encode())), sha256=sha256(TEXT.encode()).hexdigest(), chunks="1",
             origin={"Human": {"author": "quickstart"}}),
        dict(kind="text-chunk", text="text", index="0", value=TEXT),
        dict(kind="media", id="audio", ref=audio_ref, shape="audio", identity=dict(
            container_sha256=sha256(audio.read_bytes()).hexdigest(),
            decoded_sha256=sha256(samples).hexdigest(), stream="0", channel="0",
            format=dict(layout="s16le-mono", rate="48000", samples="480"))),
        dict(kind="evidence", id="source", actor="quickstart", method="manual", detail="Declared fixture interval"),
        dict(kind="mapping", id="opening", source=dict(object="text", unit="scalar", span=["0", "5"]),
             target=dict(object="audio", unit="sample", span=["0", "240"]), precision="segment", evidence="source"),
    ]
    exchange.write(doc, "quickstart", rows)
    assert exchange.read(doc, text_id="text") == TEXT
    return doc


def import_mapping(call, document, audio):
    opened = call("text_exchange_open", file=document.name)
    proof = call("text_exchange_verify_binding", handle=opened["handle"], record="audio", file=audio.name)
    call("text_exchange_import", handle=opened["handle"], proofs=[proof["proof"]],
         expected=call("revision")["revision"])
    call("text_exchange_close", handle=opened["handle"])


def package(binary, folder):
    gain = cli(binary, "computation-builtin", "gain", reference(17), json.dumps(FORMAT))
    scale = {"Integer": 500}
    graph = dict(key=reference(18), inputs={"in": FORMAT}, outputs={"out": FORMAT},
                 parameters={}, resources=[], state="Composed", compare="Exact", bytes=65536,
                 body={"Composite": dict(members={
                     "first": dict(definition=gain["key"], inputs={"in": {"Input": "in"}},
                                   parameters={"milli": scale}),
                     "second": dict(definition=gain["key"],
                                    inputs={"in": {"Output": {"node": "first", "port": "out"}}},
                                    parameters={"milli": scale}),
                 }, outputs={"out": {"Output": {"node": "second", "port": "out"}}}, expose={})})
    worker = folder / "pcm_half.py"
    shutil.copy2(HERE / worker.name, worker)
    external = dict(key=reference(19), inputs={"in": FORMAT}, outputs={"out": FORMAT},
                    parameters={}, resources=[], state="Stateless", compare="Exact", bytes=65536,
                    body={"Implementation": dict(id="fixture.half", version="1", artifact=dict(
                        id="executable", sha256=sha256(worker.read_bytes()).hexdigest(), max_bytes=4096))})
    configurations = [dict(key=reference(20 + i), definition=d["key"], resources=[],
                           parameters={"milli": scale} if i == 0 else {})
                      for i, d in enumerate((gain, graph, external))]
    source = folder / "computations.json"
    source.write_text(json.dumps(dict(format="tom.computation", version=1,
                                      definitions=[gain, graph, external], configurations=configurations)))
    packed = folder / "computations.tomc"
    cli(binary, "computation-pack", source, packed)
    assert len(cli(binary, "computation-read", packed)["definitions"]) == 3
    return packed, worker


def run_config(call, configuration, scale, grants=None):
    request = dict(inputs={"in": {"Inline": {"Audio": {"rate": 48000, "samples": SIGNAL}}}})
    if grants:
        request["grants"] = grants
    started = call("computation_start", configuration=reference(configuration), request=request,
                   expected=call("revision")["revision"])
    run = started["run"]
    deadline = time.monotonic() + 5
    while True:
        result = call("computation_status", run=run)
        if result["status"] == "completed":
            break
        assert result["status"] == "running" and time.monotonic() < deadline, result
        time.sleep(.005)
    assert call("computation_output", run=run, port="out")["data"]["Audio"]["samples"] == [
        v * scale for v in SIGNAL]
    call("computation_release", run=run)
    return result["receipt"]["backend"]


def run(binary, exchange_cli, out):
    out.mkdir()
    original, receiver, outputs = (out / n for n in ("original", "receiver", "outputs"))
    for folder in (original, receiver, outputs):
        folder.mkdir()
    a, b = out / "project-a", out / "project-b"
    issuer_a = cli(binary, "init", a)["issuer"]
    assert cli(binary, "init", b)["issuer"] != issuer_a
    audio, image, samples = create_media(original)
    vision = cli(binary, "media", a, original, image.name, 0, "-")["key"]
    text, audio_ref = reference(1), reference(2)
    document = create_document(original, audio, samples, text, audio_ref)
    assert subprocess.check_output([exchange_cli, "text", document, "text"], text=True) == TEXT
    bundle, worker = package(binary, original)

    with host(binary, a, original, outputs) as call:
        # Only the final operation names are accepted.
        call("r3_fact", denied="invalid", id="opening")
        call("r4_plan", denied="invalid", configuration=reference(20))
        import_mapping(call, document, audio)
        assert call("query", kind="text", key=text)["content"] == TEXT
        assert "Audio" in call("query", kind="object", key=audio_ref)
        assert "Visual" in call("query", kind="object", key=vision)
        mapped = call("relation_project", object=text, range={"TextScalars": {"start": 0, "end": 5}},
                      precision="Segment")
        assert mapped["segments"][0]["target"]["object"] == audio_ref
        composite = reference(33, issuer_a)
        members = [dict(object=key, role=role, source=None, position={"Order": i})
                   for i, (key, role) in enumerate(((text, "text"), (audio_ref, "audio"), (vision, "image")))]
        call("edit", expected=call("revision")["revision"], edits=[
            {"RegisterObject": {"Composite": dict(key=composite, domain="Document", members=members)}}])
        assert call("query", kind="object", key=composite)["Composite"]["members"] == members
        call("computation_import", file=bundle.name, expected=call("revision")["revision"])
        run_config(call, 20, .5)
        run_config(call, 21, .25)
        call("register", program=worker.name)
        assert run_config(call, 22, .5, {"executable": worker.name}) == ["fixture.half"]
        call("computation_export", configuration=reference(21), file="composite.tomc")
        call("save")

    shutil.copyfile(outputs / "composite.tomc", receiver / "copy.tomc")
    shutil.copyfile(document, receiver / "copy.tom")
    shutil.copyfile(audio, receiver / "independently-named.wav")
    with host(binary, b, receiver, outputs) as call:
        import_mapping(call, receiver / "copy.tom", receiver / "independently-named.wav")
        call("computation_import", file="copy.tomc", expected=call("revision")["revision"])
        run_config(call, 21, .25)
        call("save")
    with host(binary, b, receiver, outputs) as call:
        assert call("query", kind="text", key=text)["content"] == TEXT
        assert call("analysis_usage")["attempts"] == 0
        run_config(call, 21, .25)
    print(json.dumps(dict(status="pass", text=text, audio=audio_ref, visual=vision, composite=composite,
                          text_exchange_sha256=sha256(document.read_bytes()).hexdigest()),
                     indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("tom", "tom-exchange", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    run(args.tom.resolve(), args.tom_exchange.resolve(), args.out.resolve())
