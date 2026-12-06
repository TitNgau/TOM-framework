# TOM Framework 0.5.1 — Initial Public Release

Release text prepared for the planned `v0.5.1` tag.

TOM Framework (Theory of Media) is an AI-native, unified framework for building media applications. It defines shared media rules and public contracts so humans and AI can work with the same tools. Open adapters let developers assemble products from components that can evolve independently. [Foundation](foundation.md)

- The five concepts are Object, Prompt, Property, Relation, and Computation. Versioned Audio and two-dimensional Visual can be related to independent expressions and precise, qualified media ranges.
- The local Model owns revisioned state. Non-destructive Editing provides atomic transactions, history, undo and redo. Project schemas 1–3 remain readable and writable. Schema 4 is an explicit verified copy migration.
- The finite Runtime supports file media, real rendering and composition. The continuous Runtime provides bounded Audio and raw Visual transport with declared budgets, cancellation and optional endpoints.
- The Rust SDK and local Python IPC entry point provide access to public contracts. External Intelligence, native computations, code-driven Visual and devices integrate through scoped adapters.
- The open media description exchange supports independent JSON v1 and explicit v2, versioned identities, authorized media binding and compatible unknown extensions. [Architecture](architecture.md) · [SDK](sdk.md) · [Open exchange](exchange.md)

Start with the [Quick Start](quick-start.md). Run [content-driven editing](examples.md#content-driven-editing), [description reuse across applications](examples.md#analyze-once-reuse-across-applications), and [a composable Rust media pipeline](examples.md#composable-media-pipeline).

The source distribution has been tested on Apple Silicon macOS. The validation suite defines the scope of large edit histories, bounded delivery, and 4K raw RGBA8 data movement. Real-time rendering, device qualifications, model precision and third-party compatibility have separate conditions. Optional Core Audio, Chromium, VST3 and model paths require their own providers and local dependencies. [Capabilities](capabilities.md) · [Validation and benchmarks](validation.md)

Copyright 2026 ZTN. [Apache License 2.0](../LICENSE) · [Third-party dependencies](third-party.md)
