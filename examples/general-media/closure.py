#!/usr/bin/env python3
"""Exercise the closure through public IPC, Rust consumers and independent readers."""
import argparse
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import time
import zlib

from accept import HERE, Server, digest
from extended import DEFAULT, PCM16, audio_run, checked, commit, expected_error, import_member, observe, revision, time_pair

READER = HERE.parents[1] / "tools" / "tom-exchange" / "tom_text_exchange.py"


def record(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def ordinary(server, *edits):
    return server.call("edit", expected=revision(server), edits=list(edits))


def text_version(key, value):
    return {"RegisterObject": {"Text": {"key": key, "origin": {"Human": {"author": "closure test"}},
                "encoding": "Utf8", "sha256": list(hashlib.sha256(value.encode()).digest()),
                "scalars": len(value), "content": value}}}


def content_map(name, text, count, media, target):
    ends = [0, count]
    return {"PutFact": {"id": name, "fact": {"ContentMap": {
        "source": {"object": text, "range": {"TextScalars": dict(zip(("start", "end"), ends))}},
        "target": {"object": media, "range": target},
        "precision": "Segment", "law": "Whole",
        "evidence": {"actor": "fixture", "method": "authored segment", "detail": "exact endpoints on a whole segment"},
    }}}}


def digest_stream(command):
    proc = subprocess.Popen(command, stdout=subprocess.PIPE)
    with proc.stdout as raw:
        value = hashlib.file_digest(raw, "sha256").hexdigest()
    assert proc.wait() == 0, command
    return value


def native_text_case(binary, base):
    view = binary.with_name("tom-exchange")
    first = json.loads((base / "rust.json").read_text())
    words = "音画映射 café 🎧"
    target_dir = base / "bound"
    target_dir.mkdir(mode=0o700)
    target_resources = target_dir / "resources"
    target_resources.mkdir()
    checked(binary, "init", target_dir / "project", capture_output=True)
    reader = Server(binary, base)
    try:
        s24 = first["s24"]["object"]
        f32 = first["f32"]["object"]
        video = reader.call("general_task", request="video")["object"]
        text = reader.call("general_new_ref")
        facts = [
            content_map("map-s24", text, len(words), s24, {"AudioSamples": {"start": 11, "end": 217}}),
            content_map("map-f32", text, len(words), f32, {"AudioSamples": {"start": 7, "end": 55}}),
            content_map("map-visual-frames", text, len(words), video, {"VisualFrames": {"start": 1, "end": 3}}),
            content_map("map-visual-time", text, len(words), video, {"VisualTime": [[1001,30000],[1001,10000]]}),
        ]
        ordinary(reader, text_version(text, words), *facts)
        selected = [row["PutFact"]["id"] for row in facts]
        reader.call("save")
    finally:
        reader.close()
    reader = Server(binary, base)
    try:
        projected = reader.call("relation_project", object=text, range={"TextScalars":{"start":0,"end":len(words)}}, precision="Segment")
        assert len(projected["segments"]) == 4, projected
        exported = reader.call("text_exchange_create", document="native-timing", maps=selected, texts=[text], file="native.tom")
        originals = {key: reader.call("general_media", key=key) for key in (s24, f32, video)}
    finally:
        reader.close()
    native = base / "native.tom"
    lines = [json.loads(row) for row in native.read_bytes().splitlines()]
    header, *rows, footer = lines
    assert header["minor"] == "1" and header["requires"] == ["native-media-1"]
    ids = {row["ref"]:row["id"] for row in rows if row["kind"] in ("text","media")}
    assert {row["identity"]["format"]["layout"] for row in rows if row["kind"] == "media"} == {"native"}
    assert checked(view,"text",native,ids[text],capture_output=True).stdout.decode() == words
    assert checked(sys.executable,READER,"text",native,ids[text],capture_output=True).stdout.decode() == words
    validated = json.loads(checked(sys.executable,READER,"validate",native,capture_output=True).stdout)
    assert validated["sha256"] == footer["sha256"] == exported["digest"]
    checked(sys.executable, READER, "roundtrip", native, base/"python-native.tom")
    assert (base/"python-native.tom").read_bytes() == native.read_bytes()
    stream = base/"native-body.jsonl"
    stream.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in [header,*rows]))
    checked(sys.executable, READER, "write", stream, base/"python-written.tom")
    assert checked(view,"text",base/"python-written.tom",ids[text],capture_output=True).stdout.decode()==words
    old = base/"undeclared-native.tom"
    old_header = {**header,"minor":"0","requires":[]}
    body = "".join(json.dumps(row, ensure_ascii=False)+"\n" for row in [old_header,*rows]).encode()
    old.write_bytes(body + (json.dumps({**footer,"sha256":hashlib.sha256(body).hexdigest()})+"\n").encode())
    assert subprocess.run([view, "validate", old], capture_output=True).returncode != 0
    assert subprocess.run([sys.executable,READER,"validate",old], capture_output=True).returncode != 0
    inputs = {s24:"s24.wav", f32:"f32.wav", video:"picture.mp4"}
    for name in inputs.values():
        shutil.copyfile(base/"resources"/name, target_resources/name)
    shutil.copyfile(native, target_resources/"native.tom")
    valid_s24 = base/"resources"/"s24.wav"
    wrong = base/"resources"/"s16.wav"
    current = Server(binary, target_dir)
    try:
        opening = current.call("text_exchange_open", file="native.tom")
        handle = opening["handle"]
        start = revision(current)
        page = current.call("text_exchange_page",handle=handle,owner=ids[text],limit=64)
        assert page, opening
        expected_error(current,"denied","text_exchange_import",expected=start,handle=handle,proofs=[])
        assert current.call("query",kind="text",key=text) is None
        proofs = {}
        for key, file in inputs.items():
            proofs[key] = current.call("text_exchange_verify_binding", handle=handle, record=ids[key],
                                       file=file, assume_sdr=key==video)["proof"]
        # A proof does not entitle subsequent replacement of the claimed original bytes.
        shutil.copyfile(wrong, target_resources/"s24.wav")
        try:
            # Change a declared source after proofs succeeded to exercise rollback of staged media.
            expected_error(current,"identity","text_exchange_import", expected=start,handle=handle,
                           proofs=list(proofs.values()))
            assert current.call("query",kind="text",key=text) is None and revision(current) == start
            assert not list((target_dir/"project"/"media").iterdir())
        finally:
            shutil.copyfile(valid_s24, target_resources/"s24.wav")
        committed = current.call("text_exchange_import", expected=start,handle=handle,proofs=list(proofs.values()))
        current.call("save")
    finally:
        current.close()
    current = Server(binary, target_dir)
    try:
        assert current.call("query",kind="text",key=text)["content"] == words
        imported = current.call("relation_project",object=text,range={"TextScalars":{"start":0,"end":len(words)}},precision="Segment")
        assert sorted(json.dumps(segment["target"],sort_keys=True) for segment in imported["segments"]) == sorted(
            json.dumps(segment["target"],sort_keys=True) for segment in projected["segments"])
        bindings = {}
        for key, descriptor in originals.items():
            result = current.call("general_media_read",role="reader",key=key)
            assert {k:v for k,v in result.items() if k!="path"} == descriptor
            assert digest(Path(result["path"])) == descriptor["sha256"]
            bindings[key] = result
        current.call("text_exchange_export", digest=exported["digest"],file="retained.tom")
        assert (target_dir/"retained.tom").read_bytes() == native.read_bytes()
        for entry in bindings.values():
            resource = Path(entry["path"])
            offline = target_dir/(resource.name + ".offline")
            resource.rename(offline)
            try:
                expected_error(current,"failed","general_media_read",key=entry["key"])
                assert current.call("query",kind="text",key=text)["content"] == words
                assert current.call("general_media",key=entry["key"])["sha256"] == entry["sha256"]
            finally:
                offline.rename(resource)
        output = current.call("text_exchange_create",document="offline-text",maps=[],texts=[text],file="independent-text.tom")
        assert json.loads((target_dir/"independent-text.tom").read_text().splitlines()[0])["minor"] == "0"
    finally:
        current.close()
    return {"id":text,"text":words,"document_sha256":exported["digest"],"rows":exported["rows"],"specification":"1.1",
            "source_and_target_reopened": True,"offline_text":True,"whole_mappings":projected["segments"],
            "native_keys": {key:{"shape":shape,"sha256":originals[key]["sha256"],"format":originals[key]["signal"]}
                            for key,shape in [(s24,"s24"),(f32,"f32"),(video,"visual")]},
            "binding_after_redecode":committed,"changed_container_rejected_atomically":True,
            "reserved_header_rejected_by_rust_and_python":True,"independent_text_1_0":output["digest"],
            "python_roundtrip":True,"python_write_rust_read":True}


def integer(n):
    return {"Integer":n}


def rational(n,d):
    return {"Rational":[n,d]}


def parameter(unit, low, value, high):
    return {"unit":unit,"lower":low,"default":value,"upper":high}


def graph_case(binary, base, target_dir):
    source = Server(binary, base)
    flags=[{"Flag":False},{"Flag":True}]
    key = lambda s: s.call("general_new_ref")
    original = json.loads((base/"rust.json").read_text())["s24"]["object"]
    try:
        media = source.call("general_media_read",role="reader",key=original)
        sample = media["signal"]["audio"]["format"]
        port = {"NativeAudio":{"format":sample}}
        def definition(name, ports, rules, state):
            return {"key":key(source),"inputs":{p:port for p in ports},"outputs":{"out":port},
                    "parameters":rules,"resources":[],"body":{"Implementation":{"id":f"tom.audio.{name}",
                         "version":"1","artifact":None}},"state":state,"compare":"Exact","bytes":4*2**20}
        def member(definition, inputs, values=None):
            return {"definition":definition["key"],"parameters":values or {},"inputs":inputs}
        w = lambda node: {"Output":{"node":node,"port":"out"}}
        selected = {"Input":"in"}
        delay = definition("delay",["in"],{
            "delay":parameter("samples",integer(1),integer(1),integer(192000)),
            "tail":parameter("samples",integer(0),integer(1),integer(192000)),
            "extend":parameter("bool",flags[0],flags[1],flags[1]),
        },{"OriginReplay":{"history_parameter":"delay","tail_parameter":"tail","lookahead":0}})
        gain = definition("gain",["in"],{"factor":parameter("ratio",rational(-16,1),rational(1,1),rational(16,1))},"Stateless")
        mix = definition("mix",["a","b"],{},"Stateless")
        factor = parameter("ratio",rational(0,1),rational(1,2),rational(1,1))
        def composite(members,out,parameters=None,expose=None):
            return {"key":key(source),"inputs":{"in":port},"outputs":{"out":port},"parameters":parameters or {},
                    "resources":[],"body":{"Composite":{"members":members,"outputs":{"out":w(out)},
                    "expose":expose or {}}},"state":"Composed","compare":"Exact","bytes":4*2**20}
        serial = composite({"a-delay":member(delay,{"in":selected},{"delay":integer(37),"tail":integer(37)}),
                            "b-gain":member(gain,{"in":w("a-delay")})},"b-gain")
        parallel = composite({"a-serial":member(serial,{"in":selected}),
                              "b-left":member(gain,{"in":w("a-serial")}),
                              "c-right":member(gain,{"in":w("a-serial")}),
                              "d-mix":member(mix,{"a":w("b-left"),"b":w("c-right")})},
                             "d-mix",{"branch-gain":factor},{"branch-gain":[{"node":n,"parameter":"factor"} for n in ("b-left","c-right")]})
        unaligned = composite({"a-serial":member(serial,{"in":selected}),
                               "b-mix":member(mix,{"a":w("a-serial"),"b":selected})},"b-mix")
        serial_cfg = {"key":key(source),"definition":serial["key"],"parameters":{},"resources":[]}
        config = {"key":key(source),"definition":parallel["key"],"parameters":{"branch-gain":rational(1,2)},"resources":[]}
        bad_cfg = {"key":key(source),"definition":unaligned["key"],"parameters":{},"resources":[]}
        ordinary(source, *[{"RegisterComputation":{"Definition":item}} for item in [delay,gain,mix,serial,parallel,unaligned]],
                 *[{"RegisterComputation":{"Configuration":item}} for item in (serial_cfg,config,bad_cfg)])
        span = range(17,80025)
        def use(s, conf, asset):
            result={"key":key(s),"configuration":conf["key"],"inputs":{"in":{"object":asset,
                "range":{"AudioSamples":{"start":span.start,"end":span.stop}}}},"outputs":["out"],"at":None}
            ordinary(s,{"RegisterComputation":{"Use":result}})
            return result["key"]
        serial_use = use(source,serial_cfg,original)
        composite_use = use(source,config,original)
        bad_use = use(source,bad_cfg,original)
        source.call("save")
    finally:
        source.close()
    with open(media["path"],"rb") as data:
        data.seek(span.start*3)
        source_bytes=data.read(len(span)*3)
    expected = bytes(37*3) + source_bytes
    expected_sha = hashlib.sha256(expected).hexdigest()

    def run(server,name,usage,block,limit=None):
        budget={**DEFAULT,"block_frames":block}
        if limit is not None:
            budget["temporary_bytes"]=str(limit)
        task=server.call("general_use_audio",request=name,usage=usage,rounding="exact",clipping="reject",budget=budget)
        finished,meter=observe(server,name)
        if limit is not None:
            assert finished["state"]=="failed" and finished["code"]=="limit",finished
            expected_error(server,"failed","general_media", key=task["object"])
            return {"code":finished["code"],"unchanged_revision":True,"limits":budget}
        assert finished["state"]=="ready",finished
        asset=commit(server,name)
        actual = server.call("general_media_read",role="reader",key=asset)
        assert Path(actual["path"]).read_bytes()==expected and actual["sha256"]==expected_sha
        computed=actual["origin"]["computed"]
        assert computed["usage"]==usage and computed["input_ranges"]==[{"AudioSamples":{"start":str(span.start),"end":str(span.stop)}}]
        params=computed["parameters"]
        assert params["latency"]==params["tail"]=={"Integer":"37"} and actual["signal"]["audio"]["frames"]==str(len(span)+37)
        return {"object":asset,"sha256":expected_sha,"source":computed["inputs"],"configuration":computed["configuration"],
                "usage":usage,"parameters":params,"block_frames":block,"metrics":meter}

    source = Server(binary, base)
    try:
        assert source.call("computation_get",key=composite_use)["Use"]["configuration"]==config["key"]
        serial_result=run(source,"native-serial",serial_use,127)
        a=run(source,"native-parallel-A",composite_use,127)
        before=revision(source)
        reject=run(source,"native-low-budget",composite_use,127,1024)
        assert revision(source)==before
        unequal=source.call("general_use_audio",request="native-unaligned",usage=bad_use,rounding="exact",clipping="reject",budget=DEFAULT)
        failed,_=observe(source,"native-unaligned")
        assert failed["state"]=="failed" and "unequal extent" in failed["detail"] and revision(source)==before,failed
        expected_error(source,"failed","general_media",key=unequal["object"])
        expected_budget=6*(len(span)+37)*3
        assert a["parameters"]["nodes"]=={"Integer":"5"} and int(a["parameters"]["temporary_bytes"]["Integer"])==expected_budget
        source.call("computation_export",configuration=config["key"],file="native-graph.tomc")
        source.call("save")
    finally:
        source.close()
    exported = json.loads((base/"native-graph.tomc").read_text())
    assert exported["version"]==2
    downgraded = base/"wrong-native-version.tomc"
    record(downgraded,{**exported,"version":1})
    assert subprocess.run([binary,"computation-read",downgraded],capture_output=True).returncode!=0
    target_res=target_dir/"resources"
    shutil.copyfile(base/"native-graph.tomc",target_res/"native-graph.tomc")
    current=Server(binary,target_dir)
    try:
        local,_,_=import_member(current,"graph-local-s24","s24.wav",0)
        assert local["key"]!=original and local["sha256"]==media["sha256"]
        current.call("computation_import",expected=revision(current),file="native-graph.tomc")
        target_use=use(current,config,local["key"])
        b=run(current,"native-parallel-B",target_use,4096)
        assert b["source"]==[local["key"]] and a["source"]==[original] and a["sha256"]==b["sha256"]
        current.call("save")
    finally:
        current.close()
    current=Server(binary,target_dir)
    try:
        assert current.call("computation_get",key=target_use)["Use"]["inputs"]["in"]["object"]==local["key"]
        assert current.call("general_task",request="native-parallel-B")["state"]=="committed"
    finally:
        current.close()
    return {"configuration":config,"definition":parallel["key"],"serial":serial_result,"parallel_origin":a,"parallel_target":b,
            "package_sha256":digest(base/"native-graph.tomc"),"frames":len(span)+37,
            "separate_authority_and_input":True,"budget_rejected":reject,"saved_reopen":True,
            "native_ports_rejected_under_tomc_1":True,"unaligned_fan_in":failed["detail"]}


def semantic(id_, a, b):
    return {"AddRelation":{"id":id_,"relation":{"from":{"Object":a},"to":{"Object":b},
            "kind":"Description","evidence":"editor scope test"}}}


def scoped_case(binary, base, text_evidence, graph):
    reader = Server(binary, base)
    first = text_evidence["id"]
    second = first.rsplit("@",1)[0]+"@2"
    third = first.rsplit("@",1)[0]+"@3"
    media = next(key for key,data in text_evidence["native_keys"].items() if data["shape"]=="s24")
    first_cfg = graph["configuration"]["key"]
    next_cfg = first_cfg.rsplit("@",1)[0]+"@2"
    settings = lambda k: {"SetPlacementSettings":{"id":"closure-main","settings":{"computation":k,
        "parameters":{"branch-gain":{"Rational":["1","2"]}}}}}
    placement = lambda key,rank: {"object":key,"domain":"closure-document","source":None,"position":{"Order":str(rank)}}
    association = "closure-semantic"
    relation = "closure-current-map"
    words = "第二版语句"
    def scope(s,name,action,*edits):
        return s.call("general_action",expected=revision(s),label={"scope":name,"action":action},edits=list(edits))
    def find(s):
        return s.call("general_instance",id="closure-main")
    try:
        ordinary(reader,{"CreateDomain":{"id":"closure-document","domain":"Document"}})
        assert scope(reader,"create","first",{"CreatePlacement":{
            "id":"closure-main","spec":placement(first,9007199254740993)}},settings(first_cfg),
            content_map(relation,first,len(text_evidence["text"]),media,{"AudioSamples":{"start":"0","end":"83"}}),
            semantic(association,first,media))
        initial = find(reader)
        assert initial["spec"]["position"]["Order"]=="9007199254740993"
        reader.call("general_undo",expected=revision(reader),scope="create")
        expected_error(reader,"failed","general_instance",id="closure-main")
        assert reader.call("relation_get",id=relation) is None
        reader.call("general_redo",expected=revision(reader),scope="create")
        assert find(reader)==initial
        update = {**graph["configuration"],"key":next_cfg,"parameters":{"branch-gain":{"Rational":["1","2"]}}}
        def mapped(value, key):
            return content_map(relation,key,len(value),media,{"AudioSamples":{"start":"13","end":"97"}})
        scope(reader,"retarget","change-atomically",text_version(second,words),
              {"RegisterComputation":{"Configuration":update}},{"ChangePlacement":{"id":"closure-main","spec":placement(second,4)}},
              settings(next_cfg),{"RemoveRelation":{"id":relation}},mapped(words,second),
              {"RemoveRelation":{"id":association}},semantic(association,second,media))
        replacement = find(reader)
        assert replacement["spec"]["object"]==second and replacement["settings"]["computation"]==next_cfg
        scope(reader,"other","create-independent",{"CreatePlacement":{"id":"closure-other","spec":placement(first,9)}})
        saved_other = reader.call("general_instance",id="closure-other")
        reader.call("save")
    finally:
        reader.close()
    reader=Server(binary,base)
    try:
        assert find(reader)==replacement
        reader.call("general_undo",expected=revision(reader),scope="retarget")
        assert find(reader)==initial and reader.call("query",kind="text",key=second) is None
        assert reader.call("computation_get",key=next_cfg) is None
        assert reader.call("relation_get",id=relation)["ContentMap"]["source"]["object"] == first
        assert reader.call("general_instance",id="closure-other")==saved_other
        reader.call("general_redo",expected=revision(reader),scope="retarget")
        assert find(reader)==replacement and reader.call("query",kind="text",key=second)["content"]==words
        assert reader.call("computation_get",key=next_cfg)["Configuration"]["key"]==next_cfg
        assert any(entry[0]==association and entry[1]["from"]["Object"]==second for entry in reader.call("query",kind="relations"))
        before = revision(reader)
        failing = [text_version(third,"draft failed"),{"ChangePlacement":{"id":"closure-main","spec":placement(third,3)}},
                   content_map("bad-map",third,len("draft failed"),media,{"AudioSamples":{"start":"0","end":"999999999"}})]
        expected_error(reader,"range","general_action",expected=before,label={"scope":"draft","action":"broken"},edits=failing)
        assert revision(reader)==before and find(reader)==replacement and reader.call("query",kind="text",key=third) is None
        scope(reader,"draft","retry",text_version(third,"different valid content"))
        reader.call("general_undo",expected=revision(reader),scope="draft")
        scope(reader,"dependent","adds-reference",{"CreatePlacement":{"id":"closure-dependent","spec":placement(second,12)}})
        expected_error(reader,"history_conflict","general_undo",expected=revision(reader),scope="retarget")
        reader.call("general_undo",expected=revision(reader),scope="dependent")
        scope(reader,"delete","remove-main",{"RemovePlacement":{"id":"closure-main"}})
        expected_error(reader,"failed","general_instance",id="closure-main")
        expected_error(reader,"history_conflict","general_undo",expected=revision(reader),scope="retarget")
        reader.call("general_undo",expected=revision(reader),scope="delete")
        assert find(reader)==replacement
        reader.call("general_redo",expected=revision(reader),scope="delete")
        expected_error(reader,"failed","general_instance",id="closure-main")
        reader.call("general_undo",expected=revision(reader),scope="delete")
        assert find(reader)==replacement and reader.call("general_instance",id="closure-other")==saved_other
        reader.call("save")
    finally:
        reader.close()
    return {"created_undo_redo":True,"atomic_text_map_relation_configuration":True,"configuration":next_cfg,
            "initial":initial,"result":replacement,"dependent_write_conflict":True,
            "deleted_target_conflict":"history_conflict","undo_delete_restored":True,"failed_version_reuse":third,
            "reopened_and_independent_scope_preserved":True}


def png_checker(path):
    def packet(kind,data):
        return struct.pack(">I",len(data))+kind+data+struct.pack(">I",zlib.crc32(kind+data))
    colors=[bytes([c,c,c,255]) for c in (0,255,255,0)]
    header=struct.pack(">IIBBBBB",2,2,8,6,0,0,0)
    payload=zlib.compress(b"\0"+colors[0]+colors[1]+b"\0"+colors[2]+colors[3])
    path.write_bytes(bytes.fromhex("89504e470d0a1a0a")+packet(b"IHDR",header)+packet(b"IDAT",payload)+packet(b"IEND",b""))


def footprint(parent):
    data=[p.stat() for p in parent.iterdir() if p.is_file() and len(p.name)==64]
    return {"files":len(data),"logical_bytes":sum(f.st_size for f in data),
            "allocated_bytes":sum(f.st_blocks*512 for f in data)}


def scale_case(binary, base):
    resources=base/"resources"
    source_file=resources/"720p.mp4"
    checked("ffmpeg","-v","error","-f","lavfi","-i","testsrc2=size=1280x720:rate=30000/1001",
            "-frames:v","75","-c:v","libx264","-preset","fast","-bf","2","-pix_fmt","yuv420p","-color_range","tv",
            "-colorspace","bt709","-color_primaries","bt709","-color_trc","bt709",source_file)
    png_checker(resources/"checker.png")
    sdk=Server(binary,base)
    total=75
    duration=Fraction(total*1001,30000)
    audio_frames=int(duration*48000)
    before=footprint(base/"project"/"media")
    try:
        primary,_,source_stats=import_member(sdk,"hd-input",source_file.name,None,True)
        layout=footprint(base/"project"/"media")
        same,_,_=import_member(sdk,"hd-input-duplicate",source_file.name,None,True)
        assert same["key"]!=primary["key"] and same["path"]==primary["path"] and footprint(base/"project"/"media")==layout
        overlay=sdk.call("general_task",request="png")["object"]
        checker,_,_=import_member(sdk,"checker-image","checker.png",None,True)
        mono=sdk.call("general_task",request="two-hours")["object"]
        audio,_=audio_run(sdk,"hd-audio",[mono,mono],audio_frames,"mix",output=PCM16)
        def rect(x,y,w,h): return {"x":x,"y":y,"width":w,"height":h}
        def layer(key,t0,t1,target,clip=None,rotation=0,opacity=255):
            return {"object":key,"timing":{"source":time_pair(0),"at":[time_pair(t0),time_pair(t1)]},
                    "transform":{"target":target,"crop":clip,"rotation":rotation,"opacity":opacity}}
        layers=[layer(primary["key"],0,duration,rect(0,0,1264,720),rect(0,0,1264,720)),
                layer(overlay,0,duration,rect(1264,0,16,16),None,90)]
        for i in range(7):
            layers.append(layer(checker["key"],Fraction(i,5),Fraction(i+1,5),rect(i*30+3,13,24,24),None))
        rate={"numerator":30000,"denominator":1001}
        canvas={"width":1280,"height":720,"rate":rate,"frames":total,"background":[0,0,0,0]}
        plan={"canvas":canvas,"layers":layers,"budget":{**DEFAULT,"working_bytes":str(32*2**20)}}
        too_small={**plan,"budget":{**plan["budget"],"temporary_bytes":str(16*2**20)}}
        expected_error(sdk,"limit","general_compose",request="hd-too-small",plan=too_small)
        sdk.call("general_compose",request="hd-composite",plan=plan)
        ready,meter=observe(sdk,"hd-composite",timeout=180)
        assert ready["state"]=="ready",ready
        output=commit(sdk,"hd-composite")
        desc=sdk.call("general_media_read",role="reader",key=output)
        assert len(desc["signal"]["visual"]["boundaries"])==total+1
        output_cost=footprint(base/"project"/"media")
        assert Path(desc["path"]).name==desc["sha256"] and digest(Path(desc["path"]))==desc["sha256"]
        assert int(desc["bytes"])==1280*720*4*total
        with open(desc["path"],"rb") as f:
            f.seek(1270*4)
            assert f.read(4)==bytes([0,255,0,128])
            f.seek((1280*200+1270)*4)
            assert f.read(4)==bytes(4)
        sdk.call("save")
    finally:
        sdk.close()
    assert sdk.peak_rss<=256*2**20 and meter["temporary_sampled_peak"]<=2**31
    command={"visual":output,"rate":rate,"audio":audio["key"],"file":"closure-720p.mkv","max_bytes":str(256*2**20)}
    filename=base/"closure-mux.json"
    record(filename,command)
    start=time.monotonic()
    checked(binary,"general-export-mkv",base/"project",base,filename,capture_output=True)
    mux_time=time.monotonic()-start
    assert meter["wall_s"]+mux_time<=180
    mkv=base/command["file"]
    video=digest_stream(["ffmpeg","-v","error","-i",mkv,"-map","0:v:0","-pix_fmt","rgba","-f","rawvideo","pipe:1"])
    sound=digest_stream(["ffmpeg","-v","error","-i",mkv,"-map","0:a:0","-c:a","pcm_s16le","-f","s16le","pipe:1"])
    assert video==desc["sha256"] and sound==audio["sha256"]
    exe=binary.parent/"examples"/"native_closure"
    ranges=json.loads(checked(exe,base,"ranges",output,capture_output=True).stdout)
    assert len(ranges["range_frames"])==24 and ranges["lease_verified_bytes"]==int(desc["bytes"])
    renderer=json.loads(checked(exe,base,"raster",checker["key"],capture_output=True).stdout)
    return {"dimensions":[1280,720],"frames":total,"rate":rate,"layers":len(layers),"audio_samples":audio_frames,
            "video_sha256":video,"audio_sha256":sound,"mkv_sha256":digest(mkv),"mkv_bytes":mkv.stat().st_size,
            "wall_s":meter["wall_s"],"mux_s":mux_time,"source_metrics":source_stats,"worker_metrics":meter,
            "peak_rss_bytes":sdk.peak_rss,"budget_rejected":True,
            "canonical_layout":{"before":before,"with_source":layout,"with_output":output_cost,
                                "duplicate_input_new_object_same_file":True},
            "range_reads":ranges,"independent_visual_backend":renderer}


def prior_minor(binary, stage_one_binary, stage_one_example, base):
    old=base/"compat"
    old.mkdir(mode=0o700)
    checked(sys.executable,HERE/"accept.py","prepare",old)
    checked(stage_one_example,old,capture_output=True)
    from accept import TOKENS
    import os
    sdk=Server(stage_one_binary,old)
    try:
        checked("node",HERE/"organize.ts",sdk.socket,old/"rust.json","setup",
                env=dict(os.environ,TOM_SDK_TOKEN=TOKENS["editor"]),capture_output=True)
    finally:
        sdk.close()
    file=old/"project"/"state.json"
    version=json.loads(file.read_text())["minor"]
    assert version==2
    sdk=Server(binary,old)
    try:
        restored=sdk.call("general_instance",id="a")
        assert restored["spec"]["position"]["Order"]=="9007199254740993"
        sdk.call("general_undo",scope="a-editor",expected=revision(sdk))
        assert sdk.call("general_instance",id="a")["spec"]["position"]["Order"]=="0"
        sdk.call("general_redo",scope="a-editor",expected=revision(sdk))
        assert sdk.call("general_instance",id="a")==restored
        sdk.call("save")
    finally:
        sdk.close()
    current=json.loads(file.read_text())["minor"]
    assert current==3 and subprocess.run([stage_one_binary,"status",old/"project"],capture_output=True).returncode!=0
    return {"legacy_minor":version,"new_minor":current,"legacy_scope_undo_redo":True,"old_reader_rejects_new_minor":True}


def release_visual(binary, base):
    source_file = base / "resources" / "picture.mp4"
    checked("ffmpeg", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=30000/1001",
            "-frames:v", "12", "-c:v", "libx264", "-bf", "2", "-pix_fmt", "yuv420p",
            "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
            source_file)
    png_checker(base / "resources" / "checker.png")
    server = Server(binary, base)
    try:
        visual, _, _ = import_member(server, "video", source_file.name, None, True)
        checker, _, _ = import_member(server, "release-checker", "checker.png", None, True)
        assert len(visual["signal"]["visual"]["boundaries"]) == 13
        server.call("save")
    finally:
        server.close()
    reference = binary.parent / "examples" / "native_closure"
    ranges = json.loads(checked(reference, base, "ranges", visual["key"], capture_output=True).stdout)
    renderer = json.loads(checked(reference, base, "raster", checker["key"], capture_output=True).stdout)
    assert ranges["verified_sha256"] == visual["sha256"] and len(ranges["range_frames"]) == 24
    assert renderer["custom_sampling"] == "bilinear" and renderer["builtin_rejection"] == "unsupported"
    record(base / "release-visual.json", {"ranges": ranges, "renderer": renderer})
    print(json.dumps({"phase": "release-visual", "verified_reads": 24, "custom_renderer": "bilinear"}), flush=True)


def main():
    import os
    cli=argparse.ArgumentParser()
    cli.add_argument("root",type=Path)
    cli.add_argument("--tom",required=True,type=Path)
    cli.add_argument("--phase",choices=("text","graph","scope","scale","compat","release","all"),default="all")
    args=cli.parse_args()
    base=args.root.resolve()
    binary=args.tom.resolve()
    if args.phase == "release":
        release_visual(binary, base)
    if args.phase in ("text", "release", "all"):
        receipt=native_text_case(binary,base)
        record(base/"closure-text.json",receipt)
        print(json.dumps({"phase":"text","sha256":receipt["document_sha256"]}),flush=True)
    if args.phase in ("graph", "release", "all"):
        receipt=graph_case(binary,base,base/"bound")
        record(base/"closure-graph.json",receipt)
        print(json.dumps({"phase":"graph","sha256":receipt["package_sha256"]}),flush=True)
    if args.phase in ("scope", "release", "all"):
        receipt=scoped_case(binary,base,json.loads((base/"closure-text.json").read_text()),
                            json.loads((base/"closure-graph.json").read_text()))
        record(base/"closure-scope.json",receipt)
        print(json.dumps({"phase":"scope","deleted_target_conflict":receipt["deleted_target_conflict"]}),flush=True)
    if args.phase in ("scale","all"):
        receipt=scale_case(binary,base)
        record(base/"closure-scale.json",receipt)
        print(json.dumps({"phase":"scale","sha256":receipt["mkv_sha256"]}),flush=True)
    if args.phase in ("compat", "release", "all") and os.environ.get("TOM_STAGE_ONE_BIN"):
        receipt=prior_minor(binary,os.environ["TOM_STAGE_ONE_BIN"],os.environ["TOM_STAGE_ONE_EXAMPLE"],base)
        record(base/"closure-compat.json",receipt)
        print(json.dumps({"phase":"compat",**receipt}),flush=True)


if __name__=="__main__":
    main()
