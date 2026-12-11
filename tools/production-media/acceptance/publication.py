"""Exercise the public commit gate for independently encoded adapter output."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import sys

from common import ROOT, Server, await_ready, bind, record, revision, setup
sys.path.insert(0,str(ROOT/"adapters/ffmpeg"))
from timeline import staging_slot


def refused(operation, code):
    try:
        operation()
    except RuntimeError as error:
        assert code in str(error), str(error)
        return str(error)
    raise AssertionError(f"operation did not report {code}")


def run(tom, root, fixture):
    setup(tom,root,{"source.mp4":fixture})
    sdk = Server(tom,root)
    report = {}
    try:
        source = bind(sdk,"source.mp4")[0]
        sdk.call("save")
        owner = revision(sdk).split(":",1)[0]
        stage_name = lambda stage: stage.relative_to(root).as_posix()
        for case in ("stale","correct"):
            with staging_slot(root,owner) as stage:
                argv = ["ffmpeg","-v","error","-nostdin","-n","-i",str(root/"resources/source.mp4"),
                        "-map","0:v:0","-t","1","-c:v","copy","-f","mp4",str(stage)]
                subprocess.run(argv,check=True)
                inode = stage.stat().st_ino
                spec = dict(expected=revision(sdk),inputs=[source],
                            temporary=stage_name(stage),file=f"{case}.mp4",max_bytes=32*2**20)
                name = f"adopt-{case}"
                result = dict(argv=argv,spec=spec,source_inode=inode)
                if case == "stale":
                    bad = dict(spec,temporary="resources/source.mp4")
                    result["unowned_refusal"] = refused(lambda: sdk.call(
                        "production_adopt_output",request="unowned",spec=bad), "prepared output path")
                    assert (root/"resources/source.mp4").is_file()
                sdk.call("production_adopt_output",request=name,spec=spec)
                await_ready(sdk,name)
                if case == "stale":
                    sdk.call("edit",expected=revision(sdk),edits=[
                        {"CreateDomain":{"id":"changed-before-publish","domain":"Timeline"}}])
                    result["commit_refusal"] = refused(lambda: sdk.call(
                        "production_commit",request=name,expected=revision(sdk)), "conflict")
                    assert not (root/spec["file"]).exists()
                    assert sdk.call("production_cancel",request=name)["state"] == "cancelled"
                else:
                    receipt = sdk.call("production_commit",request=name,expected=spec["expected"])
                    assert receipt["state"] == "committed"
                    assert sdk.call("production_commit",request=name,expected=spec["expected"]) == receipt
                    output = root/spec["file"]
                    assert output.stat().st_ino == inode
                    with output.open("rb") as file:
                        result["sha256"] = hashlib.file_digest(file,"sha256").hexdigest()
                report[case] = result
        sdk.call("save")
    finally:
        sdk.close()

    # Leave a real encoded file in a project-owned stage as a terminated adapter would.
    with staging_slot(root,owner) as temporary:
        argv = report["correct"]["argv"][:-1] + [str(temporary)]
        subprocess.run(argv,check=True)
        sdk = Server(tom,root)
        try:
            # Opening the authority recovers unused stage paths before the first request.
            assert not temporary.exists()
            spec = report["correct"]["spec"]
            status = sdk.call("production_adopt_output",request="adopt-correct",spec=spec)
            assert status["state"] == "committed"
            assert sdk.call("production_commit",request="adopt-correct",expected=spec["expected"]) == status
            report["recovery"] = dict(removed_argv=argv,retained_receipt=status,orphan_removed=True)
        finally:
            sdk.close()
    assert not list(root.glob(".tom-stream-*"))
    record(root/"publication.json",report)
    print("stale prepared output rejected, valid output adopted without copying, recovery verified",flush=True)


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("tom","output","fixture"):
        cli.add_argument(field,type=Path)
    opts = cli.parse_args()
    run(opts.tom.resolve(),opts.output.resolve(),opts.fixture.resolve())
