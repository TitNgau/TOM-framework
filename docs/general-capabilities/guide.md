# 通用媒体能力开发指南

此页适用于本地开发版本 `1.0.0-general.0`。公共主线与版本影响见[契约和验收门槛](contract.md)。原有接口及可选运行后端见 [1.0 公共接口](../1.0/api.md)。

## 构建与复现

需要 Rust 1.89 或更新版本、FFmpeg 和 FFprobe、Python 3.11、可直接运行 TypeScript 的 Node.js 24。用权限为 0700 的短路径运行 Unix socket。两小时合成音频、实际合成和分叉测试合计需要约 4 GiB 临时空间。可选的 `TOM_REFERENCE_BIN` 指向正式 1.0 的本机二进制，用来生成真实的旧版快照。

```bash
bash tools/check-1.0.sh
cargo check --locked --workspace --all-targets --features coreaudio
bash tools/check-general-media.sh /tmp/tom-general-evidence
```

最后一个命令需要尚不存在的输出目录。它生成可逐样本复现的素材、三客户端日志、计算和持久化回执、实际 WAV/MKV 和独立重解码摘要。性能门槛见[契约](contract.md)。

| 消费者 | 公开入口 |
| --- | --- |
| [Rust 无界面工具](../../crates/tom-sdk/examples/general_media.rs) | `Session::add_media_provider`、`start_media_import`、`add_audio_backend`、`start_registered_audio_computation`、`commit_media_task`、`open_media_range` |
| [Python 素材和文档验证](../../examples/general-media/accept.py) | `general_media_read`、`general_task` 和 `general_commit`。使用独立文件读取比较样本 |
| [TypeScript 组织客户端](../../examples/general-media/organize.ts) | `general_instance`、`general_action`、`general_undo`、`general_redo`。独立使用 Unix JSON IPC |
| [多阶段复现](../../examples/general-media/extended.py) | 媒体入口、失效恢复、音频和视频运算、控制响应、分叉、独立解码以及公开调用 |

## 素材登记与读取

`MediaProvider::bind` 在私有任务目录中核验有限资源。实现返回版本、容器摘要、各流实际解释和临时占用。选择独立的流和通道后，`FiniteSource::decode` 将规范字节写到受限的输出。TOM 校验字节数、样本表示和有限浮点值，自己计算规范内容摘要。内置 FFmpeg 使用白名单容器、文件协议、私有副本和有限探测结果。外部提供者和计算后端由受信任宿主安装，并对申报的内存、磁盘和取消行为负责。

Audio Object 只含一个信号。每个流和通道有独立引用。WAV 导出使用明确的扬声器顺序，支持单声道、立体声及带后置环绕的 5.1。存在明确来源角色时，导出顺序须符合该角色。封装、编解码、时间起点、样本解释和原始文件摘要各自保存。规范资源按已核验字节的 SHA-256 存于工程内。同一摘要可以复用物理内容，不改变独立的 ObjectRef。

Rust 通过 `open_media_range` 核验完整资源后按样本或帧返回有界读取器。本机 IPC 为 Reader 角色返回只读数据位置和独立校验所需的摘要，控制连接只传描述符。外部客户端应核验读取字节的长度和摘要。Observer 可查询格式和证据。媒体缺失时，描述、Relation 和离线 Text 仍可读取。新的绑定基于已登记规范字节。旧式原文件重绑定继续走 1.0 路径。

## 计算与输出

内置音频处理包括保留样本、增益、混合、Delay、一阶滤波和显式零阶保持重采样。输入和输出分别声明采样率和表示。基准实现以 f64 承载 S32 的全部有效位。精确路径拒绝不可表示的目标样本。显式近似使用就近取偶，整数溢出可按策略拒绝或饱和。非有限浮点拒绝登记和输出。精确浮点保留负零，精确整数转换拒绝遗失其符号。分块执行不隐式重采样、混音或添加抖动。

Delay 从零状态开始，并可明确选择追加尾部。输入样本在输出中延后指定样本数。滤波从零状态连续推进。重采样输出样本 `j` 读取源相对索引 `floor(j × input_rate / output_rate)`，长度向上取整，零延迟且无尾部。它是基准保持方式，适合明确需要该规则的计算。高质量带限重采样需要专用后端。

`AudioBuiltin::definition` 提供基础 Definition。可以用既有 Edit 登记 Definition、Configuration 和 Use，再执行该 Use。原生块服务接受单个匹配端口的已登记核。外部内核同样由 `Implementation` 的 ID 和版本选择，可保留内容、选区、C 版本和参数证据。现有有限图服务继续处理其已定义的端口及复合 C。

二维计算采用独立输出时格，按有理数半开区间选择源画面。代表实现读取 8-bit SDR 和 straight alpha RGBA，支持有序叠加、裁切、最近邻缩放、定位、直角旋转、透明度和淡入淡出。混合在线性光下进行，规范结果采用 sRGB straight alpha。HDR、未知颜色和动态编码尺寸超出此后端时返回明确限制。资源可来自 FFmpeg 或其他合规提供者。分离的音频混合可以与固化的 Visual 一起导出为 FFV1＋PCM Matroska。发布命令要求输出时格和实际音频时长匹配，以免隐式补齐、截断或改速。容器时戳按封装精度表示，权威时间仍从工程描述获取。

## 权威任务与 IPC

复用 [IPC 1 信封与权限](../1.0/api.md#ipc-1)。新操作由 `general_discover` 的版本 `1` 标识。Observer 只读描述，Reader 可取本地数据位置，Editor 才可开始、取消和固化任务。媒体任务以宿主作用域中的调用方请求 ID 表示。相同请求及参数复用同一结果身份。已完成请求更换参数返回冲突。权限、范围、内容、容量、期限、取消和运行错误由响应区分。

| 操作 | 参数与返回 |
| --- | --- |
| `general_import` | `request, spec`。选择提供者、资源、流和通道，可为缺少颜色标记的 SDR 请求明确解释 |
| `general_audio` | `request, plan`。输入精确选区、算法与参数、格式、精度和临时预算 |
| `general_use_audio` | `request, usage, rounding, clipping, budget`。Use 锁定 C 及输入版本 |
| `general_compose` | `request, plan`。输出画布、时格和顺序排列的视觉使用项 |
| `general_task`、`general_cancel` | `request`。状态包括 running、ready、failed、cancelled、committed、retained |
| `general_commit` | `request, expected`。就绪只表示候选字节存在。此调用才原子登记。之后调用 `save` 保存权威检查点 |
| `general_media`、`general_media_read` | `key`。格式、长度、版本、SHA-256 和来源，后者附 Reader 授权的数据位置 |
| `general_instance` | `id`。位置、选区、源版本和局部参数 |
| `general_action` | `expected, label, edits`。当前作用域支持更改已有实例位置、范围和参数的原子动作 |
| `general_undo`、`general_redo` | `expected, scope`。返回新 Revision 和实际动作 |

精确样本序号、帧数和预算字节用十进制字符串。有理数如 `["1001","30000"]`，使用既约形式和正分母。已有 1.0 操作继续使用其原字段约定。下面的请求体供编辑角色提交。

```json
{
  "op": "general_audio",
  "request": "reduce-level",
  "plan": {
    "inputs": [{"object": "<ObjectRef>", "start": "0", "end": "5760000"}],
    "operation": {"gain": {"factor": ["1", "2"]}},
    "output": {"sample": "s24_le", "rounding": "nearest_even", "clipping": "reject"}
  }
}
```

任务只冻结输入和计算参数。完成时若 Revision 已改变，旧条件下的登记失败且任务继续可取。调用方可用新的 Revision 明确登记独立成果。更新实例引用是后续权威编辑。取消就绪任务会释放待登记内容。重开不会重新调用提供者、计算或模型。后台预核验和执行可与控制查询交错。宿主一次允许四个活动任务，每项默认临时上限 2 GiB，计算块工作区默认 16 MiB。FFmpeg 子进程和外部宿主安装后端有各自的内存和调度条件。

`tom general-export-wav PROJECT OUTPUTS REQUEST_JSON` 与 `tom general-export-mkv PROJECT OUTPUTS REQUEST_JSON` 是独立离线文件出口。要求明确文件名和输出预算，失败清理临时内容，现有目标不会被覆盖。源内容和输出之间保持各自摘要。示例中的 `mkv.json` 提供完整用法。

## 组织、恢复和版本边界

Placement 的引用、源范围、位置和局部配置互相独立。其中的计算配置版本可选。位置和选区沿用 Domain 的类型。移动保留局部配置。单改局部参数保留用于同步绑定的坐标 generation。作用域补偿沿用单一权威历史，以一项新事务记录，需要目标状态和已知依赖仍匹配。共享目标、同步绑定被后续动作改变、目标已删除或冲突时返回明确拒绝。新动作使该作用域旧的重做分支失效。已有全局 Undo/Redo 保持可用。当前作用域策略适用于可验证的 Placement 更改。更普遍的跨对象补偿需设计相应依赖语义。

工程继续使用单写者租约。预登记任务在崩溃后从私有暂存目录清理。项目存储已登记规范资源及其引用。原工程目录可重开。移动后按原有规则拒绝以新路径接管为写者。显式 `fork` 创建独立发行域和写入目录，保留已知 Object 版本与既有历史，并复制可用规范资源。未绑定资源继续可离线查询。

本开发版写入 `tom.project` 1.2，读取正式 1.1 快照。Rust 增加 `ObjectVersion::Media`、`Port::NativeAudio` 和实例配置等公开形态，使用穷举匹配的调用方需要适配。旧 Native/S16 有限媒体入口保留原契约。现行 `.tom` 与 `.tomc` 编码保持版本 1，无法表达新的原生媒体解释或原生端口时返回拒绝。当前示例使用工程内长期保存和单独输出。跨应用独立 Text 交换继续使用原公开协议。
