#!/usr/bin/env python3
"""Summarize recorded reference runs and produce an evidence manifest."""

import argparse
import hashlib
import json
import math
from pathlib import Path


def load(path):
    return json.loads(path.read_text())


def progress(path):
    latest = {}
    for line in path.read_text().splitlines():
        key, separator, value = line.partition("=")
        if separator:
            latest[key] = value
    return latest


def stats(directory, name):
    result = load(directory / f"{name}.result.json")
    telemetry = [json.loads(row) for row in (
        directory / f"{name}.samples.jsonl").read_text().splitlines()]
    keys = sorted({key for row in telemetry for key in row["gpu_system"]})
    data = {"seconds": result["seconds"], "returncode": result["returncode"],
            "peak_root_rss_bytes": result["peak_rss_bytes_wait4"],
            "peak_sampled_process_tree_rss_bytes": max((
                sum(row["rss_bytes_by_pid"].values()) for row in telemetry), default=None),
            "peak_sampled_media_allocated_bytes": max(
                [result["final_files"]["allocated_bytes"]]
                + [row["files"]["allocated_bytes"] for row in telemetry]
            ),
            "maximum_system_gpu_metrics": {
                key: max(row["gpu_system"][key] for row in telemetry if key in row["gpu_system"])
                for key in keys
            },
            "final_files": result["final_files"]}
    log = progress(directory / f"{name}.stdout.log")
    if log.get("progress") == "end":
        data.update({key: log[key] for key in ("frame", "fps", "drop_frames", "dup_frames",
                                               "out_time_us", "total_size") if key in log})
    return data


def reference(path):
    result = {"setup": load(path / "run.json"), "steps": {}}
    kept = {"source_sha256", "packets", "full-export", "proxy", "export_sha256"}
    for cmd in sorted(path.glob("*.result.json")):
        name = cmd.name.removesuffix(".result.json")
        if name in kept:
            result["steps"][name] = stats(path, name)
    if (path / "seeks.json").is_file():
        seeks = sorted(row["seconds"] * 1000 for row in load(path / "seeks.json"))
        result["random_seek_ms"] = {"n": len(seeks), "p95": seeks[math.ceil(0.95 * len(seeks)) - 1]}
    if (path / "export-verify.stdout.log").is_file():
        result["output"] = load(path / "export-verify.stdout.log")
    if (path / "extent-check.json").is_file():
        result["extent_check"] = load(path / "extent-check.json")
    for step in ("source_sha256", "export_sha256"):
        hashes = path / f"{step}.stdout.log"
        if hashes.is_file():
            result[step] = dict(line.split(maxsplit=1)[::-1] for line in hashes.read_text().splitlines())
    return result


def manifest(root):
    result = {}
    for path in sorted(root.rglob("*")):
        if not path.is_file() or path.name == "manifest.json":
            continue
        with path.open("rb") as input_file:
            result[path.relative_to(root).as_posix()] = {
                "bytes": path.stat().st_size, "sha256": hashlib.file_digest(input_file, "sha256").hexdigest(),
            }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    data = {path.name: reference(path) for path in sorted(args.evidence.glob("reference-*"))
            if path.is_dir() and (path / "run.json").is_file()}
    (args.evidence / "reference-summary.json").write_text(json.dumps(data, indent=2) + "\n")
    (args.evidence / "manifest.json").write_text(json.dumps(manifest(args.evidence), indent=2) + "\n")


if __name__ == "__main__":
    main()
