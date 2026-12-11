"""Prove cache invalidation after replacement and in-place changes."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil

from common import Server, bind, await_ready, commit, record, setup


def denied(sdk,key):
    try:
        sdk.call("production_frame",key=key,frame="1")
    except RuntimeError as failure:
        assert failure.args[0]["code"]=="identity",failure
        return failure.args[0]
    raise AssertionError("changed resource was accepted")


def run(binary,root,source):
    setup(binary,root,{"mutable.mp4":source})
    s=Server(binary,root)
    try:
        key,_,_=bind(s,"picture","mutable.mp4")
        original=s.call("production_frame",key=key,frame="1")["sha256"]
        cached=s.call("production_frame",key=key,frame="1")
        assert cached["cache"]["hits"]>=1
        file=root/"resources/mutable.mp4"
        new=root/"resources/replacement.mp4"
        shutil.copyfile(source,new)
        with new.open("ab") as output:
            output.write(b"modified source fixture")
        os.replace(new,file)
        replaced=denied(s,key)
        s.call("production_rebind",request="wrong",key=key,file="mutable.mp4")
        try:
            await_ready(s,"wrong")
        except RuntimeError as failure:
            assert failure.args[0][1]["code"]=="identity",failure
        else:
            raise AssertionError("changed digest was rebound")
        recovered=root/"resources/restored.mp4"
        shutil.copyfile(source,recovered)
        s.call("production_rebind",request="restored",key=key,file="restored.mp4")
        await_ready(s,"restored")
        assert commit(s,"restored")["object"]==key
        assert s.call("production_frame",key=key,frame="1")["sha256"]==original
        # The in-place write keeps size and deliberately restores mtime. The stamp
        # still changes because the underlying inode's ctime is captured.
        stat=recovered.stat()
        with recovered.open("r+b") as handle:
            prefix=handle.read(1)
            handle.seek(0)
            handle.write(bytes([prefix[0]^255]))
        os.utime(recovered,ns=(stat.st_atime_ns,stat.st_mtime_ns))
        inplace=denied(s,key)
        backup=root/"resources/reopened.mp4"
        shutil.copyfile(source,backup)
        s.call("production_rebind",request="reopened",key=key,file="reopened.mp4")
        await_ready(s,"reopened")
        commit(s,"reopened")
        s.call("save")
    finally:
        s.close()
    s=Server(binary,root)
    try:
        assert s.call("production_frame",key=key,frame="1")["sha256"]==original
    finally:
        s.close()
    record(root/"invalidation.json",dict(key=key,replacement=replaced,inplace=inplace,frame_sha256=original,
                                        source_sha256=hashlib.file_digest(source.open("rb"),"sha256").hexdigest(),
                                        original_cache=cached["cache"],reopened=True))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("tom",type=Path)
    cli.add_argument("root",type=Path)
    cli.add_argument("source",type=Path)
    args=cli.parse_args()
    run(args.tom.resolve(),args.root.resolve(),args.source.resolve())
