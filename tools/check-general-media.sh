#!/usr/bin/env bash
# Builds the SDK, runs the three consumers and retains raw local evidence.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:?usage: bash tools/check-general-media.sh NEW_EVIDENCE_DIRECTORY [--clients-only]}"
case "${2:-}" in
    "") full=true ;;
    --clients-only) full=false ;;
    *) printf 'Unsupported check-general-media mode: %s\n' "$2" >&2; exit 2 ;;
esac
mkdir -m 700 "$out"
out="$(cd "$out" && pwd -P)"
cargo build --locked --release -p tom-cli -p tom-sdk --bin tom --example general_media
build="$(cd "${CARGO_TARGET_DIR:-target}/release" && pwd -P)"
tom="$build/tom"
python3 examples/general-media/accept.py prepare "$out"
python3 - "$build/examples/general_media" "$out" <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys
import time

binary, root = sys.argv[1], Path(sys.argv[2])
start = time.monotonic()
with (root / "rust.log").open("w") as log:
    child = subprocess.Popen([binary, root], stdout=log, stderr=subprocess.STDOUT)
    _, status, usage = os.wait4(child.pid, 0)
    child.returncode = os.waitstatus_to_exitcode(status)
peak = usage.ru_maxrss if os.uname().sysname == "Darwin" else usage.ru_maxrss * 1024
usage = {"exit": child.returncode, "wall_s": time.monotonic() - start, "peak_rss_bytes": peak}
(root / "rust-resources.json").write_text(json.dumps(usage) + "\n")
if child.returncode:
    raise SystemExit((root / "rust.log").read_text())
receipts = json.loads((root / "rust.json").read_text())
assert receipts["s24-gain"]["ms"] <= 30_000 and peak <= 128 * 2**20, usage
print(json.dumps(usage))
PY
python3 examples/general-media/accept.py verify "$out" --tom "$tom" | tee "$out/python.log"
if "$full"; then
    for phase in organization recovery media long visual; do
        python3 examples/general-media/extended.py "$phase" "$out" --tom "$tom" | tee "$out/$phase.log"
    done
fi
if [ -n "${TOM_REFERENCE_BIN:-}" ]; then
    "$TOM_REFERENCE_BIN" init "$out/reference" > "$out/reference-init.json"
    "$tom" status "$out/reference" > "$out/reference-readback.json"
fi
"$tom" --version > "$out/version.json"
