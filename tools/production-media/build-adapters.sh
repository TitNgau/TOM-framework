#!/usr/bin/env bash
# Install the reference worker executables alongside TOM.
set -euo pipefail
adapter_directory="$(cd "$(dirname "$0")" && pwd)"
destination="${1:?directory containing the TOM executable required}"
mkdir -p "$destination"
bash "$adapter_directory/build-frame-reader.sh" "$destination/tom-frame-reader"
bash "$adapter_directory/build-mp3-writer.sh" "$destination/tom-mp3-writer"
