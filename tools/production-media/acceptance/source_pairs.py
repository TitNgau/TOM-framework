"""Compare full-source identity and exact fixed-grid indexing on the same file."""
import argparse
import json
import os
from pathlib import Path
from shutil import which
from statistics import median
import subprocess
import time

from common import Server, await_ready, commit, record, setup


def probe_wrapper(directory, ffprobe):
    wrapper = directory / "timed-ffprobe"
    trace = directory / "probe-trace.jsonl"
    wrapper.write_text(
        "#!/usr/bin/env python3\n"
        "import json, subprocess, sys, time\n"
        f"argv = [{ffprobe!r}, *sys.argv[1:]]\n"
        "descriptors = (int(argv[argv.index('-fd') + 1]),) if '-fd' in argv else ()\n"
        "begin = time.monotonic()\n"
        "result = subprocess.call(argv, pass_fds=descriptors)\n"
        "end = time.monotonic()\n"
        f"with open({str(trace)!r}, 'a') as log:\n"
        "    log.write(json.dumps(dict(argv=argv, begin=begin, end=end, code=result)) + '\\n')\n"
        "sys.exit(result)\n"
    )
    wrapper.chmod(0o700)
    return wrapper, trace


def register(sdk, trace, tag, name):
    previous = trace.read_text().count("\n") if trace.exists() else 0
    started = time.monotonic()
    sdk.call("production_bind", request=tag, spec=dict(
        file=name, source=dict(member=dict(stream=0, channel=None), decode_index=False)))
    await_ready(sdk, tag)
    key = commit(sdk, tag)["object"]
    ended = time.monotonic()
    asset = sdk.call("production_original", key=key)
    probes = list(map(json.loads, trace.read_text().splitlines()[previous:]))
    metadata, index = probes
    assert all(item["code"] == 0 for item in probes)
    assert "-show_packets" in index["argv"], index
    return dict(seconds=ended-started, digest_and_dispatch_seconds=metadata["begin"]-started,
                index_through_publication_seconds=ended-metadata["end"],
                probe_seconds=index["end"]-index["begin"], probes=probes, asset=asset)


def direct(wrapper, source, frames, step):
    command = ["shasum", "-a", "256", str(source)]
    begin = time.monotonic()
    checksum = subprocess.check_output(command, text=True).split()[0]
    duration = time.monotonic() - begin
    with source.open("rb") as file:
        fd = file.fileno()
        descriptor = str(fd)
        argv = [str(wrapper), "-v", "error", "-protocol_whitelist", "fd", "-format_whitelist",
                "mov,matroska,wav,flac,mp3,png_pipe,jpeg_pipe", "-select_streams", "0",
                "-show_packets", "-show_entries", "packet=pts,dts,duration,flags", "-of", "compact=p=0",
                "-fd", descriptor, "-i", "fd:"]
        count = 0
        begin = time.monotonic()
        with subprocess.Popen(argv, stdout=subprocess.PIPE, pass_fds=(fd,)) as process:
            for line in process.stdout:
                fields = dict(part.split(b"=", 1) for part in line.strip().split(b"|") if b"=" in part)
                if b"D" in fields[b"flags"]:
                    continue
                pts = count * step
                assert (int(fields[b"pts"]), int(fields[b"dts"]), int(fields[b"duration"])) == (pts, pts, step)
                count += 1
            assert process.wait() == 0 and count == frames
        seconds = time.monotonic() - begin
    return dict(digest_argv=command, packet_argv=argv, sha256=checksum,
                digest_seconds=duration, index_seconds=seconds, frames=count, step=step)


def run(tom, references, root, repetitions):
    names = {f"uhd{rate}.mp4": references/f"reference-4k{rate}/media/original.mp4" for rate in (30,60)}
    setup(tom, root, names)
    ffprobe = str(Path(which("ffprobe")).resolve())
    wrapper, trace = probe_wrapper(root, ffprobe)
    os.environ["TOM_PRODUCTION_FFPROBE"] = str(wrapper)
    results = {}
    sdk = Server(tom, root)
    try:
        for rate, frames in ((30, 163800), (60, 39600)):
            name = f"uhd{rate}.mp4"
            trials = []
            for trial in range(repetitions):
                tag = f"source-{rate}-{trial}"
                def reference():
                    # The SDK records only the two probe rows produced during its registration.
                    return direct(wrapper, root/"resources"/name, frames, 90000//rate)
                if trial % 2:
                    candidate = register(sdk, trace, tag, name)
                    comparison = reference()
                else:
                    comparison = reference()
                    candidate = register(sdk, trace, tag, name)
                asset = candidate["asset"]
                assert bytes(asset["evidence"]["container_sha256"]).hex() == comparison["sha256"]
                visual = asset["signal"]["visual"]
                assert (visual["frames"], visual["constant_rate"]) == (frames, [rate, 1])
                trials.append(dict(trial=trial, tom=candidate, direct=comparison))
                record(root/f"full-source-{rate}.json", trials)
                print(rate, trial, candidate["seconds"], comparison["digest_seconds"], comparison["index_seconds"], flush=True)
            digest = median(row["tom"]["digest_and_dispatch_seconds"] for row in trials)
            index = median(row["tom"]["index_through_publication_seconds"] for row in trials)
            source = median(row["direct"]["digest_seconds"] for row in trials)
            packet = median(row["direct"]["index_seconds"] for row in trials)
            results[rate] = dict(tom_import_median=median(row["tom"]["seconds"] for row in trials),
                                 tom_digest_and_dispatch_median=digest, direct_digest_median=source,
                                 tom_index_and_publication_median=index, direct_index_median=packet,
                                 digest_ratio=digest/source, index_ratio=index/packet, trials=len(trials))
            record(root/"source-summary.json", results)
        sdk.call("save")
    finally:
        sdk.close()


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("tom","references","output"):
        cli.add_argument(name,type=Path)
    cli.add_argument("--repetitions",type=int,default=3)
    args = cli.parse_args()
    run(args.tom.resolve(),args.references.resolve(),args.output.resolve(),args.repetitions)
