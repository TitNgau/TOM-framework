# TOM Framework 1.0 公共接口

Rust 提供直接库接口，本机服务公开有界的 JSON 请求。示例由 [快速入门](quickstart.md) 实际执行。

## Rust API

| 用途 | 入口 |
| --- | --- |
| 身份、时间、量化范围 | `tom_core::{ObjectRef, ObjectVersion, ComputationRef, Time, Span}` 和公开坐标类型 |
| 权威编辑、查询和事务 | `tom_local::Project` 的 `create`、`open`、`query`、`commit`、`undo`、`redo`、`save`、`fork` |
| SDK 及资源 | `tom_sdk::{Session, Access, Cancel, BindingProof}`。媒体登记走 `Session::register_media`，核验通过后提交 |
| 公共 Session | `Session::call(access, &request)` 使用下文同一请求对象。需要调用方取消时使用 `call_with_cancel` |
| 交换 | `tom_exchange::Document::open`、`text`、`page`、`select`、`write_to`。Session 提供 `verify_text_exchange_binding`、`import_text_exchange`、`export_text_exchange` |
| 计算 | `tom_sdk::computation` 提供 `Package`、`Request`、`Prepared`、`Implementations`。Session 提供 `import_computation_package`、`computation_package` |
| IPC 和可选设备 | `tom_sdk::transport::{serve,call}` 在 Unix 可用。Apple Silicon macOS 的 `coreaudio` 功能提供设备服务，可读取条件化的 `reference_device_qualifications` |

## CLI

调用 `tom --help` 查看正式命令及参数。常用入口包括 `init`、`status`、`new-ref`、`text`、`text-slice`、`media`、`media-samples`、`media-frame`、`object`、`property`、`placement`、`placements`、`apply`、`undo`、`redo`、`fork`。离线计算命令包含 `computation-read`、`computation-pack`、`computation-builtin` 和 `computation-run`。备用独立工具 `tom-exchange` 支持 `validate`、`text`、`page`、`select`、`roundtrip`、`write`。

`tom sdk-serve SOCKET DIR RESOURCES OUTPUTS EXTENSIONS` 启动本机服务。给出三个独立令牌环境变量 `TOM_SDK_OBSERVER`、`TOM_SDK_READER`、`TOM_SDK_EDITOR`，每个至少 16 字符。客户端可调用 `tom sdk-call SOCKET` 并从标准输入提供请求对象，访问令牌使用 `TOM_SDK_TOKEN`。独立 Python 调用器也使用同一请求对象。完整用法见 [示例](../../examples/ocpr-quickstart/run.py)。

## IPC 1

每个 Unix socket 连接使用一个以 LF 结尾的 UTF-8 JSON 请求及响应，每帧含换行最多 4 MiB。请求信封为 `{"protocol":"1","token":"…","request":{"op":"revision"}}`。成功响应包含 `ok:true,result`。失败响应包含 `ok:false,code,error`。Observer 查询，Reader 包含查询和授权读取，Editor 包含前两者及写入、宿主管理和显式执行。角色仍受路径与资源 grant 约束。

| 领域 | 公开操作 |
| --- | --- |
| 权威 | `revision`、`query`、`edit`、`undo`、`redo`、`save`。edit 提供 `expected` 和 `edits`，Undo/Redo 提供 `expected` |
| 查询与组织 | `query` 的 `object`、`text`、`texts`、`property`、`owned_property`、`placement`、`placements` 等种类。object 用 `key`，placement 用 `id`，placements 用 `domain` 及可选 `limit,cursor`，按当前 Revision 控制游标 |
| 媒体 | `inspect`、`attach`、`rebind`、`samples`、`render`、`visual_frames`。登记核对实物与成员，输出路径须获授权 |
| 关系与复合 | `relation_get`、`relation_mappings`、`relation_project`、`relation_edit_mapped`、`relation_sync_status`、`placement_timeline_at`、`composite_ungroup_plan`、`composite_render`。参数与坐标见 [交换](text-exchange.md) |
| 公共扩展 | `discover`、`register`、`read_extension`、`run`、`compute`、`verify_computation`。register 使用授予的可执行程序 `program` |
| Intelligence | `intelligence`、`assess_analysis`、`analysis_usage`、`intelligence_record_analysis`。最后一个入口显式运行和登记外部分析，接受 `analysis,expected` 和可选 `text_key` |
| Exchange | `text_exchange_open/page/close/select/verify_binding/import/export` 与 `text_exchange_upload_begin/chunk/finish/cancel`。表中斜线是同前缀的独立操作缩写。完整名字及参数见 [交换](text-exchange.md) |
| Computation | `computation_builtin/get/import/export/plan/measure_plan/start/status/cancel/output/verify_output/commit_output/release`。完整名称与参数见 [计算资源](computation.md) |
| 设备（可选） | `device_discover`、`device_negotiate`、`device_start`、`device_status`、`device_stop`、`device_cancel`、`device_release`。设备启动要求独立的输出 grant，资格由配置决定 |

错误代码包括 `denied`、`conflict`、`identity`、`range`、`format`、`limit`、`timeout`、`cancelled`、`contract_mismatch`、`publish_uncertain`、`invalid` 和 `failed`。诊断文本用于排查。检测到 `publish_uncertain` 后查询已保存状态再决定重试。句柄作用域限于服务会话，关闭后释放。文件格式版本与 IPC 版本独立演进。

1.0 公共契约以本目录以及 Rust 公开类型与调用入口为准。正式发布后，破坏性 API 或 IPC 变更须通过明确协议演进及框架主版本安排。开发阶段操作名与早期持久化和交换格式由对应历史版本保留。
