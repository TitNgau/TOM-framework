# Open media description exchange

TOM exchanges meaningful descriptions, references and provenance independently from the application that recorded them. A consumer can read an existing expression with no source media or original model. Editing based on the description begins only after the media member, content digest, interpretation, coordinates, covered range, precision and authorization are sufficient for the requested use. A filename or application-specific Object key alone cannot identify matching media.

The current logical specification is TOM Open Media Description Exchange V0.2. Read the corresponding implementation profile before constructing a document:

- [JSON v1](exchange-json-v1.md) encodes scoped description records, precise values, media evidence and links.
- [JSON v2](exchange-json-v2.md) encodes an explicit graph of Prompt, attributed Property, Relation and Object evidence. It also supports an independent legacy v1 section. SDK calls select this profile explicitly with `version: "2"`.
- The [independent Python readers and writers](../tools/tom-exchange/) run without a TOM Project, a media runtime, Studio, or the original model. Try the [two-application example](examples.md#analyze-once-reuse-across-applications).

## Logical records

| Part | What a publisher can express |
|---|---|
| Object evidence | A specific Audio or two-dimensional Visual version and the conditions under which its media can be verified. |
| Prompt | An independently identified, immutable version of an expression with its record, interpretation and origin. |
| Property | An attributed measurement, feature or parameter with a known owner and declared representation. |
| Relation | Source, derivation, interpretation, and precise Mapping have distinct meanings. A precise Mapping requires identified endpoints, coordinates and versioned evidence. |
| Computation and Intelligence provenance | A result can carry the identity, version and receipt of its calculation or external analysis. Analysis coverage, its precision, and the consumer's trust remain separate. |
| Resources and extensions | Resource identifiers can guide separate, authorized resolution. Third parties can use a namespaced type and version without adding a built-in category. |

Treat missing coverage as unknown. A completed analysis reporting no result is distinct from an unprocessed range. Use a versioned text anchor for textual positioning and the actual coverage and units for media positions. A moved file can be rebound after verification. Re-encoding or rearranging may produce a different version that requires explicit, independently justified range mapping. A segment-level report supplies segment-level evidence.

## Compatibility and safe use

Separate validation into structure, type understanding, semantics, and actual applicability. A structurally valid record may remain unrecognized or lack the evidence needed for a media edit. In a full compatible round-trip, preserve unknown records, links, scope, versions, exact values and extensions to the extent defined by the chosen profile. Reject a complete write when a required structure or reference cannot be retained. An explicit compatible selection still needs a valid link closure, and the application should disclose what it omitted. Every preservation decision applies to the whole cycle through registration, save, reopen, editing other records and export. If the required structure or an opaque reference cannot be represented, keep the original and fall back to read-only handling or reject the full write. JSON whitespace, ordering, and byte-level equivalence are outside the semantic preservation guarantee.

An already saved identity and version cannot be silently overwritten with different content. Preview proposed imports against the current revision, verify media bindings, then commit explicitly. Foreign Prompt text, code, URLs and resource references are data during read, preview, and import. Resource opening, execution, and Model edits are separate explicit operations with their own permissions.

## Local project checkpoints

The `.tom` documents in these examples are interchange files. TOM Local uses a separate `state.json` for authoritative project state and its editing history. Version 0.5.1 reads and writes compatible schema 1/2/3. `tom init DIR --compact-history` explicitly creates local schema 4, which stores the current state and reversible changes. `tom compact-history-copy SOURCE DESTINATION` validates the source and creates a compact copy in a new directory. The source remains intact. A schema-4-unsupported reader returns an explicit error. These internal schema numbers do not version the interchange profiles. See the [standalone compatibility check](../examples/check-compatibility.py).
