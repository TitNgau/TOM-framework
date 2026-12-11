"""Independently verify actual derived media and cache invalidation."""
import argparse
from array import array
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import wave

from common import ROOT, Server, bind, record, setup
sys.path.insert(0,str(ROOT/"adapters/ffmpeg"))
from derivatives import DerivativeCache


def reference_wave(path, bucket):
    with wave.open(str(path),"rb") as source:
        assert source.getnchannels() == 1 and source.getsampwidth() == 2
        count = 0
        output = []
        while raw := source.readframes(bucket):
            values = array("h")
            values.frombytes(raw)
            if sys.byteorder != "little":
                values.byteswap()
            output.append((min(values)/32768,max(values)/32768))
            count += len(values)
        assert count == source.getnframes() == 345_600_000
        return output


def reference_frame(path, frame):
    argv = ["ffmpeg","-v","error","-ss",str(frame//120*2),"-i",str(path),
            "-vf",f"select=eq(n\\,{frame%120}),scale=in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24",
            "-frames:v","1","-an","-threads:v","1","-f","rawvideo","pipe:1"]
    return argv, subprocess.check_output(argv)


def run(tom, references, root):
    setup(tom,root,{"source.mp4":references/"reference-4k60/media/original.mp4",
                    "source.wav":references/"reference-audio32/media/stem-02.wav"})
    sdk = Server(tom,root)
    try:
        visual = bind(sdk,"source.mp4")[0]
        audio = bind(sdk,"source.wav",channel=0)[0]
        cache = DerivativeCache(sdk.call,root,cache_bytes=256*1024,tile_bytes=128*1024)
        bucket = 1_003_001
        start = time.monotonic()
        summary = cache.waveform(audio,0,345_600_000,bucket)
        took = time.monotonic() - start
        reference = reference_wave(root/"resources/source.wav",bucket)
        assert list(struct.iter_unpack("<dd",summary.data)) == reference
        assert cache.waveform(audio,0,345_600_000,bucket) is summary
        pictures = []
        thumb_argv = ["ffmpeg","-v","error","-nostdin","-f","rawvideo","-pixel_format","rgb24",
                      "-video_size","3840x2160","-i","pipe:0","-frames:v","1",
                      "-vf","scale=240:135:flags=lanczos","-c:v","png","-threads:v","1","-f","image2pipe","pipe:1"]
        for frame in (0,21_613,39_599):
            thumb = cache.thumbnail(visual,frame,240,135)
            argv, pixels = reference_frame(root/"resources/source.mp4",frame)
            png = subprocess.check_output(thumb_argv,input=pixels)
            assert thumb.data == png, frame
            assert cache.thumbnail(visual,frame,240,135) is thumb
            pictures.append(dict(key=thumb.key,config=json.loads(thumb.descriptor),
                                 reference_decode=argv,reference_resize=thumb_argv,
                                 sha256=hashlib.sha256(png).hexdigest(),bytes=len(png)))
        tiny = DerivativeCache(sdk.call,root,cache_bytes=summary.size,tile_bytes=128*1024)
        first = tiny.waveform(audio,0,48000,1000)
        for window in range(1,8):
            tiny.waveform(audio,window*48000,(window+1)*48000,1000)
        assert tiny.bytes <= tiny.cache_bytes
        assert tiny.waveform(audio,0,48000,1000) is not first
        before = cache.bytes
        resource = root/"resources/source.wav"
        stamp = resource.stat()
        with resource.open("r+b") as handle:
            handle.seek(-2,os.SEEK_END)
            value = handle.read(2)
            handle.seek(-2,os.SEEK_END)
            handle.write(bytes((value[0]^1,value[1])))
        os.utime(resource,ns=(stamp.st_atime_ns,stamp.st_mtime_ns))
        try:
            cache.waveform(audio,0,345_600_000,bucket)
        except RuntimeError as error:
            assert "identity" in str(error) or "replaced" in str(error), str(error)
        else:
            raise AssertionError("source modification returned a stale cache tile")
        assert cache.bytes == before - summary.size
        assert not list(root.glob(".tom-derivative-*"))
        record(root/"derivatives.json",dict(
            waveform=dict(key=summary.key,config=json.loads(summary.descriptor),seconds=took,buckets=len(reference),
                          bytes=len(summary.data),sha256=hashlib.sha256(summary.data).hexdigest(),
                          source_frames=345_600_000,independent_bounds_exact=True),
            thumbnails=pictures,cache_bytes_before=before,cache_bytes_after=cache.bytes,
            lru_eviction=True,modified_source_rejected=True))
        print("full waveform and three independent UHD thumbnails matched",flush=True)
    finally:
        sdk.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("tom","references","output"):
        parser.add_argument(name,type=Path)
    args=parser.parse_args()
    run(args.tom.resolve(),args.references.resolve(),args.output.resolve())
