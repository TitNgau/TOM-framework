# TOM Framework v1.0.0 Release Notes

TOM Framework v1.0.0 establishes the first stable architecture based on TOM, or Theory of Media. OCPR defines Object and Computation as the building blocks and Property and Relation as the means to describe and connect them. Applications choose their own spaces and tools.

**Define the rules, not the way to play.**

- Independently version Audio, Visual, Text, and Computation. Compose them, declare mappings, bind resources, and edit a shared authority through explicit transactions.
- Read and write TOM Text Exchange 1.0 with standalone Rust and Python tools. Distribute and reuse computation definitions and configurations with .tomc. The exchange, computation, project, and IPC protocols keep independent versions.
- Use the public Rust SDK, CLI, and local Unix IPC directly. The quickstart generates its own media and demonstrates mapping and composition, independent file reading, cross-project computation reuse, and an external S16LE computation worker.
- The final engineering acceptance has 13 passed and 2 partially passed items. Both partial items are accepted within the release scope.

## Verified scope and limitations

- **Intelligence:** human and AI outputs use the same public rules. Existing fine-grained mapping evidence can be stored, exchanged, bound, queried, and edited. The reference ASR adapter was verified at segment level, including explicit regeneration and reuse of persisted results without model calls on reopen. The tested Paraformer model returned no native token boundaries. The end-to-end fine-grained ASR chain remains unverified.
- **Runtime:** verified finite media processing, bounded offline processing, software adapters, and authority capacity are supported within their documented limits. The first v1.0.0 candidate comparison exceeded the relative P95 threshold for 32-stream audio in the warm group, and a full follow-up passed. The release makes no stability claim for that relative throughput target.
- **Devices and platforms:** the release has no new physical-device qualification. Historical device results apply to their specific conditions. E05-R's strict real-time qualification remains unmet. The binary archive is for macOS arm64 and carries an ad hoc signature without notarization. Windows and Linux binaries are outside this release.
- **Compatibility:** earlier project formats, exchange encodings, and SDK contracts belong to their corresponding tagged versions. Projects that depend on the 0.5.1 contracts can continue to use that release.

[Public API](api.md) · [Quickstart](quickstart.md) · [Support matrix](support.md) · [License](../../LICENSE) · [Third-party notices](../third-party.md)
