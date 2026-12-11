"""Build a saved proxy for a registered original through the normal runtime."""
import argparse
from pathlib import Path
import sys

from common import ROOT, Server, bind, independent_rgb, p95, record, setup
sys.path.insert(0,str(ROOT/"adapters/ffmpeg"))
from proxy import generate, reopen


def run(tom, root, source):
    setup(tom,root,{"original.mp4":source})
    sdk=Server(tom,root)
    try:
        original,elapsed,_=bind(sdk,"original.mp4")
        result=generate(sdk.call,"derive",original,"resources/proxy.mp4","proxy.mp4",
                        width=1280,height=720,bitrate=4_000_000,max_bytes=8*2**30)
        sdk.call("save")
    finally:
        sdk.close()
    sdk=Server(tom,root)
    try:
        selection=reopen(sdk.call,result["association"])
        assert selection==result["representation"]
        key=selection["proxy"]
        signal=sdk.call("production_original",key=key)["signal"]["visual"]
        checked=[]
        for n in (0,10,signal["frames"]//2,signal["frames"]-1):
            reply=sdk.call("production_frame",key=key,frame=str(n))
            expected=independent_rgb(root/"resources/proxy.mp4",n,720,1280,30)
            assert reply["sha256"]==expected,reply
            checked.append(reply)
        result.update(original_bind_seconds=elapsed,control_p95_ms=p95(result["control_history_ms"]),
                      shape=signal,checked=checked)
        record(root/"proxy-generation.json",result)
    finally:
        sdk.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","root","source"):
        parser.add_argument(name,type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.source.resolve())
