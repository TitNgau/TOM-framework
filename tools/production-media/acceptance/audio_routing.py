"""Verify isolated stereo bus routing on two independent real WAV sources."""
import argparse
from array import array
import hashlib
from pathlib import Path
import subprocess

from common import Server, await_ready, bind, commit, record, revision, setup


def run(tom, root):
    fixtures=root.with_suffix(".fixtures")
    fixtures.mkdir()
    inputs={}
    selected=[]
    for i,frequency in enumerate((301,481)):
        name=f"signal-{i}.wav"
        argv=["ffmpeg","-v","error","-nostdin","-f","lavfi","-i",
              f"sine=frequency={frequency}:sample_rate=48000:duration=2","-c:a","pcm_s16le",str(fixtures/name)]
        subprocess.run(argv,check=True)
        inputs[name]=fixtures/name
        selected.append(argv)
    setup(tom,root,inputs)
    sdk=Server(tom,root)
    try:
        keys=[bind(sdk,name,channel=0)[0] for name in inputs]
        frames=48000
        offsets=[347,921]
        inputs_selected=[dict(input=i,sample=offsets[i],extent=frames,at=0,gain=1.0,
                              route=[float(i==0),float(i==1)]) for i in range(2)]
        plan=dict(audio=dict(rate=48000,frames=frames,clips=inputs_selected,stereo=[1,1]))
        stored=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=plan,inputs=keys))
        sdk.call("save")
    finally:
        sdk.close()
    sdk=Server(tom,root)
    try:
        req=dict(computation=stored["key"],expected=revision(sdk),file="routed.wav",max_bytes=2**20)
        sdk.call("production_run_program",request="route",spec=req)
        await_ready(sdk,"route")
        commit(sdk,"route")
    finally:
        sdk.close()
    decode=["ffmpeg","-v","error","-i",str(root/"routed.wav"),"-f","f32le","-"]
    data=subprocess.check_output(decode)
    interleaved=array("f")
    interleaved.frombytes(data)
    assert len(interleaved)==frames*2
    references=[]
    for i,(key,path) in enumerate(inputs.items()):
        argv=["ffmpeg","-v","error","-i",str(path),"-af",
              f"atrim=start_sample={offsets[i]}:end_sample={offsets[i]+frames}","-f","f32le","-"]
        expected=subprocess.check_output(argv)
        assert interleaved[i::2].tobytes()==expected,(key,i)
        references.append(dict(argv=argv,sha256=hashlib.sha256(expected).hexdigest()))
    record(root/"routing.json",dict(config=stored,fixture_argv=selected,reference=references,
        decoded_argv=decode,bytes=len(data),frames=frames,sha256=hashlib.sha256(data).hexdigest()))
    print("per-track left and right samples match their exact independent sources",flush=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("evidence",type=Path)
    args=cli.parse_args()
    run(args.tom.resolve(),args.evidence.resolve())
