"""Verify that rendered preview consumes the saved Visual and Audio plan."""
import argparse
from fractions import Fraction
import hashlib
from pathlib import Path
import subprocess
import time

from common import Server, await_ready, bind, commit, record, revision, setup
from exports import layer, rect
from extended import png


def take_at(sdk, name, ordinal):
    def control(value):
        return sdk.call("production_preview_control",request=name,control=value)
    control({"seek":ordinal})
    control("play")
    deadline=time.monotonic()+6
    while time.monotonic()<deadline:
        result=sdk.call("production_preview_take",request=name,digest=True)
        if result:
            control("pause")
            assert result["ordinal"]==ordinal,result
            return result
        time.sleep(.001)
    raise TimeoutError("rendered preview did not return a frame")


def compare(sdk, name, frame_hashes, audio, first, end):
    frames=end-first
    assert (len(frame_hashes),len(audio))==(frames,frames*1600*2*4),(len(frame_hashes),len(audio))
    rows=[]
    audio_size=1600*2*4
    for ordinal in (first,30,44,end-2):
        output=take_at(sdk,name,ordinal)
        n=ordinal-first
        picture=frame_hashes[n]
        sound=hashlib.sha256(audio[n*audio_size:(n+1)*audio_size]).hexdigest()
        assert output["sha256"]==picture,(ordinal,output["sha256"],picture)
        assert output["audio"]==dict(first_sample=1600*ordinal,end_sample=1600*(ordinal+1),
            channels=2,rate=48000,sha256=sound),(ordinal,output["audio"],sound)
        rows.append(output)
    return rows


def export(sdk, name, plan, file):
    sdk.call("production_run_program",request=name,spec=dict(computation=plan["key"],file=file,
        expected=revision(sdk),max_bytes=768*2**20))
    await_ready(sdk,name)
    commit(sdk,name)


def decoded_frames(argv):
    lines = subprocess.check_output(argv,text=True).splitlines()
    return [row.rsplit(",",1)[1].strip() for row in lines if row and not row.startswith("#")]


def run(binary, root, multi, compressed, height=360, daily=False):
    width=height*16//9
    fixtures = root.with_name(root.name + "-fixtures")
    fixtures.mkdir()
    source = fixtures/"picture.mp4"
    graphic = fixtures/"mark.png"
    wave = fixtures/("sound.m4a" if compressed else "sound.wav")
    picture_argv = ["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                    f"testsrc2=size={width}x{height}:rate=30:duration=5","-c:v","libx264","-threads","2","-g","60",
                    "-pix_fmt","yuv420p","-colorspace","bt709",str(source)]
    codec=["-c:a","aac","-b:a","256k"] if compressed else ["-c:a","pcm_s16le"]
    audio_argv = ["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                  "aevalsrc=0.2*sin(2*PI*341*t)|0.1*sin(2*PI*571*t):s=48000:d=5",*codec,str(wave)]
    subprocess.run(picture_argv,check=True)
    subprocess.run(audio_argv,check=True)
    png(graphic,130,70,bytes([17,181,201,160]))
    stem_commands=[]
    stems=[]
    if multi:
        for i in range(3):
            file=fixtures/f"stem-{i}.wav"
            argv=["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
                  f"sine=frequency={311+i*89}:sample_rate=48000:duration=4","-c:a","pcm_s16le",str(file)]
            subprocess.run(argv,check=True)
            stems.append(file)
            stem_commands.append(argv)
    setup(binary,root,{p.name:p for p in (source,graphic,wave,*stems)})
    frames = 90
    sdk=Server(binary,root)
    try:
        keys = [bind(sdk,p.name,channel=0 if p==wave else None)[0] for p in (source,graphic,wave)]
        layers = [layer(0,0,frames,rect(0,0,width,height),flip_x=True),
                  layer(1,0,frames,rect(50,70,160,90),opacity=.7,rotation_degrees=13)]
        program=dict(video=dict(width=width,height=height,rate=[30,1],frames=frames,layers=layers,
            audio=dict(input=2,source=[0,1],gain=.5),codec="ffv1",container="matroska",
            bitrate=2_000_000,hardware_decode=False))
        plan=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=program,inputs=keys))
        if multi:
            clips=[dict(input=i,sample=i*131,extent=140000,at=i*800,gain=.3+.05*i) for i in range(len(stems))]
            clips[0]["envelope"]=[dict(sample=0,value=1),dict(sample=24017,value=.4),dict(sample=138911,value=.82)]
            clips.append(dict(input=0,sample=60000,extent=32000,at=43000,gain=.3))
            bindings=[bind(sdk,path.name,channel=0)[0] for path in stems]
            mix=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=dict(audio=dict(
                rate=48000,frames=frames*1600,clips=clips,stereo=[1,.7])),inputs=bindings))
            update={"video":dict(program["video"],audio=None,layers=[layers[0],dict(layers[1],rotation_degrees=18)])}
            revised=sdk.call("production_save_program",expected=revision(sdk),spec=dict(
                program=update,inputs=keys[:2],previous=plan["key"]))
            assert revised["key"].split("@")[0]==plan["key"].split("@")[0] and revised["key"].endswith("@2")
        sdk.call("save")
    finally:
        sdk.close()

    sdk=Server(binary,root)
    try:
        name="same-plan"
        export(sdk,name,plan,"saved.mkv")
        read_frames=["ffmpeg","-v","error","-i",str(root/"saved.mkv"),"-map","0:v:0",
                     "-pix_fmt","rgb24","-c:v","rawvideo","-threads:v","1","-f","framehash","-hash","sha256","-"]
        read_audio=["ffmpeg","-v","error","-i",str(root/"saved.mkv"),"-map","0:a:0","-f","f32le","-"]
        raw = decoded_frames(read_frames)
        sound = subprocess.check_output(read_audio)
        sdk.call("production_preview_rendered",request=name,
                 spec=dict(computation=plan["key"],first_frame=0,end_frame=frames))
        rows=compare(sdk,name,raw,sound,0,frames)
        proof=dict(source_commands=[picture_argv,audio_argv,*stem_commands],plan=plan,
                   verify_commands=[read_frames,read_audio],verifications=rows)
        if multi:
            export(sdk,"revised",revised,"revised.mkv")
            export(sdk,"revised-audio",mix,"mix.wav")
            revised_picture=[str(root/"revised.mkv") if part==str(root/"saved.mkv") else part for part in read_frames]
            revised_sound=[str(root/"mix.wav") if part==str(root/"saved.mkv") else part for part in read_audio]
            raw=decoded_frames(revised_picture)
            sound=subprocess.check_output(revised_sound)
            refreshed=sdk.call("production_preview_refresh",request=name,
                     spec=dict(computation=revised["key"],mix=mix["key"],first_frame=0,end_frame=frames))
            assert refreshed["next_frame"]==89 and not refreshed["playing"],refreshed
            mixed=compare(sdk,name,raw,sound,0,frames)
            assert all(a["sha256"]!=b["sha256"] and a["audio"]["sha256"]!=b["audio"]["sha256"] for a,b in zip(rows,mixed))
            proof.update(revised=revised,mix=mix,mixed_verifications=mixed,refreshed_transport=refreshed,
                         mixed_verify_commands=[revised_picture,revised_sound],independent_audio_sources=len(stems))
        if daily:
            from authority import placement, position
            from common import p95
            sdk.call("edit",expected=revision(sdk),edits=[
                {"CreateDomain":{"id":"interactive","domain":"Timeline"}},
                {"CreatePlacement":{"id":"preview-edit","spec":placement(
                    "interactive",keys[0],position(0,1),{"VisualTime":position(0,1)["Time"]})}}])
            expected=revision(sdk)
            request="background-before-edit"
            sdk.call("production_run_program",request=request,spec=dict(computation=plan["key"],
                file="stale.mkv",expected=expected,max_bytes=768*2**20))
            edits=[]
            for offset in range(1,21):
                state=sdk.call("production_task",request=request,role="observer")["state"]
                if state!="running":
                    break
                began=time.monotonic()
                at=Fraction(offset,30)
                sdk.call("edit",expected=revision(sdk),edits=[
                    {"ChangePlacement":{"id":"preview-edit","spec":placement(
                        "interactive",keys[0],position(at,at+1),{"VisualTime":position(0,1)["Time"]})}}])
                edits.append((time.monotonic()-began)*1000)
            assert edits,"no edit overlapped running work"
            await_ready(sdk,request)
            try:
                commit(sdk,request)
            except RuntimeError as refused:
                assert not (root/"stale.mkv").exists()
                proof.update(background_edit_ms=edits,background_edit_p95_ms=p95(edits),rejection=str(refused))
            else:
                raise AssertionError("stale export published")
            sdk.call("production_cancel",request=request)
        assert sdk.call("production_preview_close",request=name)["closed"]
        record(root/"preview-rendered.json",proof)
    finally:
        sdk.close()
    print("four independently decoded Visual and F32 Audio preview ranges match the saved export",flush=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    cli.add_argument("--mix",action="store_true")
    cli.add_argument("--compressed",action="store_true")
    cli.add_argument("--height",type=int,choices=(360,1080,1440),default=360)
    cli.add_argument("--daily",action="store_true")
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.mix,args.compressed,args.height,args.daily)
