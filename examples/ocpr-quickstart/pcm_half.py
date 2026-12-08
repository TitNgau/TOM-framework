#!/usr/bin/env python3
"""Independent example worker for the existing checked S16LE extension port."""
import json
import sys

if sys.argv[1:] == ["describe"]:
    print(json.dumps({
        "id": "fixture.half", "version": "1", "implementation": "1",
        "kind": "computation", "format": "s16le-mono", "max_samples": 512,
        "computation": {"comparison": "Exact", "information_loss": True},
    }))
elif sys.argv[1:] == ["run"]:
    data = json.load(sys.stdin)
    samples = data["samples"]
    if not 0 < len(samples) <= 512 or any(type(n) is not int or not -32768 <= n < 32768 for n in samples):
        raise ValueError("expected bounded S16LE")
    print(json.dumps({"rate": data["rate"], "samples": [
        n // 2 if n >= 0 else -(-n // 2) for n in samples
    ]}))
else:
    raise SystemExit("expected describe or run")
