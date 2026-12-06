#!/usr/bin/env python3
"""Wrap interleaved little-endian Float32 PCM in RIFF/WAVE and verify decoded bytes."""
import argparse
from hashlib import sha256, file_digest
from pathlib import Path
import shutil
import struct
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pcm", type=Path)
    parser.add_argument("wav", type=Path)
    parser.add_argument("--rate", type=int, default=48000)
    parser.add_argument("--channels", type=int, default=2)
    parser.add_argument("--ffmpeg", default="ffmpeg")
    args = parser.parse_args()
    size = args.pcm.stat().st_size
    align = args.channels * 4
    if not (0 < align <= 65535 and 0 < args.rate * align <= 0xffffffff
            and 0 < size <= 0xffffffff - 36 and size % align == 0):
        parser.error("invalid channel/rate, RIFF size or interleaved Float32 frame alignment")
    header = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", size+36, b"WAVE", b"fmt ", 16, 3,
                         args.channels, args.rate, args.rate * align, align, 32, b"data", size)
    with args.pcm.open("rb") as pcm, args.wav.open("xb") as wav:
        try:
            wav.write(header)
            shutil.copyfileobj(pcm, wav)
            wav.flush()
            pcm.seek(0)
            source_hash = file_digest(pcm, "sha256").hexdigest()
            command = [args.ffmpeg, "-nostdin", "-v", "error", "-i", str(args.wav),
                       "-vn", "-f", "f32le", "-c:a", "pcm_f32le", "pipe:1"]
            with subprocess.Popen(command, stdout=subprocess.PIPE) as decoder:
                decoded = sha256()
                count = 0
                while block := decoder.stdout.read(1024 * 1024):
                    decoded.update(block)
                    count += len(block)
                if decoder.wait() or count != size or decoded.hexdigest() != source_hash:
                    raise ValueError("decoded PCM differs from source")
        except BaseException:
            args.wav.unlink()
            raise
    print(f"{size // align} frames, {args.channels} channels, {args.rate} Hz, SHA-256 {source_hash}")


if __name__ == "__main__":
    main()
