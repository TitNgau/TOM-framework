# Validation scope

## Source checks

The 0.5.1 verification platform is Apple Silicon macOS 26.7.3 (25G342), with Rust 1.100.1, Python 3.11 and FFmpeg/FFprobe 9.0.1. The default workspace uses external FFmpeg processes and source fixtures containing integer PCM and generated frame patterns. The [runnable examples](examples.md) decode generated output independently and verify the expected samples. The separate compatibility program covers the old project schemas, copy migration, transaction history, and legacy description exchange. The [CI workflow](../.github/workflows/ci.yml) uses the same source-check command as local testing. Check the repository’s Source checks workflow for the hosted result.

Independently prepared Cargo registry archives supply dependencies for offline builds. Optional Apple SDK, Node, Chrome/Chromium, JavaScript modules and VST3 SDK are separately provided. See [capabilities](capabilities.md) for the support boundaries.

## Framework measurements

This table summarizes selected recorded 0.5.1 Release measurements on an eight-core Mac with 24 GiB of RAM. Follow the [benchmark instructions](../benchmarks/README.md) for the workload, output counters and checks. Hardware, process state and host load affect timing.

| Scope | Recorded result |
|---|---|
| Large authority and history | Three runs with 100,000 records and 100 independent edits retained all 101 undo/redo points, including the initial edit. RSS after 100 edits was about 86.0–92.0 MiB. |
| Verified reopen | After five edits at 100,000 records, a compact snapshot took about 18.45 MiB. Median verified in-process reopen was 0.469 s. A 100-edit reopen with full verification took 4.10 s. |
| 4K raw RGBA delivery | 3,840 × 2,160 at four bytes per pixel used 33,177,600 B per frame, with five media slots totaling 165,888,000 B. The 60-frame workload took 689 ms median. The frame sequence and pixel stream were verified. |
| One-time setup | Paired Release controls measured a 1,000-record initial batch at 0.401 ms in 0.5.0 and 0.906 ms in 0.5.1 on this host. |

The 4K figure measures raw Runtime buffer delivery and validation. Code rendering, encoders, decoders, device latency and third-party algorithms have their own performance costs. The suite records work by stage and input size. It does not establish real-time playback or platform-wide performance thresholds.

## Historical device scope

The original F6 evidence, summarized here, covered one built-in Apple Silicon output configuration using 48 kHz, 512-frame buffers, mono Float32 routed to stereo and explicit peak authorization. Profile A used built-in gain, B ran a separately installed commercial VST3 plug-in in bypass, and C ran its wet path with explicit policy and routing. There were three formal rounds per profile. F6 measured matched HAL frame-deadline proxies. The 0.5.1 regression added one roughly 61-second session per profile with 2,928,128 useful frames each and no recorded underrun or late callback in those sessions. The median source-to-estimated-output time was approximately 171 ms. These are measurements for the selected buffers and endpoint. Acoustic latency, absolute hardware deadlines, exact plug-in wet-signal replay and other device formats have no qualification here.

Physical testing is separate from the archive regression. The candidate's device tests exercise permission and failure handling through controlled sources, runtimes and endpoints. Opening a physical route is a separate operator decision.

## Other historical evidence

- Model-backed tests used an explicitly installed Mandarin ASR adapter with segment timing, and a VAD adapter. Saved results were reused by an independent application. Coverage and model version remain part of the result. Character-level timing was outside the demonstrated model scope.
- The optional code Visual contract covers timestamped transparent frames and trusted assets. Tests separately exercise Chromium cancellation and process reaping. The optional long Runtime test checks a file-backed minute and a 20-minute-equivalent bounded sample workload. Neither test requires a physical device.
- No compatibility or qualification claim extends to additional host platforms, arbitrary plug-in graphs or arbitrary media formats.

## Reproduce local checks

From the extracted source root:

```sh
bash tools/check-release.sh
cargo build --release --locked --workspace --features tom-cli/coreaudio
cargo test --locked --workspace --features tom-cli/coreaudio
cargo clippy --locked --workspace --all-targets --features tom-cli/coreaudio -- -D warnings
```

Run the following checks separately. For Chromium, set `TOM_F4_CHROME` and `TOM_F4_NODE_MODULES` to a locally installed browser and the modules described in [Extensions](extensions.md). The 20-minute-duration workload processes synthetic samples faster than wall time.

```sh
cargo test --locked -p tom-sdk --test f4_cancel \
  real_chromium_is_reaped_when_public_rust_request_is_cancelled -- --ignored --nocapture
work=$(mktemp -d /tmp/tom-long.XXXXXX)
TOM_F5_CORE_OUT="$work" cargo test --release --locked -p tom-sdk --test f5_continuous \
  minute_outputs_and_twenty_minute_bounded_history -- --ignored --nocapture
```
