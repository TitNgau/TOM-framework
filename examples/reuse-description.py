#!/usr/bin/env python3
"""Exchange and reuse an existing description in a second independent authority."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

from local_sdk import ROOT, PROMPT, TEXT, add_use, annotation, hash_file, local_sdk, new_output, prepare, render_segment, show_result, write_audio


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom", type=Path)
    parser.add_argument("new_output_directory")
    args = parser.parse_args()
    binary = args.tom.resolve()
    out = new_output(args.new_output_directory)
    app_a, app_b = out / "analysis-app", out / "editing-app"
    prepare(app_a)
    prepare(app_b)
    source = app_a / "resources/marker.wav"
    signal = write_audio(source)
    original = hash_file(source)
    local_a, local_b, wrong = ["a-audio", 1], ["b-audio", 7], ["different-content", 1]
    with local_sdk(binary, app_a) as sdk:
        sdk.attach(local_a, source.name)
        sdk.edit(*annotation(local_a))
        sdk.call("write_exchange", version="2", file="analysis.tom")
        sdk.call("save")

    exported = app_a / "outputs/analysis.tom"
    document = out / "shared.tom"
    validator = ROOT / "tools/tom-exchange/tom_description_v2.py"
    wire = json.loads(exported.read_text(encoding="utf-8"))
    media = next(record for record in wire["records"] if record["type"] == "tom.graph.object")
    public = {k: media[k] for k in ("scope", "id", "version")}
    extra = {"scope": "example", "id": "external-note", "version": "1", "type": "example.annotation.v1",
             "payload": {"note": "carried across applications", "confidence": {"$number": "0.875"}},
             "links": [public]}
    subprocess.run([sys.executable, validator, "append", exported, document, json.dumps(extra)],
                   check=True, stdout=subprocess.DEVNULL)
    subprocess.run([sys.executable, validator, "validate", document], check=True, stdout=subprocess.DEVNULL)
    renamed = app_b / "resources/copied.wav"
    shutil.copyfile(source, renamed)
    different = app_b / "resources/different.wav"
    write_audio(different, offset=5)
    output = app_b / "outputs/reused.mkv"

    options = {"version": "2", "document": document.read_text(encoding="utf-8")}
    binding = [[public, local_b]]
    with local_sdk(binary, app_b) as sdk:
        sdk.attach(local_b, renamed.name)
        sdk.attach(wrong, different.name)
        before = sdk.revision()
        sdk.call("import_exchange", expected=before, media_bindings=[[public, wrong]],
                 rejects="identity", **options)
        assert sdk.revision() == before
        preview = sdk.call("preview_exchange", role="reader", expected=before, media_bindings=binding, **options)
        assert preview["changes"] > 0 and not preview["committed"] and sdk.revision() == before
        sdk.call("import_exchange", expected=before, media_bindings=binding, **options)
        sdk.call("save")

    with local_sdk(binary, app_b) as reopened:
        assert reopened.call("query", kind="prompt", key=PROMPT)["text"] == TEXT
        assert reopened.call("discover")["extensions"] == []
        reopened.edit(add_use(local_b))
        result = render_segment(reopened, output, signal)
        records = json.loads(reopened.call("export_exchange", version="2")["document"])["records"]
        assert next(r for r in records if r["id"] == extra["id"]) == extra
    assert hash_file(source) == hash_file(renamed) == original
    show_result({"example": "reuse-description", "document": document.name, "media": str(output.relative_to(out)),
                 "producer_local_key": local_a, "consumer_local_key": local_b,
                 "wrong_content_rejected": True, "no_analysis_in_app_b": True,
                 "unknown_record_preserved": True, **result})


if __name__ == "__main__":
    main()
