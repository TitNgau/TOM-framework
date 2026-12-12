"""Export the saved heavy project through the public timeline adapter."""
import argparse
from fractions import Fraction
import json
from pathlib import Path
import subprocess
import sys

from common import ROOT, Server, bind, digest, record, revision, setup
from authority import DOMAINS, SECONDS, placement, position, source_range
from exports import rect
from extended import png

sys.path.insert(0, str(ROOT / "adapters/ffmpeg"))
from timeline import RenderCancelled, Settings, Timeline, render, save_configuration, reopen_configuration


def configuration(smoke, height=2160):
    bitrate = {1080:8_000_000,1440:16_000_000,2160:30_000_000}[height]
    return Settings(width=height*16//9,height=height,frame_rate=Fraction(30),sample_rate=48_000,
                    frames=8*30 if smoke else SECONDS*30, window_frames=4*30 if smoke else 60*30,
                    video_bitrate=bitrate,audio_bitrate=256_000,max_output_bytes=32*2**30)


def fixture(binary, root, fixtures):
    sources = root.with_name(root.name+"-fixtures")
    sources.mkdir(mode=0o700)
    a = sources/"tone.wav"
    subprocess.run(["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                    "sine=frequency=421:sample_rate=48000:duration=10","-c:a","pcm_s16le",a],check=True)
    b = sources/"alpha.png"
    png(b,80,60,bytes([220,40,140,128]))
    setup(binary,root,{"picture.mp4":fixtures,"tone.wav":a,"image.png":b})
    s = Server(binary,root)
    try:
        image = bind(s,"image.png")[0]
        sound = bind(s,"tone.wav",channel=0)[0]
        picture = bind(s,"picture.mp4")[0]
        use = lambda id, spec: {"CreatePlacement":{"id":id,"spec":spec}}
        actions = [{"CreateDomain":{"id":d,"domain":"Timeline"}} for d in DOMAINS[:1]+DOMAINS[32:34]]
        actions.extend([
            use("source-bed",placement(DOMAINS[32],picture,position(0,8),{"VisualTime":position(0,8)["Time"]})),
            use("still",placement(DOMAINS[33],image,position(2,6),None)),
            use("voice1",placement(DOMAINS[0],sound,position(0,4),source_range(0,4))),
            use("voice2",placement(DOMAINS[0],sound,position(4,8),source_range(4,8))),
        ])
        s.call("edit",expected=revision(s),edits=actions)
        s.call("save")
    finally:
        s.close()


def verify(path, expected, evidence):
    args = ["ffprobe","-v","error","-select_streams","v:0","-show_packets","-show_entries",
            "packet=pts,dts,duration","-of","csv=p=0",str(path)]
    child = subprocess.Popen(args,stdout=subprocess.PIPE,text=True)
    seen=0
    try:
        with (evidence/"picture-grid.csv").open("w") as out:
            for line in child.stdout:
                if not line.strip():
                    continue
                fields=list(map(int,line.strip().split(",")[:3]))
                assert fields == [seen*3000,seen*3000,3000], (seen,fields)
                seen+=1
                out.write(line)
        assert child.wait()==0 and seen==expected,seen
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
    count_cmd=["ffmpeg","-v","error","-i",str(path),"-map","0:a:0","-f","f32le","-c:a","pcm_f32le","-"]
    child=subprocess.Popen(count_cmd,stdout=subprocess.PIPE)
    sample_bytes=0
    import hashlib
    sha=hashlib.sha256()
    while block:=child.stdout.read(1024*1024):
        sample_bytes+=len(block)
        sha.update(block)
    assert child.wait()==0 and abs(sample_bytes//8-expected*1600)<=1024,(sample_bytes,expected)
    record(evidence/"mixed-validation.json",dict(picture_argv=args,video_frames=seen,audio_argv=count_cmd,
                                                 audio_samples_per_channel=sample_bytes//8,
                                                 audio_sha256=sha.hexdigest(),sha256=digest(path)))


def run(binary, root, test_input, cancel_test, file="mixed.mp4", evidence=None, height=2160):
    smoke=test_input is not None
    if smoke:
        fixture(binary, root, test_input)
    if evidence is None:
        evidence = root
    else:
        evidence.mkdir(mode=0o700)
    config = configuration(smoke,height)
    audio = {domain:round(.15+.01*(index%7),2) for index,domain in enumerate(DOMAINS[:1 if smoke else 32])}
    picture = {DOMAINS[32]:dict(target=rect(0,0,config.width,config.height),sampling="lanczos",flip_x=True)}
    for n, domain in enumerate(DOMAINS[33:34 if smoke else 40]):
        picture[domain] = dict(target=rect((96+n*180)*height//2160,(72+n*25)*height//2160,384*height//2160,216*height//2160),sampling="lanczos")
    sdk = Server(binary,root)
    try:
        computation = save_configuration(sdk.call,config,audio,picture)
        record(evidence/"mixed-configuration.json",sdk.call("computation_get",key=computation))
        sdk.call("save")
    finally:
        sdk.close()
    sdk = Server(binary,root)
    try:
        config, audio, picture = reopen_configuration(sdk.call,computation)
        auth = Timeline(sdk.call,revision(sdk))
        def stopped():
            if not cancel_test:
                return False
            try:
                current=sdk.call("production_progress",request="timeline-window-0",role="observer")
            except RuntimeError:
                return False
            return current["frames"]>=3
        try:
            output = render(auth,root,file,config,audio,picture,evidence/"mixed-windows.jsonl",
                            request="timeline" if cancel_test else None,cancelled=stopped)
        except RenderCancelled:
            assert cancel_test and not (root/file).exists() and not list(root.glob(".tom-stream-*"))
            state=sdk.call("production_task",request="timeline-window-0",role="observer")
            assert state["state"]=="cancelled",state
            record(evidence/"mixed-cancelled.json",state)
            return
        assert not cancel_test
        record(evidence/"mixed-output.json",output)
    finally:
        sdk.close()
    verify(root/file,config.frames,evidence)
    if not smoke:
        from mixed_spotcheck import run as check_content
        check_content(binary,root,root/file,evidence)
    print(json.dumps({key:output[key] for key in ("seconds","windows","output_bytes","control_p95_ms")}),flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("root",type=Path)
    parser.add_argument("--smoke-source",type=Path)
    parser.add_argument("--cancel-smoke",action="store_true")
    parser.add_argument("--file",default="mixed.mp4")
    parser.add_argument("--evidence",type=Path)
    parser.add_argument("--height",type=int,choices=(1080,1440,2160),default=2160)
    args=parser.parse_args()
    if args.cancel_smoke and not args.smoke_source:
        parser.error("--cancel-smoke requires --smoke-source")
    run(args.tom.resolve(),args.root.resolve(),args.smoke_source.resolve() if args.smoke_source else None,
        args.cancel_smoke,args.file,args.evidence.resolve() if args.evidence else None,args.height)
