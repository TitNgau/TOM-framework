# general.1 审阅后的定向修复

本地版本 `1.0.0-general.2` 从 `a79367f1a7b5aab839bae77769c167b86604ec42` 开发。修复范围为原生有限媒体的资源预算和连续作用域撤销。原 [general.1 契约与验收](closure-report.md)作为基线记录保留。

## 宿主媒体政策

Rust 宿主通过 `Session::open_with_media_policy` 传入 `tom_sdk::general::MediaPolicy`。`Session::open` 继续使用默认政策。CLI 的 `sdk-serve`、`general-export-mkv` 和 `general-export-wav` 读取启动环境里的 `TOM_MEDIA_POLICY_FILE`。该文件为至多 16 KiB 的 JSON，量值采用无前导零的十进制字符串。省略的字段采用默认值。IPC 客户端通过 `general_discover.media_policy` 读取有效政策，并为任务请求合适的 `Budget`。政策在 Session 启动时确定。

| 维度 | 限额和计费点 | 默认值 |
| --- | --- | --- |
| 工作缓冲 | `max_task_working_bytes` 约束请求的 `working_bytes`。内置 Audio 与合成执行器依其块和帧缓冲进行验证。提供者的复制、探测、解码沿用各自的有界实现；进程 RSS、系统文件缓存、外部编解码器和受信实现的开销需要单独测量 | 宿主最多 64 MiB，默认任务请求 16 MiB |
| 单任务临时磁盘 | `max_task_temporary_bytes` 约束任务的 `temporary_bytes`。导入计源副本与规范写入的同时占用，合成计整个规范输出，原生复合图计中间文件和最终副本。reference 路径继续物化整段规范文件 | 宿主与默认任务请求均为 2 GiB |
| 会话临时磁盘 | `max_session_temporary_bytes` 为同一 Session 内 Running 和 Ready 任务预留其全部声明额度。任务失败、取消或成功发布后释放。原生 .tom 验证或导入批次使用单任务上限与会话剩余量中的较小值，按顺序扣除已暂存的规范文件 | 8 GiB，沿用最多四个在途任务 |
| 工程规范资源 | `max_project_canonical_bytes` 约束原生媒体发布后的工程总逻辑字节。按规范文件摘要去重，目录中留存的摘要文件继续计费。计算放行发生在当前写者提交前。Ready 的任务被拒绝发布时仍可取消并释放其暂存 | `18446744073709551615` 表示未设置工程额度 |
| 导出文件 | `max_export_bytes` 约束单个 WAV 或 MKV 的请求 `max_bytes`。参考导出器边写边限额，成功后发布完整文件。格式自身的容量限制仍按各自契约 | 2 GiB |

政策额度以逻辑字节计。磁盘分配、文件系统保留空间和其他进程占用由宿主提供。不同会话的配额分别配置。项目元数据、外部源文件及旧媒体路径使用各自的空间规则。对当前完整文件后端，1280 × 720 的 RGBA8 每帧为 3,686,400 字节，900 帧为 3,317,760,000 字节。两小时 48 kHz 单声道 IEEE F32 的本次输入为 1,382,400,044 字节，规范内容为 1,382,400,000 字节。

验收使用以下政策文件。两个大媒体样本分别在各自工程内运行；大任务仍需明确请求 4 GiB 暂存。

```json
{
  "max_task_working_bytes": "33554432",
  "max_task_temporary_bytes": "4294967296",
  "max_session_temporary_bytes": "6442450944",
  "max_project_canonical_bytes": "8589934592",
  "max_export_bytes": "536870912"
}
```

## 连续作用域历史

作用域历史保留原 Apply、Undo、Redo 记录和完整快照。检查晚于目标动作的记录时，按作用域与动作身份归组，核对可彼此抵消的事件类型和前后像。两个事件都在目标之后且互为反向效果时，它们不再被视为当前冲突来源。目标之后仍有效的写入、未成对的事件和无作用域写入继续执行原保守检查。补偿发布仍校验目标后像、活跃依赖和整个权威状态。镜像在保存重开后保留同样语义。

## 支持范围

- 原生 Audio 图覆盖内置 Copy、Gain、Delay、OnePole、Mix，通过拓扑顺序执行，支持有限离线和单个固化输出。原生 .tom 媒体交换覆盖能按声明解释从源文件重建的媒体。
- 公开 Canvas 路径的单边上限为 1920，最大帧数为 18,000，最高 120 fps，规范输出为 SDR RGBA8。内置后端能力为直角旋转和最近邻。已安装后端在公开画布契约内声明可执行的其他变换。
- 二维合成保存固化 Visual、输入引用、请求摘要、帧率与层数。完整版本化 C 配置是后续落点，包括画布、时间、裁切、变换、不透明度、采样选择和后端标识，以及 Use 对实际输入版本的显式绑定。当前固定结果可复用，配置摘要无法构造原始合成计划。
- `MediaPolicy`、`Session::open_with_media_policy`、SDK `Error::ResourceBudget` 和只读发现字段属于本地 API 增量。Rust SDK 错误枚举的穷尽匹配需处理新变体。IPC 信封仍为 1，工程仍写入 1.3 并读取 1.1 和 1.2，`.tom` 1.1 与 `.tomc` 2 沿用原契约。

## 复现与判定

需要 Rust 1.89、FFmpeg、Python 3.11、Node.js 24 和约 16 GiB 可用空间。选用较短的 Unix socket 输出路径。基线二进制从 `a79367f` 的源码单独构建。审阅附件中的 Rust 测试可原样放入基线副本的 `crates/tom-core/tests/scoped_dependent_creation.rs` 后执行，保留实际失败结果。

```bash
cargo test --locked -p tom-core --test scoped_dependent_creation -- --nocapture
cargo build --locked --release --workspace
python3 examples/general-media/targeted_review.py baseline /tmp/tom-g1-baseline --tom /path/to/a79367f/target/release/tom
python3 examples/general-media/targeted_review.py fixed /tmp/tom-g1-fixed --tom "$PWD/target/release/tom"
bash tools/check-1.0.sh
bash tools/check-native-closure.sh /tmp/tom-g1-regression
```

验收核对 900 帧的精确时格和独立重解码摘要，逐样本比较两小时 F32 的输入和 Gain×1/2 输出。分别记录额度不足、任务完成、取消、暂存清理、实际物理分配与重开。参考样本的宿主 RSS 上限为 256 MiB，采样的宿主与子进程 RSS 合计上限为 512 MiB，阶段计时上限 240 秒。取消在已写入暂存后发起，记录响应与清理。历史验证包括完整的连续撤销重做、存盘重开及仍然生效的共享依赖对照。
