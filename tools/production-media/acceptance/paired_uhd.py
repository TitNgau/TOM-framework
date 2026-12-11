"""Repeat full-size UHD30 and UHD60 comparison on the same physical inputs."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import os
import statistics
import subprocess
from threading import Event
import time

from common import Server, commit, output_storage, p95, profile_gpu, record, revision
from exports import GIB, ps_tree, verify_video, video_plan
from verify_decode import run as independently_decode


def sample_direct(pid, output, started, done):
    samples = []
    while not done.is_set():
        sample = dict(at_seconds=time.perf_counter()-started, tree=ps_tree(pid),
                      output_paths=output_storage(output))
        if len(samples) % 10 == 0:
            sample["system_gpu"] = profile_gpu()
        samples.append(sample)
        done.wait(.5)
    return samples


def run_direct(directory, argv):
    output = Path(argv[-1])
    record(directory/"reference-argv.json", argv)
    done = Event()
    progress = directory/"reference-progress.log"
    with (progress.open("w") as log,
          (directory/"reference-stderr.log").open("w") as diagnostics,
          ThreadPoolExecutor(max_workers=1) as sampler):
        started = time.perf_counter()
        proc = subprocess.Popen(argv, stdout=log, stderr=diagnostics)
        observed = sampler.submit(sample_direct, proc.pid, output, started, done)
        try:
            assert proc.wait() == 0
            with output.open("rb") as file:
                os.fsync(file.fileno())
            elapsed = time.perf_counter()-started
        finally:
            done.set()
        samples = observed.result()
    samples.append(dict(at_seconds=elapsed, output_paths=output_storage(output), finalized=True))
    record(directory/"reference-samples.json", samples)
    return elapsed


def run_tom(sdk, directory, spec, name):
    record(directory/"tom-request.json",spec)
    output = sdk.socket.parent / spec["file"]
    started=time.perf_counter()
    sdk.call("production_run_program",request=name,spec=spec)
    queries=[]
    with (directory/"tom-progress.jsonl").open("w",buffering=1) as raw:
        next_sample=started
        next_gpu=started
        while True:
            before=time.perf_counter()
            sdk.call("revision",role="observer")
            queries.append((time.perf_counter()-before)*1000)
            status=sdk.call("production_task",request=name,role="observer")
            if before>=next_sample or status["state"]!="running":
                progress=sdk.call("production_progress",request=name,role="observer")
                sample=dict(at_seconds=before-started,progress=progress,status=status,
                            tree=ps_tree(sdk.process.pid),output_paths=output_storage(output,sdk.socket.parent))
                if before>=next_gpu:
                    sample["system_gpu"]=profile_gpu()
                    next_gpu=before+5
                raw.write(json.dumps(sample)+"\n")
                next_sample=before+.5
            if status["state"]!="running":
                assert status["state"]=="ready",status
                break
            time.sleep(.05)
    receipt = commit(sdk,name)
    elapsed = time.perf_counter()-started
    assert receipt == commit(sdk,name)
    with (directory/"tom-progress.jsonl").open("a") as raw:
        raw.write(json.dumps(dict(at_seconds=elapsed,output_paths=output_storage(output),
                                   finalized=True))+"\n")
    return elapsed,p95(queries)


def run(binary, root, baseline, count, rate, start_trial):
    keys=json.loads((root/"keys.json").read_text())
    program=video_plan(rate,False)
    frames=program["video"]["frames"]
    raw=json.loads((baseline/"evidence/full-export.argv.json").read_text())
    packet_input= {"original.mp4","overlay.mp4"}
    command=[str(root/"resources"/part) if part in packet_input else part for part in raw[:-1]]
    audio_samples=frames*48000//rate
    command[command.index("-af")+1]=f"atrim=end_sample={audio_samples},asetpts=PTS-STARTPTS,volume=0.8"
    if start_trial:
        spec=json.loads((root/"formal-config.json").read_text())
        results=json.loads((root/"formal-trials.json").read_text())
        assert len(results)==start_trial and [item["trial"] for item in results]==list(range(start_trial))
    else:
        sdk=Server(binary,root)
        try:
            spec=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=program,inputs=keys))
            sdk.call("save")
            record(root/"formal-config.json",spec)
        finally:
            sdk.close()
        results=[]
    sdk=Server(binary,root)
    try:
        assert sdk.call("production_program",computation=spec["key"])==spec
        for trial in range(start_trial,start_trial+count):
            name=f"formal-uhd{rate}-{trial}"
            directory=root/name
            directory.mkdir()
            reference=directory/"reference.mp4"
            output=directory/"candidate.mp4"
            request=dict(computation=spec["key"],expected=revision(sdk),file=output.relative_to(root).as_posix(),
                         max_bytes=(36 if rate==30 else 10)*GIB)
            argv=[*command,str(reference)]
            if trial%2==0:
                candidate,control=run_tom(sdk,directory,request,name)
                direct=run_direct(directory,argv)
            else:
                direct=run_direct(directory,argv)
                candidate,control=run_tom(sdk,directory,request,name)
            row=dict(trial=trial,frames=frames,direct_seconds=direct,tom_seconds=candidate,control_p95_ms=control,
                     throughput_fraction=direct/candidate,direct_fps=frames/direct,tom_fps=frames/candidate)
            print(row,flush=True)
            record(directory/"timing.json",row)
            verify_video(output,frames,rate,reference,exact_audio=True)
            if trial==0:
                independently_decode(output,frames,rate,directory/"independent-decode")
            results.append(row)
            record(root/"formal-trials.json",results)
    finally:
        sdk.close()
    ratio=statistics.median(row["direct_seconds"] for row in results)/statistics.median(row["tom_seconds"] for row in results)
    record(root/"formal-summary.json",dict(reference=str(baseline),trials=len(results),throughput_fraction=ratio,
                                           tom_median_fps=statistics.median(row["tom_fps"] for row in results)))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    cli.add_argument("baseline",type=Path)
    cli.add_argument("rate",type=int,choices=(30,60))
    cli.add_argument("--trials",type=int,default=3)
    cli.add_argument("--start-trial",type=int,default=0)
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.baseline.resolve(),args.trials,args.rate,args.start_trial)
