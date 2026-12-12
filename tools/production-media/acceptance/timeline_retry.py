"""Make an actual hardware-encoded window short once and check exact recovery."""
import argparse
import json
import os
from pathlib import Path
from shutil import which

from common import record
from mixed_export import run


def recover(tom, root, fixture):
    ffmpeg = str(Path(which("ffmpeg")).resolve())
    injection = root.with_name(root.name+"-ffmpeg")
    receipt = root.with_name(root.name+"-injection.json")
    injection.write_text(
        "#!/usr/bin/env python3\n"
        "import json, os, sys\nfrom pathlib import Path\n"
        f"ffmpeg = {ffmpeg!r}\n"
        f"receipt = Path({str(receipt)!r})\n"
        "argv = sys.argv[1:]\n"
        "if 'h264_videotoolbox' in argv and not receipt.exists():\n"
        "    index = argv.index('-t') + 1\n"
        "    original = argv[index]\n"
        "    argv[index] = str(float(original) - .5)\n"
        "    receipt.write_text(json.dumps(dict(original=original, injection=argv[index], argv=argv)))\n"
        "os.execv(ffmpeg, [ffmpeg, *argv])\n"
    )
    injection.chmod(0o700)
    os.environ["TOM_PRODUCTION_FFMPEG"] = str(injection)
    run(tom,root,fixture,False)
    retries = [json.loads(line) for line in (root/"mixed-windows.retries.jsonl").read_text().splitlines()]
    windows = [json.loads(line) for line in (root/"mixed-windows.jsonl").read_text().splitlines()]
    failure, = retries
    assert failure["progress"]["frames"] == 105 and failure["expected_frames"] == 120
    assert [row["attempts"] for row in windows] == [2,1]
    result = json.loads((root/"mixed-validation.json").read_text())
    assert result["video_frames"] == 240 and result["audio_samples_per_channel"] == 384000
    assert not list(root.glob(".tom-stream-*"))
    record(root/"retry-verification.json",dict(injection=json.loads(receipt.read_text()),
           rejection=failure,replacement=windows[0],frames=240,audio_samples_per_channel=384000))
    print("the short real window was rejected, then re-encoded with the same request",flush=True)


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("tom","output","fixture"):
        cli.add_argument(name,type=Path)
    opts = cli.parse_args()
    recover(opts.tom.resolve(),opts.output.resolve(),opts.fixture.resolve())
