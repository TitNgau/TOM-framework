"""Windowed export from TOM's public Timeline, media and production-job APIs.

The caller supplies an authenticated SDK call function and an authorized output
root. Complete windows travel through an MPEG transport stream into an MP4
muxer. Only one compressed window and a compressed soundtrack are staged.
"""
from contextlib import ExitStack, contextmanager
from dataclasses import asdict, dataclass
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import secrets
import subprocess
import time


def exact(value, rate):
    numerator = value * rate
    if numerator.denominator != 1:
        raise ValueError("placement is not on the output grid")
    return int(numerator)


def fraction(value):
    return Fraction(*map(int, value))


def clock(value):
    return [value.numerator, value.denominator]


@dataclass
class Layer:
    key: str
    start: int
    end: int
    source: int
    still: bool
    track: str
    properties: dict


@dataclass
class Settings:
    width: int
    height: int
    frame_rate: Fraction
    sample_rate: int
    frames: int
    window_frames: int
    video_bitrate: int
    audio_bitrate: int
    max_output_bytes: int


TIMELINE_DEFINITION = {"implementation":"tom.ffmpeg.timeline","version":1,
                       "configuration_schema":"tom.production.timeline.1"}


def save_configuration(call, settings, audio_tracks, visual_tracks):
    """Save the timeline's output and track interpretation in its own authority."""
    observed = call("revision",role="observer")["revision"]
    timeline = Timeline(call, observed)
    keys = set()
    for track in [*audio_tracks, *visual_tracks]:
        keys.update(entry["spec"]["object"] for _,entry in timeline.entries(track))
    spec = asdict(settings)
    spec["frame_rate"] = clock(settings.frame_rate)
    config = json.dumps(dict(settings=spec,audio_tracks=audio_tracks,visual_tracks=visual_tracks),
                        separators=(",",":"),ensure_ascii=False,allow_nan=False)
    key = call("general_new_ref")
    record = dict(key=key,definition=TIMELINE_DEFINITION,configuration=config,
                  configuration_sha256=hashlib.sha256(config.encode()).hexdigest(),
                  use_inputs=[dict(object=key,range=None) for key in sorted(keys)])
    call("edit",expected=observed,edits=[{"RegisterComputation":{"Streaming":record}}])
    return key


def reopen_configuration(call, key):
    """Read only this declared adapter's configuration schema and verify its checksum."""
    saved = call("computation_get",role="observer",key=key)["Streaming"]
    payload = saved["configuration"]
    if saved["definition"]!=TIMELINE_DEFINITION or hashlib.sha256(payload.encode()).hexdigest()!=saved["configuration_sha256"]:
        raise ValueError("changed or unsupported timeline configuration")
    config = json.loads(payload)
    spec = config["settings"]
    spec["frame_rate"] = fraction(spec["frame_rate"])
    return Settings(**spec), config["audio_tracks"], config["visual_tracks"]


class Timeline:
    def __init__(self, call, revision):
        self.call = call
        self.expected = revision
        self.sources = {}

    def entries(self, track):
        cursor = None
        while True:
            page = self.call("query", role="observer", kind="placements", domain=track, cursor=cursor, limit=128)
            if self.call("revision", role="observer")["revision"] != self.expected:
                raise ValueError("project changed while collecting the export plan")
            yield from page["entries"]
            cursor = page["next"]
            if cursor is None:
                return

    def signal(self, key):
        if key not in self.sources:
            self.sources[key] = self.call("production_original", key=key, role="observer")["signal"]
        return self.sources[key]

    def audio(self, tracks, rate, frames):
        slots = []
        clips = []
        for track, default in tracks.items():
            prior = None
            for _, entry in self.entries(track):
                spec = entry["spec"]
                key = spec["object"]
                signal = self.signal(key)["audio"]
                if signal["format"]["rate"] != rate:
                    raise ValueError("this windowed adapter requires a shared source sample rate")
                start, end = [exact(fraction(value), rate) for value in spec["position"]["Time"]]
                selected = spec["source"]["AudioSamples"]
                first, last = int(selected["start"]), int(selected["end"])
                if end - start != last - first:
                    raise ValueError("audio range would retime the source")
                settings = entry.get("settings", {})
                parameters = settings.get("parameters", {})
                if any(parameter != "gain" for parameter in parameters) or settings.get("computation"):
                    raise ValueError("unsupported audio placement settings")
                gain = float(fraction(parameters["gain"]["Rational"])) if "gain" in parameters else default
                if prior and prior[0] == key and prior[1] == start and prior[2] == first:
                    clip = prior[3]
                    clip["extent"] += last - first
                    if clip["envelope"][-1]["value"] != gain:
                        clip["envelope"].append(dict(sample=start-clip["at"], value=gain, hold=True))
                else:
                    slot = len(slots)
                    slots.append(key)
                    clip = dict(input=slot, sample=first, extent=last-first, at=start, gain=1,
                                envelope=[dict(sample=0,value=gain,hold=True)])
                    clips.append(clip)
                prior = key, end, last, clip
        for clip in clips:
            if len(clip["envelope"]) == 1:
                clip["gain"] = clip.pop("envelope")[0]["value"]
        return slots, dict(rate=rate, frames=frames, clips=clips, stereo=[1.0,.75])

    def picture(self, tracks, rate):
        layers = []
        for track, properties in tracks.items():
            prior = None
            for _, entry in self.entries(track):
                spec = entry["spec"]
                key = spec["object"]
                signal = self.signal(key)["visual"]
                start, end = [exact(fraction(value), rate) for value in spec["position"]["Time"]]
                still = signal["duration"] is None
                if still:
                    source = 0
                else:
                    first, last = map(fraction, spec["source"]["VisualTime"])
                    if exact(last-first, rate) != end-start:
                        raise ValueError("picture range would retime the source")
                    source = exact(first, rate)
                settings = entry.get("settings", {})
                if settings.get("parameters") or settings.get("computation"):
                    raise ValueError("unsupported visual placement settings")
                if prior and prior.key == key and prior.end == start and (
                        still or prior.source + prior.end - prior.start == source):
                    prior.end = end
                else:
                    prior = Layer(key, start, end, source, still, track, properties)
                    layers.append(prior)
        return layers


class RenderCancelled(RuntimeError):
    pass


class WorkerFailed(RuntimeError):
    def __init__(self, status):
        super().__init__(status)
        self.status = status


def run_job(call, expected, tag, program, keys, file, limit, cancelled, interactions):
    if cancelled():
        raise RenderCancelled(tag)
    call("production_export", request=tag, spec=dict(program=program, inputs=keys, file=file,
                                                     max_bytes=limit, expected=expected))
    return finish_job(call, expected, tag, cancelled, interactions)


def finish_job(call, expected, tag, cancelled, interactions):
    stopping = False
    while True:
        began = time.monotonic()
        assert call("revision", role="observer")["revision"]
        interactions.append((time.monotonic()-began)*1000)
        if not stopping and cancelled():
            call("production_cancel", request=tag)
            stopping = True
        state = call("production_task", request=tag, role="observer")
        if state["state"] != "running":
            if stopping:
                raise RenderCancelled(tag)
            if state["state"] != "ready":
                raise RuntimeError(state)
            break
        time.sleep(.025)
    try:
        return call("production_commit", request=tag, expected=expected)
    except RuntimeError:
        call("production_cancel", request=tag)
        raise


def run_window(timeline, tag, plan, keys, root, active, limit, cancelled, interactions, retry_log):
    relative = active.relative_to(root).as_posix()
    for attempt in (1, 2):
        request = tag if attempt == 1 else f"{tag}-retry"
        try:
            run_job(timeline.call,timeline.expected,request,{"video":plan},keys,relative,limit,
                    cancelled,interactions)
            return attempt
        except WorkerFailed as error:
            status = error.status
            if status.get("detail") != "invalid media: encoded frame extent differs from the program":
                raise
            progress = timeline.call("production_progress",request=request,role="observer")
            with retry_log.open("a") as report:
                report.write(json.dumps(dict(request=request,attempt=attempt,status=status,
                                             progress=progress,expected_frames=plan["frames"]))+"\n")
            if attempt == 2 or active.exists() or cancelled():
                raise


def wait_worker(worker, cancelled):
    while worker.poll() is None:
        if cancelled():
            worker.kill()
            worker.wait()
            raise RenderCancelled("compressed transport")
        time.sleep(.02)
    if worker.returncode:
        raise RuntimeError("stream muxing failed")


@contextmanager
def staging_slot(root, owner):
    if len(owner) != 32 or any(symbol not in "0123456789abcdef" for symbol in owner):
        raise ValueError("invalid staging owner")
    directory = root/f".tom-stream-{owner}-{secrets.token_hex(16)}"
    directory.mkdir(mode=0o700)
    output = directory/"output"
    try:
        yield output
    finally:
        output.unlink(missing_ok=True)
        if directory.exists():
            directory.rmdir()


def render(timeline, root, output, config, audio_tracks, visual_tracks, trace, *,
           request=None, cancelled=lambda: False):
    """Render a pinned project with one rolling compressed window per worker."""
    root = Path(root).resolve()
    target = root / output
    if target.parent != root or target.exists() or config.window_frames < 1:
        raise ValueError("output path, file collision or window budget")
    if config.frame_rate != 30 and config.frame_rate != 60:
        raise ValueError("transport adapter requires an integral 30 or 60 fps grid")
    if config.frames % config.frame_rate or config.window_frames % config.frame_rate:
        raise ValueError("transport adapter expects integer-second window boundaries")
    total = config.frames
    audio_frames = exact(Fraction(total)/config.frame_rate, config.sample_rate)
    audio_keys, mix = timeline.audio(audio_tracks, config.sample_rate, audio_frames)
    layers = timeline.picture(visual_tracks, config.frame_rate)
    mix["aac_bitrate"] = config.audio_bitrate
    owner = timeline.expected.split(":",1)[0]
    request = request or f"timeline-{secrets.token_hex(10)}"
    cap = config.max_output_bytes
    mux = None
    window_peak = 0
    working_peak = 0
    interactions = []
    begun = time.monotonic()
    audio_budget = min(cap, (audio_frames * config.audio_bitrate + 4*config.sample_rate-1)
                            // (4*config.sample_rate) + 1024**2)
    slots = ExitStack()
    try:
        soundtrack, stage, active = [slots.enter_context(staging_slot(root,owner)) for _ in range(3)]
        run_job(timeline.call, timeline.expected, f"{request}-audio", {"audio":mix}, audio_keys,
                str(soundtrack.relative_to(root)), audio_budget, cancelled, interactions)
        log_path = Path(trace).with_suffix(".mux.log")
        mux_args = ["ffmpeg", "-v", "warning", "-nostdin", "-n", "-copyts", "-f", "mpegts", "-i", "pipe:0",
                    "-i", str(soundtrack), "-map", "0:v:0", "-map", "1:a:0", "-c", "copy",
                    "-video_track_timescale", "90000", "-fs", str(cap), "-f", "mp4", str(stage)]
        with log_path.open("wb") as log:
            mux = subprocess.Popen(mux_args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=log)
            with Path(trace).open("w", buffering=1) as report:
                for tip in range(0, total, config.window_frames):
                    end = min(total, tip + config.window_frames)
                    keys = []
                    window = []
                    for layer in layers:
                        left, right = max(tip,layer.start), min(end,layer.end)
                        if left >= right:
                            continue
                        # A source cut and its edit-relative destination share exactly one grid.
                        source = Fraction(layer.source + (0 if layer.still else left-layer.start))/config.frame_rate
                        window.append(dict(input=len(keys), source=clock(source), start_frame=left-tip, end_frame=right-tip,
                                           **layer.properties))
                        keys.append(layer.key)
                    if not keys:
                        raise ValueError("empty visual interval in a program requiring a full video bed")
                    plan = dict(width=config.width, height=config.height, frames=end-tip, rate=clock(config.frame_rate),
                                layers=window, codec="h264_videotoolbox", container="mp4", audio=None,
                                bitrate=config.video_bitrate, hardware_decode=True)
                    tag = f"{request}-window-{tip}"
                    limit = min(cap, max(16*1024**2, config.video_bitrate * config.window_frames //
                                         int(config.frame_rate) // 4))
                    attempts = run_window(timeline,tag,plan,keys,root,active,limit,cancelled,interactions,
                                          Path(trace).with_suffix(".retries.jsonl"))
                    size = active.stat().st_size
                    window_peak = max(window_peak, size)
                    offset = str(tip // config.frame_rate)
                    pack = ["ffmpeg", "-v", "error", "-nostdin", "-i", str(active), "-map", "0:v:0", "-c:v", "copy",
                            "-bsf:v", "h264_mp4toannexb", "-output_ts_offset", offset, "-mpegts_copyts", "1",
                            "-mpegts_flags", "+initial_discontinuity", "-muxdelay", "0", "-muxpreload", "0",
                            "-f", "mpegts", "pipe:1"]
                    with subprocess.Popen(pack, stdout=mux.stdin) as packetizer:
                        wait_worker(packetizer,cancelled)
                    work_bytes = size + soundtrack.stat().st_size
                    working_peak = max(working_peak, work_bytes)
                    active.unlink()
                    report.write(json.dumps(dict(start=tip, end=end, input_count=len(keys), bytes=size,
                        intermediate_compressed_bytes=work_bytes, at_seconds=time.monotonic()-begun,
                        argv=pack, plan=plan, inputs=keys, attempts=attempts)) + "\n")
            mux.stdin.close()
            wait_worker(mux,cancelled)
        probe = ["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(stage)]
        streams = json.loads(subprocess.check_output(probe))["streams"]
        picture, audio = streams
        if (picture["width"], picture["height"], int(picture["nb_frames"])) != (config.width, config.height, total):
            raise RuntimeError("incomplete staged visual output")
        audio_extent = int(audio["duration_ts"])*Fraction(audio["time_base"])
        if abs(audio_extent - Fraction(total)/config.frame_rate)*config.sample_rate > 1:
            raise RuntimeError("staged audio differs from the configured sample extent")
        if cancelled():
            raise RenderCancelled("publication")
        tag = f"{request}-final"
        input_keys = sorted(set(audio_keys) | {layer.key for layer in layers})
        adoption = dict(expected=timeline.expected,inputs=input_keys,
                        temporary=stage.relative_to(root).as_posix(),
                        file=target.relative_to(root).as_posix(),max_bytes=cap)
        timeline.call("production_adopt_output",request=tag,spec=adoption)
        finish_job(timeline.call,timeline.expected,tag,cancelled,interactions)
        return dict(seconds=time.monotonic()-begun, output=target.as_posix(), mux_argv=mux_args, probe=probe,
                    publication=dict(request=tag,spec=adoption),
                    windows=(total+config.window_frames-1)//config.window_frames,
                    max_window_bytes=window_peak, aac_bytes=soundtrack.stat().st_size,
                    max_temporary_compressed_bytes=working_peak, control_samples=len(interactions),
                    control_p95_ms=sorted(interactions)[(95*len(interactions)+99)//100-1],
                    control_latency_ms=interactions, output_bytes=target.stat().st_size,
                    layers=len(layers), audio_clips=len(mix["clips"]),
                    streams=streams, owner_revision=timeline.expected)
    finally:
        try:
            if mux is not None and mux.poll() is None:
                mux.kill()
                mux.wait()
        finally:
            slots.close()
