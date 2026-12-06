#!/bin/bash
# Build an optional VST3 worker against a locally prepared Steinberg SDK.
set -euo pipefail
if [[ $# != 2 ]]; then
    echo "usage: bash adapters/vst3/build.sh VST3_SDK_3.8.1_BUILD_84 NEW_BUILD_DIR" >&2
    exit 2
fi
sdk="$(cd "$1" && pwd)"
out="$2"
src="$(cd "$(dirname "$0")" && pwd)"
if [[ ! -f "$sdk/cmake/modules/SMTG_VST3_SDK.cmake" || ! -d "$sdk/public.sdk/source/vst/hosting" ]]; then
    echo "VST3 SDK source and submodules are required (v3.8.1_build_84)." >&2
    exit 2
fi
if [[ -e "$out" ]]; then
    echo "Choose a new, independent VST3 build directory." >&2
    exit 2
fi
cmake -S "$src" -B "$out" -DVST3_SDK="$sdk" -DCMAKE_BUILD_TYPE=Release >&2
cmake --build "$out" --config Release --target tom-vst3-worker --parallel 4 >&2
worker="$(cd "$out/bin/Release" && pwd)/tom-vst3-worker"
test -x "$worker"
printf '%s\n' "$worker"
