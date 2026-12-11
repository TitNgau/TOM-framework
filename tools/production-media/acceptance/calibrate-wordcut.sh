#!/bin/bash
# Run the installed release against generated, disposable inputs and output.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
sandbox="$(mktemp -d /private/tmp/tom-wordcut-calibration.XXXXXX)"
printf '%s\n' "$sandbox"
mkdir "$sandbox/temp"
cp "$repo/evidence/production-media/wordcut-2.0.12/bench.mjs" "$sandbox/bench.mjs"
export TMPDIR="$sandbox/temp"
export TOM_WORDCUT_TRACE="$sandbox/argv.jsonl"
env -u WORDCUT_MEDIA_HW -u WORDCUT_LINEAR_AUDIO -u WORDCUT_EXPORT_PROFILE -u NODE_OPTIONS \
  node --require "$repo/tools/production-media/acceptance/trace-wordcut.cjs" "$sandbox/bench.mjs" \
  >"$sandbox/result.log" 2>&1
wc_resources="/Applications/WordCut.app/Contents/Resources"
{
  sw_vers
  sysctl hw.model hw.ncpu hw.memsize
  node --version
  /usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' /Applications/WordCut.app/Contents/Info.plist
  "$wc_resources/NativeResources/ffmpeg/ffmpeg" -version
  shasum -a 256 "$wc_resources/NativeResources/ffmpeg/ffmpeg" "$wc_resources/local-engine/native-services.cjs"
} >"$sandbox/environment.log"
(cd "$sandbox" && shasum -a 256 pattern.mp4 test-1080p.mp4 test-audio.wav video-first.mp4 \
  video-repeat.mp4 mp3-audio-first.mp3 mp3-audio-repeat.mp3 mp3-from-video.mp3 > SHA256SUMS)
