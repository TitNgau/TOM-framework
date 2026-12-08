# TOM Text Exchange 1.0

2026-12-08 · TOM Framework 1.0.0

`.tom` 保存 Text，以及 Text 与 Audio、Visual 或其他 Text 之间的映射、关联、属性和来源证据。Audio、Visual 继续使用其原生文件。离线读写只处理声明。TOM SDK 将获授权且核验过的资源登记到本地权威模型。工程快照另用 `tom.project`。

## 文件与数值

- 格式为 UTF-8 JSON Lines。每行一个从 `{` 开始的 JSON 对象，每行含结尾 LF。禁止 BOM、重复 JSON 键、无效 Unicode、裸 JSON 数字及末行之后的字节。JSON 递归深度以根对象为第 1 层，最大 32。
- 首行为 Header，末行为 Footer。正文记录数含 chunk，Header 和 Footer 单独计算。Footer 的 SHA-256 覆盖 Header 和正文的原始字节，包括其各自的 LF。摘要核验字节完整性。发布者身份、授权及观察来源由宿主另行决定。
- Header 固定格式名 `tom.text-exchange`、`major:"1"`、`minor:"0"`。当前必需能力列表为 `requires:[]`。读取器拒绝未知版本、未知必需能力、未知顶层字段及未知记录类型。可选扩展通过专用记录表达。
- 无符号整数用最短十进制字符串，最大为字段允许的 u32 或 u64。规范有理数如 `["-3","25"]`，有符号 i64 分子及正 i64 分母，既约，零仅为 `["0","1"]`。值中的确切小数采用单键对象 `{"decimal":"9007199254740993.125"}`，整数部分禁止多余前导零，小数部分必须有位且禁止尾零。普通 JSON 字符串保持原 Unicode 序列。
- 局部 ID、类型和角色由 1–96 个 ASCII 字母、数字、点、连字符或下划线组成，首位为字母或数字。公开 ObjectRef 为 `<issuer>:<object>@<version>`。两个十六进制部分各 32 个小写字符且非零，版本是从 1 起的整数。项目只为自己的发行域创建新版本。外部发行者提供的确切版本可以稀疏登记。TOM 把导入的事实标识建立在包摘要和局部 ID 上。同名局部 ID 在不同包内保持独立。

```json
{"kind":"header","format":"tom.text-exchange","major":"1","minor":"0","document":"example","requires":[]}
```

## 正文记录

每条记录含 `kind`。除 text-chunk 以 `text` 和 `index` 关联外，每个正文 `id` 在本包唯一。每个公开 ObjectRef 在同一文档声明一次。所有公开链接在同一文档中闭包，允许前向引用。明确选取局部 ID 时，递归补齐其引用和 Text chunks。

| kind | 字段及验证 |
| --- | --- |
| `text` | `id, ref, encoding, scalars, bytes, sha256, chunks`，可选 `origin`。编码固定为 `utf-8`。逐字节及逐 scalar 计数，SHA-256 覆盖拼接后的 UTF-8。空值使用零 chunk 和空内容摘要。来源可为 `"Unspecified"`、`{"Human":{"author":"..."}}`、`{"External":{"capability":"...","receipt":"..."}}`。缺省表示未声明。 |
| `text-chunk` | `text, index, value`。紧随其 Text，序号从 `"0"` 连续递增。每 chunk 解码后的 UTF-8 为 1 字节至 32 KiB，不能拆开一个 scalar。 |
| `media` | `id, ref, shape, identity`。媒体声明不授权访问本地文件或外部地址。 |
| `mapping` | `id, source, target, precision, evidence`，可选 `law, boundaries`。两个范围必须指向包中的 Text 或媒体。 |
| `property` | `id, owner, type, value, evidence`。owner 引用 Text、media 或 mapping。type 为应用定义的类型 ID，value 为被动 JSON 值。 |
| `relation` | `id, type, endpoints, evidence`。type 为 `association` 或 `provenance`。endpoints 有 1–64 个 `{"object":"t","role":"caption"}` 端点，指向 Text 或媒体。provenance 需要至少一个 `in.` 和一个 `out.` 角色。相同方向的端点保持原有顺序。关联可以双向互指。 |
| `evidence` | `id, actor, method`，可选 `detail`。字段值合计最多 4096 UTF-8 字节。绑定或精度依据可引用人工标注、模型回执或不可变工件摘要。 |
| `extension` | `id, type, links, payload`。自定义类型最多 64 个 links 且均须闭包。payload 为被动 JSON 值，包含局部 ID 时由解释该类型的客户端维护。通用读取器不改写其字符串、公共引用和数值。 |

Footer 为 `{"kind":"footer","rows":"…","sha256":"…"}`。未知扩展、原始数值和引用在完整转存、闭包选择和权威登记后再导出时逐行保真。Rust/Python 构造写入器采用确定的字段顺序，校验闭包后才发布文件。已存在的文档可以逐字节往返。不同写入器可能给出不同词法和包摘要，ObjectRef 保持公开身份。

### 媒体身份与坐标

`identity` 含 `container_sha256, decoded_sha256, stream, channel, format`。stream 是实际容器流序号，channel 是 Audio 流的单声道成员索引，Visual 的 channel 为 null 或省略。容器摘要基于文件原字节。Audio 解码摘要基于所选成员依原生采样率输出的无头 S16LE。Visual 解码摘要基于所选成员的按帧、逐行 RGB24 字节。

- `shape:"audio"` 对应 `{"layout":"s16le-mono","rate":"48000","samples":"48000"}`。正整数 rate 为 u32，samples 为 u64。
- `shape:"visual"` 对应 `{"layout":"rgb24","width":"64","height":"48","frames":"50","grid_sha256":"…","duration":["2","1"]}`。时间网格摘要覆盖边界列表的紧凑 UTF-8 JSON 数字表示，无空白或 LF，例如 `[[0,1],[1,25]]`。该内部摘要算法采用精确 i64 数字词法。动态 Visual 的边界包含末帧结束，duration 为最后边界。静态 Visual 的网格为 `[]`，frames 为 `"0"`，duration 为 null 或省略，其内容坐标为像素。
- 范围采用 `{"object":"m","unit":"sample","span":["0","480"]}`。单位 `scalar` 为指定 Text 版本的 Unicode scalar 序号，`sample` 为 Audio 采样序号，`frame` 为动态 Visual 帧序号，`time` 为动态 Visual 有理数时间。`pixel` 用 `rect:[x,y,width,height]`，各项为 u32 的十进制字符串。各坐标维度取半开区间，禁止空范围、越界和跨类型解释。
- precision 为 `segment`、`word`、`grapheme`、`orthographic`、`token` 或 `exact`。scalar 只表示定位单位。字节、组合字符、ASR token、词和段需要相应的边界证据。method 为 `asr-segment` 时，只接受 segment 及完整范围对应。
- `law:"whole"` 或省略 law 时，仅整个声明范围可投影。`law:"boundaries"` 要求最多 4096 个严格递增的整型坐标对，首末同时等于两个端点的首末坐标，只能投影已登记边界。`law:"affine"` 要求两个整数轴和 `precision:"exact"`，指定端点对应整数网格时才计算投影。映射须有 evidence 引用。语义关联使用 relation。
- 反向查询保留原范围和方向。选区投影报告精度不足、映射间隙、矛盾重叠和相互独立的目标片段。不同粒度的映射层可独立查询。Text 后续版本使用各自的映射，历史映射与原版本保持绑定。

## 权威登记与接口

Rust 读取与构造使用 [tom-exchange](../../crates/tom-exchange/src/lib.rs)。[独立 Python 实现](../../tools/tom-exchange/tom_text_exchange.py) 仅使用标准库。公共 SDK 提供 `verify_text_exchange_binding`、`import_text_exchange` 和 `export_text_exchange`。证明受文档摘要、局部记录 ID、项目发行域、资源相对路径及 120 秒有效期约束。登记要求当前 Revision，并重新读取获授权路径，核对真实容器、所选成员、解码内容和解释条件。同一内容可以拥有多个公开身份。离线读取 Text 无须证明。

完整登记在一个 Revision 和一项历史中提交。重复登记等价内容保持幂等。Undo/Redo 转换已登记事实，源文档按摘要保留。导出已登记原包时，具有权威表示的原包记录必须仍有效。若引用缺失，操作失败。若只需要部分原包，显式选择有引用闭包的子集并重新核验。创建新包时使用明确选择的当前公开版本和来源。

| 边界 | 上限 |
| --- | --- |
| 单包，单行，正文 | 128 MiB，64 KiB 含 LF，300,000 条 |
| 公开引用 | 1,000,000 个，重复引用按出现次数计 |
| Text | 单个 8 MiB，全包 32 MiB，单 chunk 32 KiB |
| IPC | 单帧 4 MiB，单页 1,024 条和 512 KiB |
| 会话 | 已打开和待提交文档合计 256 MiB，最多 16 个打开句柄和 4 个上传 |
| 工程 | 快照 256 MiB，独立 Text 资源 256 MiB |

Unix socket 使用同机私有目录及不同角色令牌。IPC 1 使用 4 MiB LF 帧。文档和上传句柄按服务会话及角色隔离，120 秒无活动后失效。上传只接受严格偏移、至多 256 KiB 解码后的 hex 块，提交时核对文档摘要。文档页的 offset 对应当前句柄的正文序号。权威映射页的 cursor 固定 Revision、对象和选区。

| 用途 | 操作与参数 |
| --- | --- |
| 读取 | `text_exchange_open {file}`，`text_exchange_page {handle, from, limit, owner?, range?}`，`text_exchange_close {handle}` |
| 选择和绑定 | `text_exchange_select {handle, ids}`，`text_exchange_verify_binding {handle, record, file}`，`text_exchange_import {handle, proofs, expected}` |
| 导出 | `text_exchange_export {digest, file}`，输出在获授权目录内，禁止覆盖 |
| 分块 | `text_exchange_upload_begin {bytes}`，`text_exchange_upload_chunk {upload, offset, hex}`，`text_exchange_upload_finish {upload, digest}`，`text_exchange_upload_cancel {upload}` |
| Relation | `relation_get {id}`，`relation_sync_status {id}`，`relation_mappings {object, range?, cursor?, limit}`，`relation_project {object, range, precision}`，`relation_edit_mapped {object, range, precision, expected, binding, domain, prefix}` |
| 组织与复合 | `placement_timeline_at {domain, time}`，`composite_ungroup_plan {placement, prefix}`，`composite_render {object, expected, file, end, rate, fps, width, height}` |

IPC 参数中的坐标采用 Rust 公共类型的 JSON 形态。独立文件采用本文记录字段。[公共 IPC 最小示例](../../examples/ocpr-quickstart/run.py) 展示含真实媒体的完整调用。权威写入、绑定和输出需要 editor 权限。已登记事实可在 Query 权限查询。

在 [快速入门](quickstart.md) 生成 transcript.tom 之后，可以分别运行 Rust 和独立 Python 读取器核对内容及声明。两套写入工具各自生成和核验 Footer；正文和 Header 的详细字段见上文。

```sh
target/release/tom-exchange validate "$OUT/original/transcript.tom"
target/release/tom-exchange text "$OUT/original/transcript.tom" text
python3 tools/tom-exchange/tom_text_exchange.py text "$OUT/original/transcript.tom" text
```
