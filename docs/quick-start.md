# Quick start

Run the first example on Apple Silicon macOS. The release candidate was checked with Rust/Cargo 1.100.1, Python 3.11, and the FFmpeg 9.0.1 command-line tools. Use the [Rust installation guide](https://www.rust-lang.org/tools/install) and obtain FFmpeg and FFprobe from your usual package source. Python examples use the standard library.

From the extracted source root:

```sh
rustc --version
cargo --version
python3 --version
ffmpeg -version
ffprobe -version
cargo build --release --locked -p tom-cli

work=$(mktemp -d /tmp/tom-quick-start.XXXXXX)
python3 examples/content-driven-editing.py target/release/tom "$work/content"
```

The script generates a one-second mono WAV, registers an explicitly authored text-to-audio segment, then uses that mapping to select and move the segment to the start of the output. It saves the project, writes `$work/content/app/outputs/selected.mkv`, and decodes the audio again to verify 12,000 PCM samples. Its JSON receipt also confirms the original WAV hash. The file contains six video frames with a blank canvas and a quarter second of verified audio.

To create or inspect an authority without a media job:

```sh
target/release/tom init "$work/empty-project"
target/release/tom --help
```

These base commands use the CLI, a local authority, and external FFmpeg processes when reading or rendering media. Use a fresh output directory for each example. For the remaining runs, see [Runnable examples](examples.md).

## Optional paths

| Path | Additional requirements |
|---|---|
| Core Audio | Apple Silicon macOS, Apple SDK and clang. Build the CLI with `cargo build --release --locked -p tom-cli --features coreaudio`. Physical output also requires a separately selected and authorized endpoint. |
| Intelligence adapter | A separately installed, trusted capability with its model and runtime. The examples run without models. |
| Code-driven Visual | Node, a supported local Chrome/Chromium executable and compatible Puppeteer/pngjs modules. |
| VST3 | Optional local worker built with the pinned SDK inputs, a user-provided compatible plug-in, and explicit authorization. |

See [capabilities](capabilities.md) for tested configurations and [extensions](extensions.md) for integration instructions. Cargo uses the repository's lockfile. The verification used a separately prepared Cargo registry cache for offline commands.
