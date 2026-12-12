#!/usr/bin/env bash
set -eu
t=/private/tmp/tom-pme-dev-20261211
reference=/private/tmp/tom-pme0-20261211/runs/reference-4k30/media/original.mp4
state="$t/runs/post-comparisons.tsv"
while ! test -f "$state" || ! awk -F '\t' '$2=="final-clippy" && $3!="start" {done=1} END {exit !done}' "$state"; do
    sleep 20
done
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
tom="$t/target/release/tom"
cli=tools/production-media/acceptance
results="$t/runs/mixed-publication-final.tsv"
run() {
    local name="$1" status
    shift
    printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" "$name" >>"$results"
    "$@" >"$t/logs/$name.log" 2>&1 && status=0 || status=$?
    printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$name" "$status" >>"$results"
    return "$status"
}
run publication-final python3 "$cli/publication.py" "$tom" "$t/runs/publication-final" "$reference"
run final-mixed-smoke python3 "$cli/mixed_export.py" "$tom" "$t/runs/final-mixed-smoke" --smoke-source "$reference"
run final-mixed-cancel python3 "$cli/mixed_export.py" "$tom" "$t/runs/final-mixed-cancel" --smoke-source "$reference" --cancel-smoke
run revised-mixed-full python3 "$cli/mixed_export.py" "$tom" "$t/runs/heavy-authority-retry" --file mixed-publication.mp4 --evidence "$t/runs/revised-mixed-full"
run revised-mixed-independent python3 "$cli/verify_decode.py" "$t/runs/heavy-authority-retry/mixed-publication.mp4" 163440 30 "$t/runs/revised-mixed-independent"
