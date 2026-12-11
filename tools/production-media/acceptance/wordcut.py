"""Pair TOM and the installed WordCut release on the same 300-second source files."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import time
import threading

from common import Server, bind, commit, digest, output_storage, record, revision, setup
from exports import rect, layer, ps_tree

FRAMES = 9000
SAMPLES = 14_400_000
BENCH_DIR = Path(__file__).resolve().parent


def probe(path):
    args = ["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(path)]
    return args, json.loads(subprocess.check_output(args))["streams"]


def verify(our, their, video):
    receipts = []
    for path in (our, their):
        argv, streams = probe(path)
        item = {"argv": argv, "streams": streams, "sha256": digest(path)}
        if video:
            picture, sound = streams
            assert (picture["codec_name"], picture["width"], picture["height"], picture["nb_frames"],
                    picture["avg_frame_rate"], picture["profile"], picture["pix_fmt"]) == (
                    "h264", 1920, 1080, str(FRAMES), "30/1", "High", "yuv420p"), picture
            assert (sound["codec_name"], sound["sample_rate"], sound["channels"]) == ("aac", "48000", 2)
            assert abs(float(sound["duration"]) - 300) < .025, sound
            decode = ["ffmpeg", "-v", "error", "-i", str(path), "-map", "0:a:0", "-f", "f32le", "-"]
        else:
            sound, = streams
            assert (sound["codec_name"], sound["sample_rate"], sound["channels"]) == ("mp3", "48000", 1)
            decode = ["ffmpeg", "-v", "error", "-i", str(path), "-f", "f32le", "-"]
        raw = subprocess.check_output(decode)
        item.update(decoded_audio_argv=decode, audio_sha256=hashlib.sha256(raw).hexdigest(),
                    audio_samples_per_channel=len(raw)//(4 * sound["channels"]))
        assert abs(item["audio_samples_per_channel"] - SAMPLES) <= (1024 if video else 0), item
        receipts.append((item, raw))
    import array
    (a, raw_a), (b, raw_b) = receipts
    if raw_a == raw_b:
        audio_rms = 0.0
    else:
        # Compare all audible samples without holding a full Python object per sample.
        span = min(len(raw_a), len(raw_b))
        total = 0.0
        for offset in range(0, span, 2**18):
            left = array.array("f", raw_a[offset:min(offset + 2**18, span)])
            right = array.array("f", raw_b[offset:min(offset + 2**18, span)])
            total += sum((x-y)**2 for x, y in zip(left, right))
        audio_rms = (total / (span // 4)) ** .5
    pair = dict(tom=a, wordcut=b, audio_rms_difference=audio_rms)
    if video:
        graph = "[0:v]settb=AVTB,setpts=PTS-STARTPTS[a];[1:v]settb=AVTB,setpts=PTS-STARTPTS[b];[a][b]psnr[out]"
        argv = ["ffmpeg", "-v", "info", "-ss", "100", "-i", str(our), "-ss", "100", "-i", str(their),
                "-filter_complex", graph, "-map", "[out]", "-frames:v", "60", "-f", "null", "-"]
        output = subprocess.run(argv, capture_output=True, text=True, check=True)
        pair["decoded_video_comparison"] = dict(argv=argv, stderr=output.stderr)
    return pair


def program(name):
    if name != "video":
        return {"audio_file": dict(input=0, sample=0, extent=SAMPLES, rate=48_000, channels="downmix_mono",
                                   encoding={"mp3_abr":{"kbps":160}})}
    return {"video": dict(width=1920, height=1080, rate=[30,1], frames=FRAMES,
                          layers=[layer(0, 0, FRAMES, rect(0, 0, 1920, 1080))],
                          audio=dict(input=1, source=[0,1], gain=1.0),
                          codec="h264_videotoolbox", bitrate=8_000_000, hardware_decode=False,
                          container="mp4", tuning=dict(aac_bitrate=192_000, track_timescale=None,
                                                       group_of_pictures=None, b_frames=None, fast_start=True))}


def tom_measure(sdk, root, labels, kind, run):
    key = f"tom-{kind}-{run}"
    filename = key + (".mp4" if kind == "video" else ".mp3")
    inputs = [labels["vis"], labels["vid-aud"]] if kind == "video" else [
        labels["wav-aud" if kind == "wave-mp3" else "vid-aud"]]
    spec = dict(program=program(kind), expected=revision(sdk), inputs=inputs, file=filename, max_bytes=500 * 2**20)
    samples, stop = [], threading.Event()
    output = root / filename
    monitor = threading.Thread(target=resources,args=(sdk.process.pid,stop,samples,output,root))
    begin = time.perf_counter()
    monitor.start()
    try:
        sdk.call("production_export", request=key, spec=spec)
        while True:
            status = sdk.call("production_task", request=key, role="observer")
            if status["state"] != "running":
                assert status["state"] == "ready", status
                break
            time.sleep(.007)
        result = commit(sdk, key)
        duration = time.perf_counter() - begin
    finally:
        stop.set()
        monitor.join()
    info=output.stat()
    return dict(seconds=duration, result=result, output=str(output), spec=spec, host=samples,
                bytes=info.st_size,allocated_bytes=info.st_blocks*512)


def resources(pid, done, result, output, stage_root=None, scratch_root=None):
    import re
    next_gpu = 0.0
    started = time.monotonic()
    while not done.is_set():
        elapsed = time.monotonic() - started
        value = dict(seconds=elapsed, tree=ps_tree(pid),
                     output_paths=output_storage(output,stage_root,scratch_root))
        if elapsed >= next_gpu:
            stats = subprocess.check_output(["ioreg","-r","-c","AGXAccelerator","-d","1","-w","0","-l"],text=True)
            keys = "Device Utilization %|Renderer Utilization %|Tiler Utilization %|Alloc system memory|In use system memory"
            value["system_gpu"] = {name:int(n) for name,n in re.findall(r'"('+keys+r')"=(\d+)',stats)}
            next_gpu = elapsed + 2
        result.append(value)
        done.wait(.2)


def direct_measure(root, kind, run):
    source = root/"resources"/("test-audio.wav" if kind=="wave-mp3" else "test-1080p.mp4")
    is_video = kind=="video"
    sink = root/(f"direct-{kind}-{run}"+(".mp4" if is_video else ".mp3"))
    argv = ["ffmpeg","-hide_banner","-loglevel","warning","-nostdin","-n","-i",str(source)]
    if is_video:
        argv += ["-map","0:v:0","-map","0:a:0","-t","300","-c:v","h264_videotoolbox","-allow_sw","0",
                 "-profile:v","high","-b:v","8000000","-pix_fmt","yuv420p","-af",
                 "atrim=end_sample=14400000,asetpts=PTS-STARTPTS,volume=1","-c:a","aac","-b:a","192000",
                 "-color_range","tv","-color_primaries","bt709","-color_trc","bt709","-colorspace","bt709",
                 "-moov_size",str(4*2**20),"-f","mp4"]
    else:
        argv += ["-map","0:a:0","-vn","-af","atrim=end_sample=14400000,asetpts=PTS-STARTPTS,"
                 "aformat=sample_fmts=flt:channel_layouts=mono","-ar","48000","-c:a","libmp3lame",
                 "-abr","1","-b:a","160k","-f","mp3"]
    argv.append(str(sink))
    started=time.perf_counter()
    with (root/f"direct-{kind}-{run}.log").open("w") as log:
        proc=subprocess.Popen(argv,stdout=log,stderr=subprocess.STDOUT)
        observed=[]
        stop=threading.Event()
        monitor=threading.Thread(target=resources,args=(proc.pid,stop,observed,sink))
        monitor.start()
        try:
            assert proc.wait()==0
            with sink.open("rb") as file:
                os.fsync(file.fileno())
            duration=time.perf_counter()-started
        finally:
            stop.set()
            monitor.join()
    info = sink.stat()
    return dict(seconds=duration, argv=argv, output=sink.as_posix(), host=observed,
                bytes=info.st_size,allocated_bytes=info.st_blocks*512)


def environment(binary, root):
    bundle=Path("/Applications/WordCut.app/Contents")
    product_ffmpeg=bundle/"Resources/NativeResources/ffmpeg/ffmpeg"
    native=bundle/"Resources/local-engine/native-services.cjs"
    def result(*argv):
        return subprocess.check_output(argv,text=True).strip()
    product=result("/usr/libexec/PlistBuddy","-c","Print :CFBundleShortVersionString",bundle/"Info.plist")
    snapshot=dict(product=product,product_ffmpeg=result(product_ffmpeg,"-version"),
        product_backend_sha256=digest(native),product_ffmpeg_sha256=digest(product_ffmpeg),
        native_ffmpeg=result("ffmpeg","-version"),node=result("node","--version"),
        system=result("sw_vers"),hardware=result("sysctl","hw.model","hw.ncpu","hw.memsize"),
        tom_sha256=digest(binary),resources={path.name:dict(bytes=path.stat().st_size,sha256=digest(path))
                                            for path in (root/"resources").iterdir()})
    writer=binary.with_name("tom-mp3-writer")
    if writer.is_file():
        snapshot["mp3_adapter"]=dict(sha256=digest(writer),version=result(writer,"--version"))
    record(root/"paired-environment.json",snapshot)
    assert product=="2.0.12",product


def main(binary, fixtures, root, repetitions, measure_direct, audio_only):
    setup(binary, root, {name: fixtures / name for name in ("test-1080p.mp4", "test-audio.wav")})
    environment(binary, root)
    sandbox = root / "temp"
    sandbox.mkdir()
    env = dict(os.environ, TMPDIR=str(sandbox), TOM_WORDCUT_TRACE=str(root / "wordcut-argv.jsonl"))
    for var in ("WORDCUT_MEDIA_HW", "WORDCUT_LINEAR_AUDIO", "WORDCUT_EXPORT_PROFILE", "NODE_OPTIONS"):
        env.pop(var, None)
    s = Server(binary, root)
    child = None
    try:
        labels = {}
        for label, name, stream, channel in (("vis", "test-1080p.mp4", 0, None),
                ("vid-aud", "test-1080p.mp4", 1, 0), ("wav-aud", "test-audio.wav", 0, 0)):
            labels[label], _, _ = bind(s, label, name, stream=stream, channel=channel)
        s.call("save")
        with (root / "wordcut-stderr.log").open("w") as diagnostics:
            child = subprocess.Popen(["node", "--require", str(BENCH_DIR / "trace-wordcut.cjs"),
                                      str(BENCH_DIR / "wordcut-product.mjs"), str(root / "resources"), str(root)],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=diagnostics, text=True,
                                     env=env)
            assert json.loads(child.stdout.readline())["state"] == "ready"
            rows = []
            kinds = ("wave-mp3", "video-mp3") if audio_only else ("video", "wave-mp3", "video-mp3")
            for ordinal in range(repetitions):
                for kind in kinds:
                    def product():
                        tag = f"wordcut-{kind}-{ordinal}"
                        child.stdin.write(json.dumps({"kind":kind,"tag":tag}) + "\n")
                        child.stdin.flush()
                        stop, observed = threading.Event(), []
                        suffix = ".mp4" if kind == "video" else ".mp3"
                        output = root / (tag + suffix)
                        monitor = threading.Thread(target=resources,
                            args=(child.pid,stop,observed,output,None,sandbox))
                        monitor.start()
                        try:
                            results = json.loads(child.stdout.readline())
                            assert results["state"] == "complete", results
                            return dict(host=observed,allocated_bytes=output.stat().st_blocks*512,**results)
                        finally:
                            stop.set()
                            monitor.join()
                    if ordinal % 2:
                        ours = tom_measure(s, root, labels, kind, ordinal)
                        theirs = product()
                    else:
                        theirs = product()
                        ours = tom_measure(s, root, labels, kind, ordinal)
                    pair = dict(trial=ordinal, kind=kind, tom=ours, wordcut=theirs)
                    if measure_direct:
                        pair["direct"] = direct_measure(root, kind, ordinal)
                    rows.append(pair)
                    record(root / "paired-raw.json", rows)
                    print(kind, ordinal, "WordCut", theirs["seconds"], "TOM", ours["seconds"], flush=True)
            child.stdin.close()
            assert child.wait() == 0
            for row in rows:
                paths = [Path(row[engine]["output"]) for engine in ("tom", "wordcut")]
                verified = verify(*paths, row["kind"]=="video")
                record(root / f'verify-{row["kind"]}-{row["trial"]}.json', verified)
                if measure_direct:
                    direct = row["direct"]["output"]
                    record(root / f'verify-direct-{row["kind"]}-{row["trial"]}.json',
                           verify(Path(direct), paths[0], row["kind"]=="video"))
            summary = {}
            for kind in kinds:
                result = [row for row in rows if row["kind"] == kind]
                medians = {engine:statistics.median(row[engine]["seconds"] for row in result)
                           for engine in (("tom", "wordcut", "direct") if measure_direct else ("tom", "wordcut"))}
                summary[kind] = dict(median_seconds=medians, throughput_ratio=medians["wordcut"]/medians["tom"],
                                     repetitions=len(result))
            record(root / "paired-summary.json", summary)
    finally:
        if child is not None and child.poll() is None:
            child.terminate()
            child.wait()
        s.close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom", type=Path)
    cli.add_argument("fixtures", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("--repetitions", type=int, default=5)
    cli.add_argument("--direct", action="store_true")
    cli.add_argument("--audio-only", action="store_true")
    args = cli.parse_args()
    main(args.tom.resolve(), args.fixtures.resolve(), args.output.resolve(), args.repetitions, args.direct, args.audio_only)
