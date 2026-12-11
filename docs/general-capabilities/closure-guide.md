# 新能力贯通与工程收口复现

本地开发版本 `1.0.0-general.1` 以第一阶段提交 `65c4328` 为基础。公共接口及文件版本见[契约](contract.md)。第一阶段示例仍见[通用媒体开发指南](guide.md)。

## 构建与验收

需要 Rust 1.89 或更新版本、FFmpeg、FFprobe、Python 3.11 和 Node.js 24。选用 Unix socket 路径长度范围内的短目录，准备约 5 GiB 临时空间。可选环境变量 `TOM_REFERENCE_BIN` 指向已发布 1.0 二进制，`TOM_STAGE_ONE_BIN` 和 `TOM_STAGE_ONE_EXAMPLE` 指向冻结的 `general.0` 的 `tom` 与 `examples/general_media`，用于真实 1.1 和 1.2 工程读取验证。

```bash
bash tools/check-native-closure.sh /tmp/tom-native-closure
bash tools/check-1.0.sh
cargo check --locked --workspace --all-targets --features coreaudio
```

[贯通验证客户端](../../examples/general-media/closure.py) 使用公开 Unix IPC。它生成在另一发行域绑定的原生工程、.tom 样本、计算 .tomc 包及 720p 导出。两小时 WAV 由[固定样本生成器](../../examples/general-media/extended.py)生成，输入摘要和全量逐样本断言记录在 `long-evidence.json`。

## Text 与原生媒体

编辑端用现有权威 Edit 登记 Text 和 `Fact::ContentMap`。发起 `text_exchange_create` 时指定 `document`、`maps`、`texts` 和授权输出名 `file`。SDK 对所选映射打包其端点、证据及必要 Text。独立 Text 文件使用 .tom 1.0。含原生声明的文件使用 .tom 1.1。

接收端先调用 `text_exchange_open`，可离线分页并用 Rust 或 [Python 交换工具](../../tools/tom-exchange/tom_text_exchange.py)独立提取 Text。每个原生媒体 ID 以资源目录中的文件获取 `text_exchange_verify_binding` 证明。缺少 SDR 标记且原始登记采用显式 SDR 解读时传入 `assume_sdr:true`。随后用观察过的 Revision 和所有证明调用 `text_exchange_import`，成功后显式保存。原生声明仅在比较容器和解码摘要、时格、色彩和解释条件后变为可信绑定。资源缺失与已登记关系的离线价值分开判断。

## 原生复合计算

登记公开 C Definition、Configuration、Use，配置处保留明确参数类型，Use 处选择输入版本、样本选区和输出。通过 `general_use_audio` 启动已登记原生图，使用 `general_task` 等待就绪，之后用 `general_commit` 固化。接续 `save` 持久化。

`computation_export` 导出指定 Configuration 与全部依赖 Definition。接收端通过 `computation_import` 登记包，并以自己的媒体 ObjectRef 新建 Use。验证样例含嵌套的 Delay→Gain 串行段及两个 Gain 分支汇合到 Mix，两个工程用不同块长执行。分支延迟或尾部不对齐会拒绝。该路径按依赖顺序执行分支，支持有限离线运行。

## 作用域事务

用 `general_action` 提交一组按顺序验证的 Edit。支持在同一动作中引入 Text 或 C Configuration 版本、改用实例、替换已发出的作者映射和 Relation。名称和后端历史由 Revision 锁定。IPC 的 `label` 持有 `scope` 和 `action`，恢复仅由 `general_undo` 或 `general_redo` 发起。回读 `general_instance` 所给精确坐标可直接作为 `CreatePlacement` 或 `ChangePlacement` 的位置和范围输入。

同一实例被后续作用域删除时，撤销其旧变更会返回 `history_conflict`。以删除动作自己的作用域撤销可恢复该位置、版本、配置和范围。对当前有效的依赖关系变化也会执行冲突检查。历史中被暂时撤下的版本仍由权威版本目录保留。

## 视觉与范围读取

合成保留原 `LayerTransform.rotation` 字段。可使用 `angle:["1","2"]` 表达半度并令 `rotation` 为零。采样方式可选择 `nearest`、`bilinear`、`bicubic`、`area`。这些字段描述请求，由具体后端声明可执行的组合。`general_discover` 的 `visual_backends` 报告实现身份、版本、旋转和采样范围。可选 `general_compose.backend` 使用 `id, version` 选择宿主安装的后端。内置后端支持直角旋转和最近邻。独立小样例使用另一个后端计算线性光下的双线性取样。

Rust `Session::open_media_lease` 返回一个核验过的开放文件。后续 `read_range` 只读取选定样本或帧，并检查文件状态。第一次开启租约仍需扫描完整资源。原先的 `open_media_range` 保留一次性核验行为。可运行的[原生范围读取和渲染器示例](../../crates/tom-sdk/examples/native_closure.rs)同时测量重复全量核验及复用租约。
