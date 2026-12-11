# TOM Framework 2.0.0 Release Notes

TOM, or Theory of Media, uses the OCPR kernel to describe reusable Objects and Computations through Properties and Relations. TOM Framework 2.0 extends that foundation with native media and public composition, exchange and history contracts.

## Highlights

- Native S16, S24, S32 and F32 Audio, exact conversion diagnostics, source and canonical verification, and verified range leases.
- Instance-level parameters and atomic scoped actions with continuous undo/redo and protection for active shared dependencies.
- Native Text-to-Audio and Text-to-Visual mapping and trusted cross-project binding. Independent tools can read Text offline.
- Definition/Configuration/Use for a finite native Audio graph, with `.tomc` exchange and rebinding in another authority.
- Finite 2D composition, public Visual backends, reusable rendered Visual and independent resource controls for work buffers, scratch, project storage and export.

## Versions and migration

| Contract | Version |
| --- | --- |
| TOM Framework, SDK, CLI | 2.0.0 |
| `tom.project` writer | 1.3. Reads 1.1 and 1.2 |
| Local IPC envelope | 1 |
| TOM Text Exchange | 1.1 for native media. Reads 1.0 documents |
| Computation Resource | 2 for native ports. Reads version 1 packages |

This major release adds public enum variants including `ObjectVersion::Media`, `Port::NativeAudio`, `Edit::SetPlacementSettings`, `MediaFormat::Native`, `HistoryConflict` and `ResourceBudget`. Update exhaustive matches and initialize `PlacementSettings` when constructing a Placement directly. Native IPC includes distinct history and budget diagnostics. The [public API notes](api.md#updating-rust-clients-from-10) give the concrete entry points and migration details.

## Validation

Release validation runs format, strict Clippy, workspace tests, Rust/Python quickstarts, independent Text Exchange round trips, Computation reuse, the scoped history regression and a small host policy case. The separate verification attachment records actual results from the tagged source and an independent archive build.

The full-size acceptance on the prior `2a80f44` implementation used macOS arm64, Rust 1.89.0 and FFmpeg 9.0.1. It rendered and independently decoded 900 frames at 1280×720 and 30000/1001 fps. It imported and checked 345,600,000 F32 mono samples at 48 kHz. It exercised task refusal, approved host capacity, active cancellation, cleanup and persistence. These are inherited results. The [full-size fixtures and host policy](../general-capabilities/targeted-review.md) provide reproduction. The release verification attachment contains the relevant hashes.

## Platform and limits

The Apple Silicon macOS archive carries ad hoc signatures and has no notarization. FFmpeg, FFprobe and the optional adapter environments are external. The release gate checks Core Audio compilation. Historical device and 1.0 performance qualifications have their original scopes.

Native Audio graph execution covers the named built-in nodes, finite offline execution and one selected output. Native Text/media exchange covers verifiable source-backed media. The finite public Canvas and renderer capabilities have explicit boundaries. Complete persisted 2D C configuration, HDR, general 4K and arbitrary real-time graphs are outside this release's verified support. See the [support matrix](support.md) and [third-party notices](../third-party.md).
