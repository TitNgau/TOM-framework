#!/usr/bin/env python3
"""Read signed 16-bit mono samples from a Sun AU file."""

import json
import struct
import sys


MAX_SAMPLES = 65_536
MAX_FILE_BYTES = 256 * 1024
HEADER = struct.Struct(">6I")
MANIFEST = {
    "id": "independent.au",
    "version": "1",
    "implementation": "1",
    "kind": "resource",
    "format": "au",
    "max_samples": MAX_SAMPLES,
}


def read_resource(request):
    values = request.get("bytes") if isinstance(request, dict) else None
    if not isinstance(values, list) or len(values) > MAX_FILE_BYTES:
        raise ValueError("expected an AU byte array of at most 256 KiB")
    if any(type(value) is not int or not 0 <= value <= 255 for value in values):
        raise ValueError("AU byte array contains an invalid byte")

    data = bytes(values)
    if len(data) < HEADER.size:
        raise ValueError("incomplete AU header")
    magic, offset, length, encoding, rate, channels = HEADER.unpack_from(data)
    if magic != 0x2E736E64:
        raise ValueError("invalid AU magic")
    if encoding != 3 or channels != 1:
        raise ValueError("AU input must use signed 16-bit mono PCM")
    if not 8000 <= rate <= 192000:
        raise ValueError("AU sample rate is outside 8000–192000 Hz")
    if offset < HEADER.size or offset + length != len(data):
        raise ValueError("invalid AU data offset or length")
    if length % 2 or not 1 <= length // 2 <= MAX_SAMPLES:
        raise ValueError("AU input must contain 1–65536 complete samples")

    samples = [sample for (sample,) in struct.iter_unpack(">h", data[offset:])]
    return {"rate": rate, "samples": samples}


def main():
    try:
        if sys.argv[1:] == ["describe"]:
            result = MANIFEST
        elif sys.argv[1:] == ["read"]:
            result = read_resource(json.load(sys.stdin))
        else:
            raise ValueError("expected describe or read")
        print(json.dumps(result, separators=(",", ":")))
    except (UnicodeError, ValueError) as error:
        print(f"independent.au: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
