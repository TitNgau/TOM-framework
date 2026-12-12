# Changelog

## v3.0.0 — Production Media Engine · 2026-12-12

- Original compressed sources with verified binding, precise time indexing, bounded range reads and proxy playback.
- Persisted streaming configurations and public adapters for drawing previews, waveform and thumbnail caches, Audio processing, and rolling Visual export with revision-checked publication.
- Production qualification for Audio, 1080p and 2560×1440. Basic UHD compatibility. Includes five paired WordCut product runs, the 1440p backend comparisons and independent full mixed-project decode.
- Rust major-version changes include `ObjectVersion::Original` and `tom_local::Error::OriginalSourceChanged`. Added project snapshot 1.4 and independent production contracts. See [API migration and formats](docs/3.0/api.md).
- [Installation and tutorial](docs/3.0/quickstart.md) · [Release notes](docs/3.0/release-notes.md) · [Support and evidence](docs/3.0/support.md)

## 2.0.0

Adds native S16, S24, S32 and F32 media, verified media leases, host resource policies, finite native Audio graphs, installable Visual backends, and atomic scoped history. Native Text exchange uses `.tom` 1.1 and native computation packages use `.tomc` 2. Projects write 1.3. The local IPC envelope remains 1.

The Rust API adds media, port, editing, format and error enum variants, and Placement gains instance settings. See the [2.0 release notes](docs/2.0/release-notes.md) and the [API migration notes](docs/2.0/api.md#updating-rust-clients-from-10).

## 1.0.0

The first stable TOM Framework architecture establishes OCPR, TOM Text Exchange 1.0, independent Computation packages, and the public Rust, CLI, and IPC contracts. The release includes a standalone OCPR quickstart and verified macOS arm64 binaries. See the [release notes](docs/1.0/release-notes.md) for validated scope and remaining qualification limits.
