#!/usr/bin/env bash
set -eu
t=/private/tmp/tom-pme-dev-20261211
cli=tools/production-media/acceptance
tom="$t/target/release/tom"
fixture=/private/tmp/tom-pme0-20261211/runs/reference-4k60/media/original.mp4
work="$t/runs/heavy-authority-retry"
state="$t/runs/mixed-publication-retry.tsv"
evidence="$t/runs/revised-mixed-retry"
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
run() {
    local name="$1" result
    shift
    printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" "$name" >>"$state"
    "$@" >"$t/logs/$name.log" 2>&1 && result=0 || result=$?
    printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$name" "$result" >>"$state"
    return "$result"
}
run timeline-window-retry-confirmed python3 "$cli/timeline_retry.py" "$tom" "$t/runs/timeline-window-retry-confirmed" "$fixture"
printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" revised-mixed-retry >>"$state"
python3 "$cli/mixed_export.py" "$tom" "$work" --file mixed-publication.mp4 --evidence "$evidence" >"$t/logs/revised-mixed-retry.log" 2>&1 &
worker=$!
python3 "$cli/observe_storage.py" "$work" "$evidence/mixed-output.json" "$t/logs/revised-mixed-resources.jsonl"   --final-file mixed-publication.mp4 --pid "$worker" >"$t/logs/revised-mixed-observer.log" 2>&1 &
observer=$!
wait "$worker" && result=0 || result=$?
if (( result != 0 )); then
    kill -TERM "$observer" 2>/dev/null || true
fi
wait "$observer" || true
printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" revised-mixed-retry "$result" >>"$state"
if (( result != 0 )); then
    exit "$result"
fi
run revised-mixed-independent python3 "$cli/verify_decode.py" "$work/mixed-publication.mp4" 163440 30 "$t/runs/revised-mixed-independent"
