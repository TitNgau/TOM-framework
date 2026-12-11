#!/usr/bin/env python3
"""Acceptance cases for native media, shared history and bounded calculation."""
import argparse
from fractions import Fraction
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import time
import zlib

from accept import CLIENT, HERE, RATE, Server, TOKENS, compare_pattern, digest, wave

BUILTIN = "ffmpeg-native"
DEFAULT = {"block_frames": 4096, "temporary_bytes": str(2**31), "working_bytes": str(16*2**20)}
PCM16 = {"sample": "s16_le", "rounding": "exact", "clipping": "reject"}
MEDIA = ["flac", "mp3", "m4a"]
PATTERN = [0, -7000, -1, 1, 7000, 14000, -13000, 109]


def checked(binary, *args, **kwargs):
    return subprocess.run([binary, *map(str, args)], check=True, **kwargs)


def expected_error(server, code, op, **payload):
    value = CLIENT.call(server.socket, TOKENS["editor"], dict(op=op, **payload))
    assert not value["ok"] and value["code"] == code, value
    return value["error"]


def revision(server):
    return server.call("revision")["revision"]


def observe(server, request, after_start=None, timeout=240):
    begin = time.monotonic()
    samples = []
    disk = 0
    if after_start:
        after_start()
    while True:
        before = time.monotonic()
        revision(server)
        samples.append((time.monotonic() - before) * 1000)
        status = server.call("general_task", request=request)
        # Instrumentation only. The clients issue all content commands through IPC.
        pending = server.socket.parent / "project" / "media"
        used = 0
        for item in pending.glob("pending-*/*"):
            try:
                used += item.stat().st_size
            except FileNotFoundError:
                continue
        disk = max(disk, used)
        if status["state"] != "running":
            break
        assert time.monotonic() - begin < timeout, (request, status)
        time.sleep(0.012)
    p95 = sorted(samples)[math.ceil(len(samples)*0.95)-1]
    return status, {"wall_s": time.monotonic() - begin, "revision_p95_ms": p95,
                    "poll_count": len(samples), "temporary_sampled_peak": disk}


def commit(server, request):
    return server.call("general_commit", request=request, expected=revision(server))["object"]


def import_member(server, label, file, channel, assumed=False, stream=0):
    server.call("general_import", request=label, spec={"provider": BUILTIN, "file": file,
                "decode": {"member": {"stream": stream, "channel": channel}, "assume_sdr": assumed}})
    final, meter = observe(server, label)
    assert final["state"] == "ready", final
    key = commit(server, label)
    return server.call("general_media_read", role="reader", key=key), final, meter


def audio_request(server, name, sources, frames, operation, output=PCM16, block=4096, bytes_cap=None, start=0, deadline=None):
    budget = {**DEFAULT, "block_frames": block}
    if bytes_cap:
        budget["temporary_bytes"] = str(bytes_cap)
    if deadline is not None:
        budget["deadline_ms"] = deadline
    plan = {"inputs": [{"object": key,"start":str(start),"end":str(start+frames)} for key in sources],
            "operation": operation, "output": output,"budget":budget}
    return server.call("general_audio", request=name, plan=plan), plan


def audio_run(server, name, sources, frames, operation, **kwargs):
    audio_request(server, name, sources, frames, operation, **kwargs)
    terminal, timing = observe(server, name)
    assert terminal["state"] == "ready", terminal
    key = commit(server, name)
    return server.call("general_media_read", role="reader", key=key), timing


def document_case(binary, base):
    log = base / "organization.log"
    source = json.loads((base / "rust.json").read_text())["s24"]["object"]
    server = Server(binary, base)
    created = None
    try:
        with log.open("a") as output:
            env = dict(os.environ, TOM_SDK_TOKEN=TOKENS["editor"])
            def ts(host, mode):
                checked("node", HERE / "organize.ts", host.socket, base / "rust.json", mode,
                        env=env, stdout=output, stderr=subprocess.STDOUT)
            ts(server, "setup")
            t = "跨客户端 🎧"
            created = server.call("general_new_ref")
            sha = list(hashlib.sha256(t.encode("utf-8")).digest())
            data = {"key":created,"encoding":"Utf8","origin":{"Human":{"author":"python"}},
                    "content":t,"sha256":sha,"scalars":len(t)}
            server.call("edit", expected=revision(server), edits=[{"RegisterObject":{"Text":data}},
                          {"PutFact":{"id":"python-association","fact":{"Association":{
                              "ends":[{"role":"text","object":created},{"role":"media","object":source}],
                              "predicate":"source-description","evidence":{"actor":"python","method":"provided","detail":"independent client"}}}}}])
            server.call("general_action", label={"scope":"python-editor","action":"local-gain"},
                        expected=revision(server), edits=[{"SetPlacementSettings":{
                            "id":"b","settings":{"computation":None,"parameters":{"gain":{"Rational":["3","4"]}}}}}])
            assert server.call("general_instance", id="a")["spec"]["position"]["Order"] == "9007199254740993"
            assert server.call("general_instance", id="b")["spec"]["object"] == source
            ts(server, "undo")
            server.close()
            server = Server(binary, base)
            ts(server, "conflict")
            assert server.call("query", kind="text", key=created)["content"] == t
            assert server.call("query", kind="object", key=source) is not None
            assert server.call("relation_get", id="python-association") is not None
            server.call("save")
    finally:
        if server.process.poll() is None:
            server.close()
    # Deliberately take the canonical audio offline in this synthetic project.
    server = Server(binary, base)
    try:
        bound = Path(server.call("general_media_read", role="reader", key=source)["path"])
        offline = bound.with_name("offline-fixture")
        bound.rename(offline)
        try:
            assert server.call("query", kind="text", key=created)["content"] == t
            assert server.call("general_media", key=source)["key"] == source
            expected_error(server, "failed", "general_media_read", key=source)
        finally:
            offline.rename(bound)
    finally:
        server.close()
    return {"document": created, "original_audio": source, "log": log.name, "offline_read": True,
            "scoped_history_reopened": True, "javascript_safe_integer_boundary": "9007199254740993"}


def recovery_case(binary, base):
    source = json.loads((base/"rust.json").read_text())["s16"]["object"]
    server = Server(binary,base)
    try:
        created,_ = audio_request(server,"before-kill",[source],5000,{"gain":{"factor":["1","1"]}})
        ready,_ = observe(server,"before-kill")
        assert ready["state"] == "ready"
        state = revision(server)
        server.process.kill()
        assert server.process.wait() < 0
        server.socket.unlink()
        server.log.close()
    finally:
        if server.process.poll() is None:
            server.close()
    server = Server(binary,base)
    try:
        assert revision(server).split(":")[-1] == state.split(":")[-1]
        expected_error(server,"invalid","general_task",request="before-kill")
        expected_error(server,"failed","general_media",key=created["object"])
        assert not list((base/"project"/"media").glob("pending-*"))
        staged,_ = audio_run(server,"before-kill",[source],5000,{"gain":{"factor":["1","1"]}})
        assert staged["key"] == created["object"]
        server.call("save")
    finally:
        server.close()
    moved = base/"project-moved"
    current = base/"project"
    current.rename(moved)
    try:
        answer=subprocess.run([binary,"status",moved],capture_output=True)
        assert answer.returncode!=0 and "fork" in answer.stderr.decode(),answer.stderr
    finally:
        moved.rename(current)
    fork = base/"fork"
    receipt=json.loads(checked(binary,"fork",current,fork,capture_output=True).stdout)
    original=json.loads(checked(binary,"status",current,capture_output=True).stdout)
    assert receipt["issuer"] != original["issuer"] and receipt["history"] == original["history"]
    key=json.loads(checked(binary,"object",fork,source,capture_output=True).stdout)["Media"]["key"]
    assert key == source
    assert (fork/"media"/staged["sha256"]).read_bytes() == Path(staged["path"]).read_bytes()
    return {"staged_job_recovery":True,"replayed_key":created["object"],"fork_identity":receipt,
            "relocated_writer_rejected":True,"preserved_resource_sha256":staged["sha256"]}


def channels(path, count, mask, pattern):
    width = 2
    subformat = struct.pack("<IHH8s", 1, 0, 0x10, bytes.fromhex("800000aa00389b71"))
    fmt = struct.pack("<HHIIHHHHI",0xfffe,count,RATE,RATE*count*width,count*width,16,22,16,mask)+subformat
    pcm = struct.pack("<" + "h"*len(pattern), *pattern) * 64
    body = b"WAVEfmt " + struct.pack("<I",len(fmt)) + fmt + b"data" + struct.pack("<I",len(pcm)) + pcm
    path.write_bytes(b"RIFF"+struct.pack("<I",len(body))+body)


def media_case(binary, base):
    resource_dir = base / "resources"
    for ext, codec in zip(MEDIA, ("flac", "libmp3lame", "aac")):
        checked("ffmpeg", "-v", "error", "-i", resource_dir/"s16.wav", "-c:a", codec, resource_dir/f"loss.{ext}")
    original = json.loads((base / "rust.json").read_text())
    server = Server(binary, base)
    receipts = {}
    try:
        for ext in MEDIA:
            result, probe, _ = import_member(server, f"codec-{ext}", f"loss.{ext}", 0)
            audio = result["signal"]["audio"]
            codec = "pcm_s16le" if ext == "flac" else "pcm_f32le"
            variant = codec.removeprefix("pcm_")
            raw = checked("ffmpeg", "-v", "error", "-i", resource_dir/f"loss.{ext}",
                          "-map", "0:a:0","-ac","1","-c:a",codec,"-f",variant,"pipe:1",capture_output=True).stdout
            assert raw == Path(result["path"]).read_bytes()
            assert probe["sources"]["streams"][0]["codec"] == {"mp3":"mp3","m4a":"aac","flac":"flac"}[ext]
            receipts[ext] = {"frames": audio["frames"], "sha256": result["sha256"],
                             "stream": probe["sources"]["streams"][0]}
        for layout, roles, mask in (("stereo", ["front-left","front-right"], 3),
                                    ("5.1", ["front-left","front-right","front-center","lfe","back-left","back-right"], 0x3f)):
            samples = [i*1000-359 for i in range(len(roles))]
            fn = resource_dir / f"{layout}.wav"
            channels(fn,len(roles),mask,samples)
            result = []
            for i, role in enumerate(roles):
                decoded, _, _ = import_member(server, f"{layout}-{i}", fn.name, i)
                assert decoded["origin"]["source"]["channel"] == i
                assert decoded["origin"]["source"]["role"] == role, decoded
                assert Path(decoded["path"]).read_bytes() == struct.pack("<h",samples[i])*64
                result.append({"role":role,"value":samples[i],"object":decoded["key"]})
            receipts[layout] = result
        key = original["s32"]["object"]
        f32 = {"sample":"f32_le","rounding":"exact","clipping":"reject"}
        audio_request(server, "s32-exact-f32", [key], 5001, "copy", output=f32)
        no, _ = observe(server,"s32-exact-f32")
        assert no["state"] == "failed" and "precision" in no["detail"], no
        approximate, _ = audio_run(server,"s32-explicit-f32",[key],5001,"copy",output={**f32,"rounding":"nearest_even"})
        old = server.call("general_media_read", key=key)
        expected = b"".join(struct.pack("<f", n / 2147483648) for (n,) in struct.iter_unpack("<i",Path(old["path"]).read_bytes()))
        assert expected == Path(approximate["path"]).read_bytes()
        receipts["s32-f32"] = {"exact":no["detail"],"nearest_even":approximate["sha256"]}
        server.call("save")
    finally:
        server.close()
    for layout in ("stereo", "5.1"):
        members = receipts[layout]
        name = f"{layout}-ordered.wav"
        spec = {"layout": "surround51" if layout == "5.1" else "stereo",
                "audio": [row["object"] for row in members],
                "file": name, "max_bytes": "65536"}
        command = base / f"export-{layout}.json"
        command.write_text(json.dumps(spec))
        checked(binary,"general-export-wav",base/"project",base,command,capture_output=True)
        output = base / name
        actual = checked("ffmpeg","-v","error","-i",output,"-c:a","pcm_s16le","-f","s16le","pipe:1",capture_output=True).stdout
        block = struct.pack("<"+"h"*len(members),*(r["value"] for r in members))
        assert actual == block*64
        order = checked("ffprobe","-v","error","-select_streams","a:0","-show_entries","stream=channel_layout",
                        "-of","default=noprint_wrappers=1:nokey=1",output,capture_output=True).stdout.decode().strip()
        assert order == layout, order
        receipts[f"{layout}-export"] = {"file":name,"sha256":digest(output),"layout":order}
        spec.update(audio=spec["audio"][::-1],file=f"{layout}-invalid-order.wav")
        command.write_text(json.dumps(spec))
        fail = subprocess.run([binary,"general-export-wav",base/"project",base,command],capture_output=True)
        assert fail.returncode != 0 and not (base / spec["file"]).exists()
    return receipts


def long_case(binary, base):
    path = base / "resources" / "two-hours.wav"
    total = 7200 * RATE
    if path.exists() and path.stat().st_size == total * 2 + 44:
        fixture = {"container":digest(path),"frames":total,"width":2,"pattern":struct.pack("<8h",*PATTERN).hex()}
    else:
        fixture = wave(path, PATTERN, 2, total)

    server = Server(binary, base)
    try:
        source, _, imported = import_member(server, "two-hours", path.name, 0)
        assert source["signal"]["audio"]["frames"] == str(total)
        key = source["key"]
        answer, plan = audio_request(server, "long-gain", [key], total, {"gain":{"factor":["2","1"]}})
        assert answer["state"] == "running"
        old = revision(server)
        def concurrent():
            server.call("edit", expected=old, edits=[{"CreateDomain":{"id":"during-compute","domain":"Document"}}])
        terminal, timing = observe(server, "long-gain", concurrent)
        assert terminal["state"] == "ready" and timing["poll_count"] > 10, (terminal,timing)
        assert timing["wall_s"] <= 240 and timing["revision_p95_ms"] <= 250
        assert timing["temporary_sampled_peak"] <= 2**31
        expected_error(server,"conflict","general_commit",request="long-gain",expected=old)
        expected_error(server,"failed","general_media",key=answer["object"])
        output = commit(server, "long-gain")
        bound = server.call("general_media_read", role="reader", key=output)
        assert compare_pattern(bound["path"],struct.pack("<8h",*(x*2 for x in PATTERN)),2,total) == bound["sha256"]
        assert server.call("general_audio", request="long-gain", plan=plan)["state"] == "committed"
        assert server.call("general_commit", request="long-gain", expected=old)["reused"] is True

        ready, _ = audio_request(server, "cancel-active", [key], total, "copy")
        t0 = time.monotonic()
        server.call("general_cancel", request="cancel-active")
        ended, _ = observe(server,"cancel-active")
        cancel_ms = (time.monotonic()-t0)*1000
        assert ended["state"] == "cancelled" and cancel_ms <= 1000, (ended,cancel_ms)
        expected_error(server,"failed","general_media",key=ready["object"])

        ready, _ = audio_request(server, "deadline", [key], total, "copy", deadline=1)
        timed, _ = observe(server,"deadline")
        assert timed["state"] == "failed" and timed["code"] == "timeout", timed
        expected_error(server,"failed","general_media",key=ready["object"])

        ready, _ = audio_request(server, "disk-cap", [key], 20_000,"copy",bytes_cap=256)
        stopped, _ = observe(server,"disk-cap")
        assert stopped["state"]=="failed" and stopped["code"]=="limit",stopped
        expected_error(server,"failed","general_media",key=ready["object"])

        ready, _ = audio_request(server, "cancel-ready", [key], 20_000,"copy")
        ended, _ = observe(server,"cancel-ready")
        assert ended["state"] == "ready"
        assert server.call("general_cancel",request="cancel-ready")["state"] == "cancelled"
        expected_error(server,"invalid","general_commit",request="cancel-ready",expected=revision(server))
        expected_error(server,"failed","general_media",key=ready["object"])

        compact = 20_000
        signal = (PATTERN*(compact//len(PATTERN)+1))[:compact]
        tests = [
            ("delay", {"delay":{"frames":257,"extend":True}}, PCM16,
             struct.pack("<"+"h"*(compact+257),*([0]*257+signal))),
            ("resample", {"resample":{"rate":32000}}, PCM16,
             struct.pack("<"+"h"*((compact*2+2)//3),*[signal[i*3//2] for i in range((compact*2+2)//3)])),
        ]
        state = 0.0
        data = []
        for n in signal:
            state = n/65536 + state/2
            data.append(struct.pack("<f",state))
        tests.append(("one-pole",{"one_pole":{"alpha":["1","2"]}},
                      {"sample":"f32_le","rounding":"nearest_even","clipping":"reject"}, b"".join(data)))
        blocks = {}
        for label, operation, output_policy, expected in tests:
            hashes = []
            for block in [127,4096]:
                computed, _ = audio_run(server,f"{label}-{block}",[key],compact,operation,
                                        output=output_policy,block=block)
                assert Path(computed["path"]).read_bytes() == expected,(label,block)
                hashes.append(computed["sha256"])
            assert hashes[0] == hashes[1]
            blocks[label] = hashes[0]
        server.call("save")
    finally:
        server.close()
    assert server.peak_rss <= 128 * 2**20, server.peak_rss
    reloaded = Server(binary, base)
    try:
        assert reloaded.call("general_task", request="long-gain")["state"] == "committed"
        assert reloaded.call("general_media_read", role="reader", key=output)["sha256"] == bound["sha256"]
        assert reloaded.call("general_task", request="two-hours")["state"] == "committed"
    finally:
        reloaded.close()
    return {"source":fixture,"processing":timing,"import":imported,"peak_rss_bytes":server.peak_rss,
            "output_sha256":bound["sha256"],"cancel_ms":cancel_ms,"cross_block":blocks,
            "cancel_ready":True,"deadline_code":timed["code"],"stale_revision":True,"idempotent_reopen":True,"byte_budget_rejection":True}


def png(path, w, h, rgba):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB",w,h,8,6,0,0,0)
    data = zlib.compress((b"\0" + rgba*w)*h)
    path.write_bytes(bytes.fromhex("89504e470d0a1a0a")+chunk(b"IHDR",header)+chunk(b"IDAT",data)+chunk(b"IEND",b""))


def frame_grid(source):
    data = json.loads(checked("ffprobe","-v","error","-select_streams","v:0","-show_streams","-show_frames",
        "-show_entries","stream=time_base,has_b_frames:frame=best_effort_timestamp,duration,pkt_duration", "-of","json",source,
        capture_output=True).stdout)
    marks = [int(row["best_effort_timestamp"]) for row in data["frames"]]
    delta = int(data["frames"][-1].get("duration",data["frames"][-1].get("pkt_duration")))
    base = Fraction(data["streams"][0]["time_base"])
    return [base * (i-marks[0]) for i in marks+[marks[-1]+delta]], base*marks[0], data["streams"][0]["has_b_frames"]


def visual_prepare(resources):
    primary = resources / "picture.mp4"
    common = ["-c:v","libx264","-bf","2","-pix_fmt","yuv420p","-color_range","tv","-colorspace","bt709",
              "-color_primaries","bt709","-color_trc","bt709"]
    checked("ffmpeg","-y","-v","error","-f","lavfi","-i","testsrc2=size=320x180:rate=30000/1001",
            "-frames:v","900",*common,"-output_ts_offset","1",primary)
    vfr = resources / "vfr.mov"
    checked("ffmpeg","-y","-v","error","-f","lavfi","-i","testsrc2=size=96x64:rate=25:duration=3",
            "-vf","select='not(mod(n,3))+not(mod(n,5))'","-fps_mode","vfr",*common,"-use_editlist","1",vfr)
    overlay = resources / "green.png"
    png(overlay,64,64,bytes([0,255,0,128]))
    checked("ffmpeg","-y","-v","error","-i",overlay,"-frames:v","1","-update","1",resources/"still.jpg")


def time_pair(value):
    value = Fraction(value)
    return [str(value.numerator),str(value.denominator)]


def visual_case(binary, base):
    resources = base / "resources"
    visual_prepare(resources)
    (resources/"independent.rgba").write_bytes(bytes([255,0,0,96]) * (16*16))
    checked(binary.parent/"examples"/"general_media",base,"add-visual")
    external_key=json.loads((base/"rust-visual.json").read_text())["object"]
    if not (resources/"two-hours.wav").exists():
        wave(resources/"two-hours.wav",PATTERN,2, 2_000_000)
    server = Server(binary, base)
    info = {}
    try:
        primary, _, _ = import_member(server,"video","picture.mp4",None,True)
        alt, _, _ = import_member(server,"vfr","vfr.mov",None,True)
        still, _, _ = import_member(server,"png","green.png",None,True)
        jpeg, _, _ = import_member(server,"jpeg","still.jpg",None,True)
        external = server.call("general_media_read", role="reader", key=external_key)
        assert external["origin"]["source"]["provider"] == "example.native"
        assert Path(external["path"]).read_bytes() == (resources/"independent.rgba").read_bytes()
        assert jpeg["signal"]["visual"]["boundaries"] == []
        for item, name in [(primary,"picture.mp4"),(alt,"vfr.mov")]:
            grid, first, b_frames = frame_grid(resources/name)
            assert b_frames > 0
            assert item["signal"]["visual"]["boundaries"] == list(map(time_pair,grid))
            assert item["origin"]["source"]["stream"]["source_start"] == time_pair(first)
            info[name] = {"first":time_pair(first),"grid":len(grid),"has_b_frames":b_frames,
                          "steps":sorted(set(str(b-a) for a,b in zip(grid,grid[1:]))),"sha256":item["sha256"]}
        assert info["picture.mp4"]["first"] != ["0","1"]
        assert len(info["vfr.mov"]["steps"])>1
        assert Path(still["path"]).read_bytes() == bytes([0,255,0,128])*64*64
        refs = {r["key"]:r for r in [primary,alt,still,jpeg,external]}
        donor = server.call("general_task",request="s16")
        mix_src = server.call("query", kind="object", key=donor["object"])
        assert mix_src is not None
        # The duration and output layout are deliberately independent of the input sample and frame origins.
        end = Fraction(3003,100)
        frame_rate = {"numerator":30000,"denominator":1001}
        total_samples = int(end*RATE)
        if (resources/"two-hours.wav").stat().st_size > 690_000_000:
            audio = server.call("general_task",request="two-hours")["object"]
        else:
            audio,_,_ = import_member(server,"compose-sound","two-hours.wav",0)
            audio=audio["key"]
        mixed,_ = audio_run(server,"compose-mix",[audio,audio],total_samples,"mix")
        def layer(key, source, start, stop, target, crop=None, rotation=0, alpha=255, fade=0):
            return {"object":key,"timing":{"source":time_pair(source),"at":[time_pair(start),time_pair(stop)]},
                    "transform":{"target":dict(zip(("x","y","width","height"),target)),
                                 "crop":dict(zip(("x","y","width","height"),crop)) if crop else None,
                                 "rotation":rotation,"opacity":alpha,"fade":fade}}
        layers = [
            layer(primary["key"],0,0,end,[0,0,288,180],[0,0,288,180]),
            layer(still["key"],0,0,2,[288,0,32,32],[0,0,40,40],90),
            layer(alt["key"],Fraction(3,10),1,2,[212,20,76,50],None,180,220),
        ]
        for i in range(6):
            if i == 0:
                layers.append(layer(external_key,0,3,4,[288,0,32,32],None,270))
            else:
                layers.append(layer((jpeg if i % 2 else still)["key"],0,3+i*3,4+i*3,[15+i,20,20,24],None,0,192,5))
        assert len(layers)==9 and all(x["object"] in refs for x in layers)
        plan = {"canvas":{"width":320,"height":180,"rate":frame_rate,"frames":900,"background":[0,0,0,0]},"layers":layers}
        server.call("general_compose",request="composite",plan=plan)
        final,meter = observe(server,"composite",timeout=180)
        assert final["state"]=="ready",final
        visual_key = commit(server,"composite")
        result = server.call("general_media_read",role="reader",key=visual_key)
        assert len(result["signal"]["visual"]["boundaries"])==901
        with open(result["path"],"rb") as read:
            frame=read.read(320*180*4)
            read.seek(100 * 320 * 180 * 4 + 4*300)
            assert read.read(4) == bytes([255,0,0,96])
        assert frame[4*300:4*301] == bytes([0,255,0,128])
        assert frame[4*(320*90+300):4*(320*90+301)] == bytes(4)
        assert digest(result["path"]) == result["sha256"]
        server.call("save")
    finally:
        server.close()
    assert server.peak_rss <= 512*2**20
    spec = {"visual":visual_key,"audio":mixed["key"],"rate":frame_rate,"file":"composite.mkv","max_bytes":str(300*2**20)}
    path = base/"mkv.json"
    path.write_text(json.dumps(spec))
    t0=time.monotonic()
    checked(binary,"general-export-mkv",base/"project",base,path)
    encode=time.monotonic()-t0
    assert encode+meter["wall_s"]<=180
    actual=base/"composite.mkv"
    for args,sha in [(["-map","0:v:0","-pix_fmt","rgba","-f","rawvideo"],result["sha256"]),
                     (["-map","0:a:0","-c:a","pcm_s16le","-f","s16le"],mixed["sha256"])]:
        work=subprocess.Popen(["ffmpeg","-v","error","-i",actual,*args,"pipe:1"],stdout=subprocess.PIPE)
        with work.stdout as reader:
            got=hashlib.file_digest(reader,"sha256").hexdigest()
        assert work.wait()==0 and got==sha,(args,got,sha)
    return {"external_provider":external["origin"]["source"]["provider"],"sources":info,"visual":result["sha256"],"audio":mixed["sha256"],"mkv":digest(actual),
            "wall_s":meter["wall_s"],"encode_wall_s":encode,"rss_bytes":server.peak_rss,
            "temporary_sampled_peak":meter["temporary_sampled_peak"],"layers":len(layers),"frames":900,"samples":total_samples}


def main():
    cmd=argparse.ArgumentParser()
    cmd.add_argument("phase",choices=("organization","recovery","media","long","visual"))
    cmd.add_argument("root",type=Path)
    cmd.add_argument("--tom",required=True,type=Path)
    args=cmd.parse_args()
    base=args.root.resolve()
    fn={"organization":document_case,"recovery":recovery_case,"media":media_case,"long":long_case,"visual":visual_case}[args.phase]
    report=fn(args.tom.resolve(),base)
    (base/f"{args.phase}-evidence.json").write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n")
    print(json.dumps(report,ensure_ascii=False))


if __name__ == "__main__":
    main()
