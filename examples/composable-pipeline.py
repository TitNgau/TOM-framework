#!/usr/bin/env python3
"""Run an independently compiled Rust Computation and verify its WAVE output."""
import argparse
from pathlib import Path
import shutil
import struct
import subprocess
import wave

from local_sdk import ROOT, hash_file, new_output, show_result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("continuous_difference", type=Path)
    parser.add_argument("new_output_directory")
    args = parser.parse_args()
    out = new_output(args.new_output_directory)
    source = out / "mono.wav"
    target = out / "difference.wav"
    shutil.copyfile(ROOT / "fixtures/media/mono.wav", source)
    original = hash_file(source)
    completed = subprocess.run([args.continuous_difference.resolve(), source, target], check=True,
                               capture_output=True, text=True)
    with wave.open(str(source), "rb") as wav:
        assert wav.getnchannels() == 1 and wav.getsampwidth() == 2
        n = wav.getnframes()
        samples = struct.unpack(f"<{n}h", wav.readframes(n))
    differences = [(sample - prior) / 32768.0 for prior, sample in zip((0,) + samples[:-1], samples)]
    decoded = subprocess.check_output(["ffmpeg", "-v", "error", "-nostdin", "-i", target,
                                       "-f", "f32le", "-c:a", "pcm_f32le", "pipe:1"])
    assert decoded == struct.pack(f"<{n}f", *differences)
    assert hash_file(source) == original
    show_result({"example": "composable-pipeline", "output": target.name, "verified_samples": n,
                 "source_unchanged": True, "project_required": False, "rust_receipt": completed.stdout.strip()})


if __name__ == "__main__":
    main()
