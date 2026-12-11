#!/usr/bin/env bash
# Check the release contracts on generated fixtures. Full-scale cases have their own gate.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ "$#" -eq 0 ]; then
    scratch="$(mktemp -d /tmp/tom-2-check.XXXXXX)"
    trap 'rm -rf -- "$scratch"' EXIT
    out="$scratch/native"
else
    out="$1"
fi
repo="$PWD"
build="${CARGO_TARGET_DIR:-$repo/target}/release"
bash tools/check-1.0.sh
bash tools/check-general-media.sh "$out" --clients-only
cargo build --locked --release -p tom-sdk --example native_closure
python3 examples/general-media/closure.py "$out" --tom "$build/tom" --phase release
python3 examples/general-media/targeted_review.py smoke "$out/smoke" --tom "$build/tom"
python3 - "$build" <<'PYVERSIONS'
import json
from pathlib import Path
import subprocess
import sys
import tomllib

with open("Cargo.toml", "rb") as manifest:
    expected = tomllib.load(manifest)["workspace"]["package"]["version"]
for tool in ("tom", "tom-exchange"):
    reported = json.loads(subprocess.check_output([Path(sys.argv[1]) / tool, "--version"]))
    assert reported == {"version": expected}, (tool, reported, expected)
    print(f"{tool} {expected}")
PYVERSIONS
