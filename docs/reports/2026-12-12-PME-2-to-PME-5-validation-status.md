# TOM Framework 生产级媒体专项验收状态报告

2026 年 12 月 12 日，Apple M2、24 GiB，分支 `codex/tom-production-media`。实施从正式 `v2.0.0 / 7cf9fbedbe56d3f706841876074b0c18e38e96e1` 开始，保护已经验收的 OCPR 和公共行为。此报告记录实测状态，供 PME-2 至 PME-5 审阅。

**90 分钟以上 4K 导出、11 分钟双层 4K60、两小时 32 路音频、大工程编辑和既有 WordCut 三项性能对照均已有实际通过证据。** 90 分 48 秒混合工程在接入新版公共发布之前已完整导出并通过独立解码。**新版公共发布与有界重试的组合尚未完成该工程的全长复验。** 按用户指示，最后一次复测已停止，成品暂存已清理。[实测总表](../production-media/performance-results.md) · [新版复测停止证据](../../evidence/production-media/pme-5/mixed-publication-user-stop/)

## 已通过

| 验证范围 | 实测结果 | 证据 |
| --- | --- | --- |
| PME-2 原始资源与时间索引 | 通过公共接口登记实际 91 分钟 4K30 与 11 分钟 4K60。三轮登记中位 65.68／11.69 秒，精确索引与直接后端的耗时比为 1.007／1.107。40 点冷定位 P95 393.62／486.71 ms，并逐点比对实际解码像素。验证 B 帧、VFR、分数帧率、原地修改失效、重绑定、保存重开及连续读取取消 | [PME-2 报告](2026-12-11-PME-2-original-media.md) |
| 代理、波形与缩略图 | 代理具有完整帧网格映射。两小时波形实际计算 345,600,000 个源样本，345 个峰值桶与独立读取相符。三处 UHD 缩略图、缓存淘汰和源修改失效通过 | [派生媒体](../../evidence/production-media/pme-2/derived-media-final/) |
| PME-3 两小时 32 路音频 | 32 个独立输入，执行对齐、增益包络、立体声混音、保存重开及 F32 输出。三轮中位 13.765 秒，直接 FFmpeg 同语义对照 82.742 秒。每轮左右各 345,600,000 个样本，逐值比对无差异 | [正式三轮](../../evidence/production-media/pme-3/formal-three-pairs/) |
| PME-4 90 分 48 秒的 4K30 | 实际完成三轮全长导出。中位 56.60 fps，达到同语义直接后端的 99.98%。首轮修复版独立解码 163,440 帧和每声道 261,504,000 个有效 AAC 样本，后两轮复核全部封装时格、音频边界和抽样画面 | [全长独立解码](../../evidence/production-media/pme-4/uhd30-paired-first/) · [正式三轮](../../evidence/production-media/pme-4/uhd30-formal/) |
| PME-4 11 分钟双层 4K60 | 实际完成三轮全长合成。中位 56.57 fps，达到同语义直接后端的 99.99%。独立解码核对 39,600 帧和每声道 31,680,000 个有效 AAC 样本 | [正式三轮](../../evidence/production-media/pme-4/uhd60-formal/) |
| 流式输出与可编辑配置 | 常规生产路径由已核验原始文件按需解码，连续合成和编码。保存重开后可修改计算版本，并在独立工程重新绑定源和重跑。实际核验 H.264、HEVC、ProRes、FFV1、AAC、MP3、F32 WAV 和可复用的 FLAC 适配示例。已测流程没有生成整段未压缩视频 | [PME-4 报告](2026-12-11-PME-4-streaming-visual.md) · [公共契约](../production-media/public-contract.md) |
| PME-5 长工程编辑和历史 | 500 个媒体素材、10,001 个使用实例、32 音轨和 8 视觉轨、100,000 条映射、1,000,000 个 Unicode scalar、2,400 步历史、1,000 次时间线定位。普通编辑 P95 0.46 ms，快照保存／重开 0.832／0.735 秒。分页修改全部 100,000 条映射并原子提交，验证作用域撤销重做与冲突拒绝 | [工程和事务](../../evidence/production-media/pme-5/authority/) |
| PME-5 原版混合全长输出 | 同一保存重开的 90 分 48 秒工程实际导出 91 个滚动窗口，耗时 3,147.30 秒。完整独立解码 163,440 帧和每声道 261,504,000 个有效 AAC 样本，六处画面及六段 32 路混音通过独立核对。压缩中间文件峰值约 395 MB，控制面 P95 0.435 ms | [原版混合全长证据](../../evidence/production-media/pme-5/mixed-full/) |
| PME-5 代理实播与定位 | 独立像素宿主在持续单路 UHD 编码负载下消费 18,000 帧，30.001 fps，零丢帧，1 帧迟到（0.006%）。已准备代理的 1,000 次随机定位 P95 62.88 ms | [十分钟实播](../../evidence/production-media/pme-5/preview-final-clock/) · [定位](../../evidence/production-media/pme-5/preview-clocked/) |
| 失败、取消和新版公共发布的定向测试 | 验证任务预算、物理卷空间耗尽、源替换、子进程退出、超时、硬终止、宿主重开及幂等收据。新版发布通过旧修订拒绝、同卷接入、重开回收和双窗口导出。真实编码缺帧注入复测证明单次重试能恢复完整 240 帧和每声道 384,000 样本 | [生命周期](../../evidence/production-media/pme-5/lifecycle/) · [新版发布](../../evidence/production-media/pme-5/publication-final/) · [重试](../../evidence/production-media/pme-5/timeline-window-retry-confirmed/) |
| 视频矩阵与已有回归 | 1080p／UHD × 30／60 fps × 单／双层八种场景各三轮。UHD 四种场景为直接后端吞吐的 99.65% 至 99.82%，均达 95% 目标。最终 Rust 构建通过 38 项常规和 2 项选配回归，真 Chromium 取消与连续音频处理已实际运行。Core Audio 构建和严格 Clippy 通过 | [八种正式对照](../../evidence/production-media/pme-4/matrix-final-three-pairs/) · [回归日志](../../evidence/production-media/pme-5/regression/) |

### WordCut 2.0.12 禁止性能倒退

同一台 M2 上，每项五轮隔离配对。计时包含渲染、编码和写盘，素材登记及手动选择保存位置在计时范围之外。原始用户日志、产品调用、输入摘要及所有轮次均保存。

| 五分钟场景 | TOM 中位数 | WordCut 中位数 | 优化直接后端 | TOM／WordCut 吞吐 |
| --- | ---: | ---: | ---: | ---: |
| 1080p30 H.264 VideoToolbox＋AAC | 43.505 秒 | 43.646 秒 | 43.482 秒 | 100.32% |
| WAV 转 MP3 | 1.071 秒 | 1.111 秒 | 1.240 秒 | 103.75% |
| MP4 转 MP3 | 1.113 秒 | 1.195 秒 | 1.231 秒 | 107.34% |

首组隔离配对的视频中位数曾慢 64.4 ms。改用满足条件时前置 MP4 索引，复测三项均达到产品线。视频实际规格、H.264 流码率、画面对照和 AAC 样本通过核验，MP3 保持原 48 kHz 单声道及 160 kb/s ABR 目标。视频前置索引增大了约 4.57 MB 的成品逻辑尺寸。CPU、RSS、整机 GPU、物理文件分配和每轮波动分列于产品对照。[产品对照与质量](../production-media/wordcut-baseline.md) · [最终五轮原始结果](../../evidence/production-media/wordcut-2.0.12/paired-five-final/)

## 仍有问题或未完成

| 状态 | 事项 | 现有证据与结论 |
| --- | --- | --- |
| **全长复验未完成** | 新版公共发布及有界重试的整段混合导出 | 首次复测在第 22 个窗口遇到 VideoToolbox `-12912`，帧数校验拒绝缺帧结果。用同一源和参数单独重跑该窗口，实际独立解码全部 1,800 帧。有界重试通过真实缺帧注入。第二次全长复测在用户要求下停止，已完成 27 个窗口，第 28 个在处理 1,412 帧后收到取消。未发布该轮成品。采样到的进程、SDK 套接字和所有暂存均已释放。原版通过结果只覆盖原版路径。[第一次故障及原窗复现](../../evidence/production-media/pme-5/mixed-vt-malfunction/) · [用户取消与清理](../../evidence/production-media/pme-5/mixed-publication-user-stop/) |
| **存在实测未达标场景** | 高并发条件下的代理实时播放 | 持续单路 UHD 后台负载的独立宿主达到要求。较早的 IPC 消费路径曾超过迟到线。同时构建、编码及跑回归的压力场景记录 323 帧丢失和 81 帧宿主迟到。现有证据限定在已测负载。[压力首轮](../../evidence/production-media/pme-5/preview-packed-stress/) · [最终十分钟](../../evidence/production-media/pme-5/preview-final-clock/) |
| **相对指标未核验** | 代理抖动及大工程控制面的同构直接对照 | 代理独立实测的呈现间隔抖动 P95 为 4.773 ms，早期直接对照采用不同像素格式和滤镜。大工程事务、历史、保存与重开达到已测绝对线，等验证范围的旧版／直接对照仍缺。两项继续保留为未验证。[实测与门槛](../production-media/performance-results.md) |
| **公共能力边界** | 专业实时设备和复杂执行图 | Core Audio 构建通过。实际设备音画时钟、任意状态型音频效果跨切点恢复、含变速或部分 VFR 特效的即时跳转、逐进程专用媒体引擎占用、任意编解码器的断点续写、HDR／8K 和其他平台还没有本轮生产规模证据。[公共接口与边界](../production-media/public-contract.md) |
| **工程诊断限制** | 外部取消在滚动适配器的退出表现 | 公共任务准确返回取消，进程与暂存清理完成。当前命令行适配器将外部取消以异常和退出码 1 呈现，原始日志已保留。新版全长复验因此以用户取消登记。[实际退出日志](../../evidence/production-media/pme-5/mixed-publication-user-stop/revised-mixed-retry.log) |

早期调试中，助手曾暂停正在编码的两个硬件会话。恢复后出现 VideoToolbox 错误，已清理并用不间断的实际任务重新验证。后续暴露的 AAC 多出 768 样本问题已在编码前按样本裁切修复，修复后的全长独立解码证据齐全。这些已定位或已修复的问题与上述待验项均在统一登记中保留。[问题登记](../production-media/issues.md)

## 审阅入口

- [各阶段报告、能力与协议索引](../production-media/review.md)
- [绝对性能、完整配对与资源对照](../production-media/performance-results.md)
- [可复现命令与本地环境](../production-media/reproduction.md)
- [原始试验数据、构建和回归](../../evidence/production-media/)

已实施内容与实测状态随独立工作树交付。当前全长混合复验停在用户指定的审阅点，PME-6 和正式发布留待人工授权。
