"""Generate and register proxies using the public production session APIs."""
from fractions import Fraction
import hashlib
import json
import time


DEFINITION = dict(implementation="tom.ffmpeg.proxy",version=1,
                  configuration_schema="tom.production.proxy.1")


def revision(call):
    return call("revision",role="observer")["revision"]


def generate(call, request, original, output, resource, *, width, height, bitrate, max_bytes,
             codec="h264_videotoolbox", cancelled=lambda: False):
    """Stream a dimension-matched representation, then save its exact source binding."""
    source=call("production_original",key=original)
    signal=source["signal"]["visual"]
    if signal["constant_rate"] is None or signal["duration"] is None:
        raise ValueError("this proxy adapter requires a moving CFR source")
    rate=Fraction(*map(int,signal["constant_rate"]))
    extent=signal["frames"]
    if Fraction(*map(int,signal["duration"])) != extent/rate:
        raise ValueError("proxy source range does not cover complete output frames")
    if width*signal["height"] != height*signal["width"]:
        raise ValueError("proxy output must preserve the source aspect ratio")
    program=dict(video=dict(width=width,height=height,rate=[rate.numerator,rate.denominator],
        frames=extent,layers=[dict(input=0,source=[0,1],start_frame=0,end_frame=extent,
            target=dict(x=0,y=0,width=width,height=height),sampling="lanczos")],
        audio=None,codec=codec,container="mp4",bitrate=bitrate))
    computation=call("production_save_program",expected=revision(call),spec=dict(program=program,inputs=[original]))
    call("production_run_program",request=request,spec=dict(computation=computation["key"],
          expected=revision(call),file=output,max_bytes=max_bytes))
    logical_revision=revision(call)
    controls=[]
    def ready(name):
        while True:
            started=time.monotonic()
            revision(call)
            controls.append((time.monotonic()-started)*1000)
            if cancelled():
                call("production_cancel",request=name)
            status=call("production_task",role="observer",request=name)
            if status["state"]!="running":
                if status["state"]!="ready":
                    raise RuntimeError(status)
                return
            time.sleep(.025)
    ready(request)
    call("production_commit",request=request,expected=logical_revision)
    binder=f"{request}-resource"
    call("production_bind",request=binder,spec=dict(file=resource,
         source=dict(member=dict(stream=0,channel=None),decode_index=False)))
    ready(binder)
    proxy=call("production_commit",request=binder,expected=logical_revision)["object"]
    opened=call("production_original",key=proxy)
    proof_name=f"{request}-grid"
    call("production_preview_open",request=proof_name,spec=dict(original=original,proxy=proxy,
         representation="proxy",first_frame=0,end_frame=extent))
    call("production_preview_close",request=proof_name)
    selection=dict(original=original,proxy=proxy,generation=computation["key"],mapping="identical-frame-grid",
        original_sha256=source["evidence"]["container_sha256"],proxy_sha256=opened["evidence"]["container_sha256"])
    key=call("general_new_ref")
    payload=json.dumps(selection,separators=(",",":"),allow_nan=False)
    record=dict(key=key,definition=DEFINITION,configuration=payload,
                configuration_sha256=hashlib.sha256(payload.encode()).hexdigest(),
                use_inputs=[dict(object=original,range=None),dict(object=proxy,range=None)])
    call("edit",expected=revision(call),edits=[dict(RegisterComputation=dict(Streaming=record))])
    return dict(representation=selection,association=key,encoding=computation,
                proxy_bytes=opened["source_bytes"],control_history_ms=controls)


def reopen(call, association):
    record=call("computation_get",role="observer",key=association)["Streaming"]
    info=record["configuration"]
    if record["definition"]!=DEFINITION or hashlib.sha256(info.encode()).hexdigest()!=record["configuration_sha256"]:
        raise ValueError("unsupported proxy association")
    selection=json.loads(info)
    generation=call("production_program",computation=selection["generation"])
    if [entry["object"] for entry in generation["use_inputs"]]!=[selection["original"]]:
        raise ValueError("proxy generation lost its original input binding")
    for label in ("original","proxy"):
        source=call("production_original",key=selection[label])
        if source["evidence"]["container_sha256"]!=selection[f"{label}_sha256"]:
            raise ValueError("proxy association no longer matches its bound objects")
    return selection
