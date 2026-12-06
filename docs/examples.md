# Runnable examples

Run these commands in the source root after the [default build](quick-start.md). Each run owns its own output directory and uses synthetic media.

```sh
work=$(mktemp -d /tmp/tom-examples.XXXXXX)
python3 examples/content-driven-editing.py target/release/tom "$work/content"
python3 examples/reuse-description.py target/release/tom "$work/reuse"

cargo build --release --locked --manifest-path extensions/continuous-difference/Cargo.toml \
  --target-dir "$work/extension-target"
python3 examples/composable-pipeline.py \
  "$work/extension-target/release/continuous-difference" "$work/pipeline"
```

## Content-driven editing

[The first example](../examples/content-driven-editing.py) binds a synthetic WAV to a versioned Object. An explicitly authored Prompt has a segment Mapping to the Audio. The client queries that Mapping, then submits TrimUse and MoveUse in a revision-checked transaction. The resulting Matroska output contains 12,000 expected samples. The independent decoder verifies every sample and the source's hash is checked before and after. The authored mapping is a deterministic fixture, with the evidence and precision marked accordingly.

Output under `content/app/outputs/selected.mkv`.

## Analyze once, reuse across applications

[The exchange example](../examples/reuse-description.py) runs two separate local SDK services with their own authorities. App A publishes JSON v2. An independent Python implementation appends and validates an extension record. App B binds a renamed copy using a different local key and rejects a mismatching file before importing the document. After App B reopens the saved project, it uses the existing Mapping to render an edit and verifies both the decoded audio and retention of the unknown record. The lightweight receipt demonstrates reuse without running an analysis model. Earlier model-backed verification is described in [Validation](validation.md).

Outputs under `reuse/shared.tom` and `reuse/editing-app/outputs/reused.mkv`.

## Composable media pipeline

[The Rust extension](../extensions/continuous-difference/src/main.rs) reads a mono WAVE through WaveSource, applies a stateful first-difference Computation, and branches to a sample checker and a FloatWav sink. The stage carries the last sample across block boundaries. Try a compatible stage with the same Source, Plan, and sinks to explore the composition boundary. A Python wrapper separately verifies every Float32 sample after decoding the resulting WAVE. The pipeline runs without a Project or a registered Object.

Output under `pipeline/difference.wav`.

## Additional entry points

- [Rust endpoint extension](../extensions/device-endpoint/src/lib.rs). Its tests use a controlled in-memory endpoint and bit-exact peak checks. No physical output is opened.
- [Independent local Python caller](../tools/tom-sdk.py) and [independent exchange tools](../tools/tom-exchange/).
- [Chromium adapter source](../extensions/f4/chromium.mjs) and [optional VST3 worker](../adapters/vst3/). See the trust and dependency conditions in [Extensions](extensions.md).
- [Compatibility checks](../examples/check-compatibility.py) and the [bounded benchmark suite](../benchmarks/README.md).
