#!/usr/bin/env bash
set -euo pipefail
test_directory="$(cd "$(dirname "$0")" && pwd)"
tom="${1:?TOM binary required}"
evidence="${2:?new evidence directory required}"
mkdir -m700 "$evidence"
volume="$evidence/volume"
image="$evidence/isolated.dmg"
mkdir "$volume"
hdiutil create -size 64m -fs HFS+ -volname TOM-PME-ENOSPC "$image"
hdiutil attach -nobrowse -mountpoint "$volume" "$image"
trap 'hdiutil detach "$volume"' EXIT
python3 "$test_directory/physical_disk.py" "$tom" "$evidence/result" "$volume"
