# 生产媒体公共接口

【用户已确定】以原有 Audio、Visual、Text、Computation、Relation 和 Placement 表达媒体工程，资源授权、编解码与物理存储由适配器和宿主提供。

【推导假设】首个实现使用 FFmpeg CLI 与可选 libav 常驻解码器。采用原始容器摘要、版本化媒体解释及索引摘要，供宿主确定资源和时标。完整顺序解码后的摘要独立取证。

| 功能 | 公共入口 | 验证边界 |
| --- | --- | --- |
| 宿主策略 | `ProjectPolicy`、`Session::configure_production`、`production_discover` | 读取和快照额度、输入数、工作任务、单帧、本机缓存、输出长度及期限上限由宿主设置。FFmpeg 硬件面和进程树物理内存需要独立实测。 |
| 原始媒体与索引 | `OriginalProvider`、`production_bind`、`production_original`、`production_rebind` | 经过授权的文件描述符进入后端。绑定记录文件状态，读取和发布会复核；容器和索引摘要分别登记。 |
| 按需读取 | `VerifiedReader::read_interval`、`production_frame`、`production_time_frame`、`production_audio_range` | 按呈现时间定位，帧序列由常驻读取器读取并淘汰。WAV 可直接定位完整样本；压缩音频范围走 FFmpeg 样本域裁切。 |
| Audio／Visual 运行 | `production_export`、`production_progress`、`production_task`、`production_cancel`、`production_commit` | 结果暂存，发布要检查固定输入和当前修订。FFmpeg 图用结构化数值编译，经编码连续写出。明确选择文件编码和采样质量。 |
| 可编辑计算配置 | `production_save_program`、`production_program`、`production_run_program`、`production_export_program`、`production_import_program` | 保存实际影响结果的参数和范围。导入按显式绑定核对摘要、容器成员和媒体解释。 |
| 源监看 | `Session::prepare_preview`、`production_preview_open/status/control/take/close` | 常驻解码、有界队列、呈现时钟、跳转和倍速。代理由调用方显式选择，并核对完整帧时格。当前服务覆盖 CFR 源监看。 |
| 全工程导出适配 | `adapters/ffmpeg/timeline.py`，使用公开 Placement 页、Audio/Visual 和任务操作 | 在明确采样和时间网格上合并连续源区间，滚动完成压缩窗口和音轨，并发布合成 MP4。 |
| 重型控制面 | `relation_project_page`、`relation_edit_mapped_full`、`production_edit_open/page/apply/discard` | 投影页固定修订，支持全范围分页。分段提交前原子核验修订和权限。 |

## 协议和数据影响

| 数据或协议 | 并行支持 |
| --- | --- |
| 项目快照 `tom.project` | 含原始媒体或流式配置的工程保存为 1.4。其余沿用 1.3。新读取器接受此前 1.1–1.3 的既有项目。 |
| IPC envelope | 协议 `1` 保留，新增方法及公开资源字段。宿主可通过 discovery 读取候选 `tom.production/1` 接口。 |
| 单独计算交换 | 新候选 `tom.production.program.1` JSON 文件，包含定义、配置及输入签名，用相同证据显式重新绑定。既有 `.tomc` 及 `.tom` 采用原路径。 |
| FFmpeg 适配器 | CLI 使用具备 `fd:` 的 FFmpeg。常驻 Visual 读取器需 `tools/production-media/build-frame-reader.sh` 单独构建，并由 `TOM_PRODUCTION_READER` 指定。 |

本分支的能力实现和版本字段留待专项审阅。持续解码、多轨同步预览、平台资源适配和各编码配置可用性以实跑证据为准。
