#!/usr/bin/env python3
"""Independent TOM text-exchange 1.0 reader and writer (Python standard library)."""

import argparse
import hashlib
import json
import math
import os
import re
import tempfile
from pathlib import Path

MIB = 1 << 20
MAX_LINE = 64 << 10
SCHEMAS = {
    "text": ("id ref encoding scalars bytes sha256 chunks", "origin"),
    "text-chunk": ("text index value", ""),
    "media": ("id ref shape identity", ""),
    "mapping": ("id source target precision evidence", "law boundaries"),
    "property": ("id owner type value evidence", ""),
    "relation": ("id type endpoints evidence", ""),
    "evidence": ("id method actor", "detail"),
    "extension": ("id type links payload", ""),
}
PRECISION = {"segment", "word", "grapheme", "orthographic", "token", "exact"}


def require(predicate, message):
    if not predicate:
        raise ValueError(message)


def fields(obj, required, optional=""):
    required, optional = set(required.split()), set(optional.split())
    require(isinstance(obj, dict) and required <= obj.keys() <= required | optional,
            "wrong object fields")


def matches(value, pattern):
    require(isinstance(value, str) and re.fullmatch(pattern, value) is not None,
            "invalid string representation")
    return value


def identity(value):
    return matches(value, r"[A-Za-z0-9][A-Za-z0-9_.-]{0,95}")


def sha(value):
    return matches(value, r"[a-f0-9]{64}")


def number(value, bits=64):
    result = int(matches(value, r"0|[1-9][0-9]{0,19}"))
    require(result < 1 << bits, "integer overflow")
    return result


def ratio(value):
    require(isinstance(value, list) and len(value) == 2, "wrong rational shape")
    n = int(matches(value[0], r"0|-?[1-9][0-9]{0,18}"))
    d = number(value[1], 63)
    require(-(1 << 63) <= n < 1 << 63 and d and math.gcd(n, d) == 1,
            "noncanonical rational")
    return n, d


def less(a, b):
    return a[0] * b[1] < b[0] * a[1]


def ref(value):
    matches(value, r"[a-f0-9]{32}:[a-f0-9]{32}@[1-9][0-9]{0,19}")
    issuer, tail = value.split(":")
    local, version = tail.split("@")
    require(int(issuer, 16) and int(local, 16) and number(version), "invalid authority key")


def pairs(items):
    obj = {}
    for key, value in items:
        require(key not in obj, "duplicate JSON key")
        obj[key] = value
    return obj


def reject_number(_):
    raise ValueError("native JSON numbers are forbidden")


def check_tree(value, level=1):
    require(level <= 32, "JSON depth")
    if isinstance(value, dict):
        if set(value) == {"decimal"}:
            matches(value["decimal"], r"-?(?:0|[1-9][0-9]*)\.[0-9]*[1-9]")
        for key, child in value.items():
            key.encode("utf-8")
            check_tree(child, level + 1)
    elif isinstance(value, list):
        for child in value:
            check_tree(child, level + 1)
    elif isinstance(value, str):
        value.encode("utf-8")


def read_line(handle, *, validated=False):
    raw = handle.readline(MAX_LINE + 1)
    require(raw and len(raw) <= MAX_LINE and raw[:1] == b"{" and raw[-1:] == b"\n",
            "unterminated, overlong or invalid line")
    if validated:
        return raw, json.loads(raw)
    obj = json.loads(raw.decode("utf-8"), object_pairs_hook=pairs,
                     parse_int=reject_number, parse_float=reject_number,
                     parse_constant=reject_number)
    check_tree(obj)
    return raw, obj


def origin(value):
    if value in (None, "Unspecified"):
        return
    require(isinstance(value, dict) and len(value) == 1, "unknown Text origin")
    name, body = next(iter(value.items()))
    require(name in ("Human", "External"), "unknown Text origin")
    fields(body, "author" if name == "Human" else "capability receipt")
    require(all(isinstance(v, str) and v.strip() and len(v.encode()) <= 4096
                for v in body.values()), "invalid Text origin")


def native_media(row, interpretation, channel):
    fields(interpretation, "provider implementation container codec source_start time_base channels channel_layout role rule request_sha256 signal")
    labels = ("provider", "implementation", "container", "codec", "channel_layout", "role", "rule")
    for name in labels:
        text = interpretation[name]
        require((text is None and name in ("role","channel_layout")) or
                (isinstance(text, str) and text.strip() and len(text.encode()) <= 512),
                "invalid native evidence")
    sha(interpretation["request_sha256"])
    if interpretation["source_start"] is not None:
        ratio(interpretation["source_start"])
    if interpretation["time_base"] is not None:
        require(ratio(interpretation["time_base"])[0] > 0, "native time base")
    signal = interpretation["signal"]
    shape = row["shape"]
    require(signal.get("kind") == shape, "native media shape")
    if shape == "audio":
        fields(signal, "kind sample valid_bits rate samples")
        widths = {"s16_le":16, "s24_le":24, "s32_le":32, "f32_le":32, "f64_le":64}
        width = widths.get(signal["sample"])
        require(width, "unknown native sample representation")
        valid = number(signal["valid_bits"], 32)
        count = number(signal["samples"])
        require(0 < valid <= width and (signal["sample"][0] != "f" or valid == width)
                and number(signal["rate"],32) and 0 < count <= 2**63 - 1
                and count * (width // 8) <= 2**64-1, "native Audio extent")
        require(number(channel,32) < number(interpretation["channels"],32), "native channel selection")
        return {"sample":count}
    require(shape == "visual" and channel is None and interpretation["channels"] is None
            and interpretation["role"] is None and interpretation["channel_layout"] is None,
            "native Visual member")
    fields(signal, "kind pixels width height rotation color frames duration grid_sha256")
    width, height = number(signal["width"],32), number(signal["height"],32)
    pixels = {"rgb8":3, "rgba8":4, "rgba16_le":8}.get(signal["pixels"])
    count = number(signal["frames"])
    require(width and height and pixels and width * height * pixels * max(count,1) <= 2**64-1
            and number(signal["rotation"],32) in (0,90,180,270), "native Visual extent")
    sha(signal["grid_sha256"])
    color = signal["color"]
    fields(color,"primaries transfer matrix range alpha interpretation")
    require(color["alpha"] in ("opaque","straight","premultiplied","unknown"), "native Alpha")
    for key, label in color.items():
        if key != "alpha":
            require(label is None or (isinstance(label,str) and label.strip() and len(label.encode()) <= 512),
                    "native color description")
    result = {"pixel":(width,height),"frame":count}
    if signal["duration"] is not None:
        end = ratio(signal["duration"])
        require(count and end[0] > 0, "native Visual duration")
        result["time"] = end
    else:
        require(not count,"native static Visual timing")
    return result


def media(row, minor):
    value = row["identity"]
    fields(value, "container_sha256 decoded_sha256 stream format", "channel")
    sha(value["container_sha256"])
    sha(value["decoded_sha256"])
    number(value["stream"], 32)
    part = value["format"]
    channel = value.get("channel")
    if part.get("layout") == "native":
        require(minor == "1", "native media requires .tom 1.1")
        fields(part,"layout interpretation")
        return native_media(row, part["interpretation"], channel)

    if row["shape"] == "audio":
        fields(part, "layout rate samples")
        require(part["layout"] == "s16le-mono" and number(part["rate"], 32),
                "invalid Audio interpretation")
        number(channel, 32)
        count = number(part["samples"])
        require(count, "empty Audio")
        return {"sample": count}
    require(row["shape"] == "visual", "unknown media shape")
    fields(part, "layout width height frames grid_sha256", "duration")
    require(part["layout"] == "rgb24" and channel is None, "invalid Visual interpretation")
    size = (number(part["width"], 32), number(part["height"], 32))
    require(all(size), "empty Visual")
    sha(part["grid_sha256"])
    count = number(part["frames"])
    if part.get("duration") is None:
        require(not count, "static Visual claims intrinsic frames")
        return {"pixel": size, "frame": 0}
    end = ratio(part["duration"])
    require(count and end[0] > 0, "invalid Visual timing")
    return {"pixel": size, "frame": count, "time": end}


def links(row):
    kind = row["kind"]
    if kind == "text-chunk":
        return [row["text"]]
    if kind == "mapping":
        return [row["source"]["object"], row["target"]["object"], row["evidence"]]
    if kind == "property":
        return [row["owner"], row["evidence"]]
    if kind == "relation":
        return [row["evidence"], *(part["object"] for part in row["endpoints"])]
    if kind == "extension":
        return row["links"]
    return []


def scope(value, table):
    fields(value, "object unit", "span rect")
    key, unit = identity(value["object"]), value["unit"]
    kind, extent = table.get(key, (None, None))
    require(kind in {"text", "media"} and unit in extent, "incompatible coordinate")
    limit = extent[unit]
    if unit == "pixel":
        require(value.get("span") is None and isinstance(value.get("rect"), list)
                and len(value["rect"]) == 4, "invalid rectangle")
        x, y, w, h = (number(v, 32) for v in value["rect"])
        require(w and h and x + w <= limit[0] and y + h <= limit[1], "pixel bounds")
        return None
    require(value.get("rect") is None and isinstance(value.get("span"), list)
            and len(value["span"]) == 2, "invalid span")
    if unit == "time":
        start, end = map(ratio, value["span"])
        require(start[0] >= 0 and less(start, end) and not less(limit, end), "time bounds")
        return None
    start, end = (number(v) for v in value["span"])
    require(start < end <= limit, "integer bounds")
    return start, end


def validate_mapping(row, table):
    a = scope(row["source"], table)
    b = scope(row["target"], table)
    precision = row["precision"]
    require(precision in PRECISION, "unknown precision")
    if table[row["evidence"]][1] == "asr-segment":
        require(precision == "segment" and row.get("law") in (None,"whole"),
                "ASR segment does not certify finer boundaries")
    law = row.get("law")
    if law is None:
        law = "whole"
    grid = row.get("boundaries", [])
    require(isinstance(grid, list), "invalid boundary list")
    if law == "whole":
        require(not grid, "whole correspondence has no boundary table")
    elif law == "affine":
        require(a and b and not grid and precision == "exact", "invalid affine contract")
    else:
        require(law == "boundaries" and a and b and 2 <= len(grid) <= 4096,
                "invalid boundary table")
        require(all(isinstance(p, list) and len(p) == 2 for p in grid), "invalid boundary")
        grid = [[number(i), number(j)] for i, j in grid]
        require(grid[0] == [a[0], b[0]] and grid[-1] == [a[1], b[1]]
                and all(i < k and j < l for (i, j), (k, l) in zip(grid, grid[1:])),
                "unordered or incomplete boundaries")


def check_header(header):
    fields(header, "kind format major minor document requires")
    require((header["kind"], header["format"], header["major"]) == ("header", "tom.text-exchange", "1")
            and (header["minor"], header["requires"]) in (("0", []),("1", ["native-media-1"])),
            "unsupported format or required feature")
    identity(header["document"])


def read(path, *, text_id=None, page=None):
    """Validate the full document, with an optional Text or record page result."""
    if page is not None:
        start, limit, owner = page
        require(text_id is None and start >= 0 and 1 <= limit <= 1024, "page bounds")
    result = {"rows": [], "next": None}
    page_bytes = 64
    table, total_bytes, total_links, total_text = {}, 0, 0, 0
    count, current = 0, None
    object_refs = set()
    chosen = [] if text_id is not None else None
    digest = hashlib.sha256()
    with open(path, "rb") as handle, tempfile.TemporaryFile() as verified:
        raw, header = read_line(handle)
        check_header(header)
        total_bytes += len(raw)
        digest.update(raw)
        while True:
            raw, row = read_line(handle)
            total_bytes += len(raw)
            require(total_bytes <= 128 * MIB, "document budget")
            kind = row.get("kind")
            if kind != "text-chunk" and current:
                name, remaining, index, byte_count, scalars, predicted, h = current
                require(remaining == index and byte_count == scalars == 0
                        and h.hexdigest() == predicted, "Text extent or digest mismatch")
                current = None
            if kind == "footer":
                fields(row, "kind rows sha256")
                require(number(row["rows"]) == count and digest.hexdigest() == sha(row["sha256"])
                        and not handle.read(1), "footer or trailing bytes")
                break
            require(kind in SCHEMAS and count < 300_000, "unknown row or body budget")
            needed, allowed = SCHEMAS[kind]
            fields(row, "kind " + needed, allowed)
            count += 1
            verified.write(raw)
            digest.update(raw)
            extra = None
            if kind in {"text","media"}:
                ref(row["ref"])
                require(row["ref"] not in object_refs, "duplicate public ObjectRef in one document")
                object_refs.add(row["ref"])
            if kind == "text":
                name = identity(row["id"])
                size, scalars = number(row["bytes"]), number(row["scalars"], 32)
                total_text += size
                require(row["encoding"] == "utf-8" and size <= 8 * MIB
                        and total_text <= 32 * MIB, "Text encoding or quota")
                origin(row.get("origin"))
                chunks = number(row["chunks"])
                require(chunks <= 300_000, "chunk count budget")
                current = (name, chunks, 0, size, scalars, sha(row["sha256"]), hashlib.sha256())
                extra = {"scalar": scalars}
            elif kind == "text-chunk":
                require(current, "orphan Text chunk")
                name, remaining, index, byte_count, scalars, predicted, h = current
                value = row["value"]
                require(isinstance(value, str), "chunk is not a string")
                encoded = value.encode("utf-8")
                require(row["text"] == name and number(row["index"]) == index < remaining
                        and 0 < len(encoded) <= min(byte_count, 32 << 10)
                        and len(value) <= scalars, "invalid Text chunk")
                h.update(encoded)
                current = (name, remaining, index + 1, byte_count - len(encoded),
                           scalars - len(value), predicted, h)
                if name == text_id:
                    chosen.append(value)
            elif kind == "media":
                extra = media(row, header["minor"])
            elif kind == "evidence":
                detail = row.get("detail")
                values = [row["actor"], row["method"], detail if detail is not None else "declared evidence"]
                require(all(isinstance(v, str) and v.strip() for v in values)
                        and sum(len(v.encode()) for v in values) <= 4096, "invalid evidence")
                extra = row["method"]
            elif kind == "relation":
                endpoints = row["endpoints"]
                require(row["type"] in {"association", "provenance"}
                        and isinstance(endpoints, list) and 0 < len(endpoints) <= 64,
                        "unknown relation or invalid roles")
                for endpoint in endpoints:
                    fields(endpoint, "object role")
                    identity(endpoint["role"])
            elif kind in {"property", "extension"}:
                identity(row["type"])
                if kind == "extension":
                    require(isinstance(row["links"], list) and len(row["links"]) <= 64,
                            "invalid extension links")
            if "id" in row:
                local = identity(row["id"])
                require(local not in table, "duplicate record ID")
                table[local] = kind, extra
            total_links += len(links(row))
            require(total_links <= 1_000_000, "reference budget")
        verified.seek(0)
        for offset in range(count):
            _, row = read_line(verified, validated=True)
            kind = row["kind"]
            if page is not None and offset >= start and result["next"] is None:
                relevant = owner is None or (kind == "mapping" and owner in
                            (row["source"]["object"], row["target"]["object"]))
                if relevant:
                    size = len(encode(row))
                    if len(result["rows"]) == limit or page_bytes + size > 512 << 10:
                        result["next"] = offset
                    else:
                        result["rows"].append(row)
                        page_bytes += size
            require(all(identity(k) in table for k in links(row)), "dangling reference")
            if "evidence" in row:
                require(table[row["evidence"]][0] == "evidence", "wrong evidence kind")
            if kind == "mapping":
                validate_mapping(row, table)
            if kind == "property":
                require(table[row["owner"]][0] in {"text", "media", "mapping"}, "property owner")
            if kind == "relation":
                require(all(table[e["object"]][0] in {"text", "media"}
                            for e in row["endpoints"]), "relation endpoint")
                if row["type"] == "provenance":
                    directions = [e["role"].split(".")[0] for e in row["endpoints"]]
                    require(set(directions) == {"in", "out"}
                            and all(e["role"].startswith(("in.", "out."))
                                    for e in row["endpoints"]), "provenance roles")
    if page is not None:
        require(start <= count, "page offset")
        require(owner is None or owner in table, "unknown owner")
        return result
    if text_id is not None:
        require(table.get(text_id, (None,))[0] == "text", "unknown Text")
        return "".join(chosen)
    return {"sha256": digest.hexdigest(), "rows": count, "bytes": total_bytes}


def encode(row):
    return (json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")


def header(document, minor="0"):
    value = dict(kind="header", format="tom.text-exchange", major="1", minor=minor,
                 document=document, requires=["native-media-1"] if minor == "1" else [])
    check_header(value)
    return value


def publish(target, writer):
    target = Path(target)
    with tempfile.NamedTemporaryFile(dir=target.parent, prefix=".tom-text-") as temp:
        writer(temp)
        temp.flush()
        os.fsync(temp.fileno())
        read(temp.name)
        os.link(temp.name, target)


def write(target, document, rows, *, minor="0"):
    """Construct a valid document from an iterator of body records."""
    def create(output):
        count, size = 0, 0
        for row in stream(document, rows, minor=minor):
            # stream yields the independently checksummed footer last.
            data = encode(row)
            size += len(data)
            count += 1
            require(len(data) <= MAX_LINE and size <= 128 * MIB and count <= 300_002,
                    "writer budget")
            output.write(data)
    publish(target, create)


def stream(document, rows, *, minor="0"):
    h = hashlib.sha256()
    first = header(document, minor)
    h.update(encode(first))
    yield first
    count = 0
    for row in rows:
        h.update(encode(row))
        count += 1
        yield row
    yield dict(kind="footer", rows=str(count), sha256=h.hexdigest())


def roundtrip(source, target):
    """Copy the exact validated bytes, including unknown extensions."""
    def copy(output):
        with open(source, "rb") as handle:
            remaining = 128 * MIB + 1
            while remaining and (chunk := handle.read(min(remaining, MIB))):
                output.write(chunk)
                remaining -= len(chunk)
            require(remaining and not handle.read(1), "document budget")
    publish(target, copy)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["validate", "text", "page", "roundtrip", "write"])
    parser.add_argument("file", type=Path)
    parser.add_argument("argument", nargs="?")
    parser.add_argument("--start", type=int, default=0)
    parser.add_argument("--limit", type=int, default=256)
    parser.add_argument("--owner")
    args = parser.parse_args()
    try:
        if args.operation == "validate":
            print(json.dumps(read(args.file)))
        elif args.operation == "text":
            require(args.argument, "text ID required")
            print(read(args.file, text_id=args.argument), end="")
        elif args.operation == "page":
            print(json.dumps(read(args.file, page=(args.start, args.limit, args.owner)), ensure_ascii=False))
        elif args.operation == "roundtrip":
            require(args.argument, "target required")
            roundtrip(args.file, args.argument)
        else:
            require(args.argument, "target required")
            with args.file.open("rb") as source:
                _, metadata = read_line(source)
                check_header(metadata)
                def rows():
                    while source.peek(1):
                        yield read_line(source)[1]
                write(args.argument, metadata["document"], rows(), minor=metadata["minor"])
    except (ValueError, OSError, TypeError, KeyError, AttributeError, RecursionError) as error:
        parser.exit(1, f"invalid .tom: {error}\n")


if __name__ == "__main__":
    main()
