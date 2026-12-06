#!/usr/bin/env python3
"""Generate E02's synthetic fixtures with Python stdlib and external FFmpeg.

Zero-based video index n: each 64x48 YUV420P frame is flat limited-range
BT.709 luma 48 + 2*n (AV25 frame 25: 208), with U=V=128. Every 12th
frame is a keyframe; no B-frames. AV25: 50 frames at 25 fps (2 s);
NTSC: 60 frames at 30000/1001 fps (1001/500 s).

Mono WAV: 88200 signed 16-bit samples at 44100 Hz, value +8192 except
sample 1024 (-16384) and sample 86000 (+16384). AV25: 96000 stereo signed
16-bit samples per channel at 48000 Hz, ALAC; L=+4096 and R=-8192 except
sample 48000, where L=+24576 and R=-16384. Divide by 32768 for float PCM.

The same build should generate byte-identical files. Different encoder
builds may change the compressed bytes, not the decoded marker contract.
"""

import argparse
import hashlib
import os
from pathlib import Path
import shlex
import struct
import subprocess
import tempfile
import wave


WIDTH, HEIGHT = 64, 48
FIXTURES = Path(__file__).resolve().parent


def run(args):
    print(shlex.join(args), flush=True)
    subprocess.run(args, check=True)


def write_mono(path):
    samples = [8192] * 88200
    samples[1024] = -16384
    samples[86000] = 16384
    with wave.open(str(path), "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(44100)
        wav.writeframes(struct.pack(f"<{len(samples)}h", *samples))


def write_video(path, count, av25):
    pixels = WIDTH * HEIGHT
    chroma = bytes([128]) * (pixels // 2)
    with path.open("wb") as output:
        for n in range(count):
            y = 208 if av25 and n == 25 else 48 + 2 * n
            output.write(bytes([y]) * pixels + chroma)


def write_stereo(path):
    baseline = struct.pack("<hh", 4096, -8192)
    impulse = struct.pack("<hh", 24576, -16384)
    path.write_bytes(baseline * 48000 + impulse + baseline * 47999)


def encode(ffmpeg, scratch, dest, count, fps, timescale, av25=False):
    raw_video = scratch / "frames.yuv"
    write_video(raw_video, count, av25)
    args = [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-nostdin", "-n",
        "-f", "rawvideo", "-pixel_format", "yuv420p", "-video_size",
        f"{WIDTH}x{HEIGHT}", "-framerate", fps,
        # Tag raw input too: otherwise FFmpeg may rescale its default matrix to BT.709.
        "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709",
        "-color_trc", "bt709", "-i", str(raw_video),
    ]
    if av25:
        raw_audio = scratch / "stereo.s16le"
        write_stereo(raw_audio)
        args += ["-f", "s16le", "-ar", "48000", "-ac", "2", "-i", str(raw_audio)]
    args += [
        "-map", "0:v:0", "-c:v", "libx264", "-preset", "medium", "-crf", "0",
        "-pix_fmt", "yuv420p", "-x264-params", "keyint=12:min-keyint=12:scenecut=0:bframes=0",
        "-threads:v", "1", "-color_range", "tv", "-colorspace", "bt709",
        "-color_primaries", "bt709", "-color_trc", "bt709", "-fps_mode", "passthrough",
        "-video_track_timescale", timescale,
    ]
    if av25:
        args += ["-map", "1:a:0", "-c:a", "alac", "-sample_fmt", "s16p", "-threads:a", "1"]
    args += ["-map_metadata", "-1", "-fflags", "+bitexact", "-movflags", "+faststart", str(dest)]
    run(args)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ffmpeg", default=os.environ.get("TOM_FFMPEG", "ffmpeg"))
    parser.add_argument("--output", type=Path, default=FIXTURES)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="tom-media-fixtures-") as tmp:
        scratch = Path(tmp)
        write_mono(scratch / "mono.wav")
        encode(args.ffmpeg, scratch, scratch / "av25.mp4", 50, "25", "12800", av25=True)
        encode(args.ffmpeg, scratch, scratch / "ntsc.mp4", 60, "30000/1001", "30000")
        for name in ("mono.wav", "av25.mp4", "ntsc.mp4"):
            data = (scratch / name).read_bytes()
            with (args.output / name).open("xb") as output:
                output.write(data)
            print(f"{hashlib.sha256(data).hexdigest()}  {name} ({len(data)} bytes)")


if __name__ == "__main__":
    main()
