# TOM description JSON v2

JSON v2 is the graph profile of the [open description contract](exchange.md). It uses the exact-number, identifier, size, UTF-8 and duplicate-key rules of [v1](exchange-json-v1.md). Set `format: "tom-description"`, `version: "2"` and `records` at the root. Optional `extensions` carries compatible additional information. Optional `legacy` is an independent, valid v1 document. Links resolve within their own document. V1 readers reject the v2 major version.

SDK calls select v2 explicitly for import, preview, registration, and export. The default interchange profile is v1. A full v1 export fails when v1 cannot represent the graph. An explicit compatible selection can still be exported under its original constraints.

All records have scope, id, version, type and payload. The following graph roles impose additional requirements:

| Type | Payload and links |
|---|---|
| `tom.graph.prompt` | A text string and origin. Origin is an object with `human`, with `capability` and `receipt`, or with `legacy_id` and `version` for an explicit conversion origin. |
| `tom.graph.object` | Null payload, plus the [public media evidence](exchange-json-v1.md#records) in `media`. Scope is `tom.media`, version is `"1"`, and ID is the SHA-256 of the compact, key-sorted UTF-8 JSON representation of that media evidence. |
| `tom.graph.property` | An owner reference plus representation and value. `links` contains that owner, which must be a Prompt or Object. Values follow the exact v1 rules. |
| `tom.graph.relation` | Version `"1"`. Payload holds from, to, kind and evidence. `links` contains from followed by to. Supported endpoints are Prompt, Object and Property. Kind supports Association, Source, Description, Revision, Translation, Adaptation, Summary, MeaningClaim and Dependency. |
| Mapping relation | Set kind to Mapping. From is a Prompt and to an Object. Also include `mapping` with `unit: "Utf8Scalar"`, start and end as unsigned 32-bit decimal strings, a canonical half-open rational `span`, and `precision` of Segment or Word. From identifies the exact Prompt version used by the anchor. |

Record identities are scoped references made of only scope, id and version. Local keys never substitute for the wire identity. An import may pass `media_bindings` as pairs of public reference and already registered, authorized local Object key. Each binding matches full public media evidence. A compatible single-media request can use `object`. Preview validates the graph and context at the target revision. Import makes the separately requested atomic state change.

Types outside the reserved graph namespace, compatible extension fields and public links can be carried without interpreting opaque values. A known graph role refuses fields it cannot preserve, and unrecognized required graph types or unresolved required links cause rejection. A compatible selection includes its dependencies. See the [standalone v2 reader and writer](../tools/tom-exchange/tom_description_v2.py) and the [cross-application example](../examples/reuse-description.py).
