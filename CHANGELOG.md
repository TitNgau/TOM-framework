# Changelog

## 1.0.0

The first stable TOM Framework architecture establishes OCPR, TOM Text Exchange 1.0, independent Computation packages, and the public Rust, CLI, and IPC contracts. The release includes a standalone OCPR quickstart and verified macOS arm64 binaries. See the [release notes](docs/1.0/release-notes.md) for validated scope and remaining qualification limits.

## 0.5.1

- The first complete framework baseline includes a versioned five-concept model, atomic editing with undo and redo, exact media time and ranges, and shared Rust SDK and local IPC contracts.
- Finite computation handles local file media, composition and Matroska output. Bounded continuous computation supports Audio and raw RGBA Visual, including external stages and output endpoints.
- Description exchange supports JSON v1 and explicit v2. Project snapshots support schemas 1–3 and explicit compact schema 4 with verified copy migration.
- The 0.5.1 repair reduces large edit-history memory and verified reopen costs. It adds a configurable continuous Visual block budget, a physical output sample-peak grant and standalone source regressions.
- Local validation covers Apple Silicon macOS. Optional physical output, external plug-ins, model-driven analysis and Chromium rendering have distinct dependencies and evidence scopes. See [capabilities and limits](https://github.com/TitNgau/TOM-framework/blob/v0.5.1/docs/capabilities.md).
