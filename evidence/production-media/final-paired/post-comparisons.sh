#!/usr/bin/env bash
set -u
t=/private/tmp/tom-pme-dev-20261211
r=/private/tmp/tom-pme0-20261211/runs
wc=/private/tmp/tom-wordcut-calibration.cWf0u5
tm="$t/target/release/tom"
tests=tools/production-media/acceptance
status="$t/runs/post-comparisons.tsv"
while ! awk -F '\t' '$2=="uhd30" && $3!="start" {recorded=1} END {exit !recorded}' "$t/runs/final-comparisons/run-state.tsv"; do
    if ! kill -0 17622 2>/dev/null; then
        exit 1
    fi
    sleep 15
done
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
export CARGO_HOME="$t/cargo-home" CARGO_TARGET_DIR="$t/target" CARGO_NET_OFFLINE=true
export PATH="/private/tmp/tom-v100-release/rustup/toolchains/1.89.0-aarch64-apple-darwin/bin:$PATH"
export TOM_F4_CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
export TOM_F4_NODE_MODULES="$t/chromium-deps/node_modules"
export TOM_F5_CORE_OUT="$t/runs/coreaudio-continuous-final"
run() {
    local name="$1" result
    shift
    printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" "$name" >>"$status"
    "$@" >"$t/logs/$name.log" 2>&1
    result=$?
    printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$name" "$result" >>"$status"
    return "$result"
}
run build-final-integrated cargo build --locked --release --workspace || exit 1
run front-index-smoke python3 "$tests/fast_start_smoke.py" "$tm" "$wc/test-1080p.mp4" "$t/runs/front-index-smoke"
run wordcut-faststart-final python3 "$tests/wordcut.py" "$tm" "$wc" "$t/runs/wordcut-faststart-final" --repetitions 5 --direct
run picture-matrix-exit-clock python3 "$tests/video_matrix.py" "$tm" "$r" "$t/runs/picture-matrix-exit-clock" --duration 60 --rounds 3
run regression-final-38 bash tools/check-2.0.sh "$t/runs/v2-gate-fast-start"
run regression-final-chromium cargo test --locked --release -p tom-sdk --test f4_cancel real_chromium_is_reaped_when_public_rust_request_is_cancelled -- --ignored --nocapture
run regression-final-continuous cargo test --locked --release -p tom-sdk --test f5_continuous minute_outputs_and_twenty_minute_bounded_history -- --ignored --nocapture
run regression-final-coreaudio cargo check --locked -p tom-cli --features coreaudio
run source-pairs-final python3 "$tests/source_pairs.py" "$tm" "$r" "$t/runs/source-pairs-final" --repetitions 3
run derived-media-final python3 "$tests/derived_media.py" "$tm" "$r" "$t/runs/derived-media-final"
run final-clippy cargo clippy --locked --workspace --all-targets -- -D warnings
