"""Compare cold and resident reads at the calibrated seek points."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess
import time

from common import Server, p95, record


def direct(media, ordinal, rate, threads):
    anchor=ordinal//(2*rate)*2
    offset=ordinal-anchor*rate
    backend=["-threads",str(threads)] if threads else []
    argv=["ffmpeg","-v","error","-ss",str(anchor),*backend,"-i",str(media),"-map","0:v:0",
          "-vf",f"select=eq(n\\,{offset}),scale=in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24",
          "-frames:v","1","-an","-threads:v","1","-c:v","rawvideo","-f","rawvideo","-"]
    start=time.perf_counter()
    data=subprocess.check_output(argv)
    sha=hashlib.sha256(data).hexdigest()
    assert len(data)==3840*2160*3
    return dict(ms=(time.perf_counter()-start)*1000,sha256=sha,argv=argv)


def target(sdk, key, ordinal, rate):
    began=time.perf_counter()
    answer=sdk.call("production_frame",role="reader",key=key,frame=str(ordinal))
    elapsed=(time.perf_counter()-began)*1000
    assert answer["pts"]==str(ordinal*(90000//rate)),answer
    return dict(ms=elapsed,**answer)


def run(tom, root, refs, evidence, threads):
    evidence.mkdir()
    keys=json.loads((root/"indexed.json").read_text())
    for rate in (30,60):
        media=root/"resources"/f"picture{rate}.mp4"
        indices=json.loads((refs/f"reference-4k{rate}"/"evidence/seeks.json").read_text())
        readings=[]
        for i, entry in enumerate(indices):
            when=Fraction(str(entry["requested_seconds"]))*rate
            frame=-(-when.numerator//when.denominator)
            sdk=Server(tom,root)
            try:
                if i%2:
                    baseline=direct(media,frame,rate,threads)
                    cold=target(sdk,keys[media.name],frame,rate)
                else:
                    cold=target(sdk,keys[media.name],frame,rate)
                    baseline=direct(media,frame,rate,threads)
                cache=target(sdk,keys[media.name],frame,rate)
                assert cold["sha256"]==cache["sha256"]==baseline["sha256"]
                assert cache["cache"]["hits"]==cold["cache"]["hits"]+1
                readings.append(dict(source_point=entry,frame=frame,cold=cold,direct=baseline,cache=cache))
            finally:
                sdk.close()
        sdk=Server(tom,root)
        try:
            for item in readings:
                item["resident"]=target(sdk,keys[media.name],item["frame"],rate)
                assert item["resident"]["sha256"]==item["cold"]["sha256"]
        finally:
            sdk.close()
        stats={key:p95([row[key]["ms"] for row in readings]) for key in ("cold","resident","cache","direct")}
        record(evidence/f"uhd{rate}-seeks.json",dict(samples=readings,stats_p95_ms=stats))
        print(rate,stats,flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","project","reference","evidence"):
        parser.add_argument(name,type=Path)
    parser.add_argument("--threads",type=int)
    args=parser.parse_args()
    run(args.tom.resolve(),args.project.resolve(),args.reference.resolve(),args.evidence.resolve(),args.threads)
