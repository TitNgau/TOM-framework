"""Bounded thumbnails and waveform tiles for a public TOM production session."""
from array import array
from collections import OrderedDict
from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Lock


@dataclass(frozen=True)
class Derivative:
    descriptor: bytes
    data: bytes

    @property
    def key(self):
        return hashlib.sha256(self.descriptor).hexdigest()

    @property
    def size(self):
        return len(self.descriptor) + len(self.data)


class DerivativeCache:
    """Cache tiles in RAM by checked source, algorithm version and native coordinates."""

    def __init__(self, call, output_root, *, cache_bytes, tile_bytes, ffmpeg="ffmpeg"):
        if cache_bytes < 0 or tile_bytes < 1:
            raise ValueError("invalid derivative budget")
        self.call = call
        self.root = Path(output_root).resolve(strict=True)
        self.cache_bytes = cache_bytes
        self.tile_bytes = tile_bytes
        self.ffmpeg = ffmpeg
        self.ffmpeg_build = None
        self.entries = OrderedDict()
        self.bytes = 0
        self.lock = Lock()

    def _source(self, key):
        try:
            return self.call("production_check_original", key=key)
        except Exception:
            with self.lock:
                for address in list(self.entries):
                    if address[0] == key:
                        self.bytes -= self.entries.pop(address).size
            raise

    def _get(self, source, evidence, parameters, generate):
        descriptor = json.dumps(dict(source=source,evidence=evidence["evidence"],
                                     signal=evidence["signal"],parameters=parameters),
                                sort_keys=True,separators=(",",":")).encode()
        address = (source,hashlib.sha256(descriptor).digest())
        with self.lock:
            entry = self.entries.get(address)
            if entry is not None:
                self.entries.move_to_end(address)
                return entry
        with TemporaryDirectory(dir=self.root,prefix=".tom-derivative-") as child:
            scratch = Path(child)/"source"
            data = generate(scratch,scratch.relative_to(self.root).as_posix())
        if self._source(source) != evidence:
            raise RuntimeError("original binding changed")
        entry = Derivative(descriptor,data)
        if entry.size > self.tile_bytes:
            raise ValueError("derivative tile exceeds its budget")
        if entry.size <= self.cache_bytes:
            with self.lock:
                if address in self.entries:
                    self.bytes -= self.entries.pop(address).size
                while self.bytes + entry.size > self.cache_bytes:
                    _, evicted = self.entries.popitem(last=False)
                    self.bytes -= evicted.size
                self.entries[address] = entry
                self.bytes += entry.size
        return entry

    def thumbnail(self, key, ordinal, width, height):
        evidence = self._source(key)
        visual = evidence["signal"]["visual"]
        if not 0 <= ordinal < visual["frames"] or width < 1 or height < 1:
            raise ValueError("invalid thumbnail coordinates")
        # RGB24 bounds the scale workspace before the PNG encoder is launched.
        if width * height * 3 > self.tile_bytes:
            raise ValueError("thumbnail exceeds its workspace")
        # Resolve the FFmpeg build into the cache key as PNG and scaling are backend services.
        if self.ffmpeg_build is None:
            self.ffmpeg_build = subprocess.check_output([self.ffmpeg,"-version"]).splitlines()[0].decode()
        parameters = dict(algorithm="tom.ffmpeg.thumbnail.lanczos/1",backend=self.ffmpeg_build,
                          ordinal=ordinal,width=width,height=height,format="png")
        def generate(scratch, relative):
            frame = self.call("production_frame",key=key,frame=str(ordinal),file=relative)
            if (frame["width"],frame["height"]) != (visual["width"],visual["height"]):
                raise RuntimeError("thumbnail source geometry changed")
            argv = [self.ffmpeg,"-v","error","-nostdin","-f","rawvideo","-pixel_format","rgb24",
                    "-video_size",f"{frame['width']}x{frame['height']}","-i",str(scratch),
                    "-frames:v","1","-vf",f"scale={width}:{height}:flags=lanczos",
                    "-c:v","png","-threads:v","1","-f","image2pipe","pipe:1"]
            return subprocess.check_output(argv)
        return self._get(key,evidence,parameters,generate)

    def waveform(self, key, first, end, bucket_frames, *, cancelled=lambda: False):
        evidence = self._source(key)
        sound = evidence["signal"]["audio"]
        if first < 0 or first >= end or end > sound["frames"] or bucket_frames < 1:
            raise ValueError("invalid waveform coordinates")
        buckets = (end - first + bucket_frames - 1) // bucket_frames
        if buckets * 16 > self.tile_bytes:
            raise ValueError("waveform exceeds its tile budget")
        format_name = sound["format"]["sample"]
        kind, stride, scale = {"s16_le":("h",2,32768),"s24_le":(None,3,8388608),
                              "s32_le":("i",4,2147483648),"f32_le":("f",4,1),
                              "f64_le":("d",8,1)}[format_name]
        policy = self.call("production_discover")["policy"]
        block_frames = policy["max_audio_read_bytes"] // stride
        if block_frames < 1:
            raise ValueError("waveform cannot read a native sample within host policy")
        parameters = dict(algorithm="tom.waveform.minmax/1",first=first,end=end,bucket_frames=bucket_frames,
                          rate=sound["format"]["rate"],sample=format_name,encoding="little-endian-f64-min-max")

        def generate(scratch, relative):
            output = bytearray()
            minimum, maximum = math.inf, -math.inf
            consumed = 0
            for start in range(first,end,block_frames):
                if cancelled():
                    raise InterruptedError("waveform cancelled")
                stop = min(end,start + block_frames)
                receipt = self.call("production_audio_range",key=key,start=str(start),end=str(stop),file=relative)
                raw = scratch.read_bytes()
                scratch.unlink()
                if len(raw) != (stop-start)*stride or hashlib.sha256(raw).hexdigest() != receipt["sha256"]:
                    raise RuntimeError("waveform sample receipt differs")
                if kind is not None:
                    samples = array(kind)
                    samples.frombytes(raw)
                    if sys.byteorder != "little":
                        samples.byteswap()
                else:
                    samples = array("i",(int.from_bytes(raw[at:at+3],"little",signed=True)
                                          for at in range(0,len(raw),3)))
                view = memoryview(samples)
                at = 0
                while at < len(view):
                    count = min(bucket_frames-consumed,len(view)-at)
                    values = view[at:at+count]
                    if kind in ("f","d") and not all(map(math.isfinite,values)):
                        raise ValueError("non-finite original waveform sample")
                    minimum = min(minimum,min(values))
                    maximum = max(maximum,max(values))
                    at += count
                    consumed += count
                    if consumed == bucket_frames or start+at == end:
                        output.extend(struct.pack("<dd",minimum/scale,maximum/scale))
                        minimum, maximum, consumed = math.inf, -math.inf, 0
            return bytes(output)
        return self._get(key,evidence,parameters,generate)
