# TOM Framework

### Theory of Media

[English](README.md)

**AI 原生、统一、可组合的多媒体开发框架。**

**Build media products, not media infrastructure.**

TOM Framework 为媒体应用提供内容、计算与编辑底座。Audio、Visual、Text 各自拥有不可变版本，可以通过公共接口映射、组合、查询与处理。使用者可以自行设计产品和工具。

TOM（Theory of Media）是媒体理论。OCPR 理论内核以 Object 和 Computation 为构成单元，以 Property 和 Relation 描述与连接。TOM Framework 是开放工程实现。TOM Text Exchange 使用 `.tom` 交换 Text 及媒体映射。独立计算定义和配置使用 `.tomc`。TOM Studio 是具有独立产品周期的官方参考应用。

**Define the rules, not the way to play.**

**TOM Framework v1.0.0** 确立第一代正式基础架构。首发验证平台为 Apple Silicon macOS。已验证的后端、设备和 ASR 范围见 [支持矩阵](docs/1.0/support.md)。

## 快速开始

准备 Rust 1.89.0 或更高版本、Python 3.11、FFmpeg 及 FFprobe。示例会生成所需输入。

```sh
cargo build --locked --release --workspace
OUT="$(mktemp -d)/ocpr"
python3 examples/ocpr-quickstart/run.py --tom target/release/tom \
  --tom-exchange target/release/tom-exchange --out "$OUT"
```

- [快速入门及示例产物](docs/1.0/quickstart.md)
- [正式基础理论](docs/1.0/foundation.md) · [技术架构](docs/1.0/architecture.md)
- [Rust SDK、CLI 与 IPC](docs/1.0/api.md)
- [TOM Text Exchange](docs/1.0/text-exchange.md) · [计算资源与扩展](docs/1.0/computation.md)
- [支持范围](docs/1.0/support.md) · [资源信任与授权](docs/1.0/trust.md)
- [1.0 发布说明](docs/1.0/release-notes.md) · [许可证](LICENSE) · [第三方 notices](docs/third-party.md)

Copyright 2026 ZTN。项目归属 TitNgau。
