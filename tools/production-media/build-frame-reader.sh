#!/usr/bin/env bash
set -euo pipefail
destination=${1:?output executable required}
root=$(cd -- "$(dirname -- "$0")/../.." && pwd -P)
if [[ -n ${TOM_FFMPEG_PREFIX:-} ]]; then
  libflags=("-I$TOM_FFMPEG_PREFIX/include" "-L$TOM_FFMPEG_PREFIX/lib" -lavformat -lavcodec -lavutil -lswscale)
else
  read -r -a libflags <<< "$(pkg-config --cflags --libs libavformat libavcodec libavutil libswscale)"
fi
"${CC:-cc}" -std=c11 -O2 -Wall -Wextra "$root/adapters/ffmpeg/frame-reader.c" "${libflags[@]}" -o "$destination"
