# Changelog

## 2.0.0

Adds native S16, S24, S32 and F32 media, verified media leases, host resource policies, finite native Audio graphs, installable Visual backends, and atomic scoped history. Native Text exchange uses `.tom` 1.1 and native computation packages use `.tomc` 2. Projects write 1.3. The local IPC envelope remains 1.

The Rust API adds media, port, editing, format and error enum variants, and Placement gains instance settings. See the [2.0 release notes](docs/2.0/release-notes.md) and the [API migration notes](docs/2.0/api.md#updating-rust-clients-from-10).

## 1.0.0

The first stable TOM Framework architecture establishes OCPR, TOM Text Exchange 1.0, independent Computation packages, and the public Rust, CLI, and IPC contracts. The release includes a standalone OCPR quickstart and verified macOS arm64 binaries. See the [release notes](docs/1.0/release-notes.md) for validated scope and remaining qualification limits.
