# TOM Framework v3.0.0 — Production Media Engine

**Define the rules, not the way to play.**

**Build media products, not media infrastructure.**

TOM Framework provides independent open-source media infrastructure through its Rust SDK, CLI, local IPC, and replaceable providers and execution backends. This release delivers version-verified original media, precise indexing and on-demand decoding, proxies and derived media, saved executable configurations, high-performance multitrack Audio, stream-encoded Visual, preview and reliable output publication. It retains OCPR, existing content types, authoritative editing, scoped history, and independent computation and text exchange.

Audio, 1080p and 2560×1440 are production tiers. UHD is a basic compatibility tier. The Apple M2 qualification includes a 90 min 48 s 1080p mixed output and an independent full decode. Benchmark details, per-trial evidence and the unqualified preview, device and concurrency cases are linked in the support matrix. [Support matrix and measurements](support.md) · [中文验收](../reports/2026-12-12-PME-tier-closeout.md)

The Rust API adds `ObjectVersion::Original` and `tom_local::Error::OriginalSourceChanged`. Update exhaustive matches and review project snapshot 1.4 support when coordinating hosts of different versions. [Migration and format versions](api.md)

Get started with the macOS arm64 or source archive and the public editing tutorial. The native helpers use separately installed FFmpeg and LAME libraries. Public timeline, asset, transcript and character block UI components remain future work. [Installation and tutorial](quickstart.md) · [Third-party notices](../third-party.md)
