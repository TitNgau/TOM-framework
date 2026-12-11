#!/usr/bin/env python3
"""Verify video packet presentation grids or all 32 source audio tracks."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import subprocess
from reference import write_json


def verify_video(media, evidence, files, fps):
    results = {}
    for name, seconds in files.items():
        frames = seconds * fps
        step = 90000 // fps
        argv = ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_packets",
                "-show_entries", "packet=pts,dts,duration,flags", "-of", "csv=p=0", str(media / name)]
        (evidence / f"{name}.grid.argv.json").write_text(json.dumps(argv) + "\n")
        grid = evidence / f"{name}.grid.csv"
        with grid.open("wb") as out:
            subprocess.run(argv, stdout=out, check=True)
        actual = 0
        keyframes = 0
        with grid.open(newline="") as raw:
            for actual, row in enumerate(csv.reader(raw), start=1):
                pts, dts, duration, flags = row
                expected = (actual - 1) * step
                if (int(pts), int(dts), int(duration)) != (expected, expected, step):
                    raise RuntimeError((name, row, expected, step))
                if "K" in flags:
                    keyframes += 1
        if actual != frames:
            raise RuntimeError((name, frames, actual))
        with grid.open("rb") as raw:
            sha = hashlib.file_digest(raw, "sha256").hexdigest()
        results[name] = {"exact_packets": actual, "keyframes": keyframes,
                         "step_ticks": step, "end_ticks": actual * step, "sha256": sha}
    return results


def verify_audio(media, evidence, seconds):
    count = seconds * 48000
    tracks = []
    for track in range(32):
        name = f"stem-{track:02}.wav"
        argv = ["ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries",
                "stream=codec_name,sample_rate,duration_ts,channels", "-of", "json", str(media / name)]
        row = json.loads(subprocess.check_output(argv))["streams"][0]
        if (row["codec_name"], row["channels"], int(row["sample_rate"]),
                int(row["duration_ts"])) != ("pcm_s16le", 1, 48000, count):
            raise RuntimeError(f"source track extent differs: {row}")
        tracks.append({"argv": argv, "metadata": row})
    write_json(evidence / "audio-streams.json", tracks)
    return {"tracks": len(tracks), "source_samples_each": count,
            "source_seconds": seconds, "source_rate": 48000}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    args = parser.parse_args()
    run = args.run.resolve()
    evidence = run / "evidence"
    media = run / "media"
    parameters = json.loads((evidence / "run.json").read_text())
    seconds, case = parameters["seconds"], parameters["case"]
    if case == "audio32":
        result = verify_audio(media, evidence, seconds)
    elif case == "4k60":
        result = verify_video(media, evidence, {"original.mp4": seconds, "overlay.mp4": seconds,
                                               "export.mp4": seconds}, 60)
    else:
        export_seconds = seconds - (2 if parameters["quick"] else 12)
        result = verify_video(media, evidence, {"original.mp4": seconds, "proxy.mp4": seconds,
                                               "export.mp4": export_seconds}, 30)
    write_json(evidence / "extent-check.json", result)


if __name__ == "__main__":
    main()
