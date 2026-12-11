"""Independently decode every displayed video frame and account for AAC padding."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess
import time

from common import record


def run(path, frames, rate, evidence):
    identity = path.stat()
    fingerprint = [identity.st_size,identity.st_mtime_ns,identity.st_ino,identity.st_dev]
    existing = evidence/"verification.json"
    if existing.is_file():
        prior=json.loads(existing.read_text())
        if (prior.get("fingerprint")==fingerprint and prior["probe"][-1]==str(path)
                and (prior["video_frames"],prior["video_fps"])==(frames,rate)):
            assert abs(prior["audio_overhang_samples"])<=1,prior
            return
        raise ValueError("verification directory belongs to another output")
    evidence.mkdir()
    streams_argv=["ffprobe","-v","error","-show_streams","-of","json",str(path)]
    streams=json.loads(subprocess.check_output(streams_argv))["streams"]
    picture=next(stream for stream in streams if stream["codec_type"]=="video")
    audio=next(stream for stream in streams if stream["codec_type"]=="audio")
    assert int(picture["nb_frames"])==frames and picture["avg_frame_rate"]==f"{rate}/1"
    assert picture["start_pts"]==0 and audio["start_pts"]==0
    audio_rate=int(audio["sample_rate"])
    effective=int(audio["duration_ts"])*Fraction(audio["time_base"])*audio_rate
    expected_samples=Fraction(frames*audio_rate,rate)
    overhang=effective-expected_samples
    argv=["ffmpeg","-hide_banner","-nostats","-nostdin","-loglevel","warning","-hwaccel","videotoolbox",
          "-progress","pipe:1","-stats_period","5","-i",str(path),"-map","0:v:0","-an","-fps_mode","passthrough",
          "-f","null","-"]
    begin=time.perf_counter()
    with (evidence/"video.progress").open("w") as progress,(evidence/"decode.log").open("w") as log:
        subprocess.run(argv,stdout=progress,stderr=log,check=True)
    measured=time.perf_counter()-begin
    asserted=[int(row[6:]) for row in (evidence/"video.progress").read_text().splitlines() if row.startswith("frame=")]
    assert asserted[-1]==frames,(asserted[-1],frames)
    raw=["ffmpeg","-v","error","-i",str(path),"-map","0:a:0","-c:a","pcm_f32le","-f","f32le","-"]
    proc=subprocess.Popen(raw,stdout=subprocess.PIPE)
    amount=0
    sha=hashlib.sha256()
    while block:=proc.stdout.read(1<<20):
        sha.update(block)
        amount+=len(block)
    assert proc.wait()==0 and amount%(audio["channels"]*4)==0
    pts=["ffprobe","-v","error","-select_streams","a:0","-show_packets",
         "-show_entries","packet=pts,duration:packet_side_data=skip_samples,discard_padding",
         "-of","compact=p=0",str(path)]
    packets=0
    first=None
    last=None
    with subprocess.Popen(pts,stdout=subprocess.PIPE,text=True) as read:
        for packet in read.stdout:
            if packet.strip():
                packets+=1
                if first is None:
                    first=packet.strip()
                last=packet.strip()
        assert read.wait()==0
    decoded=amount//(audio["channels"]*4)
    assert 0 <= decoded-effective < 1024,(decoded,effective,last)
    record(evidence/"verification.json", dict(video_frames=frames,video_fps=rate,decode_seconds=measured,
            fingerprint=fingerprint,audio_overhang_samples=float(overhang),
            probe=streams_argv,video_argv=argv,audio_argv=raw,packet_argv=pts,first_audio_packet=first,last_audio_packet=last,
            number_of_audio_packets=packets,audio_codec=audio["codec_name"],decoded_samples=decoded,
            effective_audio_samples=int(effective),expected_audio_time=str(expected_samples/audio_rate),
            pcm_tail_samples=int(decoded-effective),container_audio_samples=int(audio["duration_ts"]),
            audio_time_base=audio["time_base"],audio_sha256=sha.hexdigest()))
    assert abs(overhang)<=1,(effective,expected_samples,audio)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("media",type=Path)
    cli.add_argument("frames",type=int)
    cli.add_argument("rate",type=int)
    cli.add_argument("evidence",type=Path)
    args=cli.parse_args()
    run(args.media.resolve(),args.frames,args.rate,args.evidence.resolve())
