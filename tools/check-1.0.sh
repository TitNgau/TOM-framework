#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out="$(mktemp -d /tmp/tom-1-quickstart.XXXXXX)"
trap 'rm -rf -- "$out"' EXIT

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --release --workspace --all-targets
cargo build --locked --release --workspace
release="${CARGO_TARGET_DIR:-target}/release"
python3 examples/ocpr-quickstart/run.py --tom "$release/tom" \
    --tom-exchange "$release/tom-exchange" --out "$out/ocpr"
document="$out/ocpr/original/transcript.tom"
"$release/tom-exchange" validate "$document"
"$release/tom-exchange" roundtrip "$document" "$out/rust-roundtrip.tom"
python3 tools/tom-exchange/tom_text_exchange.py roundtrip "$document" "$out/python-roundtrip.tom"
cmp "$document" "$out/rust-roundtrip.tom"
cmp "$document" "$out/python-roundtrip.tom"
cargo run --locked --release -p tom-sdk --example read_exchange -- \
    "$out/ocpr/original/transcript.tom" text "$out/ocpr/outputs/composite.tomc"
