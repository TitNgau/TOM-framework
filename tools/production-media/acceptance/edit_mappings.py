"""Replace 100,000 mappings through paged input and a single public commit."""
import argparse
import json
from pathlib import Path
import subprocess
import time

from common import Server, p95, record, revision


def project(sdk, key):
    cursor, count, timings = None, 0, []
    while True:
        begin = time.perf_counter()
        page = sdk.call("relation_project_page", role="observer", precision="Segment",
                        object=key, range={"TextScalars":{"start":0,"end":1_000_000}},
                        cursor=cursor)
        timings.append((time.perf_counter() - begin) * 1000)
        count += len(page["segments"])
        cursor = page["next"]
        if cursor is None:
            return count, timings


def run(binary, source, root):
    root.mkdir(mode=0o700)
    (root/"resources").mkdir()
    subprocess.run([binary,"fork",source/"project",root/"project"],check=True,stdout=subprocess.DEVNULL)
    sdk = Server(binary,root)
    try:
        name = "replace-mappings"
        entry = sdk.call("relation_get", id="map-000000", role="observer")
        key = entry["ContentMap"]["source"]["object"]
        expected = revision(sdk)
        sdk.call("production_edit_open", request=name, expected=expected)
        cursor, count, timings, staged = None, 0, [], {}
        samples = {}
        while True:
            page = sdk.call("relation_mappings", role="observer", object=key, cursor=cursor, limit=512)
            edits = []
            for id, reverse, fact in page["entries"]:
                assert not reverse
                selected = fact["target"]["range"]["AudioSamples"]
                selected["start"] += 1
                selected["end"] += 1
                edited = {"ContentMap":fact}
                edits.extend([{"RemoveRelation":{"id":id}},{"PutFact":{"id":id,"fact":edited}}])
                count += 1
                if id in {"map-000000","map-050000","map-099999"}:
                    samples[id] = edited
            begin = time.perf_counter()
            staged = sdk.call("production_edit_page", request=name, edits=edits)
            timings.append((time.perf_counter() - begin) * 1000)
            cursor = page["next"]
            if cursor is None:
                break
        assert count == 100_000 and staged["edits"] == 200_000, (count,staged)
        assert revision(sdk)==expected and sdk.call("relation_get",id="map-000000",role="observer")==entry
        begin = time.perf_counter()
        applied = sdk.call("production_edit_apply", request=name, expected=expected)
        elapsed = time.perf_counter() - begin
        assert applied["revision"] == revision(sdk), applied
        assert int(applied["revision"].rsplit(":",1)[-1]) == int(expected.rsplit(":",1)[-1]) + 1
        sdk.call("save")
    finally:
        sdk.close()
    sdk = Server(binary,root)
    try:
        for id, fact in samples.items():
            assert sdk.call("relation_get",id=id,role="observer")==fact
        covered, projected = project(sdk,key)
        assert covered == count
        conflict_base = revision(sdk)
        sdk.call("production_edit_open", request="obsolete", expected=conflict_base)
        sdk.call("production_edit_page", request="obsolete", edits=[{"RemoveRelation":{"id":"map-000000"}}])
        sdk.call("edit", expected=conflict_base, edits=[{"CreateDomain":{"id":"other-actor","domain":"Timeline"}}])
        try:
            sdk.call("production_edit_apply", request="obsolete", expected=conflict_base)
        except RuntimeError as failure:
            assert failure.args[0]["code"]=="conflict", failure
        else:
            raise AssertionError("obsolete pages were applied")
        assert sdk.call("production_edit_discard",request="obsolete")["discarded"]
        assert sdk.call("relation_get",id="map-000000",role="observer")==samples["map-000000"]
    finally:
        sdk.close()
    record(root/"mapping-edit.json",dict(rows=count,staged=staged,revision=applied["revision"],
        apply_seconds=elapsed,page_ms=timings,page_p95_ms=p95(timings),projected=covered,
        projection_ms=projected,persisted_samples=samples,stale_pages_rejected=True))
    print(json.dumps({"rows":count,"seconds":elapsed,"paging_p95_ms":p95(timings)}),flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("project",type=Path)
    parser.add_argument("evidence",type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.project.resolve(),args.evidence.resolve())
