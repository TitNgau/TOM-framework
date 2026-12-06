# TOM Framework

### Theory of Media

[English](README.md)

**AI 原生、统一、可组合的多媒体开发框架。**

**Build media products, not media infrastructure.**

专注于创造多媒体产品，而不是重复建设多媒体基础设施。

## Part 01 · Why TOM? · 你是否也遇到过这些问题？

### 明明有开源软件，却还是要从零开发。

你找到了一款功能相近的开源软件，本以为只需要增加几个新功能，却发现原有底层架构无法满足你的需求，最终不得不重新设计整个系统。

### 一个创新的想法，却被传统软件的架构限制。

你想通过文字、人物、故事或自然语言来编辑媒体，却不得不让自己的创意适应既有的时间线、轨道和片段体系。

### 明明处理的是同一份媒体，却需要开发多个独立的软件。

素材检索是一套系统，内容分析是一套系统，音视频编辑又是另一套系统。不同功能缺乏统一底层，同一份素材和分析成果也难以直接复用。

### AI 在不断进步，你的产品却不得不反复重构。

更强大的模型出现了，但它使用不同的运行环境、技术依赖和数据接口。你原本只想更换一个模型，却发现需要重写大量底层代码。

### 你想让 AI 参与整个创作过程，却只能为它开发一个个独立功能。

AI 已经能够理解内容、制定方案和作出决策，却往往被限制在传统软件预先设计好的功能入口中。每增加一个智能环节，就需要重新建设接口和工作流程。

**这就是我们创建 TOM 的原因。**

TOM 是一套 AI 原生、统一、开放、可组合的多媒体开发框架。

它不规定你的产品应该是什么样子，而是为不同的多媒体产品提供共同的基础。

## Part 02 · The Philosophy of TOM · 核心哲学

### Like a Physical World

**定义规律，而不是定义产品。**

物理世界没有规定一块木头必须被制作成桌子、椅子还是房屋。它只提供基本实体、属性、关系和客观规律，创造者决定最终创造什么。

TOM 同样从媒体的基本构成出发，建立共同的基础概念和运行规则，而不预设时间线、轨道、工程或任何特定的产品形态。

### AI-native by Design

**AI 不是附加功能，而是参与者。**

TOM 从底层为人类与 AI 的共同参与而设计。AI 可以通过公共接口参与素材理解、内容组织、创作决策、媒体编辑、计算与输出，而不只是执行几个预设的智能功能。

人类与 AI 负责理解和决策，框架负责准确执行。

AI-native, not AI-dependent.

为 AI 原生设计，但不依赖 AI 才能运行。

### Build Like LEGO

**自由组合，持续演进。**

AI 模型、媒体算法、插件、渲染引擎和其他媒体能力，通过开放契约独立接入、组合、升级和替换。

当更好的技术出现时，开发者可以通过兼容的适配器引入新能力，而不必重新建设整个产品。

让技术不断进化，而不必让产品不断重来。


**One foundation. Endless possibilities.**

一个基础框架，无限创作可能。

## Part 03 · 探索 TOM

| 从这里开始 | 你会看到什么 |
|---|---|
| [基础概念](docs/foundation.md) | Audio 与二维 Visual、独立 Prompt、Property、Relation 和可核验 Computation |
| [技术架构](docs/architecture.md) | Rust workspace、权威 Model、Editing、Query、Provider、Runtime 和 SDK 的职责边界 |
| [现有能力](docs/capabilities.md) | 0.5.1 已实现的能力、已验证条件和适配器入口 |
| [快速入门](docs/quick-start.md) | 从源码构建、生成夹具、基于内容执行编辑并核验实际输出 |
| [可运行示例](docs/examples.md) | 内容驱动编辑、跨应用复用及独立 Rust 媒体处理流程 |
| [SDK 与扩展](docs/sdk.md) | Rust 调用、本机 Python/IPC 和[第三方扩展](docs/extensions.md) |
| [开放媒体描述](docs/exchange.md) | 独立读写 .tom、JSON v1/v2 与单独的工程持久化格式 |
| [验收与 Benchmark](docs/validation.md) | 已测 Apple Silicon 环境、可复现负载及设备证据范围 |
| [路线图](docs/roadmap.md) | 框架优先事项、适配器与平台扩展，以及未来参考应用 |
| [参与贡献](CONTRIBUTING.md)与[Apache-2.0](LICENSE) | 贡献方式、项目许可与[第三方依赖](docs/third-party.md) |

在已安装 Rust、Python 3、FFmpeg 和 FFprobe 的 Apple Silicon macOS 上，从源码根目录执行。 [工具链要求](docs/quick-start.md)

```sh
cargo build --release --locked -p tom-cli
work=$(mktemp -d /tmp/tom-quick-start.XXXXXX)
python3 examples/content-driven-editing.py target/release/tom "$work/content"
```

示例使用合成音频和人工编写的段级范围映射，实际写出 Matroska 文件并核验重解码 PCM。另见[已独立验证的真实模型接入范围](docs/validation.md#other-historical-evidence)。

- [内容驱动剪辑](docs/examples.md#content-driven-editing)
- [一次分析，跨应用复用](docs/examples.md#analyze-once-reuse-across-applications)
- [可组合媒体计算流程](docs/examples.md#composable-media-pipeline)

版权所有 © 2026 ZTN。 [Apache License 2.0](LICENSE)
