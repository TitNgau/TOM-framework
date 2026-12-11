# 生产级媒体专项源码审计

> 2026-12-11 · 执行基线 `2a80f44a5508a9d4fac9d432d08d894d2eeb62fa`（`1.0.0-general.2`）
> 
> 表中代码位置均相对于本工作树。直接运行、源码观察和按公式计算的容量分别标明。审计覆盖正式 Cargo workspace 的媒体路径及相邻鉴权、执行、持久化和交换入口。2.0 的 Rust 差异包括交换 CLI 版本查询、合成固定宽度切片与示例修订。原生容量及保存的公开语义沿用已验收对照。[源码差异](../../evidence/production-media/general2-to-v2-rust.diff)

## 原生媒体登记与读取

| 环节 | 基线约束与代价 | 依据 |
| --- | --- | --- |
| 授权与路径 | SDK 解析宿主授权的资源路径。原生 FFmpeg 接受普通文件、指定封装白名单和本地 `file` 协议。保存外部路径与完整内容证据是不同步骤。白名单、文件授权、显式声道和解释条件要保留。 | [SDK 导入](../../crates/tom-sdk/src/general/service.rs#L435) · [Provider](../../crates/tom-media/src/general/ffmpeg.rs#L125) |
| 绑定与登记 | 每次任务复制整个源容器，同时计算 SHA-256。源副本计入临时额度。以单个流或单路 Audio 为单位解码，同一多声道容器的多个导入会重复复制、探测和解码。原生文件输出长度与摘要通过校验后进入 Ready，显式提交才登记。 | [源副本和探测](../../crates/tom-media/src/general/ffmpeg.rs#L153) · [写入及校验](../../crates/tom-sdk/src/general/service.rs#L74) · [任务导入](../../crates/tom-sdk/src/general/service.rs#L1414) |
| 容器探测 | `-show_streams -show_format` 的 JSON 需完整缓冲，硬上限 8 MiB，最多 64 个流。每次绑定还启动一次 `ffmpeg -version` 并限制 16 KiB。限制保护解析与元数据，解析代价随报告体积增长。 | [探测参数及限制](../../crates/tom-media/src/general/ffmpeg.rs#L186) |
| 解码及时间索引 | H.264 和独立 PNG/JPEG，支持限定的 SDR 8 bit 解释。视频先用 `-show_frames` 解码/探测全序列，8 MiB JSON 完整解析后再限 18,000 帧，随后再启动 FFmpeg 解码整段 RGBA8。校验实际 PTS、最后一帧时长及一致尺寸，允许符合这些条件的 VFR。每帧上限 8,294,400 字节，视频在建完网格后才检查。音频限指定 PCM/FLAC 位宽、MP3/AAC 后 priming F32，单线程解码。 | [格式、索引与帧预算](../../crates/tom-media/src/general/ffmpeg.rs#L307) · [帧索引入口](../../crates/tom-media/src/general/ffmpeg.rs#L547) |
| 持久序列描述 | `VisualSignal` 保存所有有理数边界。每个媒体 Object 的持久记录和查询包含整张网格，同一源的多项使用被准备为各自的描述和文件句柄。需要检索一帧时仍可能走整表复制、逐项比较或序列化。 | [媒体格式](../../crates/tom-core/src/media.rs#L123) · [视觉输入准备](../../crates/tom-sdk/src/general/service.rs#L866) · [媒体响应](../../crates/tom-sdk/src/general/service.rs#L1274) |
| 随机读取、代理及缓存 | `FiniteSource::decode` 交付整个成员，内置 Provider 声明 `native_seek=false`。公开 `MediaReadLease` 的随机读取是对已物化规范文件一次整文件校验后按样本或帧偏移读，逐次读检查长度、mtime 和 Unix ctime。原生路径无 GOP 寻址、代理选择、共享解码器或按字节驱逐的分块缓存。 | [公开 Provider](../../crates/tom-media/src/general/mod.rs#L50) · [打开读取租约](../../crates/tom-sdk/src/general/service.rs#L1070) · [租约读取](../../crates/tom-sdk/src/general/lease.rs#L31) |
| 磁盘与可重绑证据 | 规范文件以摘要去重。发布前按项目目录统计现有摘要文件及新增值，保留或孤立文件占用也计费。原生交换重绑要求核验容器、解释、规范摘要和完整边界，当前沿用全解码暂存路径。项目重开有已登记规范内容时不要求原容器可用。 | [规范文件和配额](../../crates/tom-local/src/media.rs#L26) · [绑定及导入证明](../../crates/tom-sdk/src/content_service.rs#L253) |

## 计算、合成与编码

| 环节 | 基线约束与代价 | 依据 |
| --- | --- | --- |
| 原生 Audio 计算 | 单个内置 Mix 允许 2～32 路，其余多为单输入，按块执行。当前简单重采样明确是零阶保持。常用图的每个节点顺序执行，在文件上保存整个中间结果，最终还复制选中节点的结果。扇入要求相同长度、延迟和尾部。公开接口有精度、范围、运算、Definition／Configuration／Use 及预算。 | [运算和块内存](../../crates/tom-media/src/general/audio.rs#L60) · [完整中间件](../../crates/tom-sdk/src/general/audio_graph.rs#L214) |
| 旧有限 C 与连续路径 | 有限 C 最多 1,000,000 个音频样本，图深度 32、节点 1,024、边 4,096、声明缓冲预算 64 MiB。连续路径另有每块默认 16 MiB 和缓冲池 256 MiB 安全上限。连续计划最多 32 个处理阶段，参数队列限 128。VST3 桥的单消息 256 KiB，协商超时最多 60 s。设备端点的环形区、回调及授权策略独立。 | [有限执行](../../crates/tom-sdk/src/computation/execute.rs#L14) · [图约束](../../crates/tom-core/src/computation.rs#L6) · [连续预算](../../crates/tom-media/src/continuous/runtime.rs#L631) · [插件预算](../../crates/tom-media/src/continuous/vst3.rs#L15) · [设备预算](../../crates/tom-media/src/device.rs#L308) |
| 视觉画布与第三方适配 | `Canvas::signal` 单边最多 1,920、帧数最多 18,000、帧率最多 120。SDK 接入第三方渲染器之前先检查同一画布、全部 128 使用项和整段 RGBA8 暂存。公开适配器能扩展采样及旋转类，无法跳过这些大小上限或输出指定网格的要求。 | [画布条件](../../crates/tom-media/src/general/compose.rs#L116) · [SDK 适配前检查](../../crates/tom-sdk/src/general/service.rs#L828) |
| 参考合成代价 | 内置 CPU 合成以线性光和浮点四分量累加，输出直通 Alpha sRGB RGBA8。每帧遍历所有使用项，未激活者在 `paint` 返回。活动图层从文件 seek 并读原始像素，缺少跨使用项和帧共享。工作空间公式含 5 份输出 RGBA 帧当量、最大输入帧及输出网格。128 用于整个提交，而非同时活跃量。 | [图层契约](../../crates/tom-media/src/general/compose.rs#L163) · [每帧处理](../../crates/tom-media/src/general/compose.rs#L342) |
| 视觉计算的重开 | 保存合成的输出、后端身份、输入引用、帧率、图层数和请求摘要。图层范围、裁切、变换、不透明度、采样等配置未作为完整 Definition／Configuration／Use 保存。摘要只能验证拿到的请求；从快照可读固化帧，缺少重建原请求的信息。 | [生成的来源证据](../../crates/tom-sdk/src/general/service.rs#L931) |
| 视频编码与输出 | `general-export-mkv` 只将已保存的固定帧率规范 sRGB RGBA8 及可选的等时长单路 PCM 编成 FFV1/Matroska，单编码线程。SDK 重哈希完整输入，输出字节受审批额度。原生导出为阻塞 Rust 或 CLI 调用。现役入口没有可发现的交付编码器、MP4、H.264/H.265、码率、像素格式、色彩质量模式或可管理的导出任务。 | [请求形状](../../crates/tom-sdk/src/general/mod.rs#L117) · [导出入口](../../crates/tom-sdk/src/general/service.rs#L963) · [编码与发布](../../crates/tom-media/src/general/mux.rs#L11) |
| 音频输出 | 经典 RIFF 的 32 位大小字段，Mono/Stereo/5.1 三种布局，全位宽 S16/S24/S32/F32，同长同格式。虽按块交错写入，仍要先校验已有文件。2 GiB 是宿主默认导出额度，约 4 GiB 是此 RIFF 编码的表示限制。32 个输入轨与交付文件的声道布局是独立需求。 | [WAVE 布局及大小](../../crates/tom-media/src/general/wave.rs#L5) · [导出核验](../../crates/tom-sdk/src/general/service.rs#L1006) |
| 并行旧媒体入口 | 旧 Provider 另有 2 GiB 封装、4 MiB 探测、18,000 帧、RGB24 每帧上限，旧视频有效网格要求 CFR。旧有限合成各最多 8 个音频、视觉和覆盖输入，最多 1,024 个字幕事件，媒体总字节 1 GiB，先写 `audio.pcm` 和 `video.rgb`。浏览器参考 SDK 有 96 MiB 批帧、3,600 输出帧、像素及参数字节限额。几条路径的范围须分别保留和测量。 | [旧 Provider](../../crates/tom-media/src/ffmpeg.rs#L19) · [旧合成](../../crates/tom-media/src/render.rs#L93) · [代码视觉](../../crates/tom-sdk/src/visual.rs#L16) |

**按代码公式计算。** UHD RGBA8 每帧 33,177,600 B。90 分钟 30 fps 的 162,000 帧单份规范文件需要 5,374,771,200,000 B（4.89 TiB）。10 分钟 60 fps 的 36,000 帧单份需要 1,194,393,600,000 B（1.09 TiB）。CPU 合成 UHD 输出加一张 UHD 原始输入需要约 190 MiB 单帧工作空间，另计索引。两小时 48 kHz 32 路 F32 单份原始数据需要 44,236,800,000 B（41.20 GiB）。这些数字由描述和执行公式得出，实测媒体大小另见原始记录。

## 控制面、持久化与故障

| 环节 | 基线约束与代价 | 依据 |
| --- | --- | --- |
| 宿主资源政策 | 单任务工作缓冲硬封顶 64 MiB，默认请求 16 MiB。块 1～65,536 帧，有显式期限时为 1～3,600,000 ms，无期限请求可用。暂存默认为单任务 2 GiB、会话 8 GiB，按 Running 和 Ready 的请求额度预留；输出和工程占用另有策略。项目额度默认未设上限。当前主要计逻辑文件字节和声明的缓冲，FFmpeg RSS、GPU、解码线程、文件描述符、不同会话及外部卷空闲容量未合并计算。 | [Budget](../../crates/tom-sdk/src/general/mod.rs#L20) · [宿主检查](../../crates/tom-sdk/src/general/policy.rs#L11) · [会话额度](../../crates/tom-sdk/src/general/service.rs#L227) |
| 任务调度与取消 | 每会话最多 4 个 Running/Ready 任务和 64 个内存记录。活跃任务会尽早在分块边界检查取消。原生 Pipe 的阻塞 read/wait 与部分文件同步无法在内部检查取消。普通 Drop 回收直接子进程和暂存；崩溃重开会删除私有 `media/pending-*`。未发布任务没有续跑日志，旧 socket 文件可能需宿主先处理。 | [任务记录与回收](../../crates/tom-sdk/src/general/service.rs#L23) · [Pipe](../../crates/tom-media/src/process.rs#L35) · [重开恢复](../../crates/tom-local/src/media.rs#L139) |
| 输出和崩溃原子性 | 规范文件内容寻址，输出邻接新建临时文件，写完、同步、检查取消后通过硬链接提交并避免覆盖。普通错误的 Drop 删除待发布文件。硬终止可能遗留待输出文件，重开的媒体暂存扫描只看项目内目录。发布回执需区分编码完成、原子发布与耐久确认。 | [输出发布](../../crates/tom-media/src/general/mux.rs#L135) · [规范媒体发布](../../crates/tom-local/src/media.rs#L79) |
| IPC 与负载 | 本机 Unix IPC 一连接一请求，4 MiB 双向帧，45 秒读写超时，单循环串行处理。大查询先构造结果再校验回复长度；阻塞请求占用循环。部分自定义 JSON 另有 1 MiB 解析边界，CLI 的批次文件最多 16 MiB。旧同步 Runtime 请求默认 5 s、最大 30 s。有限 C 运行记录最多 4，已完成记录以 600 s 为保留判据。鉴权、帧上限及请求/输出授权继续有效。 | [传输与调度](../../crates/tom-sdk/src/transport.rs#L15) · [JSON 校验](../../crates/tom-sdk/src/protocol.rs#L9) · [同步调用期限](../../crates/tom-sdk/src/session.rs#L1059) · [独立 C 任务](../../crates/tom-sdk/src/computation_service.rs#L304) · [CLI 批次](../../crates/tom-cli/src/main.rs#L454) |
| 保存、重开、历史 | 256 MiB JSON 检查点及 256 MiB 外置 Text 总量。保存借用状态和历史、复制目录，串行化整份检查点并同步。重开读取全文件，校验当前状态、重建索引，并逐步逆向应用历史。非仅 Domain 的历史步骤再次校验全状态。普通编辑已按增量应用和回滚；作用域动作最多 64 顶层编辑，验全状态并扫描历史和相关依赖。规模瓶颈集中在全量验证与历史重演、作用域冲突、整档 I/O，简单改快照上限不会移除这些工作。 | [快照读写](../../crates/tom-local/src/store.rs#L148) · [历史恢复](../../crates/tom-core/src/model.rs#L998) · [保存借用](../../crates/tom-core/src/model.rs#L1143) · [事务](../../crates/tom-core/src/editing.rs#L99) · [作用域历史](../../crates/tom-core/src/scoped.rs#L173) |
| 查询、文字映射及交换 | Placement 已有绑定修订的排序游标与 1,024 条页限，`timeline_at` 仍逐项遍历全部使用。映射按对象和边界索引再筛交集；IPC 映射页另限 512 KiB，`relation_project` 一次跨越 1,024 条以上会拒绝。整项目 Text 列表没有分页。交换有 128 MiB 文档、64 KiB 行、30 万行、100 万链接和文本总量等边界。已确认的绑定证明和文档访问有 120 s 生命周期，暂存上传最多 4 个，每块最长 256 KiB。换用更大的交换文件不能替代工程存储和查询。 | [标注及用项索引](../../crates/tom-core/src/query.rs#L181) · [活跃查询](../../crates/tom-core/src/query.rs#L365) · [IPC 映射](../../crates/tom-sdk/src/content_service.rs#L898) · [交换限额](../../crates/tom-exchange/src/lib.rs#L22) |

## 可复核的阻断顺序

1. 长视频原生导入先比较临时额度、完成源副本和 FFprobe 解析。有足够源额度时，过大的帧探测报文先于帧数检查退出。短 UHD 到达单帧字节检查也会退出。仅调大任一限额仍触发其余检查。
2. 视觉执行先受画布和整段输出大小限制，随后才进入层数、输入校验、运行资源和编码限制。第三方渲染器当前也受这些入口限制。图层数应结合实际时间重叠、幅面、后端和宿主容量估算。
3. 工作缓冲上限、CPU 线性混合布局、读写方式和导出契约相互独立。预算增量不提供按需读、代理、编解码能力或可编辑的重开。
4. 10,240 使用项已经在控制面创建、持久化并重查。全量映射跨 1,024 项拒绝、作用域动作和历史的边界保持可见。全长媒体联动与正式导出缺口仍由后续阶段验收。

源码位置的批量匹配见[原始索引](../../evidence/production-media/source-capacity-lines.txt)。边界正反对照及重开证据见[SDK 回执](../../evidence/production-media/sdk-limits.json)和[工程回执](../../evidence/production-media/sdk-authority.json)。
