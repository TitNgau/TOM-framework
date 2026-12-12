#!/usr/bin/env bash
# Run the directional performance and editing cases serially on the target host.
set -uo pipefail
t=$(cd "$(dirname "$0")" && pwd)
tom=${1:?release TOM executable}
references=${2:?reference source directory}
root=${3:?new results directory}
player=${4:?release production_preview example}
reader=${5:?release tom-frame-reader}
mkdir -m700 "$root" || exit 1
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
status=0
step() {
    local name="$1" code
    shift
    printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" "$name" >>"$root/run-state.tsv"
    "$@" >"$root/$name.log" 2>&1
    code=$?
    printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$name" "$code" >>"$root/run-state.tsv"
    if (( code != 0 )); then status=1; fi
    return "$code"
}
step matrix python3 "$t/video_matrix.py" "$tom" "$references" "$root/matrix" --heights 1440 --duration 60 --rounds 3 || true
source="$references/reference-4k30/media/original.mp4"
sound="$references/reference-audio32/media/stem-02.wav"
for height in 1440 1080; do
    width=$((height * 16 / 9))
    bitrate=8000000
    if ((height == 1440)); then bitrate=16000000; fi
    input="$root/input-$height.mp4"
    step "prepare-$height" ffmpeg -hide_banner -v error -nostdin -n -hwaccel videotoolbox -i "$source" \
        -map 0:v:0 -an -t 312 -vf "scale=$width:$height:flags=lanczos" -c:v h264_videotoolbox \
        -allow_sw 0 -profile:v high -b:v "$bitrate" -pix_fmt yuv420p -color_range tv -color_primaries bt709 \
        -color_trc bt709 -colorspace bt709 -bf 0 -g 60 "$input" || continue
    if ((height == 1440)); then
        step five-minute-1440 python3 "$t/tier_edit.py" "$tom" "$root/edit-1440" "$input" "$sound" \
             --height 1440 --seconds 300 || true
    fi
    step "preview-$height" python3 "$t/tier_preview.py" "$tom" "$player" "$reader" "$root/preview-$height" \
        "$input" "$sound" --height "$height" || true
    step "composed-$height" python3 "$t/program_preview.py" "$tom" "$root/compose-$height" \
        --height "$height" --mix --daily || true
done
step uhd-compatibility python3 "$t/tier_edit.py" "$tom" "$root/edit-2160" "$source" "$sound" \
     --height 2160 --seconds 8 || true
exit "$status"
