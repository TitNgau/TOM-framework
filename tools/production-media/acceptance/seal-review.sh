#!/usr/bin/env bash
# Archive the committed implementation and index every retained artifact.
set -euo pipefail
output="${1:?new archive destination required}"
root="$(git rev-parse --show-toplevel)"
commit="$(git -C "$root" rev-parse HEAD)"
base=7cf9fbedbe56d3f706841876074b0c18e38e96e1
if [[ -n "$(git -C "$root" status --porcelain --untracked-files=no)" ]]; then
    printf '%s\n' "Commit the files included in the review first." >&2
    exit 1
fi
mkdir -m700 "$output"
output="$(cd "$output" && pwd)"
archive="TOM-framework-PME-${commit:0:12}.tar.gz"
git -C "$root" archive --format=tar.gz --prefix=TOM-framework/ --output="$output/$archive" "$commit"
git -C "$root" log --reverse --format='%H %s' "$base..$commit" >"$output/COMMITS"
git -C "$root" diff --name-status "$base" "$commit" >"$output/CHANGED-FILES.tsv"
python3 - "$root" "$output" "$archive" "$commit" "$base" <<'PY'
import hashlib
import json
from pathlib import Path
import subprocess
import sys

root, output = map(Path,sys.argv[1:3])
archive, commit, base = sys.argv[3:]
tracked = subprocess.check_output(
    ["git","-C",str(root),"ls-tree","-r","--name-only","-z",commit]).decode().split("\0")
folders = ("docs/production-media/", "evidence/production-media/",
           "docs/reports/2026-12-11-PME-", "docs/reports/2026-12-12-PME-",
           "tools/production-media/", "adapters/ffmpeg/")
entries = []
for name in tracked:
    if not name.startswith(folders):
        continue
    file = root/name
    if not file.is_file():
        continue
    with file.open("rb") as handle:
        sha = hashlib.file_digest(handle,"sha256").hexdigest()
    entries.append(dict(path=name,bytes=file.stat().st_size,sha256=sha))
index = dict(commit=commit,baseline=base,archive=archive,evidence=entries)
(output/"EVIDENCE-INDEX.json").write_text(json.dumps(index,indent=2,ensure_ascii=False)+"\n")
PY
(
    cd "$output"
    shasum -a 256 "$archive" COMMITS CHANGED-FILES.tsv EVIDENCE-INDEX.json >SHA256SUMS
    shasum -a 256 -c SHA256SUMS
)
