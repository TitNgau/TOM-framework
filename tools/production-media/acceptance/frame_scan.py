"""Compare a real contiguous frame scan and cancel another after it starts."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import time

from common import Server, bind, await_ready, record, setup
from exports import ps_tree


def run(binary, root, source):
    setup(binary,root,{"picture.mp4":source})
    sdk=Server(binary,root)
    try:
        key=bind(sdk,"picture.mp4")[0]
        args=["ffmpeg","-v","error","-i",str(root/"resources/picture.mp4"),"-map","0:v:0",
              "-vf","scale=in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24",
              "-c:v","rawvideo","-threads:v","1","-an","-frames:v","24","-f","rawvideo","-"]
        child=subprocess.Popen(args,stdout=subprocess.PIPE)
        with child.stdout as bytes:
            expected=hashlib.file_digest(bytes,"sha256").hexdigest()
        assert child.wait()==0
        sdk.call("production_frame_scan",request="contiguous",spec=dict(object=key,first=0,end=24))
        await_ready(sdk,"contiguous")
        receipt=sdk.call("production_frame_scan_result",request="contiguous",role="reader")
        assert receipt["sha256_rgb24"]==expected,receipt
        sdk.call("production_frame_scan",request="read-and-cancel",spec=dict(object=key,first=0,end=200))
        until=time.monotonic()+5
        while True:
            progress=sdk.call("production_progress",request="read-and-cancel",role="observer")
            if progress["frames"]>=3:
                break
            assert time.monotonic()<until,"worker did not deliver"
            time.sleep(.01)
        start=time.monotonic()
        live=ps_tree(sdk.process.pid)
        sdk.call("production_cancel",request="read-and-cancel")
        while True:
            terminal=sdk.call("production_task",request="read-and-cancel",role="observer")
            if terminal["state"]!="running":
                break
            assert time.monotonic()-start<1,"cancellation did not reach terminal"
            time.sleep(.005)
        elapsed=(time.monotonic()-start)*1000
        workers=ps_tree(sdk.process.pid)
        assert terminal["state"]=="cancelled" and len(workers)==1,(terminal,workers)
        record(root/"range-scan.json",dict(verify_argv=args,receipt=receipt,task=terminal,
            cancel_response_ms=elapsed,progress_before_cancel=progress,processes_before=live,processes_after=workers))
        print("24 source frames independently matched, cancel response ms",elapsed,flush=True)
    finally:
        sdk.close()


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    cli.add_argument("source",type=Path)
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.source.resolve())
