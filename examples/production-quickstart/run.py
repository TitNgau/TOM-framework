#!/usr/bin/env python3
"""Create, edit, preview, save and export a self-contained TOM media project."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [
    str(ROOT / "tools/production-media/acceptance"),
    str(ROOT / "adapters/ffmpeg"),
]
from authority import placement
from common import Server, bind, revision, setup
from derivatives import DerivativeCache
from exports import layer, rect
from program_preview import export, take_at


def position(start, end):
    return {"Time": [[str(point), "1"] for point in (start, end)]}


def ffmpeg(*args):
    return subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", *args])


def run(tom, root, adapter=None):
    root.mkdir()
    picture, sound = root / "picture.mp4", root / "source.wav"
    ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=6",
           "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709",
           "-color_trc", "bt709", "-c:v", "h264_videotoolbox", "-b:v", "2M", picture)
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=6",
           "-c:a", "pcm_s16le", sound)
    project = root / "edit"
    setup(tom, project, {p.name: p for p in (picture, sound)})
    sdk = Server(tom, project)
    try:
        discovery = sdk.call("production_discover")
        assert discovery["contract"] == "tom.production/1"
        visual = bind(sdk, picture.name)[0]
        audio = bind(sdk, sound.name, channel=0)[0]
        time_frame = sdk.call("production_time_frame", key=visual, at=[3, 2], role="reader")
        assert time_frame["frame"] == 45
        frame = sdk.call("production_frame", key=visual, frame="45", role="reader")
        receipt = sdk.call("production_audio_range", key=audio, start="12000", end="24000")
        pcm = ffmpeg("-i", sound, "-af", "atrim=start_sample=12000:end_sample=24000", "-f", "s16le", "-")
        assert receipt["sha256"] == hashlib.sha256(pcm).hexdigest()

        def video(at, end, source):
            return placement("picture", visual, position(at, end),
                             {"VisualTime": position(source, source + end - at)["Time"]})

        def edit(action, edits):
            sdk.call("general_action", label={"scope": "picture-edit", "action": action},
                     expected=revision(sdk), edits=edits)

        sdk.call("edit", expected=revision(sdk), edits=[
            {"CreateDomain": {"id": name, "domain": "Timeline"}} for name in ("picture", "sound")
        ] + [
            {"CreatePlacement": {"id": "head", "spec": {
                "domain": "picture", "object": visual,
                "position": {"Time": [[0, 1], [4, 1]]}, "source": {"VisualTime": [[0, 1], [4, 1]]},
            }}},
            {"CreatePlacement": {"id": "sound-bed", "spec": {
                "domain": "sound", "object": audio,
                "position": {"Time": [[0, 1], [4, 1]]}, "source": {"AudioSamples": {"start": 0, "end": 192000}},
            }}},
        ])
        edit("cut", [
            {"ChangePlacement": {"id": "head", "spec": video(0, 2, 0)}},
            {"CreatePlacement": {"id": "tail", "spec": video(2, 4, 2)}},
        ])
        edit("trim-reorder", [
            {"ChangePlacement": {"id": "head", "spec": video(2, 4, 0)}},
            {"ChangePlacement": {"id": "tail", "spec": video(0, 2, 3)}},
        ])
        moved = sdk.call("general_instance", id="tail")
        sdk.call("general_undo", scope="picture-edit", expected=revision(sdk))
        assert sdk.call("general_instance", id="tail") != moved
        sdk.call("general_redo", scope="picture-edit", expected=revision(sdk))
        restored = sdk.call("general_instance", id="tail")
        assert restored["spec"] == moved["spec"]

        # The host freezes the edited ranges on the output grid and adds an inset.
        layers = []
        for name in ("tail", "head"):
            use = sdk.call("general_instance", id=name)["spec"]
            points = (Fraction(int(num), int(den)) for num, den in use["position"]["Time"])
            first, end = (int(point * 30) for point in points)
            num, den = use["source"]["VisualTime"][0]
            segment = layer(0, 0, end, rect(0, 0, 640, 360))
            layers.append(dict(segment, source=[int(num), int(den)], start_frame=first))
        layers.append(layer(0, 1, 120, rect(460, 250, 160, 90), opacity=.75))
        video_plan = dict(width=640, height=360, rate=[30, 1], frames=120, layers=layers,
                          audio=dict(input=1, source=[0, 1], gain=.5),
                          codec="h264_videotoolbox", container="mp4", bitrate=2_000_000)
        program = sdk.call("production_save_program", expected=revision(sdk),
                           spec={"inputs": [visual, audio], "program": {"video": video_plan}})
        sdk.call("save")
    finally:
        sdk.close()

    sdk = Server(tom, project)
    try:
        cache = DerivativeCache(sdk.call, project, cache_bytes=1024 * 1024, tile_bytes=128 * 1024)
        thumb = cache.thumbnail(visual, 45, 160, 90)
        waveform = cache.waveform(audio, 0, 48000, 480)
        (root / "thumbnail.png").write_bytes(thumb.data)
        (root / "waveform.f64le").write_bytes(waveform.data)
        sdk.call("production_preview_rendered", request="preview",
                 spec=dict(computation=program["key"], first_frame=0, end_frame=120))
        preview = take_at(sdk, "preview", 30)
        assert preview["ordinal"] == 30 and preview["audio"]["first_sample"] == 48000
        assert sdk.call("production_preview_close", request="preview")["closed"]
        export(sdk, "publish", program, "edit.mp4")
        mp3 = sdk.call("production_save_program", expected=revision(sdk), spec={
            "inputs": [audio],
            "program": {"audio_file": dict(input=0, sample=0, extent=48000, rate=48000,
                                           channels="downmix_mono", encoding={"mp3_abr": {"kbps": 160}})},
        })
        export(sdk, "publish-audio", mp3, "audio.mp3")
    finally:
        sdk.close()

    output = project / "edit.mp4"
    # Independent decode verifies all 120 frames and the expected Audio stream.
    decoded = ffmpeg("-i", output, "-map", "0:v:0", "-f", "framemd5", "-")
    assert len([row for row in decoded.splitlines() if not row.startswith(b"#")]) == 120
    assert len(ffmpeg("-i", output, "-map", "0:a:0", "-f", "s16le", "-")) >= 4 * 48000 * 2
    assert len(ffmpeg("-i", project / "audio.mp3", "-f", "s16le", "-")) == 48000 * 2
    with output.open("rb") as stream:
        checksum = hashlib.file_digest(stream, "sha256").hexdigest()
    report = dict(output=str(output), visual=visual, audio=audio,
                  indexed_frame=time_frame, original_frame_sha256=frame["sha256"],
                  preview=preview, output_sha256=checksum)
    if adapter:
        alternate = root / "alternate"
        setup(tom, alternate, {sound.name: sound})
        report["custom_backend"] = json.loads(subprocess.check_output([adapter, alternate]))
    (root / "verified.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tom", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="new directory with a short path")
    parser.add_argument("--adapter", type=Path, help="optional built production_adapter Rust example")
    options = parser.parse_args()
    run(options.tom.resolve(), options.out.resolve(), options.adapter.resolve() if options.adapter else None)
