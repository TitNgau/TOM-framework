"""Dedicated full-length IPC workloads derived from the PME-1 direct commands."""
import argparse
from fractions import Fraction
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

from common import Server, bind, commit, digest, p95, record, revision, setup

GIB = 1024 ** 3
RATE = 48_000
SAMPLES = 345_600_000


def seconds(value, denominator=1):
    return [value, denominator]


def rect(x, y, w, h):
    return dict(x=x, y=y, width=w, height=h)


def layer(slot, source, extent, target, **properties):
    return dict(input=slot, source=seconds(source), start_frame=0, end_frame=extent,
                target=target, sampling="lanczos", **properties)


def video_plan(rate, smoke):
    count = (8 if smoke else (5448 if rate == 30 else 660)) * rate
    trim = 6 if rate == 30 else 0
    layers = [layer(0, trim, count, rect(0, 0, 3840, 2160), flip_x=True)]
    if rate == 30:
        layers[0]["paint"] = dict(rect=rect(96, 72, 320, 180), rgba=[0, 0, 255, 153])
    else:
        layers.append(layer(1, 0, count, rect(96, 72, 960, 540)))
    return {"video": dict(width=3840, height=2160, rate=seconds(rate), frames=count, layers=layers,
                          audio=dict(input=len(layers), source=seconds(trim), gain=.8),
                          codec="h264_videotoolbox", container="mp4", bitrate=30_000_000 if rate == 30 else 45_000_000,
                          hardware_decode=True)}


def ps_tree(pid):
    lines = subprocess.check_output(["ps", "-ax", "-o", "pid=,ppid=,rss=,%cpu="], text=True)
    rows = [(int(pid), int(ppid), int(rss), float(cpu)) for pid, ppid, rss, cpu in map(str.split, lines.splitlines())]
    tree = {pid}
    while True:
        expanded = tree | {child for child, parent, _, _ in rows if parent in tree}
        if expanded == tree:
            break
        tree = expanded
    return [{"pid": pid, "parent_pid": parent, "rss_bytes": rss * 1024, "cpu_pct": cpu}
            for pid, parent, rss, cpu in rows if pid in tree]


def export(sdk, root, name, program, inputs, output_bytes):
    name = f"{name}-encode"
    filename = "mix.wav" if "audio" in program else "export.mp4"
    receipt = root / f"{name}.samples.jsonl"
    if os.environ.get("TOM_ACCEPT_SAVED_PROGRAM"):
        plan = sdk.call("production_save_program", expected=revision(sdk),
                        spec={"program": program, "inputs": inputs})
        record(root / "saved-program.json", plan)
        sdk.call("save")
        binary = sdk.process.args[0]
        sdk.close()
        sdk.__init__(binary, root)
        request = dict(computation=plan["key"], file=filename, max_bytes=output_bytes,
                       expected=revision(sdk))
        step = "production_run_program"
    else:
        request = dict(program=program, inputs=inputs, file=filename, max_bytes=output_bytes,
                       expected=revision(sdk))
        step = "production_export"
    record(root / "export-request.json", {"command": step, "request": name, "spec": request})
    started = time.monotonic()
    sdk.call(step, request=name, spec=request)
    next_sample = started
    polls = []
    peak = 0
    with receipt.open("w", buffering=1) as raw:
        while True:
            before = time.monotonic()
            sdk.call("revision", role="observer")
            polls.append((time.monotonic() - before) * 1000)
            status = sdk.call("production_task", request=name, role="observer")
            if time.monotonic() >= next_sample or status["state"] != "running":
                tree = ps_tree(sdk.process.pid)
                peak = max(peak, sum(item["rss_bytes"] for item in tree))
                progress = sdk.call("production_progress", request=name, role="observer")
                item = dict(at_seconds=time.monotonic() - started, status=status, progress=progress, tree=tree)
                raw.write(json.dumps(item) + "\n")
                if len(polls) % 20 < 2 or status["state"] != "running":
                    print(name, item["at_seconds"], progress, status, flush=True)
                next_sample = time.monotonic() + 1.0
            if status["state"] != "running":
                if status["state"] != "ready":
                    raise RuntimeError(status)
                break
            time.sleep(.05)
    result = commit(sdk, name)
    assert result == commit(sdk, name)
    end = time.monotonic()
    sdk.call("save")
    data = dict(seconds=end - started, control_p95_ms=p95(polls), samples=len(polls),
                peak_observed_rss_bytes=peak, progress=progress, result=result)
    output = root / filename
    data["output_bytes"] = output.stat().st_size
    if "video" in program:
        data["fps"] = program["video"]["frames"] / data["seconds"]
    record(root / "export-timing.json", data)
    print(name, data, flush=True)
    return output


def inspect(output):
    argv = ["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", str(output)]
    result = json.loads(subprocess.check_output(argv))
    record(output.parent / "output-probe.json", {"argv": argv, **result})
    return result["streams"]


def verify_audio(output, expected, reference):
    stream, = inspect(output)
    assert (stream["codec_name"], int(stream["sample_rate"]), stream["channels"],
            int(stream["duration_ts"])) == ("pcm_f32le", RATE, 2, expected), stream
    argv = ["ffmpeg", "-v", "error", "-i", str(output), "-map", "0:a:0", "-f", "f32le", "-c:a", "pcm_f32le", "-"]
    reference_argv = [str(reference) if item == str(output) else item for item in argv] if reference else None
    hashed = hashlib.sha256()
    count = 0
    raw = subprocess.Popen(argv, stdout=subprocess.PIPE)
    peer = subprocess.Popen(reference_argv, stdout=subprocess.PIPE) if reference else None
    try:
        while data := raw.stdout.read(2**20):
            if peer:
                assert data == peer.stdout.read(len(data)), ("first differing block at byte", count)
            hashed.update(data)
            count += len(data)
        assert count == expected * 2 * 4, count
        if peer:
            assert not peer.stdout.read(1)
            assert peer.wait() == 0
        assert raw.wait() == 0
    finally:
        for process in (raw, peer):
            if process and process.poll() is None:
                process.kill()
                process.wait()
    record(output.parent / "independent-audio.json",
           dict(argv=argv, reference_argv=reference_argv, mono_samples=expected, bytes=count,
                f32le_sha256=hashed.hexdigest(), output_sha256=digest(output)))


def verify_video(output, expected, rate, reference, width=3840, height=2160, *, exact_audio=False):
    streams = inspect(output)
    visual = next(stream for stream in streams if stream["codec_type"] == "video")
    assert (visual["codec_name"], visual["width"], visual["height"], visual["avg_frame_rate"]) == ("h264", width, height, f"{rate}/1"), visual
    assert int(visual["nb_frames"]) == expected, visual
    audio = next(stream for stream in streams if stream["codec_type"] == "audio")
    assert audio["codec_name"] == "aac" and audio["start_pts"] == 0, audio
    if exact_audio:
        presented=int(audio["duration_ts"])*Fraction(audio["time_base"])
        expected_time=Fraction(expected,rate)
        assert abs(presented-expected_time)*int(audio["sample_rate"])<=1, audio
    a_seconds = int(audio["duration_ts"]) / int(audio["sample_rate"])
    assert abs(a_seconds - expected / rate) <= .025, audio
    argv = ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_packets",
            "-show_entries", "packet=pts,dts,duration", "-of", "csv=p=0", str(output)]
    process = subprocess.Popen(argv, stdout=subprocess.PIPE, text=True)
    step = 90_000 // rate
    count = 0
    with (output.parent / "output-grid.csv").open("w") as evidence:
        for line in process.stdout:
            if not line.strip():
                continue
            pts, dts, duration = map(int, line.strip().split(",")[:3])
            assert (pts, dts, duration) == (count * step, count * step, step), (count, line)
            evidence.write(line)
            count += 1
    assert process.wait() == 0 and count == expected
    # Resolve content independently around the head, cut grid, internal points and last GOP.
    samples = []
    for timestamp in sorted({0, 1, expected // rate // 4, expected // rate // 2, expected // rate - 1}):
        def rgb(path):
            args = ["ffmpeg", "-v", "error", "-ss", str(timestamp), "-i", str(path), "-map", "0:v:0",
                    "-frames:v", "1", "-pix_fmt", "yuv420p", "-c:v", "rawvideo", "-threads:v", "1", "-f", "rawvideo", "-"]
            return args, subprocess.check_output(args)
        args, observed = rgb(output)
        assert len(observed) == width * height * 3 // 2
        comparison = {}
        if reference:
            target_argv, target = rgb(reference)
            assert len(target) == len(observed)
            # VideoToolbox output is compared on the decoded 8-bit planes at their original size.
            from collections import Counter
            mse = 0.0
            if observed != target:
                histogram = Counter(abs(l - r) for l, r in zip(observed, target))
                mse = sum(delta * delta * amount for delta, amount in histogram.items()) / len(observed)
                assert mse <= 16.0, (timestamp, mse)
            comparison = {"reference_argv": target_argv, "reference_sha256": hashlib.sha256(target).hexdigest(), "mse": mse}
        samples.append(dict(at_seconds=timestamp, argv=args, sha256=hashlib.sha256(observed).hexdigest(), **comparison))
    record(output.parent / "independent-video.json", dict(packets=count, packet_argv=argv,
           duration_seconds=expected / rate, audible_stream_declared_seconds=a_seconds,
           decoded_samples=samples, output_sha256=digest(output)))


def audio_work(binary, root, sources, envelope):
    case = sources / "reference-audio32"
    fixtures = {f"stem-{i:02}.wav": case / "media" / f"stem-{i:02}.wav" for i in range(32)}
    if not root.exists():
        setup(binary, root, fixtures)
    keys = []
    receipted = {}
    sdk = Server(binary, root)
    try:
        if (root / "keys.json").exists():
            keys = json.loads((root / "keys.json").read_text())
        else:
            for filename in fixtures:
                key, duration, control = bind(sdk, filename, channel=0)
                info = sdk.call("production_original", key=key)
                assert info["signal"]["audio"]["frames"] == SAMPLES, info
                keys.append(key)
                receipted[filename] = dict(seconds=duration, control_p95_ms=p95(control), source=info)
                print(filename, duration, flush=True)
            sdk.call("save")
            record(root / "inputs.json", receipted)
            record(root / "keys.json", keys)
        clips = [dict(input=i, sample=0, extent=SAMPLES, at=i * 47 * 48,
                      gain=round(.15 + .01 * (i % 7), 2)) for i in range(32)]
        if envelope:
            clips[0]["envelope"] = [{"sample": 0, "value": 1.0}, {"sample": 172_800_000, "value": 0.85},
                                    {"sample": 345_599_999, "value": 1.0}]
        program = {"audio": dict(rate=RATE, frames=SAMPLES, clips=clips, stereo=[1.0, .75])}
        output = export(sdk, root, "audio32", program, keys, 4 * GIB)
    finally:
        sdk.close()
    verify_audio(output, SAMPLES, None if envelope else case / "media/mix.wav")


def video_work(binary, root, sources, rate, smoke):
    case = sources / f"reference-4k{rate}"
    if not root.exists():
        assets = {"original.mp4": case / "media/original.mp4"}
        if rate == 60:
            assets["overlay.mp4"] = case / "media/overlay.mp4"
        if smoke:
            # Smoke uses the phase-1 source container, with the same coded format and color.
            # Full-length evidence always comes from the unmodified phase-1 sources.
            separate = root.with_name(f"{root.name}-fixtures")
            separate.mkdir(exist_ok=True)
            for name, media in list(assets.items()):
                short = separate / name
                if not short.exists():
                    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-i", str(media),
                                    "-map", "0", "-c", "copy", "-t", "16", str(short)], check=True)
                assets[name] = short
        setup(binary, root, assets)
    sdk = Server(binary, root)
    try:
        if (root / "keys.json").exists():
            keys = json.loads((root / "keys.json").read_text())
        else:
            labels = [("main", "original.mp4", None, 0)]
            if rate == 60:
                labels.append(("overlay", "overlay.mp4", None, 0))
            labels.append(("sound", "original.mp4", 0, 1))
            keys = []
            for label, file, channel, stream in labels:
                key, duration, control = bind(sdk, label, file, channel=channel, stream=stream)
                print(label, duration, flush=True)
                keys.append(key)
            sdk.call("save")
            record(root / "keys.json", keys)
        program = video_plan(rate, smoke)
        output = export(sdk, root, f"video{rate}", program, keys, (36 if rate == 30 else 10) * GIB)
    finally:
        sdk.close()
    verify_video(output, program["video"]["frames"], rate, None if smoke else case / "media/export.mp4")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("sources", type=Path)
    parser.add_argument("case", choices=("audio32", "video30", "video60"))
    parser.add_argument("--smoke", action="store_true")
    parser.add_argument("--envelope", action="store_true")
    args = parser.parse_args()
    BINARY = args.binary.resolve()
    if args.case == "audio32":
        audio_work(BINARY, args.root.resolve(), args.sources.resolve(), args.envelope)
    else:
        video_work(BINARY, args.root.resolve(), args.sources.resolve(), int(args.case[-2:]), args.smoke)
