"""Check the completed mixed export and its durable public publication receipt."""
import argparse
import json
from pathlib import Path

from common import Server, record, revision


def run(tom, root, evidence):
    output=json.loads((evidence/"mixed-output.json").read_text())
    validation=json.loads((evidence/"mixed-validation.json").read_text())
    records=[json.loads(row) for row in (evidence/"mixed-windows.jsonl").read_text().splitlines()]
    offset=0
    for row in records:
        assert row["start"]==offset and row["start"]<row["end"]
        assert row["plan"]["frames"]==row["end"]-offset and row["attempts"] in (1,2)
        offset=row["end"]
    assert len(records)==output["windows"] and offset==validation["video_frames"]
    assert validation["audio_samples_per_channel"]==offset*1600
    request=output["publication"]["request"]
    spec=output["publication"]["spec"]
    assert spec["expected"]==output["owner_revision"]
    file=root/spec["file"]
    assert not list(root.glob(".tom-stream-*"))
    stamp=json.loads((root/"project/production-receipts"/f"{request}.json").read_text())
    stat=file.stat()
    source=stamp["source"]
    assert stamp["destination"]==spec["file"]
    assert (stat.st_dev,stat.st_ino,stat.st_size,stat.st_mtime_ns)==(
        source["device"],source["inode"],source["bytes"],source["modified"][0]*10**9+source["modified"][1])
    sdk=Server(tom,root)
    try:
        before=revision(sdk)
        assert before.split(":")[0]==spec["expected"].split(":")[0]
        assert before.rsplit(":",1)[-1]==spec["expected"].rsplit(":",1)[-1]
        status=sdk.call("production_adopt_output",request=request,spec=spec)
        assert status["state"]=="committed"
        assert sdk.call("production_commit",request=request,expected=spec["expected"])==status
        assert revision(sdk)==before and file.stat()==stat
    finally:
        sdk.close()
    record(evidence/"durable-publication.json",dict(revision=before,encoded_revision=spec["expected"],
           request=request,receipt=stamp,result=status,pinned_inputs=len(spec["inputs"]),
           video_frames=offset,audio_samples_per_channel=offset*1600,no_staged_files=True))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","project","evidence"):
        cli.add_argument(name,type=Path)
    args=cli.parse_args()
    run(args.tom.resolve(),args.project.resolve(),args.evidence.resolve())
