#!/usr/bin/env python3
"""Exercise the accepted TOM baseline through its version-1 public socket."""

import argparse
import hashlib
from pathlib import Path
import json
import math
import os
import stat
import subprocess
import sys
import time


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")


def summarize(values):
    ordered = sorted(values)
    return {"samples": values, "p50_ms": ordered[math.ceil(len(values) / 2) - 1],
            "p95_ms": ordered[math.ceil(len(values) * 0.95) - 1]}


def request_size(op, **fields):
    return len(json.dumps({"protocol": "1", "token": TOKENS["editor"],
                           "request": dict(op=op, **fields)}, separators=(",", ":")).encode()) + 1


def measured(call, **fields):
    start = time.perf_counter()
    result = call(**fields)
    return result, (time.perf_counter() - start) * 1000


def fixture(base, name, width, height, fps, frames):
    argv = [
        "ffmpeg", "-hide_banner", "-v", "error", "-nostdin", "-n", "-f", "lavfi", "-i",
        f"testsrc2=s={width}x{height}:r={fps}", "-frames:v", str(frames), "-c:v", "libx264",
        "-threads:v", "2", "-preset", "ultrafast", "-g", str(fps * 2), "-bf", "0",
        "-pix_fmt", "yuv420p", "-color_range", "tv", "-color_primaries", "bt709",
        "-color_trc", "bt709", "-colorspace", "bt709", str(base / name),
    ]
    with (base.parent / "commands.jsonl").open("a") as log:
        log.write(json.dumps(argv) + "\n")
    subprocess.run(argv, check=True)


def import_request(server, name, file, channel=None, budget=None):
    spec = {"provider": "ffmpeg-native", "file": file,
            "decode": {"member": {"stream": 0, "channel": channel}, "assume_sdr": True},
            "budget": DEFAULT if budget is None else budget}
    return server.call("general_import", request=name, spec=spec)


def task_report(server, request, timeout=270):
    begin = time.perf_counter()
    controls = []
    bytes_peak = 0
    while True:
        _, elapsed = measured(server.call, op="revision", role="observer")
        controls.append(elapsed)
        status = server.call("general_task", request=request)
        bytes_peak = max(bytes_peak, pending_bytes(server))
        if status["state"] != "running":
            return {"status": status, "wall_ms": (time.perf_counter() - begin) * 1000,
                    "revision": summarize(controls), "scratch_logical_bytes_sampled": bytes_peak}
        if time.perf_counter() - begin > timeout:
            raise TimeoutError(request)
        time.sleep(0.025)


def pending_bytes(server):
    total = 0
    for path in (server.socket.parent / "project" / "media").glob("pending-*/*"):
        try:
            total += path.stat().st_size
        except FileNotFoundError:
            pass
    return total


def run_import(server, name, file, channel=None):
    before = revision(server)
    import_request(server, name, file, channel)
    result = task_report(server, name)
    assert revision(server) == before
    if result["status"]["state"] == "ready":
        result["object"] = commit(server, name)
    else:
        assert result["status"]["state"] == "failed"
    return result


def render_plan(objects, **dimensions):
    canvas = {"width": 64, "height": 36, "rate": {"numerator": 30, "denominator": 1},
              "frames": 1, "background": [0, 0, 0, 0], **dimensions}
    return {"canvas": canvas,
            "layers": [{"object": key, "timing": {"source": ["0", "1"], "at": [["0", "1"], ["1", "30"]]},
                        "transform": {"target": {"x": 0, "y": 0, "width": 64, "height": 36},
                                      "rotation": 0, "opacity": 255}}
                       for key in objects], "budget": DEFAULT}


def verify_caps(binary, base):
    resources = base / "resources"
    for name, count in (("frame-ceiling.mp4", 18000), ("frame-over.mp4", 18001),
                        ("probe-over.mp4", 50000)):
        fixture(resources, name, 64, 36, 60, count)
    fixture(resources, "uhd.mp4", 3840, 2160, 30, 6)
    png(resources / "title.png", 16, 16, bytes([249, 117, 38, 160]))
    subprocess.run([binary, "init", base / "project"], check=True, stdout=subprocess.DEVNULL)
    sdk = Server(binary, base)
    evidence = {}
    try:
        for label in ("frame-ceiling", "frame-over", "probe-over", "uhd"):
            evidence[label] = run_import(sdk, label, f"{label}.mp4")
        assert evidence["frame-ceiling"]["status"]["state"] == "ready"
        for name in ("frame-over", "probe-over", "uhd"):
            assert evidence[name]["status"]["code"] == "limit", evidence[name]
        for name in ("frame-ceiling", "frame-over", "probe-over", "uhd"):
            argv = [
                "ffprobe", "-v", "error", "-select_streams", "0", "-show_frames", "-show_entries",
                "frame=pts,best_effort_timestamp,duration,pkt_duration,width,height",
                "-of", "json", "-format_whitelist", "mov,wav,flac,mp3,matroska,png_pipe,jpeg_pipe",
                "-protocol_whitelist", "file", "-i", str(resources / f"{name}.mp4"),
            ]
            data = subprocess.check_output(argv)
            evidence[name]["probe"] = {"argv": argv, "bytes": len(data),
                                        "sha256": hashlib.sha256(data).hexdigest(),
                                        "frames": len(json.loads(data)["frames"])}
        assert evidence["frame-over"]["probe"]["bytes"] < 8 * 2**20
        assert evidence["probe-over"]["probe"]["bytes"] > 8 * 2**20
        title = run_import(sdk, "title", "title.png")["object"]
        accepted = render_plan([title] * 128)
        sdk.call("general_compose", request="uses-128", plan=accepted)
        evidence["uses-128"] = task_report(sdk, "uses-128")
        assert evidence["uses-128"]["status"]["state"] == "ready"
        commit(sdk, "uses-128")
        rejected = {
            "uses-129": render_plan([title] * 129),
            "output-uhd": render_plan([title], width=3840, height=2160),
            "output-18001": render_plan([title], frames=18001),
            "working-64mib-plus-one": {**render_plan([title]),
                                       "budget": {**DEFAULT, "working_bytes": str(64 * 2**20 + 1)}},
        }
        current = revision(sdk)
        for name, plan in rejected.items():
            evidence[name] = expected_error(sdk, "limit", "general_compose", request=name, plan=plan)
        assert revision(sdk) == current
        assert not list((base / "project" / "media").glob("pending-*"))
        sdk.call("save")
    finally:
        sdk.close()

    # An abnormal termination uses only this fixture's own server and socket.
    # Reopen on the same path after removing the socket whose server was reaped.
    crashed = Server(binary, base)
    saved_history = crashed.call("revision")["history"]
    import_request(crashed, "interrupt-active", "frame-ceiling.mp4")
    deadline = time.perf_counter() + 10
    while not pending_bytes(crashed):
        assert time.perf_counter() < deadline
        time.sleep(0.005)
    crashed.process.kill()
    crashed.process.wait()
    crashed.log.close()
    pending = sorted(path.name for path in (base / "project" / "media").glob("pending-*"))
    assert pending and stat.S_ISSOCK(crashed.socket.lstat().st_mode)
    crashed.socket.unlink()
    reopened = Server(binary, base)
    try:
        assert not list((base / "project" / "media").glob("pending-*"))
        assert reopened.call("revision")["history"] == saved_history
        assert reopened.call("general_task", request="uses-128")["state"] == "committed"
        evidence["restart"] = {"server_returncode": crashed.process.returncode, "orphan_before": pending,
                               "orphan_after": [], "history": saved_history, "stale_socket_removed": True}
    finally:
        reopened.close()
    evidence["server_wait4_rss_bytes"] = max(sdk.peak_rss, reopened.peak_rss)
    return evidence


def authority_case(binary, base, placements_each, history):
    resources = base / "resources"
    for index in range(32):
        wave(resources / f"audio-{index:02}.wav", [index * 24, -index * 24, 128, -256], 2, 144000)
        png(resources / f"visual-{index:02}.png", 24, 24, bytes([index * 7, 255 - index, 15, 224]))
    subprocess.run([binary, "init", base / "project"], check=True, stdout=subprocess.DEVNULL)
    sdk = Server(binary, base)
    evidence = {}
    try:
        audio_keys = [run_import(sdk, f"audio-{i:02}", f"audio-{i:02}.wav", 0)["object"] for i in range(32)]
        visual_keys = [run_import(sdk, f"visual-{i:02}", f"visual-{i:02}.png")["object"] for i in range(32)]
        domains = [f"track-{index:02}" for index in range(40)]
        sdk.call("edit", expected=revision(sdk), edits=[
            {"CreateDomain": {"id": domain, "domain": "Timeline"}} for domain in domains
        ])
        batch_times = []
        max_request = 0
        for track, domain in enumerate(domains):
            placements = []
            for n in range(placements_each):
                if track < 32:
                    key, source = audio_keys[track], {"AudioSamples": {"start": 24000, "end": 72000}}
                else:
                    key, source = visual_keys[(n + track) % len(visual_keys)], None
                time_seconds = 30 * n + track % 3
                spec = {"object": key, "domain": domain, "source": source,
                        "position": {"Time": [[time_seconds, 1], [time_seconds + 1, 1]]}}
                placements.append({"CreatePlacement": {"id": f"{domain}-{n:04}", "spec": spec}})
            before = revision(sdk)
            max_request = max(max_request, request_size("edit", expected=before, edits=placements))
            _, ms = measured(sdk.call, op="edit", expected=before, edits=placements)
            batch_times.append(ms)
        text = sdk.call("general_new_ref")
        ordinary(sdk, text_version(text, "生产基准映射"))
        for start in range(0, 1280, 128):
            facts = [content_map(f"map-{i:04}", text, 6, audio_keys[i % 32],
                                 {"AudioSamples": {"start": i * 24, "end": i * 24 + 24}})
                     for i in range(start, start + 128)]
            ordinary(sdk, *facts)
        observed = []
        mapping_count = 0
        cursor = None
        text_range = {"TextScalars": {"start": 0, "end": 6}}
        while True:
            page, ms = measured(sdk.call, op="relation_mappings", object=text,
                                range=text_range, limit=256, cursor=cursor)
            observed.append(ms)
            mapping_count += len(page["entries"])
            cursor = page["next"]
            if cursor is None:
                break
        assert mapping_count == 1280
        unpaged = expected_error(sdk, "invalid", "relation_project", object=text,
                                  range=text_range, precision="Segment")
        request = render_plan([visual_keys[0], visual_keys[1]])
        sdk.call("general_compose", request="two-layers", plan=request)
        visual = task_report(sdk, "two-layers")
        assert visual["status"]["state"] == "ready"
        rendered = commit(sdk, "two-layers")
        interactive = []
        for i in range(history):
            edit = {"SetPlacementSettings": {"id": f"track-00-{i % placements_each:04}",
                    "settings": {"computation": None, "parameters": {"gain": {"Rational": ["1", str(2 + i)]}}}}}
            _, ms = measured(sdk.call, op="general_action", label={"scope": "bench", "action": f"gain-{i:04}"},
                             expected=revision(sdk), edits=[edit])
            interactive.append(ms)
        _, undo = measured(sdk.call, op="general_undo", scope="bench", expected=revision(sdk))
        before = sdk.call("revision")["revision"]
        _, save = measured(sdk.call, op="save")
        evidence.update({"placements": len(domains) * placements_each, "assets": len(audio_keys + visual_keys),
                         "timeline_domains": len(domains), "timeline_last_start_s": 30 * (placements_each - 1) + 2,
                         "mappings": 1280, "mapping_page": summarize(observed),
                         "unpaged_map_projection": unpaged, "largest_batch_bytes": max_request,
                         "create_batch": summarize(batch_times), "scoped_edit": summarize(interactive),
                         "scoped_undo_ms": undo, "save_ms": save})
    finally:
        sdk.close()
    reopened, reopen_ms = measured(Server, binary=binary, base=base)
    try:
        after = reopened.call("revision")["revision"]
        assert before != after
        results = []
        count = 0
        for domain in domains:
            cursor = None
            while True:
                page, ms = measured(reopened.call, op="query", role="observer", kind="placements",
                                    domain=domain, cursor=cursor, limit=128)
                results.append(ms)
                count += len(page["entries"])
                cursor = page["next"]
                if cursor is None:
                    break
        assert count == evidence["placements"]
        evidence["reopen_placements"] = count
        evidence["placement_page"] = summarize(results)
        assert reopened.call("general_task", request="two-layers")["object"] == rendered
        assert reopened.call("general_task", request="two-layers")["state"] == "committed"
        _, redo = measured(reopened.call, op="general_redo", scope="bench", expected=after)
        item = reopened.call("general_instance", id=f"track-00-{(history - 1) % placements_each:04}")
        assert item["settings"]["parameters"]["gain"]["Rational"] == ["1", str(history + 1)]
        evidence["scoped_redo_ms"] = redo
    finally:
        reopened.close()
    state = base / "project" / "state.json"
    evidence.update({"reopen_ms": reopen_ms, "snapshot_bytes": state.stat().st_size,
                     "snapshot_sha256": digest(state), "first_server_wait4_rss_bytes": sdk.peak_rss,
                     "reopened_server_wait4_rss_bytes": reopened.peak_rss})
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=("limits", "authority"))
    parser.add_argument("output", type=Path)
    parser.add_argument("--tom", type=Path, required=True)
    parser.add_argument("--source", type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument("--uses-per-track", type=int, default=256)
    parser.add_argument("--history", type=int, default=240)
    args = parser.parse_args()
    if args.uses_per_track < 1 or args.history < 1:
        parser.error("positive placement and history counts required")
    global Server, TOKENS, commit, revision, expected_error, DEFAULT, wave, png, digest
    global ordinary, content_map, text_version
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(args.source.resolve() / "examples" / "general-media"))
    from accept import Server, TOKENS, digest, wave
    from extended import DEFAULT, commit, expected_error, png, revision
    from closure import content_map, ordinary, text_version

    base = args.output.resolve()
    base.mkdir(mode=0o700)
    (base / "resources").mkdir()
    if args.case == "limits":
        result = verify_caps(args.tom.resolve(), base)
    else:
        result = authority_case(args.tom.resolve(), base, args.uses_per_track, args.history)
    write_json(base / "result.json", result)


if __name__ == "__main__":
    main()
