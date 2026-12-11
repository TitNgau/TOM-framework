import argparse
from pathlib import Path
import time
from common import Server, bind, independent_rgb, p95, record, revision, setup


def run(binary, root, source):
    fixtures = {
        "picture30.mp4": source / "reference-4k30/media/original.mp4",
        "picture60.mp4": source / "reference-4k60/media/original.mp4",
        "overlay.mp4": source / "reference-4k60/media/overlay.mp4",
        "proxy.mp4": source / "reference-4k30/media/proxy.mp4",
    }
    setup(binary, root, fixtures)
    keys = {}
    receipt = {}
    sdk = Server(binary, root)
    try:
        for label, frames, fps, shape in (
                ("picture30.mp4", 163800, 30, (3840, 2160)),
                ("picture60.mp4", 39600, 60, (3840, 2160)),
                ("proxy.mp4", 163800, 30, (1280, 720)),
                ("overlay.mp4", 39600, 60, (960, 540))):
            key, seconds, polling = bind(sdk, label)
            asset = sdk.call("production_original", key=key)
            visual = asset["signal"]["visual"]
            assert (visual["frames"], visual["constant_rate"], (visual["width"], visual["height"])) == (frames, [fps, 1], shape), asset
            assert not list((root / "project/media").glob("pending-*"))
            keys[label] = key
            receipt[label] = {"asset": asset, "bind_s": seconds, "revision_p95_ms": p95(polling), "frames": []}
            for frame in (0, 1, frames // 2 + 3, frames - 2, 1):
                start = time.perf_counter()
                chosen = sdk.call("production_frame", key=key, frame=str(frame))
                elapsed = (time.perf_counter() - start) * 1000
                independent = independent_rgb(fixtures[label], frame, shape[1], shape[0], fps)
                assert chosen["sha256"] == independent, (label, frame, chosen["sha256"], independent)
                receipt[label]["frames"].append({"frame": frame, "response_ms": elapsed, **chosen})
            print(label, seconds, flush=True)
            record(root / "indexed.json", keys)
            record(root / "receipts.json", receipt)
        sdk.call("save")
    finally:
        sdk.close()
    s = Server(binary, root)
    try:
        pairs = list(zip(receipt["picture30.mp4"]["frames"], receipt["proxy.mp4"]["frames"]))
        assert all(a["interval"] == b["interval"] for a, b in pairs)
        key = keys["picture30.mp4"]
        assert s.call("production_frame", key=key, frame="1")["sha256"] == pairs[-1][0]["sha256"]
        s.call("save")
    finally:
        s.close()
    receipt["reopened"] = True
    record(root / "receipts.json", receipt)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description="Bind the full-size original and proxy fixtures through public TOM IPC.")
    cli.add_argument("tom", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("reference", type=Path)
    args = cli.parse_args()
    run(args.tom.resolve(), args.output.resolve(), args.reference.resolve())
