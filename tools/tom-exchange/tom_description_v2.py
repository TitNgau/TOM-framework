#!/usr/bin/env python3
"""Stand-alone reader/writer for the TOM V0.5 graph exchange profile."""
import argparse
from fractions import Fraction
from hashlib import sha256
import json
import os
from pathlib import Path
import sys
import tempfile

import tom_description as v1

PROMPT = "tom.graph.prompt"
PROPERTY = "tom.graph.property"
OBJECT = "tom.graph.object"
RELATION = "tom.graph.relation"
ROLES = {PROMPT, PROPERTY, OBJECT, RELATION}
RELATIONS = {"Association", "Source", "Description", "Revision", "Translation",
             "Adaptation", "Summary", "MeaningClaim", "Dependency", "Mapping"}
BASE = {"scope", "id", "version", "type", "payload"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fields(data, expected):
    require(isinstance(data, dict) and data.keys() == expected, "unsupported required fields")


def number(value, maximum):
    require(v1.matches(v1.UINT, value) and len(value) <= 20 and int(value) <= maximum,
            "noncanonical number or bounds")
    return int(value)


def reference(v):
    fields(v, set(v1.IDENTITY_FIELDS))
    return v1.identity(v, "reference")


def duration(media):
    v1.validate_media(media, "media identity")
    fields(media, {"digest", "domain", "format"})
    if media["domain"] == "sha256:pcm-s16le-mono":
        fields(media["format"], {"Audio"})
        audio = media["format"]["Audio"]
        fields(audio, {"rate", "samples"})
        rate = number(audio["rate"], 192000)
        samples = number(audio["samples"], v1.I64_MAX)
        require(rate >= 8000 and samples > 0, "invalid PCM interpretation")
        return Fraction(samples, rate)
    fields(media["format"], {"Visual"})
    visual = media["format"]["Visual"]
    fields(visual, {"width", "height", "boundaries"})
    number(visual["width"], v1.U64_MAX)
    number(visual["height"], v1.U64_MAX)
    return v1.rational(visual["boundaries"][-1], "media end")


def known(record, records):
    kind = record["type"]
    payload = record["payload"]
    extra = {"links"} if kind in (PROPERTY, RELATION) else {"media"} if kind == OBJECT else set()
    fields(record, BASE | extra)
    if kind == OBJECT:
        identity = record["media"]
        duration(identity)
        canonical = json.dumps(identity, sort_keys=True, separators=(",", ":")).encode("ascii")
        require(record["scope"] == "tom.media" and record["version"] == "1"
                and record["id"] == sha256(canonical).hexdigest() and payload is None,
                "media public identity mismatch")
    elif kind == PROMPT:
        fields(payload, {"text", "origin"})
        require(isinstance(payload["text"], str) and payload["text"].strip(), "empty expression")
        origin = payload["origin"]
        require(isinstance(origin, dict) and origin.keys() in
                ({"human"}, {"capability", "receipt"}, {"legacy_id", "version"})
                and all(isinstance(v, str) and v.strip() for v in origin.values()), "invalid origin")
        if "legacy_id" in origin:
            require(number(origin["version"], v1.U64_MAX) > 0, "invalid legacy version")
    elif kind == PROPERTY:
        fields(payload, {"owner", "representation", "value"})
        owner = reference(payload["owner"])
        require(owner in records and records[owner]["type"] in {PROMPT, OBJECT}, "invalid owner")
        require(v1.matches(v1.TOKEN, payload["representation"]), "invalid property representation")
        require(record["links"] == [payload["owner"]], "owner link mismatch")
    else:
        require(isinstance(payload, dict) and isinstance(payload.get("kind"), str)
                and payload["kind"] in RELATIONS and record["version"] == "1", "invalid relation")
        mapping = payload["kind"] == "Mapping"
        fields(payload, {"from", "to", "kind", "evidence"} | ({"mapping"} if mapping else set()))
        first, last = reference(payload["from"]), reference(payload["to"])
        require(first in records and last in records, "unresolved endpoint")
        a, b = records[first], records[last]
        require(a["type"] in {PROMPT, PROPERTY, OBJECT} and b["type"] in {PROMPT, PROPERTY, OBJECT},
                "unsupported relationship endpoint")
        require(record["links"] == [payload["from"], payload["to"]] and
                isinstance(payload["evidence"], str) and payload["evidence"].strip(), "invalid evidence")
        if mapping:
            m = payload["mapping"]
            fields(m, {"unit", "start", "end", "span", "precision"})
            require(a["type"] == PROMPT and b["type"] == OBJECT and m["unit"] == "Utf8Scalar"
                    and m["precision"] in ["Segment", "Word"], "invalid mapping conditions")
            start, end = (number(m[i], 2**32 - 1) for i in ("start", "end"))
            require(start < end <= len(a["payload"]["text"]), "text anchor outside expression")
            v1.validate_range(m["span"], "mapping")
            require(v1.rational(m["span"][1], "mapping end") <= duration(b["media"]),
                    "mapping outside media")


def validate(doc):
    require(isinstance(doc, dict) and not (doc.keys() - (v1.ROOT_FIELDS | {"legacy"}))
            and doc.get("format") == "tom-description" and doc.get("version") == "2"
            and isinstance(doc.get("records"), list), "expected TOM description v2")
    require("extensions" not in doc or isinstance(doc["extensions"], dict), "invalid extensions")
    if "legacy" in doc:
        legacy = v1.validate_document(doc["legacy"])
        require(len(legacy) == len(doc["legacy"]["records"]), "duplicate legacy identity")
    records = {}
    for record in doc["records"]:
        key, _ = v1.validate_record(record, "graph record")
        require(key not in records, "duplicate graph identity")
        records[key] = record
    for record in records.values():
        for link in record.get("links", []):
            require(reference(link) in records, "unresolved public link")
        if "media" in record:
            end = duration(record["media"])
            if "range" in record:
                require(v1.rational(record["range"][1], "range end") <= end, "range outside media")
        else:
            require("range" not in record, "range without media")
        kind = record["type"]
        if kind in ROLES:
            known(record, records)
        else:
            require(not kind.startswith("tom.graph."), "unknown required graph role")
    return doc


def read(path):
    with path.open("rb") as handle:
        return validate(v1.parse(handle.read(v1.MAX_BYTES + 1)))


def write(path, doc):
    data = json.dumps(validate(doc), ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    require(len(data) <= v1.MAX_BYTES, "output budget")
    # Atomic no-clobber output leaves existing files intact on failure.
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as handle:
        temporary = Path(handle.name)
        try:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
            os.link(temporary, path)
        finally:
            temporary.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    for action in ("validate", "roundtrip", "append"):
        cmd = sub.add_parser(action)
        cmd.add_argument("source", type=Path)
        if action != "validate":
            cmd.add_argument("destination", type=Path)
        if action == "append":
            cmd.add_argument("record")
    args = parser.parse_args()
    try:
        doc = read(args.source)
        if args.action == "append":
            doc["records"].append(v1.parse(args.record.encode()))
        if args.action != "validate":
            write(args.destination, doc)
    except (ValueError, OSError, KeyError, TypeError) as exc:
        print(f"tom_description_v2: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
