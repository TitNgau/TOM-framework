#!/usr/bin/env python3
"""Generate or check the deterministic, headerless F1 audio fixture."""

import argparse
import hashlib
import pathlib
import struct

SAMPLE_RATE = 48_000
FRAMES = 4 * SAMPLE_RATE
MARKERS = {0: 12345, 48_000: -23456, 72_000: 30000, 120_000: -30000, FRAMES - 1: 2345}
DEFAULT_PATH = pathlib.Path(__file__).with_name("markers.s16le")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare without modifying the file")
    parser.add_argument("path", type=pathlib.Path, nargs="?", default=DEFAULT_PATH)
    args = parser.parse_args()
    data = b"".join(
        struct.pack("<h", MARKERS.get(i, ((i * 97) % 2048) - 1024))
        for i in range(FRAMES)
    )
    if args.check:
        if args.path.read_bytes() != data:
            parser.exit(1, "fixture differs from the deterministic PCM recipe\n")
    else:
        with args.path.open("xb") as fixture:
            fixture.write(data)
    print(f"{FRAMES} samples at {SAMPLE_RATE} Hz; {len(data)} bytes; sha256={hashlib.sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
