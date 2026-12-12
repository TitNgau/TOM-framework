# Production media quickstart / 生产媒体快速入门

The macOS arm64 package is built for Apple Silicon macOS and uses external FFmpeg/FFprobe and LAME. Python 3.11 or newer runs the tutorial and reference Python adapters. Apple's Command Line Tools provide the toolchain used by the installer to build the frame helper against installed FFmpeg libraries and set the MP3 helper library path. The archive binaries are ad hoc signed. Distribution does not include notarization.

在 Apple Silicon macOS 上安装外部 FFmpeg／FFprobe、LAME、Python 3.11 或更新版本，以及 Apple Command Line Tools。CLI 会从自身所在目录发现本机媒体助手。下载应以发布页的 SHA-256 校验为准。

```sh
xcode-select --install  # if the command line tools aren't already installed
brew install ffmpeg lame pkgconf python
shasum -a 256 -c SHA256SUMS  # outer manifest, with the listed release assets present
tar xzf tom-framework-3.0.0-macos-arm64.tar.gz
cd tom-framework-3.0.0-macos-arm64
bash install-macos-arm64.sh "$HOME/.local/tom-3.0.0"
"$HOME/.local/tom-3.0.0/bin/tom" --version
work="$(mktemp -d /tmp/tom-tutorial.XXXXXX)"
python3 examples/production-quickstart/run.py \
  --tom "$HOME/.local/tom-3.0.0/bin/tom" --out "$work/demo"
```

[Release and hashes](https://github.com/TitNgau/TOM-framework/releases/tag/v3.0.0)

## What the example does

1. Generates local BT.709 H.264 video and 48 kHz PCM, initializes an empty project and opens the authenticated Unix IPC host.
2. Binds original files using `production_bind`, waits for readiness and commits at the latest revision. It locates the frame at 3/2 seconds and checks the SHA-256 of a half-open Audio range against independently decoded PCM.
3. Creates picture and sound Placements. A scoped edit cuts a range, trims and moves it, then verifies undo and redo. The host builds an export graph from the edited ranges, adds an inset and applies gain.
4. Saves the project and production configuration, closes the host, and opens it again to preview the saved composition. It requests one frame and the aligned Audio block. The derived-media cache generates PNG and little-endian F64 minimum/maximum waveform pairs.
5. Runs and publishes the saved program. An outside FFmpeg process decodes the complete four-second result and the one-second MP3. Look for `demo/edit/edit.mp4`, `demo/edit/audio.mp3`, `demo/thumbnail.png`, `demo/waveform.f64le`, and `demo/verified.json`.

示例展示登记原始素材、精确定位与范围核对、切割、调整源范围、移动、增益、基础合成、撤销重做、保存重开、取预览画面、派生内容及正式导出。生成的是独立示例工程，可查看输出收据、波形数据、缩略图和 MP4。[完整教程代码](../../examples/production-quickstart/run.py)

## Build from source or use a custom backend

```sh
git clone --branch v3.0.0 https://github.com/TitNgau/TOM-framework.git
cd TOM-framework
cargo +1.89.0 build --locked --release --workspace
bash tools/production-media/build-adapters.sh target/release
cargo +1.89.0 build --locked --release -p tom-sdk --example production_adapter
work="$(mktemp -d /tmp/tom-tutorial.XXXXXX)"
python3 examples/production-quickstart/run.py --tom target/release/tom \
  --adapter target/release/examples/production_adapter --out "$work/demo"
```

Install Rust 1.89.0 with `rustup toolchain install 1.89.0 --component rustfmt --component clippy` if needed. The Rust [custom backend](../../crates/tom-sdk/examples/production_adapter.rs) installs a `StreamExecutor`, validates a typed gain/FLAC configuration, accepts authorized descriptors and emits independently checked samples after save/reopen. Use the source build for Rust extensions and SDK integration.

The installer compiles the supplied frame helper source against local FFmpeg headers and dylibs. Qualification used FFmpeg 9.0.1, with libavformat 63, libavcodec 63, libavutil 61 and libswscale 10. The bundled MP3 helper uses libmp3lame 0, with LAME 4.0 used at qualification. For a different LAME ABI, build the helper from source using the intended LAME development libraries. Use `TOM_FFMPEG_PREFIX` and `TOM_LAME_PREFIX` for dependency installations discovered outside Homebrew or use `pkg-config` for source builds. During runtime, `TOM_PRODUCTION_READER`, `TOM_PRODUCTION_MP3_WRITER`, `TOM_PRODUCTION_FFMPEG`, `TOM_PRODUCTION_FFPROBE` and `TOM_PRODUCTION_POLICY_FILE` select explicit workers, executables and budget configuration. For a single-task host policy, use the packaged `example-production-policy.json` or the one under `tools/release/` in the source checkout. The policy uses defaults for omitted settings. By default the CLI locates its helpers beside `tom`. Ensure FFmpeg has `fd:` and `h264_videotoolbox`; `production_discover` reports configured paths and capacity.

[Public SDK, CLI and IPC](api.md) · [Production contract](../production-media/public-contract.md) · [Resource policy](../production-media/reproduction.md) · [Original OCPR and exchange quickstart](../2.0/quickstart.md)
