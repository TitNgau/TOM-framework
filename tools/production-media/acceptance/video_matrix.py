"""Compare eight picture-export workloads at fixed quality through public IPC."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess

from common import Server, bind, digest, record, revision, setup
from exports import GIB, layer, rect, verify_video
from paired_uhd import run_direct, run_tom


def inputs(references, root, duration, heights):
    root.mkdir(mode=0o700)
    final = {}
    recipes = {}
    for height, rate in ((h,r) for h in heights for r in (30,60)):
        source = references/f"reference-4k{rate}"/"media/original.mp4"
        name = f"{height}-{rate}.mp4"
        if height == 2160:
            final[name] = source
            continue
        prepared = root/name
        argv=["ffmpeg","-hide_banner","-v","error","-nostdin","-n","-hwaccel","videotoolbox",
              "-i",str(source),"-map","0:v:0","-map","0:a:0","-t",str(duration),
              "-vf",f"scale={height*16//9}:{height}:flags=lanczos","-c:v","h264_videotoolbox","-allow_sw","0","-profile:v","high",
              "-b:v",str(BITRATES[height][rate]),"-pix_fmt","yuv420p",
              "-color_range","tv","-color_primaries","bt709","-color_trc","bt709","-colorspace","bt709",
              "-bf","0","-g",str(rate*2),"-c:a","copy",str(prepared)]
        subprocess.run(argv,check=True)
        recipes[prepared.name]=argv
        final[prepared.name]=prepared
    final["overlay.mp4"]=references/"reference-4k60/media/overlay.mp4"
    record(root/"fixture-commands.json",recipes)
    record(root/"fixture-digests.json",{name:dict(path=str(path),sha256=digest(path)) for name,path in final.items()})
    return final


BITRATES = {1080:{30:8_000_000,60:12_000_000},
            1440:{30:16_000_000,60:24_000_000},
            2160:{30:30_000_000,60:45_000_000}}


def plans(root, duration, rate, height, dual):
    size = (height*16//9,height)
    frames = duration*rate
    bitrate = BITRATES[height][rate]
    seek = root/"resources"/f"{height}-{rate}.mp4"
    mark = root/"resources"/"overlay.mp4"
    layers = [layer(0,0,frames,rect(0,0,*size),flip_x=True)]
    argv=["ffmpeg","-hide_banner","-loglevel","warning","-nostats","-nostdin","-n",
          "-stats_period","0.25","-progress","pipe:1","-filter_threads","4","-filter_complex_threads","4"]
    acceleration=[] if height == 1080 else ["-hwaccel","videotoolbox"]
    argv.extend([*acceleration,"-i",str(seek)])
    if dual:
        w,h,x,y=(size[0]//4,height//4,size[0]//40,height//30)
        layers.append(layer(1,0,frames,rect(x,y,w,h)))
        argv.extend([*(acceleration if height != 1440 else []),"-i",str(mark)])
        shape=[]
        if height != 2160:
            shape.append(f"scale={w}:{h}:flags=lanczos")
        if rate==30:
            shape.append("fps=30/1:round=up:eof_action=pass")
        foreground="[1:v]"
        overlay=""
        if shape:
            overlay=f"[1:v]{','.join(shape)}[mark];"
            foreground="[mark]"
        graph=f"[0:v]hflip[primary];{overlay}[primary]{foreground}overlay=x={x}:y={y}:shortest=1[visual]"
    else:
        graph="[0:v]hflip[visual]"
    soundtrack=f"atrim=end_sample={duration*48000},asetpts=PTS-STARTPTS,volume=0.8"
    argv.extend(["-filter_complex",graph,"-map","[visual]","-map","0:a:0","-af",soundtrack,
                 "-c:a","aac","-b:a","256000","-t",str(duration),"-c:v","h264_videotoolbox",
                 "-allow_sw","0","-profile:v","high","-pix_fmt","yuv420p","-b:v",str(bitrate),
                 "-color_range","tv","-color_primaries","bt709","-color_trc","bt709","-colorspace","bt709",
                 "-bf","0","-g",str(rate*2),"-video_track_timescale","90000","-f","mp4"])
    plan=dict(video=dict(width=size[0],height=size[1],rate=[rate,1],frames=frames,layers=layers,
              audio=dict(input=len(layers),source=[0,1],gain=.8),codec="h264_videotoolbox",
              container="mp4",bitrate=bitrate,hardware_decode=None if height == 1440 else bool(acceleration)))
    return seek.name, plan, argv


def run(binary, references, root, duration, count, heights=(1080,2160)):
    fixtures = inputs(references,root.with_name(root.name+"-fixtures"),duration,heights)
    setup(binary,root,fixtures)
    sdk=Server(binary,root)
    keys={}
    try:
        for path in fixtures:
            picture = bind(sdk,path)[0]
            sound = None if path=="overlay.mp4" else bind(sdk,"audio-"+path,path,channel=0,stream=1)[0]
            keys[path]=(picture,sound)
        records={}
        for height in heights:
            for rate in (30,60):
                for dual in (False,True):
                    tag=f'{height}p{rate}-{2 if dual else 1}'
                    name, plan, argv=plans(root,duration,rate,height,dual)
                    picture,sound=keys[name]
                    refs=[picture,*([keys["overlay.mp4"][0]] if dual else []),sound]
                    spec=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=plan,inputs=refs))
                    records[tag] = dict(plan=plan,computation=spec["key"],argv=argv)
        record(root/"matrix-plans.json",records)
        sdk.call("save")
    finally:
        sdk.close()
    sdk=Server(binary,root)
    try:
        summary={}
        for tag, item in records.items():
            video=item["plan"]["video"]
            width,height,frames=video["width"],video["height"],video["frames"]
            rate=video["rate"][0]
            measurements=[]
            for trial in range(count):
                name=f"matrix-{tag}-{trial}"
                target=root/name
                target.mkdir()
                ref, candidate=target/"reference.mp4",target/"candidate.mp4"
                request=dict(computation=item["computation"],expected=revision(sdk),
                             file=f"{name}/candidate.mp4",max_bytes=8*GIB)
                args=[*item["argv"],str(ref)]
                if trial % 2 == 0:
                    direct=run_direct(target,args)
                    elapsed, control=run_tom(sdk,target,request,name)
                else:
                    elapsed, control=run_tom(sdk,target,request,name)
                    direct=run_direct(target,args)
                timing=dict(seconds=elapsed,direct_seconds=direct,control_p95_ms=control,
                            throughput_ratio=direct/elapsed,actual_frames=frames)
                record(target/"timing.json",timing)
                verify_video(candidate,frames,rate,ref,width,height,exact_audio=True)
                measurements.append(timing)
                print(tag,trial,json.dumps(timing),flush=True)
            ours=statistics.median(row["seconds"] for row in measurements)
            theirs=statistics.median(row["direct_seconds"] for row in measurements)
            summary[tag]=dict(rounds=measurements,seconds=ours,direct_seconds=theirs,ratio=theirs/ours,
                              fps=frames/ours,realtime_ratio=duration/ours,nominal_duration_s=duration)
            record(root/"matrix-summary.json",summary)
    finally:
        sdk.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("reference",type=Path)
    parser.add_argument("root",type=Path)
    parser.add_argument("--duration",type=int,default=60)
    parser.add_argument("--rounds",type=int,default=3)
    parser.add_argument("--heights",type=int,nargs="+",choices=(1080,1440,2160),default=(1080,2160))
    opts=parser.parse_args()
    run(opts.tom.resolve(),opts.reference.resolve(),opts.root.resolve(),opts.duration,opts.rounds,opts.heights)
