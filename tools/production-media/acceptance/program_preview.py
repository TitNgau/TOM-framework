"""Verify that rendered preview consumes the saved Visual and Audio plan."""
import argparse
import hashlib
from pathlib import Path
import subprocess
import time

from common import Server, await_ready, bind, commit, record, revision, setup
from exports import layer, rect
from extended import png


def run(binary, root):
    fixtures = root.with_name(root.name + "-fixtures")
    fixtures.mkdir()
    source = fixtures/"picture.mp4"
    graphic = fixtures/"mark.png"
    wave = fixtures/"sound.wav"
    picture_argv = ["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                    "testsrc2=size=640x360:rate=30:duration=5","-c:v","libx264","-threads","2","-g","60",
                    "-pix_fmt","yuv420p","-colorspace","bt709",str(source)]
    audio_argv = ["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                  "aevalsrc=0.2*sin(2*PI*341*t)|0.1*sin(2*PI*571*t):s=48000:d=5","-c:a","pcm_s16le",str(wave)]
    subprocess.run(picture_argv,check=True)
    subprocess.run(audio_argv,check=True)
    png(graphic,130,70,bytes([17,181,201,160]))
    setup(binary,root,{p.name:p for p in (source,graphic,wave)})
    frames = 90
    sdk=Server(binary,root)
    try:
        keys = [bind(sdk,p.name,channel=0 if p==wave else None)[0] for p in (source,graphic,wave)]
        layers = [layer(0,0,frames,rect(0,0,640,360),flip_x=True),
                  layer(1,0,frames,rect(50,70,160,90),opacity=.7,rotation_degrees=13)]
        program=dict(video=dict(width=640,height=360,rate=[30,1],frames=frames,layers=layers,
            audio=dict(input=2,source=[0,1],gain=.5),codec="ffv1",container="matroska",
            bitrate=2_000_000,hardware_decode=False))
        plan=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=program,inputs=keys))
        sdk.call("save")
    finally:
        sdk.close()

    sdk=Server(binary,root)
    try:
        name="same-plan"
        sdk.call("production_run_program",request=name,spec=dict(computation=plan["key"],file="saved.mkv",
            expected=revision(sdk),max_bytes=64*2**20))
        await_ready(sdk,name)
        commit(sdk,name)
        read_frames=["ffmpeg","-v","error","-i",str(root/"saved.mkv"),"-map","0:v:0",
                     "-pix_fmt","rgb24","-c:v","rawvideo","-threads:v","1","-f","rawvideo","-"]
        read_audio=["ffmpeg","-v","error","-i",str(root/"saved.mkv"),"-map","0:a:0","-f","f32le","-"]
        raw = subprocess.check_output(read_frames)
        sound = subprocess.check_output(read_audio)
        frame_size=640*360*3
        audio_size=1600*2*4
        assert (len(raw),len(sound))==(frames*frame_size,frames*audio_size),(len(raw),len(sound))

        sdk.call("production_preview_rendered",request=name,
                 spec=dict(computation=plan["key"],first_frame=0,end_frame=frames))
        def control(value):
            return sdk.call("production_preview_control",request=name,control=value)
        def take():
            deadline=time.monotonic()+6
            while time.monotonic()<deadline:
                result=sdk.call("production_preview_take",request=name,digest=True)
                if result:
                    return result
                time.sleep(.001)
            raise TimeoutError("rendered preview did not return a frame")

        rows=[]
        for ordinal in (0,30,44,88):
            control({"seek":ordinal})
            control("play")
            output=take()
            control("pause")
            assert output["ordinal"]==ordinal,output
            picture=hashlib.sha256(raw[ordinal*frame_size:(ordinal+1)*frame_size]).hexdigest()
            audio=hashlib.sha256(sound[ordinal*audio_size:(ordinal+1)*audio_size]).hexdigest()
            assert output["sha256"]==picture,(ordinal,output["sha256"],picture)
            assert output["audio"]==dict(first_sample=1600*ordinal,end_sample=1600*(ordinal+1),
                channels=2,rate=48000,sha256=audio),(ordinal,output["audio"],audio)
            rows.append(output)
        assert sdk.call("production_preview_close",request=name)["closed"]
        record(root/"preview-rendered.json",dict(source_commands=[picture_argv,audio_argv],
            plan=plan,verify_commands=[read_frames,read_audio],verifications=rows))
    finally:
        sdk.close()
    print("four independently decoded Visual and F32 Audio preview ranges match the saved export",flush=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve())
