"""Exercise persisted cut, trim, and move before a native-resolution export."""
import argparse
from fractions import Fraction
from pathlib import Path
import subprocess
import time

from authority import placement, position, source_range
from common import Server, bind, record, revision, setup
from exports import rect, verify_video
from mixed_export import Settings, Timeline, render, save_configuration, reopen_configuration
from video_matrix import BITRATES


def run(tom, root, picture, sound, height, seconds):
    setup(tom, root, {"picture.mp4":picture, "sound.wav":sound})
    width = height*16//9
    settings = Settings(width,height,Fraction(30),48_000,seconds*30,60*30,
                        BITRATES[height][30],256_000,8*2**30)
    sdk=Server(tom,root)
    try:
        key, bind_time, _ = bind(sdk,"picture.mp4")
        audio = bind(sdk,"sound.wav",channel=0)[0]
        def video(start,end,src):
            return placement("picture",key,position(start,end),{"VisualTime":position(src,src+end-start)["Time"]})
        a=seconds//2
        sdk.call("edit",expected=revision(sdk),edits=[
            {"CreateDomain":{"id":domain,"domain":"Timeline"}} for domain in ("picture","sound")]+[
            {"CreatePlacement":{"id":"picture-left","spec":video(0,seconds,0)}},
            {"CreatePlacement":{"id":"sound-main","spec":placement(
                "sound",audio,position(0,seconds),source_range(0,seconds))}}])
        batches=[
            [{"ChangePlacement":{"id":"picture-left","spec":video(0,a,0)}},
             {"CreatePlacement":{"id":"picture-right","spec":video(a,seconds,a)}}],
            [{"ChangePlacement":{"id":"picture-right","spec":video(a,seconds,a+3)}}],
            [{"ChangePlacement":{"id":"picture-left","spec":video(seconds-a,seconds,0)}},
             {"ChangePlacement":{"id":"picture-right","spec":video(0,seconds-a,a+3)}}],
        ]
        timings=[]
        for label,changes in zip(("cut","trim-source","move"),batches):
            began=time.monotonic()
            sdk.call("edit",expected=revision(sdk),edits=changes)
            timings.append(dict(label=label,ms=(time.monotonic()-began)*1000,changes=changes))
        computation=save_configuration(sdk.call,settings,{"sound":.75},
                 {"picture":{"target":rect(0,0,width,height),"sampling":"lanczos"}})
        sdk.call("save")
    finally:
        sdk.close()
    sdk=Server(tom,root)
    try:
        config, audio_tracks, picture_tracks=reopen_configuration(sdk.call,computation)
        timeline=Timeline(sdk.call,revision(sdk))
        layers=timeline.picture(picture_tracks,Fraction(30))
        assert [(r.start,r.end,r.source) for r in layers] == [
            (0,(seconds-a)*30,(a+3)*30),((seconds-a)*30,seconds*30,0)]
        result=render(timeline,root,"edit.mp4",config,audio_tracks,picture_tracks,root/"windows.jsonl")
    finally:
        sdk.close()
    output=root/"edit.mp4"
    verify_video(output,seconds*30,30,None,width,height,exact_audio=True)
    # Independently decode both sides of the moved cut and compare luma to the intended source.
    samples=[]
    for dest,source in [(0,a+3),(seconds-a-1,seconds+2),(seconds-a,0),(seconds-1,a-1)]:
        def luma(path,at):
            argv=["ffmpeg","-v","error","-ss",str(at),"-i",str(path),"-frames:v","1",
                  "-map","0:v","-vf","extractplanes=y","-threads:v","1","-f","rawvideo","-"]
            return argv,subprocess.check_output(argv)
        ca,c=luma(output,dest)
        ra,r=luma(picture,source)
        assert len(c)==len(r)==width*height
        mse=sum((x-y)**2 for x,y in zip(c,r))/len(c)
        assert mse<=16,(dest,source,mse)
        samples.append(dict(destination=dest,source=source,mse=mse,argv=[ca,ra]))
    result.update(bind_seconds=bind_time,edit_transactions=timings,samples=samples,
                  published_revision=result["publication"]["spec"]["expected"])
    record(root/"tier-edit.json",result)
    print(height,seconds,result["seconds"],flush=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","root","picture","sound"):
        cli.add_argument(name,type=Path)
    cli.add_argument("--height",type=int,choices=BITRATES,required=True)
    cli.add_argument("--seconds",type=int,required=True)
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.picture.resolve(),args.sound.resolve(),args.height,args.seconds)
