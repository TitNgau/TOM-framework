"""Actual heavy authority state for the mixed-media project."""
import argparse
from fractions import Fraction
import json
from pathlib import Path
import random
import time

from common import Server, bind, digest, p95, record, revision, setup
from closure import content_map
from extended import png

SECONDS = 5448
HISTORY = 2400
CLIPS = 250
MAPS = 100_000
DOMAINS = [f"track-{index:02}" for index in range(40)]
RATE = 48_000


def timed(call, **fields):
    started = time.perf_counter()
    result = call(**fields)
    return result, (time.perf_counter() - started) * 1000


def pos(n):
    return (SECONDS * n) // CLIPS


def time_json(value):
    ratio = Fraction(value)
    return [ratio.numerator, ratio.denominator]


def position(start, end):
    return {"Time":[time_json(start), time_json(end)]}


def source_range(start, end):
    return {"AudioSamples": {"start": start * RATE, "end": end * RATE}}


def ident(track, n):
    return f"track-{track:02}-{n:04}"


def placement(domain, key, place, selected):
    return {"domain": domain, "object": key, "source": selected, "position": place}


def ordinary(sdk, edits):
    return sdk.call("edit", expected=revision(sdk), edits=edits)


def run(binary, root, sources):
    names = {f"stem-{n:02}.wav": sources / "reference-audio32/media" / f"stem-{n:02}.wav" for n in range(32)}
    names["bed.mp4"] = sources / "reference-4k30/media/original.mp4"
    setup(binary, root, names)
    for n in range(467):
        name = f"graphic-{n:03}.png"
        png(root / "resources" / name, 192, 108, bytes([n & 255, n >> 8, (3*n) & 255, 192]))
        names[name] = None
    text = "字幕映射 🎬é山川" * MAPS
    assert len(text) == 1_000_000, len(text)
    (root / "resources/script.txt").write_text(text)
    s = Server(binary, root)
    results = {"stages":{}}
    keys = {}
    try:
        for n, name in enumerate(names):
            key, elapsed, _ = bind(s, f"asset-{n:03}", name, channel=0 if name.endswith(".wav") else None)
            keys[name] = key
            if n % 25 == 0:
                print("asset", n + 1, name, elapsed, flush=True)
        record(root / "inputs.json", keys)
        script = s.call("production_register_text", expected=revision(s), file="script.txt",
                        origin={"Human":{"author":"heavy-project fixture"}})
        key = script["object"]
        assert script["scalars"] == 1_000_000
        ordinary(s, [{"CreateDomain":{"id":d,"domain":"Timeline"}} for d in DOMAINS])
        build_times = []
        for tr, domain in enumerate(DOMAINS):
            edits = []
            for n in range(CLIPS):
                a, b = pos(n), pos(n+1)
                if tr < 32:
                    asset = keys[f"stem-{tr:02}.wav"]
                    spec = placement(domain, asset, position(a,b), source_range(a,b))
                elif tr == 32:
                    spec = placement(domain, keys["bed.mp4"], position(a,b), {"VisualTime":position(a+6,b+6)["Time"]})
                else:
                    asset = keys[f"graphic-{((tr-33) * CLIPS + n) % 467:03}.png"]
                    offset = (tr - 33) * 2
                    spec = placement(domain, asset, position(a+offset, a+offset+4), None)
                edits.append({"CreatePlacement":{"id":ident(tr,n),"spec":spec}})
            _, ms = timed(ordinary, sdk=s, edits=edits)
            build_times.append(ms)

        mapping_times = []
        for start in range(0, MAPS, 500):
            edits = []
            for n in range(start, min(MAPS, start + 500)):
                track = n % 32
                begin = n * 2400
                mapping = content_map(f"map-{n:06}", key, 1_000_000, keys[f"stem-{track:02}.wav"],
                                      {"AudioSamples":{"start":begin,"end":begin + 2400}})
                mapping["PutFact"]["fact"]["ContentMap"]["source"]["range"]["TextScalars"] = {
                    "start":10*n, "end":10*(n+1)}
                edits.append(mapping)
            _, ms = timed(ordinary, sdk=s, edits=edits)
            mapping_times.append(ms)
            if start % 20000 == 0:
                print("mapping", start, flush=True)
        assert s.call("relation_get", id="map-099999", role="observer") is not None
        s.call("save")

        def action(name, edits, scope="heavy-audio"):
            for edit in edits:
                command = edit.get("ChangePlacement") or edit.get("CreatePlacement")
                if not command:
                    continue
                spec = command["spec"]
                spec["position"]["Time"] = [[str(x) for x in part] for part in spec["position"]["Time"]]
                if spec["source"] and "VisualTime" in spec["source"]:
                    spec["source"]["VisualTime"] = [[str(x) for x in part] for part in spec["source"]["VisualTime"]]
            return timed(s.call, op="general_action", label={"scope":scope,"action":name},
                         expected=revision(s), edits=edits)[1]

        def settings(i):
            return {"computation": None, "parameters": {"gain": {"Rational":[str(10 + i % 3), "100"]}}}

        edits_ms = []
        for i in range(HISTORY):
            target = ident(0,i % CLIPS)
            value = settings(i)
            edits_ms.append(action(f"gain-{i:04}", [{"SetPlacementSettings":{"id": target, "settings": value}}]))
        original = s.call("general_instance", id=ident(32, 1))["spec"]
        moved = s.call("general_instance", id=ident(33, 2))["spec"]
        a,b = pos(1), pos(2)
        mid = (a + b) // 2
        keybed = original["object"]
        modifications = [
            {"ChangePlacement":{"id":ident(32,1),"spec":placement(DOMAINS[32],keybed,position(a,mid),
                                                                  {"VisualTime":position(a+6,mid+6)["Time"]})}},
            {"CreatePlacement":{"id":"base-split-tail","spec":placement(DOMAINS[32],keybed,position(mid,b),
                                                                        {"VisualTime":position(mid+6,b+6)["Time"]})}},
            {"RemovePlacement":{"id":ident(33,2)}},
            {"CreatePlacement":{"id":"relocated-graphic","spec":dict(moved, domain=DOMAINS[34],
                                                                      position=position(pos(2)+1,pos(2)+5))}},
        ]
        record(root / "history-first.json", {"edit_ms":edits_ms,"p95_ms":p95(edits_ms)})
        structural = action("split-and-relocate", modifications, "heavy-visual")
        _, undo_ms = timed(s.call, op="general_undo", scope="heavy-audio", expected=revision(s))
        _, save_ms = timed(s.call, op="save")
        results.update(assets=len(keys), duration_s=SECONDS, audio_tracks=32, visual_tracks=8,
                       original_placements=CLIPS*40, text_scalars=script["scalars"], maps=MAPS,
                       scoped_edits=HISTORY, edit_ms=edits_ms, build_ms=build_times, mapping_insert_ms=mapping_times,
                       edit_p95_ms=p95(edits_ms), structural_ms=structural, undo_ms=undo_ms, save_ms=save_ms)
        print("saved", save_ms, "edits-p95", p95(edits_ms), flush=True)
        record(root / "authority-first.json", results)
    finally:
        s.close()
    results["first_rss_bytes"] = s.peak_rss
    return finish(binary, root, results)


def finish(binary, root, results):
    last_id = ident(0, (HISTORY-1) % CLIPS)
    gain = Fraction(10 + (HISTORY-1)%3, 100)
    expected = {"computation":None,"parameters":{"gain":{"Rational":[str(gain.numerator),str(gain.denominator)]}}}
    s, reopen_ms = timed(Server, binary=binary, base=root)
    try:
        count = 0
        placements = []
        for domain in DOMAINS:
            cursor = None
            while True:
                page, ms = timed(s.call, op="query", role="observer", kind="placements", domain=domain,
                                 limit=128, cursor=cursor)
                placements.append(ms)
                count += len(page["entries"])
                cursor = page["next"]
                if cursor is None:
                    break
        assert count == CLIPS * 40 + 1, count
        _, redo_ms = timed(s.call, op="general_redo", scope="heavy-audio", expected=revision(s))
        assert s.call("general_instance", id=last_id)["settings"] == expected
        key = s.call("relation_get", id="map-000000", role="observer")["ContentMap"]["source"]["object"]
        cursor = None
        covered = 0
        projection = []
        while True:
            page, ms = timed(s.call, op="relation_project_page", role="observer", precision="Segment",
                             object=key, range={"TextScalars":{"start":0,"end":1_000_000}}, cursor=cursor)
            projection.append(ms)
            covered += len(page["segments"])
            cursor = page["next"]
            if cursor is None:
                break
        assert covered == 100_000, covered
        rn = random.Random(125901)
        seek = []
        for _ in range(1000):
            at = rn.randrange(SECONDS * 30)
            page, ms = timed(s.call, op="placement_timeline_at", role="observer", domain=DOMAINS[32],
                             time=time_json(Fraction(at,30)))
            assert len(page) == 1, (at,page)
            seek.append(ms)
        s.call("save")
        results.update(placement_count_after_edit=count, reopened_ms=reopen_ms, redo_ms=redo_ms,
                       placement_page_p95_ms=p95(placements), projected_segments=covered,
                       projection_ms=projection, projection_p95_ms=p95(projection),
                       timeline_seek_ms=seek, timeline_seek_p95_ms=p95(seek))
    finally:
        s.close()
    results["reopened_rss_bytes"] = s.peak_rss
    state = root / "project/state.json"
    results.update(snapshot_bytes=state.stat().st_size, snapshot_sha256=digest(state))
    record(root / "authority-result.json", results)
    print({k:v for k,v in results.items() if not isinstance(v,list)}, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("--resume", action="store_true")
    args = parser.parse_args()
    if args.resume:
        finish(args.tom.resolve(), args.root.resolve(), json.loads((args.root / "authority-first.json").read_text()))
    else:
        run(args.tom.resolve(), args.root.resolve(), args.reference.resolve())
