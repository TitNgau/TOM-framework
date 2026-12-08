# TOM Framework

### Theory of Media

[简体中文](README.zh-CN.md)

**An AI-native, unified and composable framework for building multimedia applications.**

**Build media products, not media infrastructure.**

TOM Framework gives media applications a shared foundation for content, computation, and editing. Audio, Visual, and Text are independently versioned and can be mapped, composed, inspected, and processed through public interfaces. Applications choose their own product shape and tools.

TOM is Theory of Media. Its OCPR kernel defines two building blocks, Object and Computation, and two ways to describe and connect them, Property and Relation. TOM Framework is the open implementation. TOM Text Exchange uses `.tom` for Text and its media mappings. Independent Computation definitions and configurations use `.tomc`. TOM Studio is the official reference application concept, with its own product lifecycle.

**Define the rules, not the way to play.**

**TOM Framework v1.0.0** establishes the first stable TOM Framework architecture. The verified release platform is Apple Silicon macOS. The [support matrix](docs/1.0/support.md) records the supported backends and the scope of device, real-time, and ASR evidence.

## Get started

Use Rust 1.89.0 or later, Python 3.11, and FFmpeg with FFprobe on the path. The example generates its own inputs.

```sh
cargo build --locked --release --workspace
OUT="$(mktemp -d)/ocpr"
python3 examples/ocpr-quickstart/run.py --tom target/release/tom \
  --tom-exchange target/release/tom-exchange --out "$OUT"
```

- [Quickstart and example outputs](docs/1.0/quickstart.md)
- [Theory and OCPR](docs/1.0/foundation.md) · [Technical architecture](docs/1.0/architecture.md)
- [Rust SDK, CLI and IPC](docs/1.0/api.md)
- [TOM Text Exchange](docs/1.0/text-exchange.md) · [Computation packages and extensions](docs/1.0/computation.md)
- [Support and limitations](docs/1.0/support.md) · [Resource trust and authorization](docs/1.0/trust.md)
- [1.0 release notes](docs/1.0/release-notes.md) · [License](LICENSE) · [Third-party notices](docs/third-party.md)

Copyright 2026 ZTN. Project stewardship is TitNgau.
