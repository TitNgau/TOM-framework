# Reproduce the bounded benchmarks

Use the [verified tools](../docs/quick-start.md) on Apple Silicon macOS. Build in Release using the supplied lockfile, then run the harness in a fresh output directory.

```sh
work=$(mktemp -d /tmp/tom-benchmark.XXXXXX)
cargo build --release --locked --manifest-path benchmarks/Cargo.toml --target-dir "$work/target"
cargo build --release --locked -p tom-cli
mkdir "$work/smoke"
python3 benchmarks/smoke.py target/release/tom "$work/smoke"
python3 benchmarks/run.py "$work/target/release/tom-rr-a-benchmarks" "$work/results"
```

The suite records environment, time, sampled peak RSS, per-round counters and correctness results in `benchmark.json`, `benchmark.csv`, per-workload JSONL and error logs. Inspect case status before comparing values. The script uses a 75 second case limit, 900 second suite limit and 640 MiB sampled RSS threshold. It uses generated data and disposable working files. Select a workload with, for example, `--case visual-3840`.

| Measurement | Scope |
|---|---|
| Core, history, range queries, SDK IPC | Framework CPU and authority or transport overhead under the described fixture loads |
| Audio 1/8/32 routes, bounded Runtime | Generated sample delivery and reference stages through the graph |
| 1080p and 4K RGBA | Raw Visual delivery and correctness through the bounded pool |
| Persistence | Snapshot size, save and verified reopen at declared history depths |
| Physical device | Separate historical sessions. The basic suite requires no device, plugin, model or browser. |

There are no codec or application performance rankings in this suite. For device, platform, timing and rendering distinctions see [Validation](../docs/validation.md).
