"""Verify leading MP4 indexes, encoded slices, and decoded media."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

from common import Server, await_ready, bind, commit, record, revision, setup
from wordcut import program


def packet_digests(path):
    argv=["ffprobe","-v","error","-show_packets","-show_data_hash","sha256",
          "-show_entries","packet=stream_index,pts,dts,duration,data_hash,size,pos","-of","json",str(path)]
    return argv,json.loads(subprocess.check_output(argv))["packets"]


def h264_units(path, packet):
    with path.open("rb") as file:
        file.seek(int(packet["pos"]))
        data = file.read(int(packet["size"]))
    offset = 0
    units = []
    while offset < len(data):
        size = int.from_bytes(data[offset:offset+4],"big")
        unit = data[offset+4:offset+4+size]
        assert size > 0 and len(unit) == size
        offset += 4+size
        nal_type = unit[0] & 31
        unregistered = nal_type == 6 and len(unit) > 1 and unit[1] == 5
        units.append(dict(nal_type=nal_type,bytes=size,sha256=hashlib.sha256(unit).hexdigest(),
                          unregistered_user_data=unregistered))
    return units


def compare(front, reference, expected_frames):
    a, ours = packet_digests(front)
    b, theirs = packet_digests(reference)
    def grid(rows):
        return [[packet[field] for field in ("stream_index","pts","dts","duration")] for packet in rows]
    assert grid(ours) == grid(theirs)
    assert len([row for row in ours if row["stream_index"]==0]) == expected_frames
    encoder_metadata = []
    for ours_packet, their_packet in zip(ours,theirs):
        if ours_packet["data_hash"] == their_packet["data_hash"]:
            continue
        assert ours_packet["stream_index"] == 0, (ours_packet,their_packet)
        left = h264_units(front,ours_packet)
        right = h264_units(reference,their_packet)
        assert [entry for entry in left if not entry["unregistered_user_data"]] == [
            entry for entry in right if not entry["unregistered_user_data"]], (left,right)
        encoder_metadata.append(dict(pts=ours_packet["pts"],tom=left,reference=right))
    def decoded(path):
        argv = ["ffmpeg","-v","error","-i",str(path),"-pix_fmt","yuv420p","-map","0:v:0",
                "-an","-threads:v","1","-f","framemd5","pipe:1"]
        output = subprocess.check_output(argv).decode()
        assert sum(line and not line.startswith("#") for line in output.splitlines()) == expected_frames
        return dict(argv=argv,output=output)
    frames=[decoded(front),decoded(reference)]
    assert frames[0]["output"] == frames[1]["output"]
    return dict(packet_probe=[a,b],packets=ours,reference_packets=theirs,
                different_h264_user_data=encoder_metadata,frame_digests=frames)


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
    frames = 1_800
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
        plan["video"]["frames"]=frames
        plan["video"]["layers"][0]["end_frame"]=frames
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
    proof = compare(front,reference,frames)
    layout=boxes(front)
    names=[part["type"] for part in layout]
    assert names.index("moov")<names.index("mdat")
    record(root/"fast-start.json",dict(encoded_argv=opts,reference_argv=argv,
           index_layout=layout,normal_layout=boxes(reference),
           bytes=front.stat().st_size,reference_bytes=reference.stat().st_size,**proof))
    print("verified coded slices, audio and decoded frames, moov precedes mdat",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","source","evidence"):
        parser.add_argument(name,type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.source.resolve(),args.evidence.resolve())
