#!/usr/bin/env bash
# Run the first-stage capabilities and the second-stage public closure on synthetic inputs.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:?usage: bash tools/check-native-closure.sh NEW_EVIDENCE_DIRECTORY}"
cargo build --locked --release --workspace
cargo build --locked --release -p tom-sdk --example native_closure
build="$(cd "${CARGO_TARGET_DIR:-target}/release" && pwd -P)"
bash tools/check-general-media.sh "$out"
out="$(cd "$out" && pwd -P)"
python3 examples/general-media/closure.py "$out" --tom "$build/tom" | tee "$out/closure.log"
