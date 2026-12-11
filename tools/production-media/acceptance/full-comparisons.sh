#!/usr/bin/env bash
# Run paired and full-sized comparisons serially on the target host.
set -u -o pipefail
test_dir="$(cd "$(dirname "$0")" && pwd)"
tom="${1:?TOM CLI path required}"
project_runs="${2:?directory of accepted full workload projects}"
references="${3:?PME-1 media fixture root}"
wordcut_fixtures="${4:?WordCut fixture root}"
results="${5:?new results directory}"
mkdir -m700 "$results" || exit 1
if [[ "$(uname -s)" == Darwin ]] && [[ -x /usr/bin/caffeinate ]]; then
    /usr/bin/caffeinate -i -w "$$" >/dev/null 2>&1 &
fi
export PYTHONDONTWRITEBYTECODE=1
export TOM_ACCEPT_SAVED_PROGRAM=1
failures=0
run_trial() {
    local stage="$1" status
    shift
    printf '%s\t%s\tstart\n' "$(date -u +%FT%TZ)" "$stage" >>"$results/run-state.tsv"
    "$@" >"$results/$stage.log" 2>&1
    status=$?
    printf '%s\t%s\t%s\n' "$(date -u +%FT%TZ)" "$stage" "$status" >>"$results/run-state.tsv"
    if (( status != 0 )); then
        failures=1
    fi
    python3 "$test_dir/performance_summary.py" "$project_runs" "$results" "$results/performance-summary.json"
}

run_trial uhd30-corrected python3 "$test_dir/paired_uhd.py" "$tom" "$project_runs/encode30-full" "$references/reference-4k30" 30 --trials 1
run_trial wordcut python3 "$test_dir/wordcut.py" "$tom" "$wordcut_fixtures" "$results/wordcut" --repetitions 5 --direct
run_trial audio32 python3 "$test_dir/audio_pairs.py" "$tom" "$project_runs/audio32-full" --repetitions 3 --tag audio-formal
run_trial picture-matrix python3 "$test_dir/video_matrix.py" "$tom" "$references" "$results/picture-matrix" --duration 60 --rounds 3
run_trial uhd60 python3 "$test_dir/paired_uhd.py" "$tom" "$project_runs/encode60-full" "$references/reference-4k60" 60 --trials 3
run_trial uhd30 python3 "$test_dir/paired_uhd.py" "$tom" "$project_runs/encode30-full" "$references/reference-4k30" 30 --trials 2 --start-trial 1
exit "$failures"
