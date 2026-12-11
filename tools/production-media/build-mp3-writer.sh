#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
output="${1:?destination executable required}"
if [[ -n "${TOM_LAME_PREFIX:-}" ]]; then
    cc -std=c17 -O3 -ffp-contract=off -Wall -Wextra -Werror "$root/adapters/ffmpeg/mp3-writer.c" \
        -I"$TOM_LAME_PREFIX/include" -L"$TOM_LAME_PREFIX/lib" -lmp3lame -o "$output"
else
    cc -std=c17 -O3 -ffp-contract=off -Wall -Wextra -Werror "$root/adapters/ffmpeg/mp3-writer.c" \
        $(pkg-config --cflags --libs lame) -o "$output"
fi
