# Production Media Engine support and measurements

Mac14,2 with Apple M2 and 24 GB on macOS 26.7.3 is the reference platform. Host resource policy, source interpretation and backend capabilities determine executable workloads. The tiers describe qualification coverage.

| Workload | Support tier | Qualification |
| --- | --- | --- |
| Audio | High-performance production | Two-hour 32-input processing, scoped edits, WAV and MP3 output, independent sample checks |
| 1920×1080 | High-performance production | Original and 720p proxy playback at 30 fps, multi-track updates, editing during export, full mixed-project publication |
| 2560×1440 | High-performance production | Original and 720p proxy playback at 30 fps, 30/60 fps export, five-minute cut/trim/move/save/reopen project |
| 3840×2160 UHD | Basic compatibility | Original registration, seek, cut/trim/move, save/reopen and UHD export. Full-length UHD30 and two-layer UHD60 evidence, plus representative final-path UHD export |

## Reference timings

The encoders, source generators, argv, individual samples and independent checks are recorded with each qualification. Export timings include the active render, encode and write phase. Source generation, import, preflight and post-run independent verification are timed separately where applicable. These observations apply to the named workloads.

| Workload | Elapsed | Conditions and source |
| --- | ---: | --- |
| Five-minute 1080p30 MP4 with Audio | 43.505 s | Median of five paired runs against WordCut 2.0.12, same recommended quality and VideoToolbox. WordCut 43.646 s. [Five trials and timing scope](../production-media/wordcut-baseline.md) |
| 90 min 48 s mixed project, 1080p30 | 1,291.19 s | 32 Audio tracks, 500 fixed input versions, 91 rolling windows, H.264 VideoToolbox and AAC, timed through public publication. [Run](../../evidence/production-media/tier-closeout/mixed-1080/) · [Independent decode and receipt](../../evidence/production-media/tier-closeout/mixed-independent/) |
| Five-minute 2560×1440p30 edit | 81.61 s | Saved cut, trim and move, VideoToolbox H.264 with AAC. Full decode and comparisons around the cut. [Run](../../evidence/production-media/tier-closeout/tiers/) |
| 60 s 2560×1440p30, two layers | 15.361 s | Three-pair median, same H.264 High VideoToolbox, BT.709 SDR, AAC and two-layer processing. [Paired report](../reports/2026-12-12-PME-tier-closeout.md#2k-导出性能配对) |
| 60 s 2560×1440p60, two layers | 30.004 s | Same three-pair method at 60 fps. [Trials](../../evidence/production-media/tier-closeout/tiers/matrix/) |
| 90 min 48 s 3840×2160p30 | About 48 min 7 s | Inherited full-length H.264 VideoToolbox/AAC qualification, original-source processing. [Trials and preset](../production-media/performance-results.md) |
| 11 min 3840×2160p60, two layers | About 11 min 40 s | Inherited full-length H.264 VideoToolbox/AAC qualification, two-layer composition. [Trials and preset](../production-media/performance-results.md) |
| Two-hour 32-input Audio processing | 13.77 s | Independent 48 kHz PCM sources, mixed with gain and routing, streaming stereo F32 PCM output. [Audio comparison](../production-media/performance-results.md) |
| Five-minute WAV to MP3 | 1.071 s | Five-pair median, same workload, MP3 settings and timing scope. WordCut 1.111 s. [Trials](../production-media/wordcut-baseline.md) |
| Five-minute MP4 to MP3 | 1.113 s | Five-pair median from the same compressed input, same MP3 settings and timing scope. WordCut 1.195 s. [Trials](../production-media/wordcut-baseline.md) |

The four 1440p 60-second comparisons achieved 99.41% (30 fps single layer), 99.23% (30 fps two layers), 99.48% (60 fps single layer) and 99.86% (60 fps two layers) of the optimized same-semantics direct backend's median throughput. The report includes RSS, disk allocation, the render graph and independent packet, audio and sampled image validation. [Full 1440p matrix and quality checks](../reports/2026-12-12-PME-tier-closeout.md)

Original and proxy playback each consumed 3,600 frames in the 1080p and 1440p cases, with zero recorded drops, late frames or underruns. The heavy editing fixture covered 500 assets, 10,001 uses and 100,000 Text mappings. The final mixed output decoded to 163,440 picture frames and 261,504,000 effective samples per audio channel, with a receipt bound to the published revision. [Preview, heavy authority and publication evidence](../../evidence/production-media/tier-closeout/)

Continuous 60 fps preview, some mixed-rate preview and arbitrary stateful seeks, complex live UHD effects, physical device clock synchronization and heavy concurrency limits remain pending qualification. Codec, color, pixel and time-grid coverage depends on the provider and backend. The shipped runtime examples use an off-device host. [Original acceptance and remaining issues](../reports/2026-12-12-PME-2-to-PME-5-validation-status.md)

[[中文支持矩阵及验收数据]](../reports/2026-12-12-PME-tier-closeout.md)
