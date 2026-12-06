#!/usr/bin/env python3
"""Independent TOM local SDK caller using the public Unix JSON v1 protocol."""
import json
import os
import socket
import sys

LIMIT = 4 * 1024 * 1024


def call(path, token, request):
    data = json.dumps({"protocol": "1", "token": token, "request": request},
                      separators=(",", ":")).encode() + b"\n"
    if len(data) > LIMIT:
        raise ValueError("request budget")
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(45)
        connection.connect(str(path))
        connection.sendall(data)
        with connection.makefile("rb") as stream:
            line = stream.readline(LIMIT + 1)
    if not line.endswith(b"\n") or len(line) > LIMIT:
        raise ValueError("invalid response frame")
    return json.loads(line)


if __name__ == "__main__":
    ret = call(sys.argv[1], os.environ["TOM_SDK_TOKEN"], json.load(sys.stdin))
    json.dump(ret, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
