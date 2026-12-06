# Capabilities and limits

Release scope for the 0.5.1 source candidate. Local verification used Apple Silicon arm64, macOS 26.7.3 (25G342), Rust 1.100.1, and FFmpeg/FFprobe 9.0.1. The table distinguishes the interface from the environment in which the behavior was established.

| Capability | Status | Scope |
|---|---|---|
| Versioned Objects, Prompt, Property and Relation | Implemented and tested | Audio and two-dimensional Visual, independent expressions and typed relationships, rational time, revision conflicts, atomic Edit batches, undo and redo. |
| Local persistence | Implemented and tested | Schema 1/2/3 read/write and explicit compact schema 4 with a verified copy path. Schema 4 and the exchange wire versions are separate. |
| Finite file Provider | Implemented and tested | File-only allowlist for MOV/MP4 family, WAV, FLAC and PNG. Actual decoding depends on the installed FFmpeg build. Fixtures exercise mono WAV, stereo member selection, exact-rate video and rational-rate video. Visual decoded identity uses RGB24 and timestamps. |
| Finite render | Implemented and tested | Media ranges and placements, audio mixing, visual layers, optional RGBA overlays, and Matroska output with FFV1 and S16LE PCM in the reference render. The included examples independently verify decoded output. |
| Continuous Runtime | Implemented and tested | Bounded Source → Computation → Sink, interleaved Float32 Audio, RGBA8 frames, EOS, failures, cancellation, release and separate budgets. State-carrying stages and multi-route tests have distinct measured scopes. |
| 4K raw continuous Visual | Implemented and tested | 3,840 × 2,160 RGBA8 at an explicit block and pool budget. 60-frame delivery with per-pixel and timing checks. The measurement covers raw data movement. Rendering and codec throughput are separate measurements. |
| Rust SDK and local IPC | Implemented and tested | Native Rust authority, finite, continuous and device APIs. Local Unix socket with JSON protocol v1 and role checks. Python is a protocol client. Arbitrary Rust stages and continuous frames go through the native data API. |
| Description exchange | Implemented and tested | JSON v1 and explicit v2, independent Python tools, version and trusted content binding checks, exact numbers and unknown-compatible record retention in the verified scope. |
| Core Audio physical output | Tested on a specific configuration | Optional Apple Silicon macOS adapter, reference built-in output, 48 kHz/512 frames, F32 mono to stereo. Explicit endpoint and peak grant. Other physical output configurations and platforms require separate evidence. |
| F6 versus 0.5.1 timing | Specific historical evidence | F6 recorded multiple rounds per profile with matched HAL deadline-proxy evidence. 0.5.1 ran one new regression round per profile and issued no new qualification catalog. Wet-signal exact replay, absolute hardware deadlines and acoustic end-to-end latency remain unverified. |
| VST3 computation | Optional third-party adapter | Separate native worker on tested macOS. Reference plug-in behavior depended on the user-installed version, format, routing, parameters and policy. Arbitrary plug-in and layout support has not been established. |
| Chromium code-driven Visual | Optional third-party adapter | Trusted local scripts and pinned resources, with external Chrome/Chromium, Node and modules. Prior tests covered bounded frames and cancellation, not arbitrary untrusted web content or full real-time rendering. |
| External Intelligence | Public adapter interface, exercised in specific environments | Local manifest discovery and explicit bounded invocation against verified audio or transient PCM. Historical model-backed tests covered Mandarin ASR and segment-level analysis. Models, model runtimes, and the internal reference model setup are obtained separately. |
| Physical inputs, virtual devices and network endpoints | Outside current supplied support | Source/Sink and adapter design can express other routes. These implementations and their timing or permission evidence are future work. |
| Other host platforms, Studio, products, autonomous agents | Separate scope | Current platform claims follow this validation matrix. Higher-level applications and agent workflows can use the contracts. A Studio or autonomous agent product is not shipped with the framework. |

See [Validation](validation.md) for the reproducible workloads and [Architecture](architecture.md) for the interface boundaries.
