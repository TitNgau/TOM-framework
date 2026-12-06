#!/usr/bin/env bash
# Source-only checks. Run from a clean tree with Rust, Python, FFmpeg and FFprobe installed.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d /tmp/tom-check.XXXXXX)
trap 'rm -rf "$work"' EXIT
export PYTHONDONTWRITEBYTECODE=1

rustc --version
cargo --version
python3 --version
ffmpeg -version
ffprobe -version

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo build --locked --release --workspace
cargo test --locked --workspace
cargo test --locked --manifest-path extensions/device-endpoint/Cargo.toml \
  --target-dir "$work/endpoint-target"
cargo build --locked --release --manifest-path extensions/continuous-difference/Cargo.toml \
  --target-dir "$work/extension-target"

target="${CARGO_TARGET_DIR:-target}"
test -x "$target/release/tom"
python3 examples/content-driven-editing.py "$target/release/tom" "$work/content"
python3 examples/reuse-description.py "$target/release/tom" "$work/reuse"
python3 examples/composable-pipeline.py \
  "$work/extension-target/release/continuous-difference" "$work/pipeline"
python3 examples/check-compatibility.py "$target/release/tom" "$work/compat"
