# TOM description JSON v1

This UTF-8 implementation profile uses the working file extension `.tom`. The [exchange overview](exchange.md) describes the logical contract. The profile is specified for independent reading and writing. Long-term encoding and API/ABI stability have separate release decisions.

## Document and values

The root is an object with `format` equal to `"tom-description"`, `version` equal to `"1"`, and `records` as an array of objects. An optional `extensions` object is supported. Other root keys and unsupported document versions must be rejected for full round-trip.

Input is bounded to 1 MiB and 64 levels of nesting. Reject duplicate keys, invalid Unicode, and bare JSON numbers. Use canonical positive decimal version strings in the range 1 to 2^64 − 1. Represent exact numbers as single-field objects, for example `{"$number":"-9007199254740993.125"}`. Use decimal digits and an optional fractional part or minus sign, with no exponent, plus sign, or redundant leading zeros. Preserve the decimal representation without passing it through binary floating point. Ordinary strings, objects, arrays, booleans and null can carry additional public information.

## Records

| Field | Rules |
|---|---|
| `scope`, `id`, `version` | Required public identity, independent of an application's local key. Scope and ID are nonempty ASCII identifiers using letters, digits, dot, underscore or hyphen, with a 160-character maximum. |
| `type`, `payload` | Both required. Type uses the same identifier rules. A publisher can namespace and version the type, for example `example.analysis.peak.v1`. Payload follows the public value rules. |
| `links` | Optional array of references, each an object with only scope, id, and version. Targets must resolve within the export set. Declare public references used by opaque payloads and keep their original values. |
| `media` | Optional public evidence object with domain, digest, and format. A record can be read without media. Attaching it to local media requires a match on the full public evidence under an authorized binding. |
| `range` | Optional half-open interval. Use two rational pairs of canonical decimal strings, each reduced, with positive denominators. Parts belong to signed 64-bit range. Start is nonnegative and before the end. Registration checks the actual media extent. |
| `source`, `extensions` and additional compatible fields | Provenance and optional public information can be carried and preserved. Treat opaque values as data and maintain declared references. |

Public digests are lowercase hexadecimal SHA-256. Audio uses `sha256:pcm-s16le-mono` and format such as `{"Audio":{"rate":"48000","samples":"96000"}}`. Visual uses `sha256:rgb24-pts-zero` and Visual format with decimal width and height plus rational frame boundaries. Media evidence describes decoded content under those interpretations. Local paths, stream indices, and local ObjectRef keys are outside the public identity check.

Identical records can be registered idempotently. Reject a different payload or incompatible links for the same public identity and version. A revision may use the same scope and ID, a new version, and a link to its predecessor. Keep unknown compatible fields and records during full transport; reorderings and spelling choices such as JSON escapes have no byte-level guarantee. Reject a dangling selected link and make the difference between failure and a compatible selected export visible.

[independent v1 validator and writer](../tools/tom-exchange/tom_description.py) · [Compatibility example](../examples/check-compatibility.py)
