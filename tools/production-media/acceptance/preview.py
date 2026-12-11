"""Clocked, independent IPC consumer of the source-preview frames."""
import argparse
import json
from pathlib import Path
import random
import time

from common import Server, independent_rgb, p95, record


def run(binary, root, evidence, count, seeks, lead_us):
    evidence.mkdir(mode=0o700)
    keys = json.loads((root / "indexed.json").read_text())
    original, proxy = keys["picture30.mp4"], keys["proxy.mp4"]
    first = 30 * 60 * 15
    s = Server(binary, root)
    try:
        assert s.call("production_preview_open", request="proxy", spec=dict(original=original,
                      proxy=proxy, representation="proxy", first_frame=first, end_frame=first + count))
        ready = time.monotonic()
        while s.call("production_preview_status", request="proxy")["buffered"] < 4:
            if time.monotonic() - ready > 10:
                raise RuntimeError("preview did not prefill")
            time.sleep(.005)
        startup_ms = (time.monotonic() - ready) * 1000
        phase = lambda control: s.call("production_preview_control", request="proxy", control=control)
        phase("play")
        started = time.monotonic()
        receipt = []
        count_late = 0
        with (evidence / "consumer.jsonl").open("w", buffering=1) as raw:
            next_request = first
            until = started + count / 30 + 2
            while next_request < first + count and time.monotonic() < until:
                scheduled = started + (next_request - first) / 30
                delay = scheduled - time.monotonic() - lead_us / 1_000_000
                if delay > 0:
                    time.sleep(delay)
                frame = s.call("production_preview_take", request="proxy", digest=next_request % 3000 == 0, lead_us=lead_us)
                now = time.monotonic()
                if frame is None:
                    if now >= scheduled + 1 / 30:
                        state = s.call("production_preview_status", request="proxy")
                        if state["done"]:
                            break
                        next_request = max(next_request, state["next_frame"])
                    time.sleep(.001)
                    continue
                assert not receipt or frame["ordinal"] > receipt[-1]["ordinal"]
                due = started + (frame["ordinal"] - first) / 30
                ready = now
                if now < due:
                    time.sleep(due - now)
                now = time.monotonic()
                frame["available_at_ms"] = (ready - started) * 1000
                frame["host_elapsed_ms"] = (now - started) * 1000
                frame["host_lateness_ms"] = (now - started - (frame["ordinal"] - first) / 30) * 1000
                count_late += frame["host_lateness_ms"] >= (1000 / 30)
                receipt.append(frame)
                raw.write(json.dumps(frame) + "\n")
                next_request = frame["ordinal"] + 1
        took = time.monotonic() - started
        stats = s.call("production_preview_status", request="proxy")
        throughput = len(receipt) / took
        assert stats["delivered"] == len(receipt), stats
        for item in (frame for frame in receipt if frame["sha256"] is not None):
            found = independent_rgb(root / "resources/proxy.mp4", item["ordinal"], 720, 1280, 30)
            assert found == item["sha256"], item
        record(evidence / "clocked-playback.json", dict(
            measured_seconds=took,delivery_fps=throughput,late_at_host=count_late,
            real_delivered=len(receipt),statistics=stats,lead_us=lead_us))
        phase("stop")
        phase({"seek": first + 7})
        phase({"speed": [2, 1]})
        phase("play")
        deadline = time.monotonic() + 10
        result = None
        while result is None and time.monotonic() < deadline:
            result = s.call("production_preview_take", request="proxy")
            time.sleep(.001)
        phase("pause")
        assert result["ordinal"] == first + 7
        paused = s.call("production_preview_status", request="proxy")
        assert not paused["playing"]
        assert s.call("production_preview_take", request="proxy") is None
        assert s.call("production_preview_close", request="proxy")["closed"]
        rn = random.Random(41202111)
        timings = []
        with (evidence / "seeks.jsonl").open("w", buffering=1) as raw:
            for i in range(seeks):
                frame = rn.randrange(163800)
                before = time.monotonic()
                actual = s.call("production_frame", key=proxy, frame=str(frame))
                timings.append((time.monotonic() - before) * 1000)
                assert actual["pts"] == str(frame * 3000)
                if i % 100 == 0:
                    assert actual["sha256"] == independent_rgb(root / "resources/proxy.mp4", frame, 720, 1280, 30)
                raw.write(json.dumps({"ordinal":frame, "ipc_ms":timings[-1], **actual}) + "\n")
        result = dict(scheduled_frames=count, measured_seconds=took, prepared_ms=startup_ms,
                      delivery_fps=throughput, late_at_host=count_late, session=stats, lead_us=lead_us,
                      cold_media_startup_sample=receipt[0], seek_count=seeks,
                      seek_p95_ms=p95(timings) if seeks else None)
        record(evidence / "preview-result.json", result)
        print(json.dumps(result), flush=True)
        assert throughput >= 29.97 and (count - len(receipt) + count_late) / count <= .001
        assert not seeks or result["seek_p95_ms"] <= 200
    finally:
        s.close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom", type=Path)
    cli.add_argument("root", type=Path)
    cli.add_argument("evidence", type=Path)
    cli.add_argument("--frames", type=int, default=18_000)
    cli.add_argument("--seeks", type=int, default=1000)
    cli.add_argument("--lead-us",type=int,default=0)
    args = cli.parse_args()
    run(args.tom.resolve(), args.root.resolve(), args.evidence.resolve(), args.frames, args.seeks, args.lead_us)
