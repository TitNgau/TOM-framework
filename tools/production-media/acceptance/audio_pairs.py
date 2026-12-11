"""Paired 2-hour 32-input audio runs with independent envelope and output verification."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import time

from common import Server, commit, record, revision
from exports import GIB, RATE, SAMPLES, ps_tree, verify_audio


def clips():
    result = [dict(input=i,sample=0,extent=SAMPLES,at=i*47*48,gain=round(.15+.01*(i%7),2)) for i in range(32)]
    result[0]["envelope"] = [dict(sample=0,value=1.0),dict(sample=SAMPLES//2,value=.85),
                             dict(sample=SAMPLES-1,value=1.0)]
    return result


def direct(root, destination, generator):
    argv=["ffmpeg","-hide_banner","-loglevel","warning","-nostats","-nostdin","-n","-filter_threads","4",
          "-filter_complex_threads","4"]
    graph = []
    for part in clips():
        i = part["input"]
        argv += ["-threads","1","-thread_queue_size","16","-i",str(root/"resources"/f"stem-{i:02}.wav")]
        if i == 0:
            graph.append("[0:a]aformat=sample_fmts=dblp[source];[source][32:a]amultiply[amplitude]")
            graph.append(f"[amplitude]adelay=0S:all=1,atrim=end_sample={SAMPLES}[a0]")
            continue
        gain = f"volume={part['gain']}"
        graph.append(f"[{i}:a]{gain},adelay={part['at']}S:all=1,atrim=end_sample={SAMPLES}[a{i}]")
    graph.append("".join(f"[a{i}]" for i in range(32))+
                 f"amix=inputs=32:duration=longest:normalize=0,pan=stereo|c0=1*c0|c1=0.75*c0,"
                 f"apad=whole_len={SAMPLES},atrim=end_sample={SAMPLES}[out]")
    argv += ["-f","f64le","-ar",str(RATE),"-ch_layout","mono","-i","pipe:0"]
    argv += ["-filter_complex",";".join(graph),"-map","[out]","-c:a","pcm_f32le","-rf64","auto","-f","wav",str(destination)]
    record(destination.parent/"direct-argv.json",argv)
    envelope = [str(generator), str(SAMPLES)]
    record(destination.parent/"reference-envelope-argv.json", envelope)
    begin=time.perf_counter()
    with (destination.parent/"direct.log").open("w") as log:
        gen=subprocess.Popen(envelope,stdout=subprocess.PIPE,stderr=log)
        try:
            process=subprocess.Popen(argv,stdin=gen.stdout,stdout=log,stderr=subprocess.STDOUT)
            gen.stdout.close()
            peak=0
            while process.poll() is None:
                peak=max(peak,sum(item["rss_bytes"] for item in ps_tree(process.pid)+ps_tree(gen.pid)))
                time.sleep(.2)
            assert process.returncode==0
            assert gen.wait()==0
            with destination.open("rb") as f:
                import os
                os.fsync(f.fileno())
        finally:
            if gen.poll() is None:
                gen.kill()
                gen.wait()
    return dict(seconds=time.perf_counter()-begin,rss_bytes=peak,bytes=destination.stat().st_size)


def candidate(sdk, root, path, key, tag):
    begin=time.perf_counter()
    spec=dict(computation=key,expected=revision(sdk),file=str(path.relative_to(root)),max_bytes=4*GIB)
    sdk.call("production_run_program",request=tag,spec=spec)
    peak=0
    polls=[]
    next_sample=begin
    while True:
        now=time.perf_counter()
        sdk.call("revision",role="observer")
        polls.append((time.perf_counter()-now)*1000)
        status=sdk.call("production_task",request=tag,role="observer")
        if now>=next_sample:
            peak=max(peak,sum(item["rss_bytes"] for item in ps_tree(sdk.process.pid)))
            next_sample=now+.2
        if status["state"]!="running":
            assert status["state"]=="ready",status
            break
        time.sleep(.025)
    assert commit(sdk,tag)==commit(sdk,tag)
    from common import p95
    return dict(seconds=time.perf_counter()-begin,rss_bytes=peak,bytes=path.stat().st_size,
                control_p95_ms=p95(polls),request=spec)


def run(binary, root, count, tag):
    keys=json.loads((root/"keys.json").read_text())
    generator = root / "reference-envelope"
    source = Path(__file__).with_name("reference-envelope.c")
    subprocess.run(["cc","-std=c17","-O3","-ffp-contract=off",str(source),"-o",str(generator)],check=True)
    sdk=Server(binary,root)
    try:
        plan=sdk.call("production_save_program",expected=revision(sdk),
                      spec=dict(program={"audio":dict(rate=RATE,frames=SAMPLES,stereo=[1.0,.75],clips=clips())},inputs=keys))
        sdk.call("save")
        record(root/"audio-envelope-plan.json", plan)
    finally:
        sdk.close()
    sdk=Server(binary,root)
    rows=[]
    try:
        assert plan==sdk.call("production_program",computation=plan["key"])
        for i in range(count):
            trial_name=f"{tag}-{i}"
            trial=root/trial_name
            trial.mkdir()
            reference=trial/"direct.wav"
            output=trial/"tom.wav"
            if i%2==0:
                left=direct(root,reference,generator)
                right=candidate(sdk,root,output,plan["key"],trial_name)
            else:
                right=candidate(sdk,root,output,plan["key"],trial_name)
                left=direct(root,reference,generator)
            timing=dict(trial=i,direct=left,tom=right)
            record(trial/"timing.json",timing)
            print(json.dumps(timing),flush=True)
            verify_audio(output,SAMPLES,reference)
            rows.append(timing)
            record(root/"audio-pairs.json",rows)
    finally:
        sdk.close()
    base=statistics.median(entry["direct"]["seconds"] for entry in rows)
    target=statistics.median(entry["tom"]["seconds"] for entry in rows)
    record(root/"audio-pairs-summary.json",dict(repetitions=len(rows),median_direct=base,median_tom=target,throughput_ratio=base/target))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    cli.add_argument("--repetitions",type=int,default=3)
    cli.add_argument("--tag", default="audio-envelope-optimized")
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.repetitions,args.tag)
