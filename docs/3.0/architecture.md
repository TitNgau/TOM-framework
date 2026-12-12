# Production Media Engine architecture

The existing OCPR model, authoritative edits, exact time and versioned input relationships are shared across the Rust SDK and CLI/IPC. The [v2 architecture](../2.0/architecture.md) describes the underlying model and established interfaces.

Original-backed Audio and Visual carry interpretation, source evidence, exact time/index metadata and an explicit local binding. The host verifies the approved descriptor and file identity. The reference FFmpeg backend can read the bounded requested range from the compressed original. Its long-lived indexed helper amortizes seeks and decoding. The proxy adapter associates a derived source with a verified time grid. The thumbnail and waveform cache is bounded and checks the original before serving hits.

A saved streaming configuration contains the implementation and schema versions, its parameter digest, and ordered uses of versioned Objects and ranges. Reopening restores inputs and the executable configuration. Hosts can supply a compatible `StreamExecutor`. Media work and host controls use separate paths. Snapshot, cache, job, time and output-size policies constrain resource use. Track- and application-specific UI behavior belongs in client code.

The reference timeline adapter consumes public paged projections at a fixed revision, renders rolling compressed windows and verifies them before final assembly. One bounded retry for an invalid window reuses its original input, range and encoding settings. The file publication path verifies input versions and the current revision, persists evidence of the file identity and handles retries after interrupted publication. Final export uses original inputs.

[Public contract](../production-media/public-contract.md) · [SDK and IPC](api.md) · [Support and evidence](support.md)
