# 在本机运行最小 OCPR 应用

准备 Rust 1.89.0 或更高版本、Python 3.11、FFmpeg 和 FFprobe。实际验收的环境见 [支持范围](support.md)。基础示例只使用本机临时目录和生成的测试数据。

```sh
cargo build --locked --release --workspace
OUT="$(mktemp -d)/ocpr"
python3 examples/ocpr-quickstart/run.py --tom target/release/tom \
  --tom-exchange target/release/tom-exchange --out "$OUT"
```

脚本先生成 WAV 和 PNG，将 Text、Visual、Audio 作为独立 Object 登记。随后使用 `relation_project` 查询 Text 到实际采样的映射，并建立包含三个对象的有序 Composite。Rust 和 Python 读取器各自从 .tom 读取 Text。宿主在两个独立 Project 中分别核验同一 WAV，即使接收方文件名不同。

计算示例生成三个 Definition。第一个独立 Gain 将信号减半，两个 Gain 复合后得到四分之一信号，第三个使用显式注册并提供摘要的有限 S16LE Python 工作者。第二个 Project 读取导出的 `.tomc` 复合包并取得相同输出，保存重开后再次求值。所有操作经公开 CLI、IPC 及资源规则执行。

| 示例输出 | 用途 |
| --- | --- |
| `$OUT/original/transcript.tom` | 带 Text、实际 Audio 声明及映射的开放文档 |
| `$OUT/original/computations.tomc` | 独立 Gain、复合 Gain 和外部实现的定义与配置 |
| `$OUT/outputs/composite.tomc` | 跨工程复用的计算包 |
| `$OUT/project-a` 和 `$OUT/project-b` | 分别核验、独立保存的权威状态 |

```sh
target/release/tom-exchange text "$OUT/original/transcript.tom" text
target/release/tom computation-read "$OUT/outputs/composite.tomc"
cargo run --locked --release -p tom-sdk --example read_exchange -- \
  "$OUT/original/transcript.tom" text "$OUT/outputs/composite.tomc"
```

输出 Text 为 `hello media`。[Python 完整客户端](../../examples/ocpr-quickstart/run.py) · [第三方工作者](../../examples/ocpr-quickstart/pcm_half.py) · [公共 API](api.md) · [授权与信任](trust.md)
