#!/usr/bin/env python3
"""Report the exact absolute peak of signed 16-bit mono PCM."""

import json
import sys


MAX_SAMPLES = 65_536
MANIFEST = {
    "id": "independent.peak",
    "version": "1",
    "implementation": "1",
    "kind": "operation",
    "format": "s16le-mono",
    "max_samples": MAX_SAMPLES,
}


def run_operation(request):
    if not isinstance(request, dict):
        raise ValueError("expected a rate and sample array")
    rate = request.get("rate")
    samples = request.get("samples")
    if type(rate) is not int or rate <= 0:
        raise ValueError("sample rate must be a positive integer")
    if not isinstance(samples, list) or not 1 <= len(samples) <= MAX_SAMPLES:
        raise ValueError("expected 1–65536 mono samples")
    if any(type(sample) is not int or not -32768 <= sample <= 32767 for sample in samples):
        raise ValueError("samples must be signed 16-bit integers")

    peak = max(abs(sample) for sample in samples)
    return {"type": "independent.peak.v1", "payload": {"peak": {"$number": str(peak)}}}


def main():
    try:
        if sys.argv[1:] == ["describe"]:
            result = MANIFEST
        elif sys.argv[1:] == ["run"]:
            result = run_operation(json.load(sys.stdin))
        else:
            raise ValueError("expected describe or run")
        print(json.dumps(result, separators=(",", ":")))
    except (UnicodeError, ValueError) as error:
        print(f"independent.peak: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
