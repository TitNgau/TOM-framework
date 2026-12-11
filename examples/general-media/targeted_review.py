#!/usr/bin/env python3
"""Public IPC acceptance for the two general.1 review findings, using synthetic media."""
import argparse
from collections import defaultdict
from contextlib import contextmanager
from fractions import Fraction
import json
import os
from pathlib import Path
import struct
import subprocess
import time

from accept import RATE, Server, compare_pattern, digest, wave
from closure import digest_stream, footprint, ordinary, png_checker, record, text_version
from extended import BUILTIN, DEFAULT, checked, commit, expected_error, revision, time_pair

GIB = 2**30
MIB = 2**20
FRAMES = 900
WIDTH, HEIGHT = 1280, 720
RATE_VIDEO = {"numerator": 30000, "denominator": 1001}
DURATION = Fraction(FRAMES * 1001, 30000)
VIDEO_BYTES = WIDTH * HEIGHT * 4 * FRAMES
AUDIO_FRAMES = 7200 * RATE
AUDIO_BYTES = AUDIO_FRAMES * 4
FLOAT_PATTERN = [0.0, 0.125, -0.125, 0.25, -0.25, 0.5, -0.5, 0.875]
POLICY = {
    "max_task_working_bytes": str(32 * MIB),
    "max_task_temporary_bytes": str(4 * GIB),
    "max_session_temporary_bytes": str(6 * GIB),
    "max_project_canonical_bytes": str(8 * GIB),
    "max_export_bytes": str(512 * MIB),
}


def budget(temporary=4 * GIB, working=32 * MIB, **extra):
    return {**DEFAULT, "temporary_bytes": str(temporary), "working_bytes": str(working), **extra}


def prepare_fixtures(root):
    root.mkdir(parents=True, exist_ok=True)
    audio = root / "two-hour-f32.wav"
    receipt = root / "audio.json"
    if not receipt.exists():
        record(receipt, wave(audio, FLOAT_PATTERN, 4, AUDIO_FRAMES, floating=True))
    info = json.loads(receipt.read_text())
    assert audio.stat().st_size == AUDIO_BYTES + 44 and digest(audio) == info["container"]
    png_checker(root / "checker.png")
    return info


def prepare_video(root):
    video = root / "720p-900-h264.mp4"
    if not video.exists():
        checked("ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                "testsrc2=size=1280x720:rate=30000/1001", "-frames:v", FRAMES,
                "-c:v", "libx264", "-preset", "fast", "-threads:v", "2", "-bf", "2",
                "-pix_fmt", "yuv420p", "-color_range", "tv", "-colorspace", "bt709",
                "-color_primaries", "bt709", "-color_trc", "bt709", video)
    return video


def new_case(binary, base, fixtures, *names):
    base.mkdir(parents=True, mode=0o700)
    resources = base / "resources"
    resources.mkdir(parents=True)
    for name in names:
        os.link(fixtures / name, resources / name)
    checked(binary, "init", base / "project", capture_output=True)


@contextmanager
def serving(binary, base, policy=None):
    variable = "TOM_MEDIA_POLICY_FILE"
    previous = os.environ.pop(variable, None)
    try:
        if policy is not None:
            path = base / "policy.json"
            record(path, policy)
            os.environ[variable] = str(path)
        server = Server(binary, base)
    finally:
        os.environ.pop(variable, None)
        if previous is not None:
            os.environ[variable] = previous
    try:
        yield server
    finally:
        server.close()


def imports(name, channel, allowance):
    return {"provider": BUILTIN, "file": name,
            "decode": {"member": {"stream": 0, "channel": channel}, "assume_sdr": True},
            "budget": allowance}


def pending(base):
    return sorted(path for path in (base / "project" / "media").glob("pending-*"))


def sizes(base):
    files = []
    for directory in pending(base):
        try:
            entries = list(directory.iterdir())
        except FileNotFoundError:
            continue
        for path in entries:
            try:
                files.append(path.stat())
            except FileNotFoundError:
                pass
    return sum(f.st_size for f in files), sum(f.st_blocks * 512 for f in files)


def rss_tree(pid):
    rows = subprocess.check_output(
        ["ps", "-axo", "pid=,ppid=,rss="], text=True
    ).splitlines()
    sizes_by_pid = {}
    children = defaultdict(list)
    for row in rows:
        child, parent, kib = map(int, row.split())
        sizes_by_pid[child] = kib * 1024
        children[parent].append(child)
    queue = [pid]
    for node in queue:
        queue.extend(children[node])
    return sum(sizes_by_pid.get(node, 0) for node in queue), len(queue) - 1


def watch(server, base, name, cancel_at=None):
    start = time.monotonic()
    peak_logical = peak_allocated = peak_tree = children = polls = 0
    cancelled_at = None
    while True:
        status = server.call("general_task", request=name)
        logical, allocated = sizes(base)
        rss, descendants = rss_tree(server.process.pid)
        peak_logical = max(peak_logical, logical)
        peak_allocated = max(peak_allocated, allocated)
        peak_tree = max(peak_tree, rss)
        children = max(children, descendants)
        polls += 1
        if status["state"] != "running":
            break
        if cancel_at is not None and cancelled_at is None and logical >= cancel_at:
            cancelled_at = time.monotonic()
            server.call("general_cancel", request=name)
        assert time.monotonic() - start < 240, (name, status)
        time.sleep(0.03)
    finish = time.monotonic()
    metrics = {"seconds": finish - start, "polls": polls, "peak_pending_logical_bytes": peak_logical,
               "peak_pending_allocated_bytes": peak_allocated, "peak_process_tree_rss_sampled": peak_tree,
               "max_sampled_child_processes": children}
    if cancel_at is not None:
        assert cancelled_at is not None, metrics
        metrics["cancel_response_ms"] = (finish - cancelled_at) * 1000
        assert metrics["cancel_response_ms"] <= 3000, metrics
    assert peak_tree <= 512 * MIB, metrics
    return status, metrics


def ready_import(server, base, label, file, channel, allowance):
    server.call("general_import", request=label, spec=imports(file, channel, allowance))
    result, metrics = watch(server, base, label)
    assert result["state"] == "ready", result
    key = commit(server, label)
    return server.call("general_media_read", role="reader", key=key), metrics


def visual_plan(key, allowance, overlay=None):
    def layer(obj, width, height, x=0):
        return {"object": obj, "timing": {"source": time_pair(0), "at": [time_pair(0), time_pair(DURATION)]},
                "transform": {"target": {"x": x, "y": 0, "width": width, "height": height},
                              "crop": None, "rotation": 0, "opacity": 255}}
    layers = [layer(key, WIDTH - 16 if overlay else WIDTH, HEIGHT)]
    if overlay:
        layers.append(layer(overlay, 16, 16, WIDTH - 16))
    return {"canvas": {"width": WIDTH, "height": HEIGHT, "rate": RATE_VIDEO,
                       "frames": FRAMES, "background": [0, 0, 0, 0]},
            "layers": layers, "budget": allowance}


def baseline(binary, base, fixtures, audio_info):
    video = base / "baseline-video"
    audio = base / "baseline-audio"
    new_case(binary, video, fixtures, "checker.png")
    new_case(binary, audio, fixtures, "two-hour-f32.wav")
    with serving(binary, video) as sdk:
        source, _ = ready_import(sdk, video, "checker", "checker.png", None, budget(32*MIB))
        before = revision(sdk)
        refusals = {}
        for amount in (2 * GIB, 4 * GIB):
            refusals[str(amount)] = expected_error(
                sdk, "limit", "general_compose", request=f"video-{amount}",
                plan=visual_plan(source["key"], budget(amount)))
        assert revision(sdk) == before and not pending(video)
    with serving(binary, audio) as sdk:
        before = revision(sdk)
        start = sdk.call("general_import", request="f32-low",
                         spec=imports("two-hour-f32.wav", 0, budget(2 * GIB)))
        result, metrics = watch(sdk, audio, "f32-low")
        assert result["state"] == "failed" and result["code"] == "limit", result
        expected_error(sdk, "failed", "general_media", key=start["object"])
        refused = expected_error(sdk, "limit", "general_import", request="f32-sufficient",
                                 spec=imports("two-hour-f32.wav", 0, budget()))
        assert revision(sdk) == before and not pending(audio)
    return {"version": json.loads(checked(binary, "--version", capture_output=True).stdout),
            "video_bytes_required": VIDEO_BYTES, "video_preflight_refusals": refusals,
            "f32_source": audio_info, "f32_source_plus_canonical_required": 2 * AUDIO_BYTES + 44,
            "f32_request_2_gib": result, "actual_failure_metrics": metrics, "f32_request_4_gib": refused,
            "revision_preserved_and_pending_removed": True}


def fixed_audio(binary, base, fixtures, audio_info):
    new_case(binary, base, fixtures, "two-hour-f32.wav")
    media = base / "project" / "media"
    file = "two-hour-f32.wav"
    with serving(binary, base) as sdk:
        default_host = expected_error(
            sdk, "limit", "general_import", request="default-policy", spec=imports(file, 0, budget()))
        assert "host task temporary disk" in default_host and not pending(base)
    tight = {**POLICY, "max_project_canonical_bytes": str(AUDIO_BYTES)}
    with serving(binary, base, tight) as sdk:
        assert sdk.call("general_discover", role="observer")["media_policy"] == tight
        before = revision(sdk)
        working = expected_error(sdk, "limit", "general_import", request="working-rejected",
                                 spec=imports(file, 0, budget(working=33*MIB)))
        assert "host task working memory" in working
        started = sdk.call("general_import", request="short-scratch",
                           spec=imports(file, 0, budget(2*GIB)))
        failed, failed_metrics = watch(sdk, base, "short-scratch")
        assert failed["state"] == "failed" and failed["code"] == "limit", failed
        assert "task temporary disk" in failed["detail"] and str(2*GIB) in failed["detail"]
        expected_error(sdk, "failed", "general_media", key=started["object"])
        assert revision(sdk) == before and footprint(media)["files"] == 0 and not pending(base)

        started = sdk.call("general_import", request="cancel-active",
                           spec=imports(file, 0, budget()))
        cancelled, cancel_metrics = watch(sdk, base, "cancel-active", cancel_at=64*MIB)
        assert cancelled["state"] == "cancelled" and cancel_metrics["peak_pending_logical_bytes"] >= 64*MIB
        expected_error(sdk, "failed", "general_media", key=started["object"])
        assert revision(sdk) == before and footprint(media)["files"] == 0 and not pending(base)

        sdk.call("general_import", request="source", spec=imports(file, 0, budget()))
        ready, imported = watch(sdk, base, "source")
        assert ready["state"] == "ready", ready
        assert 2*GIB < imported["peak_pending_logical_bytes"] <= 2*AUDIO_BYTES+44, imported
        aggregate = expected_error(sdk, "limit", "general_import", request="quota-retry",
                                   spec=imports(file, 0, budget()))
        assert "available session temporary disk" in aggregate and len(pending(base)) == 1
        key = commit(sdk, "source")
        source = sdk.call("general_media_read", role="reader", key=key)
        assert source["signal"]["audio"] == {
            "format": {"rate": RATE, "valid_bits": 32, "sample": "f32_le"},
            "frames": str(AUDIO_FRAMES), "duration": ["7200", "1"]}
        assert source["origin"]["source"]["container_sha256"] == audio_info["container"]
        assert not pending(base)
        stored_source = footprint(media)
        assert stored_source["files"] == 1 and stored_source["logical_bytes"] == AUDIO_BYTES
        source_sha = compare_pattern(source["path"], bytes.fromhex(audio_info["pattern"]), 4, AUDIO_FRAMES)
        assert source_sha == source["sha256"]

        plan = {"inputs": [{"object": key, "start": "0", "end": "4096"}],
                "operation": {"gain": {"factor": ["1", "2"]}},
                "output": {"sample": "f32_le", "rounding": "exact", "clipping": "reject"},
                "budget": budget(4*MIB, working=16*MIB)}
        sdk.call("general_audio", request="canonical-quota", plan=plan)
        quota_result, _ = watch(sdk, base, "canonical-quota")
        assert quota_result["state"] == "ready", quota_result
        before = revision(sdk)
        persistent = expected_error(sdk, "limit", "general_commit", request="canonical-quota", expected=before)
        assert "project canonical media" in persistent and str(AUDIO_BYTES + 4096 * 4) in persistent
        expected_error(sdk, "failed", "general_media", key=quota_result["object"])
        assert revision(sdk) == before and footprint(media) == stored_source
        sdk.call("general_cancel", request="canonical-quota")
        assert not pending(base)
        sdk.call("save")

    assert sdk.peak_rss <= 256*MIB
    import_rss = sdk.peak_rss
    with serving(binary, base, POLICY) as sdk:
        again = sdk.call("general_import", request="source", spec=imports(file, 0, budget()))
        assert again["state"] == "committed" and again["object"] == key and not pending(base)
        plan["inputs"][0]["end"] = str(AUDIO_FRAMES)
        plan["budget"] = budget(2*GIB, working=16*MIB)
        sdk.call("general_audio", request="full-f32-gain", plan=plan)
        ready, compute = watch(sdk, base, "full-f32-gain")
        assert ready["state"] == "ready", ready
        output_key = commit(sdk, "full-f32-gain")
        output = sdk.call("general_media_read", role="reader", key=output_key)
        expected = struct.pack("<8f", *(sample / 2 for sample in FLOAT_PATTERN))
        output_sha = compare_pattern(output["path"], expected, 4, AUDIO_FRAMES)
        known_origin = output["origin"]["computed"]
        assert output_sha == output["sha256"] != source_sha
        assert known_origin["inputs"] == [key] and output["signal"] == source["signal"]
        stored_result = footprint(media)
        assert stored_result["files"] == 2 and stored_result["logical_bytes"] == 2*AUDIO_BYTES
        assert not pending(base)
        sdk.call("save")
    assert sdk.peak_rss <= 256*MIB
    compute_rss = sdk.peak_rss
    with serving(binary, base, POLICY) as sdk:
        assert sdk.call("general_task", request="full-f32-gain")["state"] == "committed"
        reopened = sdk.call("general_media_read", role="reader", key=output_key)
        assert reopened == output and digest(Path(reopened["path"])) == output_sha and not pending(base)
    return {"duration_seconds": 7200, "frames": AUDIO_FRAMES, "sample_hz": RATE, "fixture": audio_info,
            "required_import_scratch_bytes": 2*AUDIO_BYTES+44, "source_sha256": source_sha, "gain_result_sha256": output_sha, "origin": known_origin,
            "host_default_rejection": default_host, "working_rejection": working,
            "session_reservation_rejection": aggregate, "canonical_rejection": persistent,
            "insufficient_task": failed, "failed_metrics": failed_metrics, "cancelled": cancelled,
            "cancel_metrics": cancel_metrics, "import_metrics": imported, "compute_metrics": compute,
            "sdk_import_peak_rss": import_rss, "sdk_compute_peak_rss": compute_rss,
            "stored_source": stored_source, "stored_result": stored_result,
            "dedicated_reopen_and_verified_reuse": True, "failed_and_cancelled_staging_removed": True,
            "task_scratch_reusable_after_rejection": True}


def fixed_video(binary, base, fixtures):
    fixture = prepare_video(fixtures)
    new_case(binary, base, fixtures, fixture.name, "checker.png")
    media = base / "project" / "media"
    with serving(binary, base, POLICY) as sdk:
        primary, source_metrics = ready_import(sdk, base, "video-source", fixture.name, None, budget())
        overlay, _ = ready_import(sdk, base, "checker", "checker.png", None, budget(32*MIB))
        source_grid = primary["signal"]["visual"]["boundaries"]
        assert len(source_grid) == FRAMES+1 and source_grid[-1] == time_pair(DURATION), source_grid[-1]
        assert int(primary["bytes"]) == VIDEO_BYTES and digest(Path(primary["path"])) == primary["sha256"]
        before = revision(sdk)
        stored_source = footprint(media)
        assert stored_source["logical_bytes"] == VIDEO_BYTES+16
        short_disk = expected_error(
            sdk, "limit", "general_compose", request="video-2g",
            plan=visual_plan(primary["key"], budget(2*GIB), overlay["key"]))
        assert str(VIDEO_BYTES) in short_disk and str(2*GIB) in short_disk
        host_denied = expected_error(
            sdk, "limit", "general_compose", request="video-not-allowed",
            plan=visual_plan(primary["key"], budget(4*GIB+1), overlay["key"]))
        assert "host task temporary disk" in host_denied and not pending(base)

        plan = visual_plan(primary["key"], budget(), overlay["key"])
        running = sdk.call("general_compose", request="cancel-video", plan=plan)
        cancelled, cancel_metrics = watch(sdk, base, "cancel-video", cancel_at=64*MIB)
        assert cancelled["state"] == "cancelled" and int(cancelled["completed"]) > 0
        expected_error(sdk, "failed", "general_media", key=running["object"])
        assert revision(sdk) == before and footprint(media) == stored_source and not pending(base)

        sdk.call("general_compose", request="full-720p", plan=plan)
        ready, comp_metrics = watch(sdk, base, "full-720p")
        assert ready["state"] == "ready" and int(ready["completed"]) == FRAMES, ready
        output_key = commit(sdk, "full-720p")
        output = sdk.call("general_media_read", role="reader", key=output_key)
        assert output["signal"]["visual"]["boundaries"] == source_grid
        assert int(output["bytes"]) == VIDEO_BYTES and output["sha256"] != primary["sha256"]
        path = Path(output["path"])
        assert digest(path) == output["sha256"] and path.stat().st_size == VIDEO_BYTES
        source_pixels = [(0, WIDTH-2, 100), (1, WIDTH-8, 100), (FRAMES-1, WIDTH-1, 500)]
        with path.open("rb") as data:
            for frame, x, y in source_pixels:
                data.seek(4 * (frame*WIDTH*HEIGHT + WIDTH*y + x))
                assert data.read(4) == bytes(4)
        stored_result = footprint(media)
        assert stored_result["logical_bytes"] == 2*VIDEO_BYTES+16 and not pending(base)
        sdk.call("save")
    assert sdk.peak_rss <= 256*MIB
    sdk_rss = sdk.peak_rss
    with serving(binary, base, POLICY) as sdk:
        assert sdk.call("general_task", request="full-720p")["state"] == "committed"
        assert sdk.call("general_media_read", role="reader", key=output_key) == output
    command = {"visual": output_key, "rate": RATE_VIDEO, "audio": None,
               "file": "720p-900-result.mkv", "max_bytes": POLICY["max_export_bytes"]}
    env = dict(os.environ, TOM_MEDIA_POLICY_FILE=str(base / "policy.json"))
    output_path = base / command["file"]
    refusals = {}
    for name, cap in (("host_ceiling", int(command["max_bytes"])+1), ("small_output", 256*1024)):
        req = base / f"mux-{name}.json"
        record(req, {**command, "max_bytes": str(cap)})
        failure = subprocess.run([binary, "general-export-mkv", base/"project", base, req],
                                 env=env, capture_output=True, text=True)
        assert failure.returncode != 0 and "limit" in failure.stderr, failure.stderr
        assert not output_path.exists() and not list(base.glob(".tom-output-*"))
        refusals[name] = failure.stderr.strip()
    mux_command = base / "mux.json"
    record(mux_command, command)
    begin = time.monotonic()
    mux = checked(binary, "general-export-mkv", base/"project", base, mux_command,
                  env=env, capture_output=True)
    mux_time = time.monotonic() - begin
    assert comp_metrics["seconds"] + mux_time <= 240
    assert json.loads(mux.stdout)["bytes"] == str(output_path.stat().st_size)
    pixel_hash = digest_stream(["ffmpeg", "-v", "error", "-threads", "1", "-i", output_path,
                                "-map", "0:v:0", "-pix_fmt", "rgba", "-threads:v", "1",
                                "-f", "rawvideo", "pipe:1"])
    assert output["sha256"] == pixel_hash
    probe = json.loads(checked("ffprobe", "-v", "error", "-select_streams", "v:0",
                              "-count_frames", "-show_entries", "stream=width,height,nb_read_frames,duration_ts,r_frame_rate",
                              "-of", "json", output_path, capture_output=True).stdout)["streams"][0]
    assert int(probe["nb_read_frames"]) == FRAMES and (probe["width"], probe["height"]) == (WIDTH, HEIGHT)
    observed_ranges = [[frame, digest_range(path, frame)] for frame in (0, FRAMES//2, FRAMES-1)]
    return {"frames": FRAMES, "grid": source_grid[-1], "frame_rate": RATE_VIDEO, "dimensions": [WIDTH, HEIGHT],
            "canonical_output_bytes": VIDEO_BYTES, "input_container_bytes": fixture.stat().st_size,
            "input_container_sha256": digest(fixture), "input_canonical_sha256": primary["sha256"],
            "output_canonical_sha256": pixel_hash, "known_frame_ranges": observed_ranges,
            "source_metrics": source_metrics, "composition_metrics": comp_metrics, "sdk_peak_rss": sdk_rss,
            "cancel_metrics": cancel_metrics, "cancel_status": cancelled,
            "stored_source": stored_source, "stored_result": stored_result,
            "small_task_rejection": short_disk, "host_rejection": host_denied,
            "export_failures": refusals, "mux_seconds": mux_time, "mkv_sha256": digest(output_path),
            "mkv_bytes": output_path.stat().st_size, "independent_probe": probe,
            "saved_reopen": True, "cancelled_and_failed_partial_files_removed": True}


def digest_range(path, frame):
    from hashlib import sha256
    size = WIDTH * HEIGHT * 4
    with path.open("rb") as data:
        data.seek(frame * size)
        block = data.read(size)
        assert len(block) == size
    return sha256(block).hexdigest()


def scope(server, name, action, *edits):
    return server.call("general_action", expected=revision(server), label={"scope": name, "action": action},
                       edits=list(edits))


def transition(server, operation, name, action):
    result = server.call(f"general_{operation}", expected=revision(server), scope=name)
    assert result["action"] == {"scope": name, "action": action}, result
    return result["revision"]


def placement(key, position=0):
    return {"object": key, "domain": "doc", "source": None, "position": {"Order": str(position)}}


def fixed_history(binary, base, fixtures):
    new_case(binary, base, fixtures)
    with serving(binary, base) as sdk:
        ordinary(sdk, {"CreateDomain": {"id": "doc", "domain": "Document"}})
        text = sdk.call("general_new_ref")
        reference = sdk.call("general_new_ref")
        ordinary(sdk, text_version(reference, "independent reference"))
        scope(sdk, "editor", "A", text_version(text, "T"))
        scope(sdk, "editor", "B", {"CreatePlacement": {"id": "P", "spec": placement(text)}},
              {"AddRelation": {"id": "text-relation", "relation": {"from": {"Object": text},
               "to": {"Object": reference}, "kind": "Description", "evidence": "scoped regression"}}})
        original = sdk.call("general_instance", id="P")
        # A later editor owns an active shared dependency.
        scope(sdk, "other", "shared", {"CreatePlacement": {"id": "Q", "spec": placement(text, 4)}})
        transition(sdk, "undo", "editor", "B")
        blocked = expected_error(sdk, "history_conflict", "general_undo", expected=revision(sdk), scope="editor")
        assert sdk.call("general_instance", id="Q")["spec"]["object"] == text
        transition(sdk, "undo", "other", "shared")
        transition(sdk, "undo", "editor", "A")
        assert sdk.call("query", kind="text", key=text) is None
        sdk.call("save")

    with serving(binary, base) as sdk:
        assert sdk.call("query", kind="text", key=text) is None
        transition(sdk, "redo", "editor", "A")
        transition(sdk, "redo", "editor", "B")
        assert sdk.call("general_instance", id="P") == original
        assert any(name == "text-relation" for name, _ in sdk.call("query", kind="relations"))
        transition(sdk, "undo", "editor", "B")
        assert not any(name == "text-relation" for name, _ in sdk.call("query", kind="relations"))
        transition(sdk, "undo", "editor", "A")
        assert sdk.call("query", kind="text", key=text) is None
        transition(sdk, "redo", "editor", "A")
        transition(sdk, "redo", "editor", "B")
        scope(sdk, "other", "delete", {"RemovePlacement": {"id": "P"}})
        deleted = expected_error(sdk, "history_conflict", "general_undo", expected=revision(sdk), scope="editor")
        transition(sdk, "undo", "other", "delete")
        assert sdk.call("general_instance", id="P") == original
        sdk.call("save")
    return {"actions": ["A-register-Text", "B-create-Placement-and-Relation"],
            "shared_dependency_active": blocked, "dependents_undone_allow_undo": True,
            "saved_reopen_before_consecutive_redo": True, "second_full_undo_redo_after_reopen": True,
            "cross_scope_deletion": deleted, "undo_of_deletion_restored_instance": True,
            "configuration_regression": "cargo test -p tom-core --test scoped_dependent_creation"}


def fixed(binary, base, fixtures, audio, selected):
    for case, run in (("history", lambda: fixed_history(binary, base/"history", fixtures)),
                      ("audio", lambda: fixed_audio(binary, base/"audio", fixtures, audio)),
                      ("video", lambda: fixed_video(binary, base/"video", fixtures))):
        if selected not in ("all", case):
            continue
        receipt = run()
        record(base / f"{case}-verified.json", receipt)
        print(json.dumps({"case": case, "result": "pass", "receipt": receipt}), flush=True)


def release_smoke(binary, root):
    fixtures = root / "fixtures"
    fixtures.mkdir()
    filename = "smoke-f32.wav"
    frames = 4096
    fixture = wave(fixtures / filename, FLOAT_PATTERN, 4, frames, floating=True)
    base = root / "policy"
    new_case(binary, base, fixtures, filename)
    with serving(binary, base) as sdk:
        denied = expected_error(sdk, "limit", "general_import", request="default-ceiling",
                                spec=imports(filename, 0, budget()))
        assert "host task temporary disk" in denied and not pending(base)
    with serving(binary, base, POLICY) as sdk:
        assert sdk.call("general_discover", role="observer")["media_policy"] == POLICY
        before = revision(sdk)
        low = sdk.call("general_import", request="low", spec=imports(filename, 0, budget(20 * 1024)))
        failed, _ = watch(sdk, base, "low")
        assert failed["state"] == "failed" and failed["code"] == "limit", failed
        expected_error(sdk, "failed", "general_media", key=low["object"])
        assert revision(sdk) == before and not pending(base)
        imported, _ = ready_import(sdk, base, "approved", filename, 0, budget())
        assert imported["origin"]["source"]["container_sha256"] == fixture["container"]
        sha = compare_pattern(imported["path"], bytes.fromhex(fixture["pattern"]), 4, frames)
        assert sha == imported["sha256"] and not pending(base)
        sdk.call("save")
    record(root / "policy-smoke.json", {"default": denied, "task_cap": failed, "authorized_bytes": 4 * GIB,
                "samples": frames, "verified_sha256": sha, "failed_staging_removed": True})
    history = fixed_history(binary, root / "history", fixtures)
    record(root / "history-verified.json", history)
    print(json.dumps({"phase": "resource-policy", "samples": frames, "finite_accounting": True,
                      "phase_history": "scoped continuous undo and redo passed"}), flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("mode", choices=("baseline", "fixed", "smoke"))
    cli.add_argument("out", type=Path)
    cli.add_argument("--tom", type=Path, required=True)
    cli.add_argument("--fixtures", type=Path)
    cli.add_argument("--case", choices=("all", "history", "audio", "video"), default="all")
    args = cli.parse_args()
    base = args.out.resolve()
    base.mkdir(parents=True, exist_ok=True)
    if args.mode == "smoke":
        release_smoke(args.tom.resolve(), base)
        return
    fixtures = (args.fixtures or base / "fixtures").resolve()
    audio = prepare_fixtures(fixtures)
    if args.mode == "baseline":
        receipt = baseline(args.tom.resolve(), base, fixtures, audio)
        record(base / "baseline.json", receipt)
        print(json.dumps(receipt), flush=True)
    else:
        fixed(args.tom.resolve(), base, fixtures, audio, args.case)


if __name__ == "__main__":
    main()
