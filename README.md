# TOM Framework

### Theory of Media

[简体中文](README.zh-CN.md)

**An AI-native, unified and composable framework for building multimedia applications.**

**Build media products, not media infrastructure.**

## Part 01 · Why TOM?

### The open-source head start becomes a rewrite

You find an open-source application that almost fits. A few features should get you there, until you discover that they need a different underlying architecture and you have to redesign the whole system.

### Your idea has to fit someone else’s timeline

You want to edit media through text, characters, stories, or natural language. Your idea ends up having to fit a system already organized around timelines, tracks, and clips.

### One piece of media, three separate systems to build

You build one system for search, another for content analysis, and another for audio and video editing. Without a shared foundation, media, metadata, and analysis results get stranded inside each system and are difficult to reuse.

### A better AI model turns into another rebuild

A stronger model arrives with a different environment, dependencies, and data contracts. You set out to replace one model and end up rewriting a large part of your infrastructure.

### Every new role for AI takes a custom integration

AI can understand content, make plans, and help decide how a piece should come together. When it is limited to prebuilt features, every new step requires its own interface and workflow.

**This is why we built TOM.**

TOM is an AI-native, unified, open, and composable framework. It gives different media products a shared foundation and leaves the shape of the product to its creators.

## Part 02 · The Philosophy of TOM

### Like a Physical World

**Define the rules, not the product.**

The physical world gives us entities, properties, relationships, and objective laws. A piece of wood can become a table, a chair, or a house. The maker decides.

TOM starts from the basic elements of media and sets common rules for how they work. Timelines, tracks, projects, and other ways of organizing the work are choices for the product.

### AI-native by Design

**AI is not an add-on. AI is a participant.**

TOM is designed for humans and AI to use the same public interfaces. AI can take part in understanding media, organizing content, making creative decisions, editing, computation, and output. Humans and AI bring understanding and intent. The framework executes their decisions precisely.

**AI-native, not AI-dependent.**

### Build Like LEGO

**Let technology evolve without rebuilding your product.**

Models, media algorithms, plug-ins, renderers, and other capabilities connect through open contracts. Developers can combine, upgrade, and replace them through compatible adapters as better technology becomes available.

**One foundation. Endless possibilities.**

## Part 03 · Explore TOM

| Start here | What you will find |
|---|---|
| [Core concepts](docs/foundation.md) | Audio and two-dimensional Visual, independent Prompt, Property, Relation, and verifiable Computation |
| [Architecture](docs/architecture.md) | The Rust workspace, authoritative Model, Editing, Query, Provider, Runtime, and SDK boundaries |
| [Current capabilities](docs/capabilities.md) | What 0.5.1 implements, the conditions tested, and supported adapter paths |
| [Quick start](docs/quick-start.md) | Build from source, generate a fixture, edit by content, and verify a real output |
| [Runnable examples](docs/examples.md) | Content-driven editing, cross-application reuse, and a standalone Rust media pipeline |
| [SDK and extensions](docs/sdk.md) | Rust calls, local Python/IPC, and [extensions](docs/extensions.md) |
| [Open media descriptions](docs/exchange.md) | Independent .tom read/write, JSON v1/v2, and separate project persistence |
| [Validation and benchmarks](docs/validation.md) | Tested Apple Silicon environment, reproducible loads, and device evidence scope |
| [Roadmap](docs/roadmap.md) | Framework priorities, additional adapters and platforms, and a future reference application |
| [Contributing](CONTRIBUTING.md) and [Apache-2.0](LICENSE) | Contribution guidance, project licensing, and [third-party dependencies](docs/third-party.md). |

Build from the source root on Apple Silicon macOS with Rust, Python 3, FFmpeg, and FFprobe installed. See [toolchain requirements](docs/quick-start.md).

```sh
cargo build --release --locked -p tom-cli
work=$(mktemp -d /tmp/tom-quick-start.XXXXXX)
python3 examples/content-driven-editing.py target/release/tom "$work/content"
```

The example uses synthetic audio and a manually authored segment map. It writes a real Matroska file and verifies the decoded PCM. Historical [model-backed validation](docs/validation.md#other-historical-evidence) covers separately installed analysis adapters.

- [Content-driven Editing](docs/examples.md#content-driven-editing)
- [Analyze Once, Reuse Across Applications](docs/examples.md#analyze-once-reuse-across-applications)
- [Composable Media Pipeline](docs/examples.md#composable-media-pipeline)

Copyright 2026 ZTN. [Apache License 2.0](LICENSE).
