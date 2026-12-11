#!/usr/bin/env python3
"""Measure deadline delivery to a headless sink from a prepared 720p30 proxy."""

import argparse
import csv
import math
from pathlib import Path
import subprocess
import time
from reference import write_json


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("proxy", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--start", type=int, default=2700)
    parser.add_argument("--seconds", type=int, default=60)
    args = parser.parse_args()
    if args.start < 0 or args.seconds <= 0:
        parser.error("valid start time and positive duration required")
    args.output.mkdir(mode=0o700)
    command = [
        "ffmpeg", "-hide_banner", "-v", "warning", "-nostdin", "-hwaccel", "videotoolbox",
        "-readrate", "1", "-ss", str(args.start), "-i", str(args.proxy.resolve()),
        "-map", "0:v:0", "-an", "-t", str(args.seconds), "-vf",
        "hflip,drawbox=x=32:y=24:w=107:h=60:color=blue@0.6:t=fill",
        "-c:v", "rawvideo", "-threads:v", "1", "-pix_fmt", "nv12", "-f", "rawvideo", "pipe:1",
    ]
    write_json(args.output / "preview.argv.json", command)
    frame_bytes = 1280 * 720 * 3 // 2
    arrivals = []
    with (args.output / "preview.stderr.log").open("wb") as err:
        started = time.monotonic()
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=err)
        try:
            if process.stdout is None:
                raise RuntimeError("decoder output pipe unavailable")
            with process.stdout as pipe:
                while frame := pipe.read(frame_bytes):
                    if len(frame) != frame_bytes:
                        raise RuntimeError("an incomplete proxy frame was returned")
                    arrivals.append(time.monotonic())
            if process.wait(timeout=10):
                raise RuntimeError("proxy decoder failed")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
    if len(arrivals) < 2:
        raise RuntimeError("proxy sink received fewer than two frames")
    origin = arrivals[0]
    period = 1 / 30
    lateness = [arrived - (origin + n * period) for n, arrived in enumerate(arrivals)]
    with (args.output / "preview-arrivals.csv").open("w", newline="") as log:
        rows = csv.writer(log)
        rows.writerow(["frame", "received_seconds_since_launch", "late_seconds_since_first_frame"])
        rows.writerows((n, at - started, lateness[n]) for n, at in enumerate(arrivals))
    expected = 30 * args.seconds
    result = {"requested_seconds": args.seconds, "expected_frames": expected,
              "delivered_frames": len(arrivals), "missing_frames": max(0, expected - len(arrivals)),
              "first_frame_ms": (origin - started) * 1000,
              "delivery_fps": (len(arrivals) - 1) / (arrivals[-1] - origin),
              "over_one_frame_deadline": sum(value > period for value in lateness),
              "lateness_p95_ms": 1000 * sorted(lateness)[math.ceil(len(lateness) * 0.95) - 1]}
    write_json(args.output / "preview.result.json", result)
    if len(arrivals) != expected:
        raise RuntimeError(f"unexpected proxy frame count: {result}")


if __name__ == "__main__":
    main()
