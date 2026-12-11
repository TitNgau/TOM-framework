"""Exercise real worker cancellation, timeout, budget failure and hard restart."""
import argparse
import json
import os
import shutil
import signal
from pathlib import Path
import subprocess
import time

from common import Server, await_ready, bind, commit, record, revision, setup
from exports import layer, ps_tree, rect, GIB


def error(sdk, code, op, **fields):
    try:
        sdk.call(op, **fields)
    except RuntimeError as response:
        assert response.args[0]["code"] == code, response
        return response.args[0]
    raise AssertionError(f"unexpected success for {op}")


def wait(sdk, name, timeout=10):
    started = time.monotonic()
    while True:
        response = sdk.call("production_task", request=name, role="observer")
        if response["state"] != "running":
            return response, (time.monotonic()-started)*1000
        if time.monotonic() - started > timeout:
            raise TimeoutError(name)
        time.sleep(.01)


def run(binary, root, source):
    setup(binary, root, {"picture.mp4": source})
    policy = root / "policy.json"
    record(policy, dict(max_tasks=1))
    os.environ["TOM_PRODUCTION_POLICY_FILE"] = str(policy)
    s = Server(binary, root)
    result = {}
    try:
        source, _, _ = bind(s, "picture.mp4")
        s.call("save")
        expected = revision(s)

        def spec(name, count=120, maximum=GIB, deadline=None):
            return dict(expected=revision(s), file=f"{name}.mp4", inputs=[source], max_bytes=maximum,
                        deadline_ms=deadline, program={"video":dict(width=3840,height=2160,rate=[30,1],frames=count,
                                   layers=[layer(0,0,count,rect(0,0,3840,2160),flip_x=True)],audio=None,
                                   codec="h264_videotoolbox",container="mp4",bitrate=30_000_000,hardware_decode=True)})

        started = spec("cancelled", count=360)
        s.call("production_export", request="cancelled", spec=started)
        time.sleep(.25)
        result["competing_task"] = error(s, "limit", "production_export", request="saturated", spec=spec("saturated"))
        at = time.monotonic()
        before = ps_tree(s.process.pid)
        s.call("production_cancel", request="cancelled")
        state, _ = wait(s, "cancelled")
        assert state["state"] == "cancelled", state
        result["in_flight_cancel_ms"] = (time.monotonic()-at)*1000
        result["before_cancel"] = before
        result["after_cancel"] = ps_tree(s.process.pid)
        assert result["in_flight_cancel_ms"] < 1000, result
        assert len(result["after_cancel"]) == 1
        assert not list(root.glob(".tom-stream-*"))
        assert not (root/"cancelled.mp4").exists()

        for label, parameters, code in (("over-size", {"maximum":100000}, None),
                                        ("deadline", {"deadline":1}, "timeout")):
            s.call("production_export", request=label, spec=spec(label, **parameters))
            terminal, duration = wait(s, label)
            assert terminal["state"] == "failed" and (code is None or terminal["code"] == code), terminal
            assert not list(root.glob(".tom-stream-*"))
            assert not (root/f"{label}.mp4").exists()
            result[label] = dict(response=terminal, elapsed_ms=duration)

        request = "stale"
        value = spec(request, count=30)
        s.call("production_export", request=request, spec=value)
        assert await_ready(s, request)[0]["state"] == "ready"
        s.call("edit", expected=revision(s), edits=[{"CreateDomain":{"id":"later","domain":"Timeline"}}])
        assert revision(s) != expected
        result["stale_publish"] = error(s, "conflict", "production_commit", request=request, expected=revision(s))
        s.call("production_cancel", request=request)
        assert not (root/"stale.mp4").exists()
        assert not list(root.glob(".tom-stream-*"))
        child_spec=spec("worker-killed",count=360)
        s.call("production_export",request="worker-killed",spec=child_spec)
        until=time.monotonic()+3
        while True:
            active=[entry for entry in ps_tree(s.process.pid) if entry["parent_pid"]==s.process.pid]
            if active:
                break
            assert time.monotonic()<until,"encoder did not start"
            time.sleep(.01)
        os.kill(active[0]["pid"],signal.SIGKILL)
        killed, elapsed=wait(s,"worker-killed")
        assert killed["state"]=="failed" and not (root/"worker-killed.mp4").exists(),killed
        assert not list(root.glob(".tom-stream-*"))
        result["worker_killed"]=dict(worker=active[0],response=killed,terminal_ms=elapsed)
        s.call("save")
        preserved = spec("already-published", count=30)
        s.call("production_export", request="already-published", spec=preserved)
        await_ready(s,"already-published")
        prior_receipt = commit(s,"already-published")
        assert prior_receipt == commit(s,"already-published")
        request = "interrupted"
        s.call("production_export", request=request, spec=spec(request, count=390))
        time.sleep(.6)
        result["before_kill"] = ps_tree(s.process.pid)
        assert len(result["before_kill"]) > 1
        assert list(root.glob(".tom-stream-*"))
    except BaseException:
        s.close()
        raise
    s.process.kill()
    s.process.wait()
    s.log.close()
    started = time.monotonic()
    reopen = Server(binary, root)
    try:
        for attempt in range(200):
            try:
                page = reopen.call("query", role="observer", kind="placements", domain="later")
                assert page["entries"] == []
                break
            except (ConnectionRefusedError, FileNotFoundError):
                if attempt == 199:
                    raise
                time.sleep(.025)
        assert reopen.call("production_task", request="already-published") == prior_receipt
        assert reopen.call("production_export", request="already-published", spec=preserved) == prior_receipt
        assert commit(reopen,"already-published") == prior_receipt
        result["durable_retry"] = prior_receipt
        assert not (root/"interrupted.mp4").exists()
        assert not list(root.glob(".tom-stream-*"))
        remaining = set(item["pid"] for item in result["before_kill"]) - {s.process.pid}
        while remaining and time.monotonic()-started < 5:
            active = subprocess.run(["ps","-o","pid=,state=","-p",",".join(map(str,remaining))], capture_output=True,text=True)
            remaining = {int(line.split()[0]) for line in active.stdout.splitlines() if "Z" not in line.split()[1]}
            if remaining:
                time.sleep(.05)
        result["hard_restart"] = dict(ms=(time.monotonic()-started)*1000, surviving_pids=sorted(remaining))
        original_path=root/"resources/picture.mp4"
        replacement=original_path.with_suffix(".replacement")
        shutil.copyfile(original_path,replacement)
        expect=revision(reopen)
        export_request={**child_spec,"file":"source-replaced.mp4","expected":expect}
        reopen.call("production_export",request="source-replaced",spec=export_request)
        until=time.monotonic()+5
        while True:
            live=reopen.call("production_progress",request="source-replaced",role="observer")
            if live["frames"]>=3:
                break
            assert time.monotonic()<until,"encoder produced no frames"
            time.sleep(.01)
        os.replace(replacement,original_path)
        invalid,elapsed=wait(reopen,"source-replaced",timeout=20)
        assert invalid["state"]=="failed" and invalid["code"]=="identity",invalid
        assert not (root/"source-replaced.mp4").exists() and not list(root.glob(".tom-stream-*"))
        result["inflight_source_replaced"]=dict(result=invalid,frames_before_replacement=live["frames"],elapsed_ms=elapsed)
        record(root/"lifecycle.json", result)
        assert not remaining, result
    finally:
        reopen.close()
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    run(args.tom.resolve(), args.root.resolve(), args.source.resolve())
