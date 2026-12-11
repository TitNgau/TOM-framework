# TOM Framework 生产级媒体专项第一阶段报告

> 2026-12-11 · `codex/tom-production-media` · 审计、实测基线和实施设计，待人工验收

## 1. 本轮目标

【用户已确定】明确正式媒体链和长工程的真实扩展性，先建立可复现的后端、主机和公开 SDK 对照，再提出实施方案与验收门槛。最终验收范围包含长时 UHD、32 轨 Audio、上万使用实例的可编辑工程，以及大任务的资源和故障恢复。[专项授权](../DECISIONS.md#d-0072-启动-tom-framework-生产级媒体专项)

## 2. 实际完成内容

本轮先在 `general.2 / 2a80f44a5508a9d4fac9d432d08d894d2eeb62fa` 上审计及复跑。GitHub 公开核验显示，`v2.0.0` 于 2026-12-11 19:58:03（中国标准时间）正式发布，注解标签解引用到 `7cf9fbedbe56d3f706841876074b0c18e38e96e1`。专项工作树对齐正式版本。两个版本的源码差异、版本状态和回归分别保留。[正式发布](https://github.com/TitNgau/TOM-framework/releases/tag/v2.0.0) · [发布元数据](../../evidence/production-media/upstream-release.json) · [注解标签](../../evidence/production-media/upstream-release-tag.json) · [源码差异](../../evidence/production-media/general2-to-v2-stat.txt)

原生路径中，写入整段规范媒体、整份探测 JSON、入场前的固定 Canvas 限额和同步执行互相叠加。仅一份 90 分钟 UHD30 RGBA8 就需要 4.89 TiB，当前宿主初始可用约 572 GiB。公开第三方渲染器也受 SDK 画布、使用项和整段暂存入口约束。PCM 的计算块本身有界，原生图中间结果、持久快照和历史重演仍然随规模增长。[源码审计](../production-media/source-audit.md)

## 3. 新增或修改的文件

| 路径 | 交付 |
| --- | --- |
| [项目进度](../PROGRESS.md)、[授权登记](../DECISIONS.md)、[待确认项](../OPEN_QUESTIONS.md) | 项目状态、D-0072 与 Q-0051～Q-0053 |
| [专项文档](../production-media/)及本报告 | 容量清单、实施依赖、性能门槛候选、复现方法 |
| [复现工具](../../tools/production-media/) | FFmpeg 后端、公开 SDK、独立验证、代理帧到达及证据汇总 |
| [证据清单](../../evidence/production-media/manifest.json) | 文件 SHA-256 和字节数。回归、输入输出核对、容量及原始日志作为独立文件或归档保存 |

本轮文件均为审计、试验工具和证据，正式实现仍处于已发布基线。压缩媒体和生成工程位于本机专项临时目录，仓库中只保存能复核的记录及复现入口。

## 4. 已验证事项及依据

### 公开接口与项目权威

- 在既有 SDK 中实际复测 18,000／18,001 帧、128／129 视觉使用项、6 帧 UHD、UHD 输出画布和 64 MiB + 1 B 的工作预算。18,000 帧和 128 项对照通过。18,001 帧的探测 JSON 为 3,123,678 B，50,000 帧的探测 JSON 为 8,713,378 B。拒绝了超限的请求，结果与源码所示的检查顺序一致。[general.2 容量回执](../../evidence/production-media/sdk-limits.json) · [v2.0.0 对照回执](../../evidence/production-media/v2-sdk-limits.json)
- 在 40 个公开组织域、64 个实际登记素材、10,240 项使用和 1,280 个文字映射的工程中，保存重开后重新分页数到 10,240 项，执行确切的作用域撤销／重做并读回小型合成。240 次作用域编辑 IPC p95 为 1.99 ms，放置页 p95 为 1.13 ms。相同项目规模下，历史从 240 增至 2,400 步，重开从 0.40 s 增至 3.96 s，检查点从 3,425,540 B 增至 5,017,082 B。对一项文字选择覆盖超过 1,024 条映射，单次投影仍拒绝，分页读取完整。[工程回执](../../evidence/production-media/sdk-authority.json) · [长历史回执](../../evidence/production-media/sdk-authority-long-history.json) · [发布版工程复现](../../evidence/production-media/v2-sdk-authority.json)
- 对生成工程的 TOM 服务进行硬终止，恢复时清理了一项遗留媒体暂存，保持已保存历史及已提交结果。测试在确认旧服务器退出后移除其旧 socket。原生闭环另外完成两小时单路 Audio 实际读取及处理、活跃取消、期限、暂存和授权不足对照。[重开回执](../../evidence/production-media/sdk-limits.json) · [原生闭环日志](../../evidence/production-media/native-regression.log)

### Apple M2／24 GB 的成熟后端对照

macOS 26.7.3 arm64，FFmpeg／FFprobe 9.0.1，本地存储。视频由 H.264 VideoToolbox 编码，明确关闭编码端软件回退。源保留实际 BT.709 SDR 8-bit 尺寸、时基及码率条件。样本为可复现的重复测试图案及独立 PCM 波形，处于完整尺寸与时长。CPU、GPU、磁盘及内存各自记录。SDK 核查与部分后端时间窗口有并行负载，量产对比时按相同条件重复测量。[宿主和工具版本](../../evidence/production-media/host.log) · [后端汇总](../../evidence/production-media/reference-summary.json) · [原始日志归档](../../evidence/production-media/reference-backend-logs.tar.gz)

| 裸后端真实任务 | 核对结果 | 耗时和资源 |
| --- | --- | --- |
| 91 分钟 UHD30，裁剪、翻转、覆盖和音频增益 | 90 分 48 秒，163,440 帧。全部输出包 PTS 通过 90 kHz 网格核对 | 2909.73 s，56.17 fps，RSS 峰值 477.8 MiB，输出 20,583,008,810 B，试验媒体目录实配峰值 38.54 GiB |
| 11 分钟 UHD60 双层合成、翻转及音频增益 | 11 分钟，39,600 帧。全输出通过同一包时基核对 | 700.15 s，56.56 fps，RSS 峰值 2331.9 MiB，输出 3,732,903,069 B，试验媒体目录实配峰值 7.70 GiB |
| 两小时 32 轨增益、对齐、混音和双声道导出 | 每个输入及输出声道 345,600,000 样本，输出 F32 | 58.30 s，123.5× 实时，RSS 峰值 86.8 MiB，输出 2,764,800,128 B，试验媒体目录实配峰值 23.18 GiB |

UHD30 成品的视频轨时长为 5,448.000 秒，AAC 轨报告 5,448.016 秒，多 768 个 48 kHz 样本。保留这一尾部差异并纳入后续音画同步验收。UHD60 成品的两条媒体轨均报告 660.000 秒。

4K30 源全文件校验耗时 66.90 s，包级索引 8.93 s，40 个随机定位测试 p95 709.76 ms。4K60 对应 12.30 s、0.63 s 和 1,252.55 ms。随机定位含新 FFmpeg 进程、解码及生成单帧摘要，系统缓存维持自然状态。包级对照用于度量输入遍历和时标，正式精确显示索引还需在重排序、VFR 和实际帧边界上独立验证。[后端汇总](../../evidence/production-media/reference-summary.json)

代理单独生成完整 91 分钟 1,280×720 表示，耗时 1084.16 s。随后从其第 45 分钟开始测量 60 秒的无界面交付。共交付 1,800 帧，首帧 253.5 ms，计算的到达速率为 30.20 fps，未到达帧 0，迟于一帧预算的帧 0（以首帧为时钟原点）。 [代理回执](../../evidence/production-media/proxy-preview.json)

音频初次尝试以 NUT 拼接 FLAC，源封装报告 7,200 秒，但实际输出只得到 218.88 秒，长度校验拒绝。用 32 份各两小时的实际 PCM WAV 重跑，保留了 48 kHz、32 路输入、增益、对齐、混音及 F32 交付，全部源与输出样本数已独立核对。失败命令和结果留存于原始归档。[原始日志归档](../../evidence/production-media/reference-backend-logs.tar.gz)

### 保护既有回归

general.2 的严格 Clippy、格式、38 项工作区测试、另行执行的两项 opt-in、Rust/Python/TypeScript 示例及原生闭环均通过。Core Audio 功能编译通过。最初沙箱内执行时，原 f2 RSS 用例的 `ps` 调用被环境拒绝。用具备本机进程采样权限的同一源码重跑通过。[general.2 回归日志](../../evidence/production-media/framework-regression.log) · [首次沙箱日志](../../evidence/production-media/framework-sandbox-attempt.log) · [Chromium 选配](../../evidence/production-media/optional-chromium.log) · [连续路径选配](../../evidence/production-media/optional-continuous.log)

v2.0.0 的发布门槛复跑通过，38 项常规测试、2 项选配测试及 Core Audio 功能编译均通过。发布版专项复跑保存重开仍查到 10,240 个使用实例，240 次作用域编辑 IPC p95 为 1.63 ms。 [发布版回归日志](../../evidence/production-media/v2-release-regression.log) · [发布版 Core Audio](../../evidence/production-media/v2-coreaudio-check.log) · [发布版 Chromium](../../evidence/production-media/v2-optional-chromium.log) · [发布版连续路径](../../evidence/production-media/v2-optional-continuous.log)

## 5. 未验证事项

完整 TOM 媒体执行仍待后续阶段。现役 TOM 的公开工程测试覆盖多轨组织、媒体引用、文字映射、实例参数、短合成和历史。原始媒体按需绑定、跨重开的完整 Visual 计算重跑、全长 UHD 原始源导出与 32 轨音频执行均是生产验收要求。成熟后端的输出规格、包数及打包时间轴已有独立证据，TOM 的生产规模支持仍待实现与验收。

本轮设备 GPU 采样是系统级读数，独立进程/单任务表面资源和最终屏幕呈现需要独立仪器选型。真实摄制素材、长 GOP、VFR、音画同步、跨会话缓存及后续适配器的质量验证仍待专项实测。HDR 尚未验证。两小时 32 轨首个直接参考及两组长 UHD 参考各完成一轮，稳定的相对性能比较仍要重复运行。[门槛及比较规则](../production-media/performance-gates.md)

## 6. 发现的问题与风险

- 不能用调大容量常量解决原生 Video 的双次读取、整段暂存、颜色转换和 CPU 工作集。大小可通过宿主、后端和任务条件决定。进程、GPU、缓存、暂存、输出和超限拒绝需在各层独立量化。
- 固定版本的计算配置及实际输入关系若只有摘要，工程重开后无法推导对应参数。历史和索引的校验扩大时，嵌入帧明细、高频检查点和全状态历史复验会叠加。
- 原生 Pipe 的取消依赖阻塞 I/O 退出并进入检查点。正常回收、硬终止的媒体暂存回收和旧 socket 的宿主恢复属于不同条件。编码临时文件、外部子进程及尚未回执的提交点需做专项故障验证。[源码审计](../production-media/source-audit.md)

## 7. 新决策与待确认事项

【用户已确定】D-0072 记录本轮专项授权、最终规模、应用停点及公开发布独立授权。历史 V0.5 总纲中的 Prompt 与正式 OCPR 的 Text 表达差异登记 Q-0051，专项事实报告以用户指定的版本为工程基线，基础理论保留各自原记录。

【未验证建议】使用版本化公共 Provider、稀疏寻址与精确索引、流式 Runtime 和可恢复输出。现有媒体对象、关系、配置及事务可表达所需语义。下一步将按完整输入证据、公共迁移兼容和实测效果审定。宿主门槛及原始/代理的配对比较待负责人确认。[开放问题](../OPEN_QUESTIONS.md) · [实施设计](../production-media/implementation-design.md) · [性能门槛](../production-media/performance-gates.md)

## 8. 下一阶段建议

负责人验收第一阶段后启动原始媒体绑定、精确索引和资源生命周期的实现及独立验收。再按依赖推进长时 Audio、长时 Visual/编码及综合长工程。TOM Studio 正式应用的门槛保留在生产规模实测验收之后。[实施阶段表](../production-media/implementation-design.md#依赖与验收顺序)
