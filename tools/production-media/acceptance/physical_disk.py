"""Exercise an actual filesystem ENOSPC on an isolated mounted test volume."""
import argparse
import os
from pathlib import Path
import subprocess

from common import Server, await_ready, bind, commit, record, revision, setup
from exports import GIB, layer, rect
from lifecycle import wait


def free(path):
    info=os.statvfs(path)
    return info.f_bavail*info.f_frsize


def run(binary, root, volume):
    assert volume.is_mount(), volume
    destination=volume/"tom-output"
    destination.mkdir()
    fixture=root.with_suffix(".mp4")
    argv=["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
          "testsrc2=size=640x360:rate=30:duration=6","-c:v","libx264","-threads","2","-g","60",str(fixture)]
    subprocess.run(argv,check=True)
    setup(binary,root,{"picture.mp4":fixture})
    sdk=Server(binary,root,outputs=destination)
    payload=destination/"touched-fixture"
    evidence={}
    try:
        key=bind(sdk,"picture.mp4")[0]
        plan=dict(video=dict(width=640,height=360,rate=[30,1],frames=180,layers=[
            layer(0,0,180,rect(0,0,640,360))],codec="ffv1",container="matroska",
            bitrate=8_000_000,hardware_decode=False,audio=None))
        evidence["initial_free_bytes"]=free(volume)
        assert evidence["initial_free_bytes"] < 128*2**20,evidence
        with payload.open("xb",buffering=0) as handle:
            filler=os.urandom(256*1024)
            while free(volume)>=2*2**20:
                handle.write(filler)
            os.fsync(handle.fileno())
        evidence["free_bytes_at_start"]=free(volume)
        spec=dict(expected=revision(sdk),file="result.mkv",max_bytes=GIB,inputs=[key],program=plan)
        sdk.call("production_export",request="full-volume",spec=spec)
        state,elapsed=wait(sdk,"full-volume",timeout=20)
        assert state["state"]=="failed",state
        assert list(destination.iterdir())==[payload],list(destination.iterdir())
        evidence.update(response=state,elapsed_ms=elapsed,free_bytes_after_failure=free(volume))
        payload.unlink()
        sdk.call("production_export",request="volume-released",spec=spec)
        await_ready(sdk,"volume-released",timeout=20)
        receipt=commit(sdk,"volume-released")
        info=(destination/"result.mkv").stat()
        assert info.st_size>evidence["free_bytes_at_start"]
        evidence.update(after_release=receipt,output_bytes=info.st_size,command=argv)
    finally:
        sdk.close()
    record(root/"disk-shortage.json",evidence)
    print(evidence,flush=True)


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","root","volume"):
        args.add_argument(name,type=Path)
    opts=args.parse_args()
    run(opts.tom.resolve(),opts.root.resolve(),opts.volume.resolve())
