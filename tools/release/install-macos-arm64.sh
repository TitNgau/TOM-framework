#!/usr/bin/env bash
# Run from the extracted macOS archive. The helper libraries stay external.
set -euo pipefail
archive="$(cd "$(dirname "$0")" && pwd -P)"
prefix="${1:?Usage: bash install-macos-arm64.sh INSTALL_PREFIX}"
[[ "$(uname -s)/$(uname -m)" == Darwin/arm64 ]] || { echo "Apple Silicon macOS required." >&2; exit 1; }

for tool in ffmpeg ffprobe cc codesign install_name_tool otool; do
    command -v "$tool" >/dev/null || { echo "Install ffmpeg and lame with Homebrew and run xcode-select --install. Missing $tool." >&2; exit 1; }
done
ffmpeg -hide_banner -protocols | awk '$1 == "fd" {found=1} END {exit !found}' ||
    { echo "FFmpeg must support the fd protocol." >&2; exit 1; }
ffmpeg -hide_banner -encoders | awk '$2 == "h264_videotoolbox" {found=1} END {exit !found}' ||
    { echo "FFmpeg must support h264_videotoolbox." >&2; exit 1; }
ffprobe -version >/dev/null

ffmpeg_prefix="${TOM_FFMPEG_PREFIX:-}"
lame_prefix="${TOM_LAME_PREFIX:-}"
if [[ -z "$ffmpeg_prefix" ]]; then ffmpeg_prefix="$(brew --prefix ffmpeg)"; fi
if [[ -z "$lame_prefix" ]]; then lame_prefix="$(brew --prefix lame)"; fi
if [[ ! -r "$ffmpeg_prefix/include/libavformat/avformat.h" ]]; then
    echo "FFmpeg headers are required to compile the frame reader. Check TOM_FFMPEG_PREFIX." >&2
    exit 1
fi
if [[ ! -r "$lame_prefix/lib/libmp3lame.0.dylib" ]]; then
    echo "libmp3lame.0.dylib is required. Check TOM_LAME_PREFIX." >&2
    exit 1
fi

(cd "$archive" && shasum -a 256 -c SHA256SUMS >/dev/null)
mkdir -p "$prefix/bin"
for name in tom tom-exchange tom-frame-reader tom-mp3-writer; do
    if [[ -e "$prefix/bin/$name" || -L "$prefix/bin/$name" ]]; then
        echo "Choose a new installation prefix. Already present: $prefix/bin/$name" >&2
        exit 1
    fi
done
stage="$(mktemp -d "$prefix/.tom-install.XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
cp "$archive"/bin/* "$stage/"
TOM_FFMPEG_PREFIX="$ffmpeg_prefix" bash "$archive/tools/production-media/build-frame-reader.sh" "$stage/tom-frame-reader"
if otool -L "$stage/tom-frame-reader" | awk '$1 ~ /^@rpath\// {found=1} END {exit !found}'; then
    install_name_tool -add_rpath "$ffmpeg_prefix/lib" "$stage/tom-frame-reader"
fi
install_name_tool -add_rpath "$lame_prefix/lib" "$stage/tom-mp3-writer"
for helper in "$stage/tom-frame-reader" "$stage/tom-mp3-writer"; do
    codesign --force --sign - --timestamp=none "$helper"
done
for binary in "$stage"/*; do
    codesign --verify --strict "$binary"
done
"$stage/tom" --version
"$stage/tom-exchange" --version
mv -n "$stage"/* "$prefix/bin/"
printf 'Installed TOM Framework in %s/bin\n' "$prefix"
