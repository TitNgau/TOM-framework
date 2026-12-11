"""Measure a complete saved PCM project through the default TOM mixer."""
import argparse
import json
from pathlib import Path
import subprocess

from audio_pairs import candidate, clips
from common import Server, record, revision
from exports import RATE, SAMPLES, verify_audio


def compare(comparator, tom, direct):
    def decoder(file):
        return ["ffmpeg","-v","error","-i",str(file),"-map","0:a:0","-c:a","pcm_f32le","-f","f32le","-"]
    left = subprocess.Popen(decoder(tom),stdout=subprocess.PIPE)
    right = subprocess.Popen(decoder(direct),stdout=subprocess.PIPE)
    try:
        fds = [left.stdout.fileno(),right.stdout.fileno()]
        argv=[str(comparator),*(f"/dev/fd/{fd}" for fd in fds)]
        result=json.loads(subprocess.check_output(argv,pass_fds=tuple(fds)))
        assert left.wait()==0 and right.wait()==0
        assert result["samples"]==2*SAMPLES
        return dict(tom_argv=decoder(tom),direct_argv=decoder(direct),comparison_argv=argv,**result)
    finally:
        for child in (left,right):
            if child.poll() is None:
                child.kill()
                child.wait()


def run(binary, root, direct, tag):
    output_dir=root/tag
    output_dir.mkdir()
    comparator=output_dir/"compare-f32"
    subprocess.run(["cc","-std=c17","-O3",str(Path(__file__).with_name("compare-f32.c")),"-o",str(comparator)],check=True)
    sdk=Server(binary,root)
    try:
        keys=json.loads((root/"keys.json").read_text())
        plan=sdk.call("production_save_program",expected=revision(sdk),spec=dict(inputs=keys,
                      program={"audio":dict(rate=RATE,frames=SAMPLES,stereo=[1.0,.75],clips=clips())}))
        sdk.call("save")
        record(output_dir/"program.json",plan)
    finally:
        sdk.close()
    sdk=Server(binary,root)
    out=output_dir/"measured.wav"
    try:
        assert plan==sdk.call("production_program",computation=plan["key"])
        perf=candidate(sdk,root,out,plan["key"],tag)
        print(json.dumps(perf),flush=True)
        record(output_dir/"timing.json",perf)
    finally:
        sdk.close()
    verify_audio(out,SAMPLES,None)
    measured=compare(comparator,out,direct)
    record(output_dir/"sample-comparison.json",measured)
    print(json.dumps(measured),flush=True)
    assert measured["max_abs"] <= 2**-22, measured


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("root",type=Path)
    parser.add_argument("direct",type=Path)
    parser.add_argument("tag")
    args=parser.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.direct.resolve(),args.tag)
