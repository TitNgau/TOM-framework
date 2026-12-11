"""Independent PTS, decoded pixel, exact PCM and portable-plan checks."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import subprocess

from common import Server, await_ready, bind, commit, digest, record, revision, setup
from exports import layer, rect, GIB
from extended import png


def generate(root, live):
    root.mkdir()
    commands = {}
    colors = ["-pix_fmt","yuv420p","-color_range","tv","-colorspace","bt709","-color_primaries","bt709","-color_trc","bt709"]
    common = ["ffmpeg","-hide_banner","-loglevel","error","-nostdin","-n"]
    vf = "select='not(mod(n,3))+eq(mod(n,8),1)',setpts=PTS+2/TB"
    args = ["-f","lavfi","-i","testsrc2=size=320x180:rate=30000/1001:duration=12"]
    recipes = {
        "vfr.mp4":[*args, "-vf",vf, "-c:v","libx264","-g","120","-bf","3","-threads","2",
                   "-fps_mode","vfr","-use_editlist","1",*colors],
        "fraction.mp4":[*args, "-c:v","libx264","-g","150","-bf","3","-threads","2",*colors],
        "prores.mov":[*args, "-c:v","prores_aw","-pix_fmt","yuv422p10le","-colorspace","bt709"],
        "sound.wav":["-f","lavfi","-i",
                     "aevalsrc=0.5*sin(2*PI*329*t)|0.25*sin(2*PI*502*t):s=48000:d=2","-c:a","pcm_s24le"],
    }
    if live:
        recipes["live-hevc.mp4"] = ["-ss","4","-i",str(live),"-map","0:v:0","-t","6","-an",
                                     "-c:v","libx265","-x265-params","pools=2:frame-threads=2:log-level=error",
                                     "-g","75","-bf","3",*colors]
    else:
        recipes["coded-hevc.mp4"] = [*args, "-c:v","libx265",
                                     "-x265-params","pools=2:frame-threads=2:log-level=error","-g","120","-bf","3",*colors]
    for name, recipe in recipes.items():
        commands[name] = [*common,*recipe,str(root/name)]
        subprocess.run(commands[name], check=True)
    png(root/"alpha.png", 80, 60, bytes([230, 40, 140, 112]))
    record(root/"commands.json", commands)
    return {name:root/name for name in [*recipes,"alpha.png"]}


def seek_checks(s, root, name, key):
    path = root / "resources" / name
    args = ["ffprobe","-v","error","-select_streams","v:0","-show_frames","-show_streams","-show_entries",
            "stream=time_base,width,height,has_b_frames:frame=pts,best_effort_timestamp,duration","-of","json",str(path)]
    info = json.loads(subprocess.check_output(args))
    marks = [frame["pts"] for frame in info["frames"]]
    stream = info["streams"][0]
    basis = Fraction(stream["time_base"])
    last = info["frames"][-1]
    upper = (marks[-1] + last["duration"] - marks[0]) * basis
    if name == "vfr.mp4":
        assert len({current-prior for prior,current in zip(marks,marks[1:])}) > 1 and marks[0] > 0
    if name in ("vfr.mp4", "fraction.mp4"):
        assert stream["has_b_frames"] > 0
    opened = s.call("production_original",key=key)
    signal = opened["signal"]["visual"]
    assert signal["frames"] == len(marks) and Fraction(*signal["duration"]) == upper
    samples = {0,1,3,len(marks)//2,len(marks)-1}
    decoder = ["ffmpeg","-v","error","-i",str(path),"-map","0:v:0","-vf",
               "scale=in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24","-fps_mode","passthrough",
               "-c:v","rawvideo","-threads:v","1","-f","rawvideo","pipe:1"]
    process = subprocess.Popen(decoder, stdout=subprocess.PIPE)
    stride = stream["width"]*stream["height"]*3
    hashed = {}
    for n in range(len(marks)):
        pixels = process.stdout.read(stride)
        assert len(pixels) == stride
        if n in samples:
            hashed[n] = hashlib.sha256(pixels).hexdigest()
    assert not process.stdout.read(1) and process.wait() == 0
    observed = []
    for n in sorted(samples, reverse=True):
        found = s.call("production_frame", role="reader", key=key, frame=str(n))
        assert found["pts"] == str(marks[n]), (name,n,found)
        assert found["sha256"] == hashed[n], (name,n,found,hashed[n])
        t = (marks[n]-marks[0])*basis
        located = s.call("production_time_frame", key=key, at=[t.numerator,t.denominator], role="reader")
        assert located["frame"] == n, (name,n,located)
        observed.append(dict(frame=n, **found))
    return dict(index=argv_summary(args,decoder), origin_pts=marks[0], key=key, observed=observed,
                points=len(marks), source_sha256=digest(path), source=opened)


def argv_summary(probe, decode):
    return dict(probe=probe, decode=decode)


def check_encoders(sdk, root, key):
    outs={}
    for codec,container,name,pixels in (
            ("prores","mov","representative.mov","yuv422p10le"),
            ("hevc_videotoolbox","mp4","representative.mp4","yuv420p")):
        extent=60
        program=dict(video=dict(width=320,height=180,rate=[30000,1001],frames=extent,
            layers=[layer(0,0,extent,rect(0,0,320,180))],audio=None,codec=codec,container=container,
            bitrate=3_000_000,hardware_decode=False))
        selected=sdk.call("production_save_program",expected=revision(sdk),spec=dict(program=program,inputs=[key]))
        sdk.call("production_run_program",request=codec,spec=dict(computation=selected["key"],
            expected=revision(sdk),file=name,max_bytes=GIB))
        await_ready(sdk,codec)
        commit(sdk,codec)
        output=root/name
        probe=["ffprobe","-v","error","-show_streams","-of","json",str(output)]
        video,=json.loads(subprocess.check_output(probe))["streams"]
        assert (video["codec_name"],video["width"],video["height"],video["pix_fmt"],video["avg_frame_rate"],
                int(video["nb_frames"]))==(codec.split("_")[0],320,180,pixels,"30000/1001",extent),video
        decode=["ffmpeg","-v","error","-i",str(output),"-map","0:v:0","-c:v","rawvideo","-threads:v","1",
                "-pix_fmt",pixels,"-f","rawvideo","-"]
        decoded=subprocess.check_output(decode)
        assert len(decoded)==extent*320*180*(4 if container=="mov" else 3/2)
        outs[codec]=dict(config=selected,probe_argv=probe,streams=video,decode_argv=decode,
                        decoded_sha256=hashlib.sha256(decoded).hexdigest(),file_sha256=digest(output))
    record(root/"encoded-formats.json",outs)


def run(binary, root, live, check_output_formats):
    fixtures = generate(root.with_name(root.name+"-fixtures"), live)
    setup(binary, root, fixtures)
    s = Server(binary, root)
    observed = {}
    try:
        assets = {}
        for name in fixtures:
            key, elapsed, _ = bind(s, name, channel=1 if name=="sound.wav" else None)
            assets[name] = key
            if name.endswith((".mp4",".mov")):
                evidence = seek_checks(s, root, name, key)
                observed[name] = dict(seconds=elapsed, **evidence)
        raw = s.call("production_audio_range", key=assets["sound.wav"], start="1234", end="3199")
        argv = ["ffmpeg","-v","error","-i",str(root/"resources/sound.wav"),"-af",
                "atrim=start_sample=1234:end_sample=3199,pan=mono|c0=c1","-c:a","pcm_s24le","-f","s24le","-"]
        data = subprocess.check_output(argv)
        assert len(data) == (3199-1234)*3 and raw["sha256"] == hashlib.sha256(data).hexdigest()
        observed["audio_range"] = dict(argv=argv, **raw)
        program = {"video":dict(width=320,height=180,rate=[30,1],frames=120,
                   layers=[layer(0,0,120,rect(0,0,320,180)),
                           layer(1,0,120,rect(115,48,90,72),rotation_degrees=27.0,opacity=.7,
                                 fade_in_frames=15,fade_out_frames=15)],
                   audio=None, codec="ffv1",container="matroska",bitrate=0,hardware_decode=False)}
        keys = [assets["fraction.mp4"],assets["alpha.png"]]
        record(root/"asset-verification.json", observed)
        stored = s.call("production_save_program", expected=revision(s), spec=dict(program=program,inputs=keys))
        assert len(stored["use_inputs"]) == 2
        config = stored["key"]
        exported = s.call("production_export_program", computation=config)
        record(root/"manifest.json",exported)
        s.call("save")
    finally:
        s.close()
    s = Server(binary, root)
    try:
        assert stored == s.call("production_program", computation=config)
        changed = json.loads(json.dumps(program))
        changed["video"]["layers"][1]["rotation_degrees"] = 32
        new = s.call("production_save_program", expected=revision(s),
                     spec=dict(program=changed,inputs=keys,previous=config))
        assert config.split("@")[0] == new["key"].split("@")[0] and new["key"].endswith("@2")
        s.call("production_run_program", request="rotated",spec=dict(expected=revision(s),computation=config,
                                                                      file="composite.mkv",max_bytes=GIB))
        await_ready(s,"rotated")
        commit(s,"rotated")
        if check_output_formats:
            check_encoders(s,root,assets["prores.mov"])
        s.call("save")
    finally:
        s.close()
    other = root.with_name(root.name+"-portable")
    setup(binary, other, {n:fixtures[n] for n in ("fraction.mp4","alpha.png")})
    s = Server(binary,other)
    try:
        refs = [bind(s,name)[0] for name in ("fraction.mp4","alpha.png")]
        stored = s.call("production_import_program", expected=revision(s), manifest=exported, inputs=refs)
        s.call("production_run_program",request="imported",spec=dict(expected=revision(s),computation=stored["key"],
                                                                     file="imported.mkv",max_bytes=GIB))
        await_ready(s,"imported")
        commit(s,"imported")
    finally:
        s.close()
    decodes = {}
    for path in (root/"composite.mkv",other/"imported.mkv"):
        decode = ["ffmpeg","-v","error","-i",str(path),"-map","0:v:0","-c:v","rawvideo",
                  "-threads:v","1","-pix_fmt","bgra","-f","rawvideo","-"]
        pixels = subprocess.check_output(decode)
        assert len(pixels) == 120*320*180*4
        # Chroma changes at the overlay center once opacity has risen.
        center = (80*320+150)*4
        assert pixels[center:center+4] != pixels[60*320*180*4+center:60*320*180*4+center+4]
        decodes[str(path)] = dict(argv=decode, pixels_sha256=hashlib.sha256(pixels).hexdigest(),frames=120)
    assert len({item["pixels_sha256"] for item in decodes.values()}) == 1
    record(root/"portable-verification.json",decodes)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tom",type=Path)
    parser.add_argument("root",type=Path)
    parser.add_argument("--live",type=Path)
    parser.add_argument("--check-encoders",action="store_true")
    args=parser.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.live,args.check_encoders)
