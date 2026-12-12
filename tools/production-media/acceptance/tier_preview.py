"""Prepare a native-resolution source and proxy, then exercise the public playback surface."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

from common import ROOT, Server, bind, independent_rgb, p95, record, setup
sys.path.insert(0,str(ROOT/"adapters/ffmpeg"))
from exports import ps_tree
from derivatives import DerivativeCache
from proxy import generate, reopen


def run(tom, player, reader, root, picture, sound, height, count):
    setup(tom,root,{"picture30.mp4":picture,"wave.wav":sound})
    sdk=Server(tom,root)
    try:
        original=bind(sdk,"picture30.mp4")[0]
        audio=bind(sdk,"wave.wav",channel=0)[0]
        saved=generate(sdk.call,"daily-proxy",original,"resources/proxy.mp4","proxy.mp4",
                       width=1280,height=720,bitrate=4_000_000,max_bytes=2**30)
        sdk.call("save")
    finally:
        sdk.close()
    sdk=Server(tom,root)
    try:
        choice=reopen(sdk.call,saved["association"])
        assert choice==saved["representation"]
        proxy=choice["proxy"]
        record(root/"indexed.json",{"picture30.mp4":original,"proxy.mp4":proxy})
        derivatives=DerivativeCache(sdk.call,root,cache_bytes=256*1024,tile_bytes=128*1024)
        raw={}
        for label,key,size in (("original",original,(height*16//9,height)),("proxy",proxy,(1280,720))):
            name=f"daily-{label}"
            sdk.call("production_preview_open",request=name,spec=dict(original=original,proxy=proxy,
                      representation=label,first_frame=0,end_frame=count))
            timings=[]
            for point in (0,31,77,250,133,5,450,11,699,42,12,899,17,44,600,3):
                begin=time.monotonic()
                sdk.call("production_preview_control",request=name,control={"seek":point})
                sdk.call("production_preview_control",request=name,control="play")
                frame=None
                while frame is None and time.monotonic()-begin<5:
                    frame=sdk.call("production_preview_take",request=name,digest=True)
                    if not frame:
                        time.sleep(.001)
                sdk.call("production_preview_control",request=name,control="pause")
                assert frame and frame["ordinal"]==point,frame
                timings.append((time.monotonic()-begin)*1000)
                assert sdk.call("production_preview_take",request=name) is None
                if point in (77,600):
                    assert frame["sha256"]==independent_rgb(root/"resources"/("proxy.mp4" if label=="proxy" else "picture30.mp4"),
                                                             point,size[1],size[0],30)
            assert sdk.call("production_preview_close",request=name)["closed"]
            raw[label]=dict(seek_ms=timings,seek_p95_ms=p95(timings))
        thumb=derivatives.thumbnail(original,31,240,135)
        wave=derivatives.waveform(audio,0,48000,1000)
        assert derivatives.thumbnail(original,31,240,135) is thumb
        assert derivatives.waveform(audio,0,48000,1000) is wave
        record(root/"daily.json",dict(sources=choice,playback_controls=raw,
               thumbnail_bytes=len(thumb.data),waveform_bytes=len(wave.data),derivative_cache_bytes=derivatives.bytes))
    finally:
        sdk.close()
    failures=[]
    for mode in ("proxy","original"):
        argv=[str(player),str(root),str(reader),str(root/mode),mode,"0",str(count)]
        resources=[]
        started=time.monotonic()
        with (root/f"{mode}.log").open("w") as log, subprocess.Popen(
            argv,stdout=log,stderr=subprocess.STDOUT
        ) as process:
            while process.poll() is None:
                resources.append(dict(seconds=time.monotonic()-started,tree=ps_tree(process.pid)))
                time.sleep(2)
            rc=process.returncode
        witnesses=[]
        frames=root/mode/"rendered-surfaces.jsonl"
        if frames.exists():
            source_file=root/"resources"/("proxy.mp4" if mode=="proxy" else "picture30.mp4")
            h=720 if mode=="proxy" else height
            for line in frames.read_text().splitlines():
                frame=json.loads(line)
                if frame["sha256"]:
                    assert frame["sha256"]==independent_rgb(source_file,frame["ordinal"],h,h*16//9,30)
                    witnesses.append(frame["ordinal"])
        record(root/f"{mode}-command.json",dict(argv=argv,exit_code=rc,resources=resources,
               independent_frames=witnesses,peak_tree_rss_bytes=max(
                   (sum(row["rss_bytes"] for row in sample["tree"]) for sample in resources),default=0)))
        if rc:
            failures.append(mode)
    assert not list(root.glob(".tom-stream-*")) and not list(root.glob(".tom-derivative-*"))
    if failures:
        raise RuntimeError(f"native playback missed its cadence on {failures}")


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","player","reader","root","picture","sound"):
        cli.add_argument(name,type=Path)
    cli.add_argument("--height",type=int,choices=(1080,1440),required=True)
    cli.add_argument("--frames",type=int,default=3600)
    args=cli.parse_args()
    run(*(getattr(args,k).resolve() for k in ("tom","player","reader","root","picture","sound")),args.height,args.frames)
