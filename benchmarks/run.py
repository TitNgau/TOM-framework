"""Run the isolated RR-A Release suite with bounded time and resident memory."""
import argparse
import csv
import json
import os
from pathlib import Path
import platform
import signal
from statistics import median
import subprocess
import tempfile
import time

CASES = (
    ("probe", 1), ("sdk", 1),
    *((kind, scale) for kind in ("core", "history", "persistence") for scale in (1_000, 10_000, 100_000)),
    *(("audio", scale) for scale in (1, 8, 32)),
    *(("visual", scale) for scale in (1920, 3840)),
    ("persistence-full", 100_000),
)
CASE_SECONDS = 75
SUITE_SECONDS = 900
RSS_KIB = 640 * 1024


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def load(path):
    return json.loads(path.read_text())


def percentile(values, percent):
    ordered = sorted(values)
    return ordered[max(0, (len(ordered) * percent + 99) // 100 - 1)] if ordered else None


def historical(directory):
    measurements = load(directory / "measurements.json")
    media = directory / "local-media"

    def host_resources(name, start, end):
        trace = load(media / f"{name}-resources.json")
        samples = [
            p for row in trace["samples"] if start <= row["seconds"] <= end
            for p in row["processes"] if p["exe"] == "f6_device_acceptance"
        ]
        return {
            "input": f"local-media/{name}-resources.json", "window_seconds": [start, end],
            "count": len(samples), "median_cpu_percent": median(p["cpu_percent"] for p in samples),
            "p95_cpu_percent": percentile([p["cpu_percent"] for p in samples], 95),
            "peak_rss_kib": max(p["rss_kib"] for p in samples),
        }

    runs = []
    for name, run in measurements["runs"].items():
        if name not in {f"{mode}-{round_number}" for mode in "ABC" for round_number in (1, 2, 3)}:
            continue
        runs.append({
            "round": name, "valid_frames": run["valid_frames"],
            "qualification": run["qualification"], "ring_frames": run["ring_frames"],
            "ring_peak_frames": run["ring_peak_frames"], "producer_waits": run["formal"]["producer_waits"],
            "callback_ms": run["metrics_ms"]["callback_duration"],
            "estimated_output_ms": run["metrics_ms"]["source_to_estimated_device_output"],
            "steady_host": host_resources(name, 5, 55), "entire_run_resources": run["resources"],
        })
    unknown = load(media / "unknown/formal.json")
    qualified = load(media / "qualified/formal.json")
    return {
        "benchmark": "BM09", "status": "historical-evidence", "fresh_device_runs": 0,
        "source": "evidence/f6/measurements.json and local-media native traces",
        "platform": measurements["hardware_platform"], "runs": runs,
        "unknown_end": {
            "position": unknown["report"]["position"], "producer_waits": unknown["report"]["producer_waits"],
            "profile": unknown["report"]["profile"], "retained_diagnostic_records": unknown["records"],
            "steady_host": host_resources("unknown", 5, 115),
            "duration_seconds": measurements["unknown_end"]["seconds_device"],
        },
        "final_binary_repeat": {
            "has_attached_qualification": qualified["report"]["qualification"] is not None,
            "position": qualified["report"]["position"], "producer_waits": qualified["report"]["producer_waits"],
        },
    }


def supervise(binary, out, work, name, scale, deadline, *arguments):
    key = "-".join(str(value) for value in (name, scale, *arguments))
    data = out / f"{key}.jsonl"
    errors = out / f"{key}.stderr.txt"
    start = time.monotonic()
    samples = []
    stopped = None
    folder = work / key
    folder.mkdir()
    with data.open("w") as stdout, errors.open("w") as stderr:
        argv = [binary, name, str(scale), folder, *(str(value) for value in arguments)]
        child = subprocess.Popen(argv, stdout=stdout, stderr=stderr, start_new_session=True)
        while child.poll() is None:
            remaining = min(deadline, start + CASE_SECONDS) - time.monotonic()
            if remaining <= 0:
                stopped = "wall clock budget"
                break
            lines = subprocess.run(["ps", "-p", str(child.pid), "-o", "rss=,%cpu="],
                                   capture_output=True, text=True, check=False).stdout.strip().split()
            if len(lines) == 2:
                rss, cpu = int(lines[0]), float(lines[1])
                samples.append([round(time.monotonic() - start, 6), rss, cpu])
                if rss >= RSS_KIB:
                    stopped = "resident memory budget"
                    break
            time.sleep(min(0.05, remaining))
        if stopped is not None:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        code = child.wait()
    rows = []
    for line in data.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except json.JSONDecodeError:
            if stopped is None:
                raise
    if not stopped:
        stopped = next((r["detail"]["stopped"] for r in rows if r["detail"].get("stopped")), None)
    status = "failed" if code != 0 else "pass"
    if stopped:
        status = "budget-stopped"
    elif code == 0 and any(r["detail"].get("status") == "rejected" for r in rows):
        status = "unsupported"
    return {
        "name": key, "status": status,
        "reason": stopped, "exit": code, "elapsed_seconds": time.monotonic() - start,
        "samples_t_seconds_rss_kib_cpu_percent": samples,
        "observed_peak_rss_kib": max((s[1] for s in samples), default=None),
        "raw": data.name, "stderr": errors.name, "measurements": rows,
    }


def persistence_rounds(binary, out, work, scale, deadline):
    rounds = []
    status = "pass"
    for number in range(1, 4):
        run = supervise(binary, out, work, "persistence", scale, deadline, number)
        rounds.append(run)
        if run["status"] != "pass":
            status = run["status"]
            break
    return {
        "name": f"persistence-{scale}", "status": status,
        "rounds": [{k: v for k, v in run.items() if k != "measurements"} for run in rounds],
        "elapsed_seconds": sum(run["elapsed_seconds"] for run in rounds),
        "observed_peak_rss_kib": max((run["observed_peak_rss_kib"] or 0 for run in rounds), default=None),
        "measurements": [metric for run in rounds for metric in run["measurements"]],
    }


def history_comparison(binary, out, work, scale, deadline):
    result = supervise(binary, out, work, "history", scale, deadline)
    independent = [row for row in result["measurements"] if row["case"] == "independent-transactions"]
    rounds = []
    for row in independent:
        detail = row["detail"]
        comparison = supervise(binary, out, work, "history-batch", scale, deadline,
                               detail["actual_operations"], detail["round"])
        result["measurements"].extend(comparison.pop("measurements"))
        rounds.append(comparison)
        if comparison["status"] != "pass":
            result["status"] = comparison["status"]
            break
    result["batch_processes"] = rounds
    return result


def write_csv(path, runs, device):
    columns = ("benchmark", "case", "scale", "sample_count", "median_ns", "p95_ns", "max_ns",
               "operations", "operations_per_second", "rss_peak_bytes", "cpu_user_us",
               "cpu_system_us", "case_status", "median_host_cpu_percent", "producer_waits",
               "callback_p95_ms", "estimated_output_p50_ms")
    with path.open("w", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=columns, extrasaction="ignore")
        writer.writeheader()
        for run in runs:
            for metric in run["measurements"]:
                data = metric["resources"]
                writer.writerow(dict(metric, rss_peak_bytes=data["peak_rss_bytes"], cpu_user_us=data["user_cpu_us"],
                                     cpu_system_us=data["system_cpu_us"], case_status=run["status"]))
        if device:
            for run in device["runs"]:
                writer.writerow({"benchmark": "BM09", "case": run["round"], "operations": run["valid_frames"],
                                 "case_status": device["status"], "rss_peak_bytes": run["steady_host"]["peak_rss_kib"] * 1024,
                                 "median_host_cpu_percent": run["steady_host"]["median_cpu_percent"],
                                 "producer_waits": run["producer_waits"], "callback_p95_ms": run["callback_ms"]["p95"],
                                 "estimated_output_p50_ms": run["estimated_output_ms"]["p50"]})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--f6-evidence", type=Path)
    parser.add_argument("--case", action="append", choices=[f"{a}-{b}" for a, b in CASES])
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(exist_ok=True, parents=True)
    assert not (out / "benchmark.json").exists(), "select a new output directory"
    device = historical(args.f6_evidence) if args.f6_evidence else None
    start = time.monotonic()
    runs = []
    with tempfile.TemporaryDirectory(prefix="ta-", dir="/tmp") as temp:
        for name, scale in CASES:
            key = f"{name}-{scale}"
            if args.case and key not in args.case:
                continue
            if time.monotonic() >= start + SUITE_SECONDS:
                runs.append({"name": key, "status": "not-run", "reason": "suite budget", "measurements": []})
                continue
            if name == "persistence":
                result = persistence_rounds(args.binary.resolve(), out, Path(temp), scale, start + SUITE_SECONDS)
            elif name == "history":
                result = history_comparison(args.binary.resolve(), out, Path(temp), scale, start + SUITE_SECONDS)
            else:
                result = supervise(args.binary.resolve(), out, Path(temp), name, scale, start + SUITE_SECONDS)
            runs.append(result)
            print(key, result["status"], flush=True)
    info = {
        "platform": platform.platform(), "processor": platform.machine(),
        "python": platform.python_version(), "rustc": command("rustc", "--version"),
        "binary_sha256": command("shasum", "-a", "256", str(args.binary.resolve())).split()[0],
        "profile": "Cargo Release", "case_wall_limit_s": CASE_SECONDS,
        "suite_wall_limit_s": SUITE_SECONDS, "sample_interval_s_minimum": 0.05,
        "case_parent_rss_limit_kib": RSS_KIB, "history_soft_rss_mib": 384, "history_soft_wall_s": 25,
    }
    report = {"format": "tom-rr-a-benchmark/1", "environment": info,
              "total_seconds": time.monotonic() - start, "runs": runs, "historical_device": device}
    (out / "benchmark.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    write_csv(out / "benchmark.csv", runs, device)
    return int(any(r["status"] in ("failed", "not-run") for r in runs))


if __name__ == "__main__":
    raise SystemExit(main())
