#!/usr/bin/env python3
"""Measure local FFmpeg reference jobs. Use a new output directory per run."""

import argparse
from array import array
import math
import json
import os
from pathlib import Path
import plistlib
import random
import signal
import subprocess
import sys
import time
import wave


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n")


def profile_gpu():
    try:
        query = ["/usr/sbin/ioreg", "-r", "-c", "IOAccelerator", "-d", "1", "-a"]
        devices = plistlib.loads(subprocess.check_output(query, timeout=3))
        stats = next(device["PerformanceStatistics"] for device in devices
                     if "PerformanceStatistics" in device)
        return {key: stats[key] for key in (
            "Device Utilization %", "Renderer Utilization %", "Tiler Utilization %",
            "In use system memory", "In use system memory (driver)"
        ) if isinstance(stats.get(key), int)}
    except (OSError, ValueError, StopIteration, subprocess.SubprocessError):
        return {}


def process_rss(root_pid):
    if root_pid is None:
        return {}
    data = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss="], text=True)
    processes = [tuple(map(int, line.split())) for line in data.splitlines() if line.strip()]
    tracked = {root_pid}
    while True:
        children = {pid for pid, parent, _ in processes if parent in tracked}
        if children <= tracked:
            break
        tracked |= children
    return {str(pid): kib * 1024 for pid, _, kib in processes if pid in tracked}


def disk_usage(directory):
    stats = [path.stat() for path in directory.iterdir() if path.is_file()]
    return {
        "logical_bytes": sum(stat.st_size for stat in stats),
        "allocated_bytes": sum(stat.st_blocks * 512 for stat in stats),
    }


def measure(run, name, argv, *, sample=True):
    evidence, media = run / "evidence", run / "media"
    write_json(evidence / f"{name}.argv.json", argv)
    started = time.monotonic()
    started_utc = time.time()
    wait_status, usage = None, None
    with (evidence / f"{name}.stdout.log").open("wb") as out, (
        evidence / f"{name}.stderr.log"
    ).open("wb") as err, (evidence / f"{name}.samples.jsonl").open("w") as telemetry:
        child = subprocess.Popen(argv, cwd=media, stdout=out, stderr=err,
                                 stdin=subprocess.DEVNULL, start_new_session=True)
        try:
            if sample:
                next_sample = started
                while time.monotonic() - started < 4 * 3600:
                    pid, wait_status, usage = os.wait4(child.pid, os.WNOHANG)
                    if pid:
                        break
                    now = time.monotonic()
                    if now >= next_sample:
                        row = {"seconds": now - started, "rss_bytes_by_pid": process_rss(child.pid),
                               "gpu_system": profile_gpu(), "files": disk_usage(media)}
                        telemetry.write(json.dumps(row) + "\n")
                        telemetry.flush()
                        next_sample = now + 1
                    time.sleep(0.05)
                else:
                    raise TimeoutError(name)
            else:
                _, wait_status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(wait_status)
        finally:
            if child.returncode is None:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait()
    meta = {
        "command": name, "started_epoch": started_utc, "seconds": time.monotonic() - started,
        "returncode": child.returncode, "user_seconds": usage.ru_utime,
        "system_seconds": usage.ru_stime, "peak_rss_bytes_wait4": (
            usage.ru_maxrss if os.uname().sysname == "Darwin" else usage.ru_maxrss * 1024
        ), "final_files": disk_usage(media),
    }
    write_json(evidence / f"{name}.result.json", meta)
    print(f"{name} {meta['seconds']:.3f}s exit={child.returncode}", flush=True)
    if child.returncode:
        raise RuntimeError(f"{name} failed, see {evidence}")
    return meta


def ffmpeg(run, name, args, **options):
    return measure(run, name, [
        "ffmpeg", "-hide_banner", "-loglevel", "warning", "-nostats",
        "-stats_period", "15", "-progress", "pipe:1", "-nostdin", "-n",
        "-filter_threads", "4", "-filter_complex_threads", "4", *args,
    ], **options)


def metadata(run, name, path):
    measure(run, name, [
        "ffprobe", "-v", "error", "-count_packets", "-show_streams", "-show_format",
        "-of", "json", path,
    ])
    return json.loads((run / "evidence" / f"{name}.stdout.log").read_text())


def concat(run, clip, repetitions):
    (run / "media" / f"{clip}.concat").write_text(
        "ffconcat version 1.0\n" + (f"file {clip}\nduration 12\n" * repetitions)
    )
    return ["-f", "concat", "-safe", "1", "-i", f"{clip}.concat"]


def h264(fps, bitrate):
    return [
        "-c:v", "h264_videotoolbox", "-allow_sw", "0", "-profile:v", "high",
        "-pix_fmt", "yuv420p", "-g", str(2 * fps), "-bf", "0",
        "-b:v", bitrate, "-color_range", "tv", "-color_primaries", "bt709",
        "-color_trc", "bt709", "-colorspace", "bt709",
        "-video_track_timescale", "90000",
    ]


def ingest_reference(run, source, seconds, quick):
    measure(run, "source_sha256", ["shasum", "-a", "256", source])
    measure(run, "packets", [
        "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_packets",
        "-show_entries", "packet=pts,dts,duration,pos,size,flags", "-of", "csv=p=0", source,
    ])
    rng = random.Random(20261211)
    timestamps = [0.341, seconds - 2.412] + [
        rng.randrange(0, (seconds - 2) * 1000) / 1000 for _ in range(38)
    ]
    timing = []
    for index, timestamp in enumerate(timestamps[:4] if quick else timestamps):
        name = f"seek-{index:02}"
        result = ffmpeg(run, name, [
            "-hwaccel", "videotoolbox", "-ss", f"{timestamp:.3f}", "-i", source,
            "-map", "0:v:0", "-frames:v", "1", "-an", "-c:v", "rawvideo", "-threads:v", "1",
            "-pix_fmt", "yuv420p", "-f", "framehash", "-",
        ], sample=False)
        with (run / "evidence" / f"{name}.stdout.log").open() as log:
            hashes = [line.strip() for line in log if line.startswith("0,")]
        if len(hashes) != 1:
            raise RuntimeError(f"{name} did not deliver exactly one frame")
        timing.append({"requested_seconds": timestamp, "seconds": result["seconds"],
                       "framehash": hashes[0]})
    write_json(run / "evidence" / "seeks.json", timing)


def video(run, fps, duration, quick):
    source = "original.mp4"
    bitrate = "30M" if fps == 30 else "45M"
    ffmpeg(run, "source-seed", [
        "-f", "lavfi", "-i", f"testsrc2=s=3840x2160:r={fps}:d=12",
        "-vf", "setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709",
        *h264(fps, bitrate), "video-seed.mp4",
    ])
    ffmpeg(run, "source-assembly", [
        *concat(run, "video-seed.mp4", duration // 12),
        "-f", "lavfi", "-i",
        f"aevalsrc=0.1*sin(2*PI*440*t)|0.1*sin(2*PI*676*t):s=48000:d={duration}",
        "-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-video_track_timescale", "90000",
        "-c:a", "aac", "-b:a", "256k", source,
    ])
    ingest_reference(run, source, duration, quick)
    if fps == 60:
        ffmpeg(run, "overlay-seed", [
            "-f", "lavfi", "-i", f"testsrc2=s=960x540:r={fps}:d=12",
            "-vf", "negate,setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709",
            *h264(fps, "8M"), "overlay-seed.mp4",
        ])
        ffmpeg(run, "overlay-assembly", [
            *concat(run, "overlay-seed.mp4", duration // 12), "-map", "0:v:0", "-c", "copy",
            "-video_track_timescale", "90000", "overlay.mp4",
        ])
        ffmpeg(run, "full-export", [
            "-hwaccel", "videotoolbox", "-i", source,
            "-hwaccel", "videotoolbox", "-i", "overlay.mp4",
            "-filter_complex", "[0:v]hflip[base];[base][1:v]overlay=x=96:y=72:shortest=1[video]",
            "-map", "[video]", "-map", "0:a:0", "-af", "volume=0.8",
            *h264(fps, bitrate), "-c:a", "aac", "-b:a", "256k", "export.mp4",
        ])
        output_duration = duration
    else:
        trim_seconds = 2 if quick else 12
        output_duration = duration - trim_seconds
        ffmpeg(run, "full-export", [
            "-hwaccel", "videotoolbox", "-ss", str(trim_seconds // 2), "-i", source,
            "-map", "0:v:0", "-map", "0:a:0", "-t", str(output_duration),
            "-vf", "hflip,drawbox=x=96:y=72:w=320:h=180:color=blue@0.6:t=fill",
            "-af", "volume=0.8", *h264(fps, bitrate),
            "-c:a", "aac", "-b:a", "256k", "export.mp4",
        ])
        ffmpeg(run, "proxy", [
            "-hwaccel", "videotoolbox", "-i", source, "-map", "0:v:0", "-map", "0:a:0",
            "-vf", "scale=1280:720:flags=bilinear", *h264(fps, "6M"), "-c:a", "copy", "proxy.mp4",
        ])
    for name, seconds, width, height in (
        ("original", duration, 3840, 2160), ("export", output_duration, 3840, 2160),
        *((("proxy", duration, 1280, 720),) if fps == 30 else ()),
    ):
        info = metadata(run, f"{name}-verify", f"{name}.mp4")
        visual = info["streams"][0]
        expected = (width, height, f"{fps}/1", seconds * fps)
        actual = (visual["width"], visual["height"], visual["avg_frame_rate"],
                  int(visual["nb_read_packets"]))
        if (actual != expected or int(visual["duration_ts"]) != seconds * 90000
                or visual["codec_name"] != "h264" or visual["color_space"] != "bt709"
                or info["streams"][1]["codec_name"] != "aac"
                or int(info["streams"][1]["sample_rate"]) != 48000):
            raise RuntimeError(f"{name} profile mismatch {expected=} {actual=}")
    measure(run, "export_sha256", ["shasum", "-a", "256", "export.mp4"])


def write_stems(seconds):
    rate = 48000
    amount = 12 * rate
    repeats = seconds // 12
    for track in range(32):
        frequency = 143 + 19 * track
        carrier = 2 * math.pi * frequency / rate
        envelope = 2 * math.pi / (5 * rate)
        values = array("h", (round(0.08 * 32767 * math.sin(carrier * i) *
                                      (0.7 + 0.3 * math.cos(envelope * i)))
                             for i in range(amount)))
        if sys.byteorder == "big":
            values.byteswap()
        block = values.tobytes()
        path = f"stem-{track:02}.wav"
        with wave.open(path, "wb") as out:
            out.setparams((1, 2, rate, 0, "NONE", "not compressed"))
            for _ in range(repeats):
                out.writeframesraw(block)
        print(path, flush=True)


def audio(run, seconds):
    measure(run, "source-generate", [sys.executable, str(Path(__file__).resolve()),
                                      "--write-stems", str(seconds)])
    names = [f"stem-{track:02}.wav" for track in range(32)]
    measure(run, "source_sha256", ["shasum", "-a", "256", *names])
    count = seconds * 48000
    branches = [
        f"[{track}:a:0]volume={0.15 + 0.01 * (track % 7):.2f},"
        f"adelay={track * 47}:all=1,atrim=end_sample={count}[s{track}]"
        for track in range(32)
    ]
    mix = "".join(f"[s{track}]" for track in range(32))
    branches.append(f"{mix}amix=inputs=32:duration=longest:normalize=0,"
                    "pan=stereo|c0=c0|c1=0.75*c0[out]")
    sources = [item for name in names for item in
               ("-threads", "1", "-thread_queue_size", "16", "-i", name)]
    ffmpeg(run, "full-export", [
        *sources, "-filter_complex", ";".join(branches), "-map", "[out]",
        "-c:a", "pcm_f32le", "-rf64", "auto", "mix.wav",
    ])
    info = metadata(run, "export-verify", "mix.wav")["streams"][0]
    if (info["codec_name"], info["channels"], int(info["sample_rate"]),
            int(info["duration_ts"])) != ("pcm_f32le", 2, 48000, count):
        raise RuntimeError("wrong mix profile or sample count")
    measure(run, "export_sha256", ["shasum", "-a", "256", "mix.wav"])


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--write-stems":
        write_stems(int(sys.argv[2]))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=("4k30", "4k60", "audio32"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--quick", action="store_true", help="12-second harness check")
    arguments = parser.parse_args()
    run = arguments.output.resolve()
    run.mkdir(mode=0o700)
    (run / "evidence").mkdir()
    (run / "media").mkdir()
    seconds = 12 if arguments.quick else {"4k30": 5460, "4k60": 660, "audio32": 7200}[arguments.case]
    write_json(run / "evidence" / "run.json", {
        "case": arguments.case, "seconds": seconds, "quick": arguments.quick,
        "ffmpeg": subprocess.check_output(["ffmpeg", "-version"], text=True),
        "ffprobe": subprocess.check_output(["ffprobe", "-version"], text=True),
        "os": list(os.uname()),
    })
    if arguments.case == "audio32":
        audio(run, seconds)
    else:
        video(run, int(arguments.case[2:]), seconds, arguments.quick)


if __name__ == "__main__":
    main()
