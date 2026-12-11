"""Verify that reserved MP4 index space preserves the encoded media packets."""
import argparse
import json
from pathlib import Path
import subprocess

from common import Server, await_ready, bind, commit, record, revision, setup
from wordcut import program


def packet_digests(path):
    argv=["ffprobe","-v","error","-show_packets","-show_data_hash","sha256",
          "-show_entries","packet=stream_index,pts,dts,duration,data_hash","-of","json",str(path)]
    return argv,json.loads(subprocess.check_output(argv))["packets"]


def boxes(path):
    result=[]
    with path.open("rb") as handle:
        end=path.stat().st_size
        while handle.tell() < end:
            size=int.from_bytes(handle.read(4),"big")
            kind=handle.read(4).decode("ascii")
            if size==1:
                size=int.from_bytes(handle.read(8),"big")
                assert size>=16
                handle.seek(size-16,1)
            else:
                assert size>=8
                handle.seek(size-8,1)
            result.append(dict(type=kind,bytes=size))
    return result


def run(tom, source, root):
    import os
    setup(tom,root,{"picture.mp4":source})
    script=root/"encoder"
    log=root/"encoder-argv.json"
    script.write_text("#!/usr/bin/env python3\nimport json, os, sys\n"
                      f"with open({str(log)!r}, 'w') as f: json.dump(sys.argv[1:], f)\n"
                      "os.execvp('ffmpeg', ['ffmpeg',*sys.argv[1:]])\n")
    script.chmod(0o700)
    os.environ["TOM_PRODUCTION_FFMPEG"]=str(script)
    sdk=Server(tom,root)
    try:
        video=bind(sdk,"picture.mp4")[0]
        audio=bind(sdk,"sound","picture.mp4",stream=1,channel=0)[0]
        plan=program("video")
        plan["video"]["frames"]=90
        plan["video"]["layers"][0]["end_frame"]=90
        sdk.call("production_export",request="front",spec=dict(program=plan,inputs=[video,audio],
                 expected=revision(sdk),file="front.mp4",max_bytes=500*2**20))
        await_ready(sdk,"front")
        commit(sdk,"front")
    finally:
        sdk.close()
    opts=json.loads(log.read_text())
    ix=opts.index("-moov_size")
    assert int(opts[ix+1])>0
    direct=opts[:]
    direct[ix:ix+2]=["-movflags","+faststart"]
    protocol=direct.index("-protocol_whitelist")
    direct[protocol+1]="file"
    fd=direct.index("-fd")
    assert direct[fd+2:fd+4]==["-i","fd:"]
    direct[fd:fd+4]=["-i",str(root/"resources/picture.mp4")]
    direct[-1]=str(root/"reference.mp4")
    argv=["ffmpeg",*direct]
    subprocess.run(argv,check=True,stdout=subprocess.DEVNULL)
    front,reference=root/"front.mp4",root/"reference.mp4"
    a, ours=packet_digests(front)
    b, theirs=packet_digests(reference)
    assert ours==theirs and len([row for row in ours if row["stream_index"]==0])==90
    layout=boxes(front)
    names=[part["type"] for part in layout]
    assert names.index("moov")<names.index("mdat")
    record(root/"fast-start.json",dict(encoded_argv=opts,reference_argv=argv,packet_probe=[a,b],
           packets=ours,index_layout=layout,normal_layout=boxes(reference),
           bytes=front.stat().st_size,reference_bytes=reference.stat().st_size))
    print("exact encoded video and audio packets, moov precedes mdat",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","source","evidence"):
        parser.add_argument(name,type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.source.resolve(),args.evidence.resolve())
