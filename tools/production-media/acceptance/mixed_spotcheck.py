"""Independently check edits, overlays and 32-channel source contributions."""
import argparse
from array import array
from fractions import Fraction
import hashlib
import json
import math
from pathlib import Path
import subprocess
import wave

from common import Server, record


def ratio(pair):
    return Fraction(*map(int,pair))


def mean_error(actual, expected):
    assert len(actual)==len(expected) and actual
    return sum((a-b)**2 for a,b in zip(actual,expected))/len(actual)


def picture(sdk, root, files, effects, settings, sec, *, artifact=None, origin=0):
    width,height=settings["width"],settings["height"]
    argv=["ffmpeg","-v","error","-nostdin","-filter_complex_threads","2"]
    stages=[]
    output=None
    inputs=0
    placed=[]
    for track, effect in effects.items():
        entries=sdk.call("placement_timeline_at",role="observer",domain=track,time=[sec,1])
        for item in entries:
            id, entry=placement_spec(item)
            spec=entry["spec"]
            source=root/"resources"/files[spec["object"]]
            if spec["source"]:
                selected=ratio(spec["source"]["VisualTime"][0])
                start=ratio(spec["position"]["Time"][0])
                argv+=["-ss",str(float(selected+sec-start))]
            argv+=["-i",str(source)]
            target=effect["target"]
            filters=[]
            if effect.get("flip_x"):
                filters.append("hflip")
            source_shape = sdk.call("production_original",role="observer",key=spec["object"])["signal"]["visual"]
            if (target["width"],target["height"]) != (source_shape["width"],source_shape["height"]):
                filters.append(f'scale={target["width"]}:{target["height"]}:flags=lanczos')
            layer=f"[{inputs}:v]"
            if filters:
                label=f"[l{inputs}]"
                stages.append(layer+",".join(filters)+label)
            else:
                label=layer
            if output is None:
                output=label
            else:
                combined=f"[u{inputs}]"
                stages.append(f'{output}{label}overlay=x={target["x"]}:y={target["y"]}:eof_action=repeat{combined}')
                output=combined
            placed.append(dict(instance=id,track=track,object=spec["object"]))
            inputs+=1
    assert inputs>1,(sec,placed)
    argv+=["-filter_complex",";".join(stages),"-map",output,"-frames:v","1","-an",
           "-pix_fmt","yuv420p","-c:v","rawvideo","-threads:v","1","-f","rawvideo","-"]
    expected=subprocess.check_output(argv)
    artifact = artifact or root/"mixed.mp4"
    compare=["ffmpeg","-v","error","-nostdin","-ss",str(sec-origin),"-i",str(artifact),"-map","0:v:0",
             "-frames:v","1","-an","-pix_fmt","yuv420p","-c:v","rawvideo","-threads:v","1","-f","rawvideo","-"]
    actual=subprocess.check_output(compare)
    assert len(actual)==width*height*3//2
    mse=mean_error(actual,expected)
    threshold=16.0
    assert mse<=threshold,(sec,mse,placed)
    return dict(seconds=sec,active_visual=placed,reference_argv=argv,decoded_argv=compare,mse=mse,
                psnr_db=20*math.log10(255/math.sqrt(mse)) if mse else None,
                output_sha256=hashlib.sha256(actual).hexdigest())


def placement_spec(entry):
    if isinstance(entry,list):
        return entry[0],entry[1]
    return entry["id"],entry


def audio(sdk, root, files, tracks, sec, raw, decoder):
    frames=9600
    left=[0.0]*frames
    used=[]
    for track,default in tracks.items():
        found=sdk.call("placement_timeline_at",role="observer",domain=track,time=[sec,1])
        assert len(found)==1,(track,found)
        id,entry=placement_spec(found[0])
        spec=entry["spec"]
        start,end=map(ratio,spec["position"]["Time"])
        assert Fraction(sec)+Fraction(frames,48000)<=end
        selected=spec["source"]["AudioSamples"]
        sample=int(int(selected["start"])+(sec-start)*48000)
        gain=entry.get("settings",{}).get("parameters",{}).get("gain")
        gain=float(ratio(gain["Rational"])) if gain else default
        with wave.open(str(root/"resources"/files[spec["object"]]),"rb") as source:
            assert source.getnchannels()==1 and source.getframerate()==48000 and source.getsampwidth()==2
            source.setpos(sample)
            values=array("h")
            values.frombytes(source.readframes(frames))
            assert len(values)==frames
        for index,value in enumerate(values):
            left[index]+=value*gain/32768
        used.append(dict(track=track,instance=id,offset=sample,gain=gain))
    actual=array("f")
    actual.frombytes(raw)
    assert len(actual)==2*frames
    rms_left=math.sqrt(mean_error(actual[0::2],left))
    rms_right=math.sqrt(mean_error(actual[1::2],[v*.75 for v in left]))
    assert max(rms_left,rms_right)<.012,(sec,rms_left,rms_right)
    return dict(seconds=sec,contributing_inputs=used,comparison_samples_per_channel=frames,
                output_argv=decoder,rms_error_left=rms_left,rms_error_right=rms_right)


def read_audio_windows(artifact, positions):
    # Decode continuously so the reference cursor includes the same AAC priming
    # and presentation crop as playback, independent of demux seek preroll.
    decoder=["ffmpeg","-v","error","-nostdin","-i",str(artifact),"-map","0:a:0",
             "-c:a","pcm_f32le","-f","f32le","-"]
    cursor=0
    packet_bytes=9600*8
    with subprocess.Popen(decoder,stdout=subprocess.PIPE) as process:
        for sec in positions:
            target=sec*48000*8
            assert target>=cursor
            while cursor<target:
                block=process.stdout.read(min(target-cursor,1<<20))
                assert block,"decoded audio ended before the selected window"
                cursor+=len(block)
            raw=process.stdout.read(packet_bytes)
            assert len(raw)==packet_bytes
            cursor+=len(raw)
            yield sec,raw,decoder
        while process.stdout.read(1<<20):
            pass
        assert process.wait()==0


def run(tom, root, artifact=None, evidence=None):
    artifact = artifact or root/"mixed.mp4"
    evidence = evidence or root
    config=json.loads((evidence/"mixed-configuration.json").read_text())["Streaming"]
    plan=json.loads(config["configuration"])
    files={key:name for name,key in json.loads((root/"inputs.json").read_text()).items()}
    sdk=Server(tom,root)
    try:
        pictures=[picture(sdk,root,files,plan["visual_tracks"],plan["settings"],sec,artifact=artifact)
                  for sec in (0,22,45,1204,2726,5438)]
        sound=[audio(sdk,root,files,plan["audio_tracks"],sec,raw,decoder)
               for sec,raw,decoder in read_audio_windows(artifact,(1,23,45,1800,3598,5446))]
    finally:
        sdk.close()
    record(evidence/"mixed-content-comparison.json",
           dict(picture_reference=pictures,audio_reference=sound,computation=config["key"]))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("project",type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.project.resolve())
