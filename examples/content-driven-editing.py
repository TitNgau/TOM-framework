#!/usr/bin/env python3
"""Resolve an authored text segment to media, then trim, place, and render it."""
import argparse
from pathlib import Path

from local_sdk import add_use, annotation, hash_file, local_sdk, new_output, prepare, render_segment, show_result, write_audio


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom", type=Path)
    parser.add_argument("new_output_directory")
    args = parser.parse_args()
    out = new_output(args.new_output_directory)
    app = out / "app"
    prepare(app)
    source = app / "resources/source.wav"
    signal = write_audio(source)
    original = hash_file(source)
    media = ["source-audio", 1]
    output = app / "outputs/selected.mkv"
    with local_sdk(args.tom.resolve(), app) as sdk:
        sdk.attach(media, source.name)
        sdk.edit(add_use(media), *annotation(media))
        result = render_segment(sdk, output, signal)
        sdk.call("save")
    assert hash_file(source) == original
    show_result({"example": "content-driven-editing", "media": str(output.relative_to(out)),
                 "fixture": "authored segment on synthetic audio", "source_unchanged": True, **result})


if __name__ == "__main__":
    main()
