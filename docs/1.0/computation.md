# TOM Framework · Computation 公共契约

`tom.computation` 1 · TOM Framework 1.0

TOM（Theory of Media）的 OCPR 内核以 Object 和 Computation 为构成单元，以 Property 和 Relation 为表达机制。TOM Framework 的 Computation 契约以公开端口、明确条件和可验证结果描述机械计算。外部 Intelligence 可通过公共接口交付内容和来源。

## 数据与生命周期

| 层次 | 权威字段与调用 |
| --- | --- |
| Definition | 发行身份、版本、输入输出端口、参数类型、单位和取值区间、状态历史、尾部及结果比较条件。实现由内置标识或宿主已授权工件的 SHA-256 锁定。复合 Definition 持有唯一的成员和 wire 表，使用 `Composed` 从锁定成员解析状态、历史及尾部。 |
| Configuration | 固定 Definition 版本，解析参数默认值、合法覆盖与资源要求。支持独立保存和发行。 |
| Use | 在 Model 中显式保存输入 Object 版本与范围、Configuration、输出选择及可选时间范围。SDK 可用同一个 Configuration 直接从临时输入运行。复合成员通过显式 wire 连接上游输出。 |
| Run | 从当前 Revision 冻结计划、绑定实物、解析资源及参数后建立隔离实例。Run 返回输入、输出、引用版本、后端、状态、采样/帧数量、耗时及摘要。原始结果在临时数据中存放，通过显式输出或固化操作交付。 |

发布 C 记录使用独立强类型 `ComputationRef`，其词法复用发行者、身份、版本三段。外部包按收录版本登记，普通 Edit 只为本发行域发行新版本。版本目录接受已授权的跨工程共享。活动记录、属性、非执行联系及固化事实统一使用 Model、Editing、Query、History 和 Revision。撤销后可重读旧版本证据，发出的版本号保持保留。从应用时间域改变 Use 时不改变计算依赖。

`AnnotationOwner::Computation` 可以为 Definition、Configuration 或 Use 附加无执行性的属性。计算参数以 Definition schema 和 Configuration 值为唯一可变来源。普通 `ComputationAssociation` 用于描述联系。 `ResultOrigin` 由受信任的实际运行通道登记，固定 Definition、Configuration、Use（若有）、成果端口、Run、回执摘要与源 Object 版本。

### 端口与参数

- `UnicodeScalars` 用 UTF-8 传输。Text 的内容范围按固定版本的 Unicode scalar 使用半开坐标。
- `AudioMonoF32 { rate }` 为显式采样率、单声道、有限 F32 采样。首批 Object 输入从核验后的 S16LE 成员做精确归一化。
- `LinearRgba25 { width, height }` 为相同尺寸的 25 帧线性预乘 RGBA8。边界固定为 `i/25`，含最后的排他终点。在 FFV1 Matroska 中额外保存 `TOM_COLOR=linear` 和 `TOM_ALPHA=premultiplied` 流标记，读取时核对时格、类型、标记与实际像素。普通 RGB 视频需要明确转换。
- 参数使用 `Integer`、`Flag` 或规范 `Rational`。给定默认值和包含端点的范围。复合参数暴露只允许身份明确且单位相容的直接传递，多个目标可以共享同一参数。重复覆盖和取值域越界被拒绝。
- 结果比较支持确切摘要、绝对 Audio 百万分率和绝对 S16LE 样本差。具体语义由选择的 Definition 与实际适配器共同约束。
- 保存的 Use 可以给 Audio 设置精确时间范围。长度与输入样本时长吻合，Runtime 输出原点由区间起点确定。算法尾部以约定的实际采样和回执表示。

## 计算资源包

首期采用单个有界 UTF-8 JSON manifest，示例扩展名为 `.tomc`。顶层字段是 `format:"tom.computation"`、`version:1`、`definitions` 和 `configurations`。本文格式与 TOM Text Exchange 各自演进。包体最大 8 MiB，拒绝重复键、类型错误、未知字段、缺失的依赖及不相容版本。依赖 Definition 先于引用它的复合 Definition。Configuration 声明精确版本和参数。字段可直接参照 [快速入门生成的资源包](quickstart.md) 及 [Rust 公共类型](../../crates/tom-core/src/computation.rs)。

`Body::Composite` 的成员包含局部 ID、子定义引用、参数模板及命名输入。 `Wire::Input` 引用复合公开输入，`Wire::Output { node, port }` 引用已指定节点和端口。公开输出使用相同的 wire 形态。编译遍历在同阶使用稳定局部 ID 顺序，核对端口格式、全部所需输入、版本、递归和复合资源。展开深度至多 32，节点至多 1,024，边至多 4,096。递归预算包含复合实例。非执行性语义联系在该流程中无调度作用。

资源需求只有局部 ID、SHA-256 和大小上限。文件路径、设备许可、令牌和运行状态由宿主提供。读取与计划分析无需安装实现。实际运行要求独立的活跃授权，安全读取获授权目录的显式资源并核验摘要。外部已登记有限 S16LE 工件通过公共实现注册机制接入，自身 Comparison 条件还要和计划相符。

## 执行与发布

内置当前能力包括 Gain、带明确样本历史和尾部的 Delay、固定测试脉冲、采样对齐 Mix、必需分流、固定纯色、25 帧有限转场、Text scalar 截取及拼接。连续单源 Gain／Delay 方案编译为现有 Source → 阶段数组 → Sink。分流和对齐汇合复用 RequiredBranches、AlignedAudio。首期有限分支按拓扑求值并保留有界结果。输入、计划中结果与资源分别有预算，素材由宿主验证后转入计划；计算热路径独立于 Model。取消、超时或格式校验失败时拒绝发布结果。

有限转场在每帧用 `i/24` 权重，中点向偶数舍入。输出编码采用 FFV1，独立工具可以将其解码后逐字节比较。显式固化将成果及来源放入一个权威事务。Text 使用工程 Text 存储；Audio 只在可以精确落到现行 S16LE Object 端口时固化；Visual 使用有解释标记的 FFV1 资源，并在权威登记前重新解码。媒体目标需同时处于本次宿主授权的输出及资源目录。用 `computation_output` 输出临时 F32 WAV，保留超出 S16LE 的计算结果精度。

## 调用示例

[快速入门](quickstart.md) 生成可独立读写的包，并在两个工程实际运行。

| SDK／本机 IPC 操作 | 主要参数 |
| --- | --- |
| `computation_import`、`computation_export` | 导入 `file, expected`，导出 `configuration, file`。 |
| `computation_get`、`computation_plan` | 查询 `key`，编译 `configuration, expected`。 |
| `computation_builtin`、`computation_measure_plan` | 构造 `native, key, format`，诊断 `configuration, expected, samples`。 |
| `computation_start` | `expected` 加 `configuration` 或已保存的 `usage`。`request` 提供 `inputs, grants, options`。 |
| `computation_status`、`computation_cancel`、`computation_release` | `run`。关闭句柄时回收运行实例和缓冲。 |
| `computation_output`、`computation_verify_output` | `run, port` 加显式输出 `file` 或对比 `reference`。 |
| `computation_commit_output` | `run, port, expected`，可选结果 `key`，媒体带 `file`。 |
| `intelligence_record_analysis` | 已有外部 Intelligence 适配器的 `analysis` 请求、当前 `expected` 及可选新 `text_key`。实际成果作为 Text 和来源、段级映射入库。 |

独立库通过 `tom_sdk::computation` 提供 `Package`、`Request`、`Prepared` 和 `Implementations`。公共 CLI 与 SDK 共享契约。 [公共 API](api.md)。
