# 生产媒体公共接口

【用户已确定】以原有 Audio、Visual、Text、Computation、Relation 和 Placement 表达媒体工程，资源授权、编解码与物理存储由适配器和宿主提供。

【推导假设】首个实现使用 FFmpeg CLI 与可选 libav 常驻解码器。采用原始容器摘要、版本化媒体解释及索引摘要，供宿主确定资源和时标。完整顺序解码后的摘要独立取证。

| 功能 | 公共入口 | 验证边界 |
| --- | --- | --- |
| 宿主策略 | `ProjectPolicy`、`Session::configure_production`、`production_discover` | 读取和快照额度、输入数、工作任务、单帧、本机缓存、输出长度及期限上限由宿主设置。FFmpeg 硬件面和进程树物理内存需要独立实测。 |
| 原始媒体与索引 | `OriginalProvider`、`production_bind`、`production_original`、`production_check_original`、`production_rebind` | 经过授权的文件描述符进入后端。绑定记录文件状态，读取和发布会复核；容器和索引摘要分别登记。 |
| 按需读取 | `VerifiedReader::read_interval`、`production_frame`、`production_time_frame`、`production_audio_range` | 按呈现时间定位，帧序列由常驻读取器读取并淘汰。WAV 可直接定位完整样本；压缩音频范围走 FFmpeg 样本域裁切。 |
| Audio／Visual 运行 | `production_export`、`production_progress`、`production_task`、`production_cancel`、`production_commit` | 结果暂存，发布要检查固定输入和当前修订。FFmpeg 图用结构化数值编译，经编码连续写出。明确选择文件编码和采样质量。 |
| 可编辑计算配置 | `production_save_program`、`production_program`、`production_run_program`、`production_export_program`、`production_import_program` | 保存实际影响结果的参数和范围。导入按显式绑定核对摘要、容器成员和媒体解释。 |
| 源监看 | `Session::prepare_preview`、`production_preview_open/status/control/take/close` | 常驻解码、有界队列、呈现时钟、跳转和倍速。代理由调用方显式选择，并核对完整帧时格。当前服务覆盖 CFR 源监看。 |
| 全工程导出适配 | `adapters/ffmpeg/timeline.py`，使用公开 Placement 页、Audio／Visual 和发布操作 | 在明确采样和时间网格上合并连续源区间，滚动输出压缩窗口和音轨。最终 MP4 使用 `production_adopt_output` 和 `production_commit` 发布。 |
| 派生缓存 | `adapters/ffmpeg/derivatives.py` 的 `DerivativeCache` | 可按精确显示帧生成 Lanczos PNG 缩略图，按样本半开区间生成波形上下包络。额度与块大小由宿主配置。 |
| 重型控制面 | `relation_project_page`、`relation_edit_mapped_full`、`production_edit_open/page/apply/discard` | 投影页固定修订，支持全范围分页。分段提交前原子核验修订和权限。 |

## 协议和数据影响

| 数据或协议 | 并行支持 |
| --- | --- |
| 项目快照 `tom.project` | 含原始媒体或流式配置的工程保存为 1.4。其余沿用 1.3。新读取器接受此前 1.1–1.3 的既有项目。 |
| IPC envelope | 协议 `1` 保留，新增方法及公开资源字段。宿主可通过 discovery 读取`tom.production/1` 接口。 |
| 单独计算交换 | `tom.production.program.1` JSON 文件，包含定义、配置及输入签名，用相同证据显式重新绑定。既有 `.tomc` 及 `.tom` 采用原路径。 |
| FFmpeg 适配器 | CLI 使用具备 `fd:` 的 FFmpeg。常驻 Visual 读取器需 `tools/production-media/build-frame-reader.sh` 单独构建，并由 `TOM_PRODUCTION_READER` 指定。 |

v3.0.0 的版本对照与迁移见 [公共 API](../3.0/api.md)。实际预览、导出及设备边界见 [支持矩阵](../3.0/support.md)。

## 执行适配器和发布收据

- 宿主通过 `StreamExecutor` 声明版本化执行实现，验证同一组公开类型的计算配置，接收已经核验的文件描述符、资源预算、取消信号和进度接口。SDK 仍负责修订、授权及输出发布条件。FFmpeg 参考适配器的像素、格式和队列条件由其实现声明。
- 输出发布前保存带有请求指纹与文件身份的本地收据。强制退出时按实际发布路径恢复已完成结果。对已存在且身份匹配的文件进行重试可重试目录同步。仍在写入的文件在专用暂存目录，恢复时可回收。
- 代理取帧允许至多提前一个呈现间隔向宿主交付，实际消费时间由宿主时钟验证。跳转后等请求位置的首帧可取时再启动呈现时钟。

## 参考适配器部署

在已构建的 `tom` 可执行文件旁运行 `bash tools/production-media/build-adapters.sh 目标目录`。FFmpeg libav 与 libmp3lame 可以通过 `TOM_FFMPEG_PREFIX` 和 `TOM_LAME_PREFIX` 指定，安装后的 CLI 自动发现两个适配器。宿主也可通过公开配置指定适配器路径。FFmpeg 编码器与解码器的实际配置、能力和质量随部署核验。[复现](reproduction.md)

`production_preview_rendered` 从已保存的计算配置读取输入范围和画布规则，采用与导出相同的 Visual 图。帧可携带同一时间段的 F32 音频采样区间。首轮核对了双图层的旋转、透明度和一条立体声音轨，四处独立定位结果与完整无损导出逐字节一致。该适配器对被截断的动画图层和改变帧率的图层拒绝可能改变语义的跳转。[预览验证](../../evidence/production-media/pme-5/preview-composed/)

## 可扩展配置与实时操作

- StreamExecutor 可使用自定义 schema、按序声明用到的 Object 与范围，并接收固定的授权描述符。SDK 统一执行额度、时限、源有效性、发布前修订检查与文件同步。已有 FFmpeg 型配置的字段和行为可继续使用。示例以自定义 FLAC schema 保存、重开并独立核对真实音频。[适配器证据](../../evidence/production-media/pme-4/alternate-adapter/)
- 参考 Audio 图接受每条使用的左右轨贡献系数和明确的总输出路由。有界 PCM16 优化路径可在相同采样率下处理有增益包络的共同混音，逐轨任意路由和重采样可走 FFmpeg 连续执行。[样本验证](../../evidence/production-media/pme-3/routing/)
- 主机可以绑定保存的纯 Visual 与额外 Audio 配置用于同一呈现时钟，并通过 production_preview_refresh 替换当前计算计划。首个无界面适配器验证共享时格的 PCM16 混音和静态 Visual 图的精确定位。音频设备时钟、状态型计算跨任意切点的实时恢复及改变帧率图层的直接跳转仍待验证。[预览刷新](../../evidence/production-media/pme-5/preview-refresh/)
- 可复用的代理适配器透过公共执行、核验与发布接口写出压缩媒体，保存生成所用版本、源与代理摘要以及完整帧时格关联。正常预览和原始最终输出按所选表示执行。[代理实测](../../evidence/production-media/pme-2/generated-proxy/)

## 派生内容和适配器暂存

【推导假设】先提供可组合的会话缓存和同卷结果发布，按实际读写能力验证。双方通过已发布操作取得源绑定和执行额度，缓存和暂存路径均可从宿主重建。

- 波形的每个桶涵盖从请求起点按指定样本宽度划分的区间，最后一桶到排他结束点。返回原生值计算的归一化上下界，以小端 F64 对编码。缩略图按显式 Object 版本和显示帧序号查找，以固定缩放策略编码为 PNG。
- 缓存键含原始 Object 版本、容器摘要、解释和时格、参数及实现版本。每次命中前用 `production_check_original` 检查访问与文件身份，失效时移除对应缓存。缓存按字节淘汰最久未使用的条目。波形只暂存授权的有限样本块，缩略图只暂存所选帧。
- 公开适配器可把已经完成写入的编码文件交给 `production_adopt_output`，并声明带版本的输入、预期修订及输出额度。调用方将暂存放在宿主输出根目录下属于该工程的 `.tom-stream-<issuer>-<随机十六进制标识>/output`，移交前关闭写者。接入和发布沿用同卷文件链接，并用公共任务提交复核原始输入及修订。恢复扫描处理该命名空间内的暂存。调用方仍负责其外部计算过程及编码格式核验。

滚动适配器可对帧数核验失败的压缩窗口发起一次独立任务重试。旧任务的部分输出由宿主回收，重试继续使用固定修订、相同图层、编码器、画质和帧范围。失败详情、实际帧数及重试次数随报告记录。
