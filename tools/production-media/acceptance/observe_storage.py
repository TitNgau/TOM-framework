"""Sample the actual output filesystem and shared macOS GPU during a job."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import time


def gpu():
    argv=["/usr/sbin/ioreg","-r","-c","AGXAccelerator","-d","1","-w","0","-l"]
    result=subprocess.run(argv,text=True,capture_output=True,timeout=5)
    fields="Device Utilization %|Renderer Utilization %|Tiler Utilization %|Alloc system memory|In use system memory"
    parsed={name:int(n) for name,n in re.findall(r'"('+fields+r')"=(\d+)',result.stdout)}
    return dict(argv=argv,value=parsed,exit_code=result.returncode,error=result.stderr.strip())


def sample(root):
    out=[]
    for path in [*root.glob(".tom-stream-*/output"),*root.glob(".timeline-output/*"),
                 *root.glob("export.mp4"),*root.glob("mixed.mp4")]:
        try:
            info=path.stat()
        except FileNotFoundError:
            continue
        out.append(dict(path=path.relative_to(root).as_posix(),logical_bytes=info.st_size,
                        allocated_bytes=info.st_blocks*512))
    return out


def monitor(root, until, output, limit, final_file=None, pid=None):
    from common import output_storage
    from exports import ps_tree
    started=time.monotonic()
    output=output.open("w",buffering=1)
    try:
        while True:
            elapsed=time.monotonic()-started
            finished=until.is_file()
            storage = output_storage(root/final_file,root) if final_file else None
            report = dict(seconds=elapsed,time_epoch=time.time(),gpu_system=gpu(),completed=finished)
            if storage is None:
                report["files"] = sample(root)
            else:
                report["output_paths"] = storage
            if pid is not None:
                report["tree"] = ps_tree(pid)
            output.write(json.dumps(report)+"\n")
            if finished:
                return
            if elapsed>limit:
                raise TimeoutError(until)
            time.sleep(5)
    finally:
        output.close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for name in ("root","until","output"):
        parser.add_argument(name,type=Path)
    parser.add_argument("--maximum-seconds",type=float,default=14400)
    parser.add_argument("--final-file")
    parser.add_argument("--pid",type=int)
    args=parser.parse_args()
    monitor(args.root.resolve(),args.until.resolve(),args.output.resolve(),args.maximum_seconds,
            args.final_file,args.pid)
