#!/usr/bin/env python3
"""Exercise all local checkpoint versions and the independent JSON v1 validator."""
import argparse
import json
from pathlib import Path
import subprocess
import sys

from local_sdk import ROOT, PROMPT, TEXT, annotation, hash_file, local_sdk, new_output, prepare, show_result, write_audio


def schema(path, expected):
    data = json.loads(path.read_bytes())
    assert data["schema"] == expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom", type=Path)
    parser.add_argument("new_output_directory")
    args = parser.parse_args()
    binary, out = args.tom.resolve(), new_output(args.new_output_directory)
    app = out / "authority"
    prepare(app)
    write_audio(app / "resources/source.wav")
    state = app / "project/state.json"
    media = ["compat-audio", 1]
    record = {"scope": "example", "id": "exact-value", "version": "1",
              "type": "example.metric.v1", "payload": {"precision": {"$number": "9007199254740993.100"}}}
    v1 = {"format": "tom-description", "version": "1", "records": [record]}
    with local_sdk(binary, app) as sdk:
        schema(state, 1)
        sdk.attach(media, "source.wav")
        sdk.call("import_exchange", document=json.dumps(v1), expected=sdk.revision())
        sdk.call("save")
        schema(state, 2)

    wire = out / "exchange-v1.tom"
    with local_sdk(binary, app) as sdk:
        record_again = json.loads(sdk.call("export_exchange")["document"])["records"][0]
        assert record_again == record
        wire.write_text(json.dumps(v1), encoding="utf-8")
        old_revision = sdk.revision()
        sdk.edit(*annotation(media))
        sdk.call("edit", expected=old_revision, edits=[], rejects="conflict")
        sdk.call("save")
        schema(state, 3)
    subprocess.run([sys.executable, ROOT / "tools/tom-exchange/tom_description.py", "validate", wire],
                   check=True, stdout=subprocess.DEVNULL)

    original = hash_file(state)
    compact = out / "compact-authority"
    prepare(compact)
    subprocess.run([binary, "compact-history-copy", app / "project", compact / "project"],
                   check=True, stdout=subprocess.DEVNULL)
    schema(compact / "project/state.json", 4)
    assert hash_file(state) == original
    with local_sdk(binary, compact) as sdk:
        assert sdk.call("query", kind="prompt", key=PROMPT)["text"] == TEXT
        sdk.call("undo", expected=sdk.revision())
        assert sdk.call("query", kind="prompt", key=PROMPT) is None
        sdk.call("redo", expected=sdk.revision())
        assert sdk.call("query", kind="prompt", key=PROMPT)["text"] == TEXT
        sdk.call("save")
    schema(compact / "project/state.json", 4)
    show_result({"snapshot_versions": [1, 2, 3, 4], "legacy_source_unchanged": True,
                 "v1_exact_record_preserved": True, "compact_undo_redo": True,
                 "stale_edit_refused": True})


if __name__ == "__main__":
    main()
