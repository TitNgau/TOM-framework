#!/usr/bin/env python3
"""Validate and edit standalone TOM description exchange JSON v1."""

import argparse
import json
import os
import re
import sys
import tempfile
from fractions import Fraction
from math import gcd
from pathlib import Path


MAX_BYTES = 1024 * 1024
MAX_DEPTH = 64
U64_MAX = 2**64 - 1
I64_MIN = -(2**63)
I64_MAX = 2**63 - 1
ROOT_FIELDS = {"format", "version", "records", "extensions"}
IDENTITY_FIELDS = ("scope", "id", "version")
TOKEN = re.compile(r"[A-Za-z0-9._-]{1,160}")
UINT = re.compile(r"0|[1-9][0-9]*")
INT = re.compile(r"0|-?[1-9][0-9]*")
DECIMAL = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?")
DIGEST = re.compile(r"[0-9a-f]{64}")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def reject_number(_value):
    raise ValueError("JSON numbers must use a $number tag")


def check_values(value, depth=1):
    if isinstance(value, (dict, list)) and depth > MAX_DEPTH:
        raise ValueError("document exceeds 64 levels")
    if isinstance(value, dict):
        if "$number" in value and (len(value) != 1 or not matches(DECIMAL, value["$number"])):
            raise ValueError("invalid $number tag")
        for key, member in value.items():
            key.encode("utf-8")
            check_values(member, depth + 1)
    elif isinstance(value, list):
        for member in value:
            check_values(member, depth + 1)
    elif isinstance(value, str):
        value.encode("utf-8")


def parse(data):
    if len(data) > MAX_BYTES:
        raise ValueError("input exceeds 1 MiB")
    try:
        value = json.loads(
            data.decode("utf-8"),
            object_pairs_hook=unique_object,
            parse_int=reject_number,
            parse_float=reject_number,
            parse_constant=reject_number,
        )
    except RecursionError as error:
        raise ValueError("document exceeds 64 levels") from error
    check_values(value)
    return value


def matches(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def require_fields(value, fields, label):
    if not isinstance(value, dict) or not all(field in value for field in fields):
        raise ValueError(f"{label} must be an object with {', '.join(fields)}")


def identity(value, label):
    require_fields(value, IDENTITY_FIELDS, label)
    scope, identifier, version = (value[field] for field in IDENTITY_FIELDS)
    if not matches(TOKEN, scope) or not matches(TOKEN, identifier):
        raise ValueError(f"{label} has an invalid scope or id")
    if (
        not matches(UINT, version)
        or version == "0"
        or len(version) > 20
        or int(version) > U64_MAX
    ):
        raise ValueError(f"{label} version must be a canonical positive u64")
    return scope, identifier, version


def signed_integer(value, label):
    if not matches(INT, value) or len(value) > 20:
        raise ValueError(f"{label} must be a canonical i64 string")
    integer = int(value)
    if not I64_MIN <= integer <= I64_MAX:
        raise ValueError(f"{label} is outside the i64 range")
    return integer


def rational(value, label):
    if not isinstance(value, list) or len(value) != 2:
        raise ValueError(f"{label} must contain a numerator and denominator")
    numerator = signed_integer(value[0], f"{label} numerator")
    denominator = signed_integer(value[1], f"{label} denominator")
    if denominator <= 0 or gcd(numerator, denominator) != 1:
        raise ValueError(f"{label} must be reduced with a positive denominator")
    return Fraction(numerator, denominator)


def validate_range(value, label):
    if not isinstance(value, list) or len(value) != 2:
        raise ValueError(f"{label} must contain a start and end")
    start = rational(value[0], f"{label} start")
    end = rational(value[1], f"{label} end")
    if not 0 <= start < end:
        raise ValueError(f"{label} must have a nonnegative start and a greater end")


def validate_media(media, label):
    require_fields(media, ("domain", "digest", "format"), label)
    if not matches(DIGEST, media["digest"]):
        raise ValueError(f"{label} digest must be lowercase SHA-256 hex")
    if media["domain"] == "sha256:pcm-s16le-mono":
        require_fields(media["format"], ("Audio",), f"{label} format")
        audio = media["format"]["Audio"]
        require_fields(audio, ("rate", "samples"), f"{label} Audio format")
        if not matches(UINT, audio["rate"]) or audio["rate"] == "0":
            raise ValueError(f"{label} Audio rate must be a positive decimal string")
        if not matches(UINT, audio["samples"]):
            raise ValueError(f"{label} Audio samples must be an unsigned decimal string")
    elif media["domain"] == "sha256:rgb24-pts-zero":
        require_fields(media["format"], ("Visual",), f"{label} format")
        visual = media["format"]["Visual"]
        require_fields(visual, ("width", "height", "boundaries"), f"{label} Visual format")
        if any(not matches(UINT, visual[key]) or visual[key] == "0" for key in ("width", "height")):
            raise ValueError(f"{label} Visual dimensions must be positive decimal strings")
        boundaries = visual["boundaries"]
        if not isinstance(boundaries, list) or len(boundaries) < 2:
            raise ValueError(f"{label} Visual format requires at least two boundaries")
        previous = rational(boundaries[0], f"{label} first boundary")
        if previous != 0:
            raise ValueError(f"{label} Visual boundaries must start at zero")
        for boundary in boundaries[1:]:
            current = rational(boundary, f"{label} boundary")
            if current <= previous:
                raise ValueError(f"{label} Visual boundaries must increase")
            previous = current
    else:
        raise ValueError(f"{label} uses an unsupported media domain")


def validate_record(record, label):
    key = identity(record, label)
    require_fields(record, ("type", "payload"), label)
    if not matches(TOKEN, record["type"]):
        raise ValueError(f"{label} has an invalid type")
    if "media" in record:
        validate_media(record["media"], f"{label} media")
    if "range" in record:
        validate_range(record["range"], f"{label} range")
    if "extensions" in record and not isinstance(record["extensions"], dict):
        raise ValueError(f"{label} extensions must be an object")
    links = record.get("links", [])
    if not isinstance(links, list):
        raise ValueError(f"{label} links must be an array")
    return key, [identity(link, f"{label} link") for link in links]


def validate_document(document):
    require_fields(document, ("format", "version", "records"), "root")
    if document.keys() - ROOT_FIELDS:
        raise ValueError("unsupported root field")
    if document["format"] != "tom-description" or document["version"] != "1":
        raise ValueError("expected tom-description version 1")
    if "extensions" in document and not isinstance(document["extensions"], dict):
        raise ValueError("root extensions must be an object")
    if not isinstance(document["records"], list):
        raise ValueError("root records must be an array")

    records = {}
    targets = set()
    for index, record in enumerate(document["records"]):
        key, links = validate_record(record, f"record {index}")
        if record != records.setdefault(key, record):
            raise ValueError(f"conflicting records share public identity {key!r}")
        targets.update(links)
    if missing := targets - records.keys():
        raise ValueError(f"unresolved public link {min(missing)!r}")
    return records


def read_document(path):
    with path.open("rb") as handle:
        document = parse(handle.read(MAX_BYTES + 1))
    return document, validate_document(document)


def write_document(path, document):
    check_values(document)
    data = json.dumps(document, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    if len(data) > MAX_BYTES:
        raise ValueError("output exceeds 1 MiB")
    if len(data) < MAX_BYTES:
        data += b"\n"

    temporary_path = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".tom-", delete=False) as handle:
            temporary_path = Path(handle.name)
            handle.write(data)
        os.replace(temporary_path, path)
    finally:
        if temporary_path is not None:
            temporary_path.unlink(missing_ok=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="command", required=True)
    for command in ("validate", "roundtrip", "append"):
        subparser = commands.add_parser(command)
        subparser.add_argument("input", type=Path)
        if command != "validate":
            subparser.add_argument("output", type=Path)
        if command == "append":
            subparser.add_argument("record_json", metavar="RECORD_JSON")
    args = cli.parse_args()

    try:
        document, records = read_document(args.input)
        if args.command == "validate":
            print("valid")
            return 0
        if args.command == "append":
            record = parse(args.record_json.encode("utf-8"))
            key, _ = validate_record(record, "appended record")
            if key not in records or records[key] != record:
                document["records"].append(record)
                validate_document(document)
        write_document(args.output, document)
    except (OSError, ValueError) as error:
        print(f"tom_description: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
