# 基线与回归复现

从专项工作树根运行。工作树基于 `v2.0.0`，若要复跑已验收对照，用 `--source` 指定对应 `2a80f44` 的工作树，并从该源码编译独立的 TOM 二进制。把 `run` 设为新的短路径目录所在位置。在目标宿主执行，避免 Unix socket、进程采样或硬件编解码被沙箱限制。基准与对照的可比窗口应使用单一主要媒体任务，保持系统负载、供电、FFmpeg 构建、硬件编解码配置及宿主政策一致。

```bash
run=$(mktemp -d /tmp/tom-pme.XXXXXX)
export CARGO_TARGET_DIR="$run/build"
export PYTHONDONTWRITEBYTECODE=1

cargo build --locked --release --workspace
bash tools/check-2.0.sh "$run/native" > "$run/regression.log" 2>&1
cargo check --locked -p tom-cli --features coreaudio

python3 tools/production-media/framework.py limits "$run/limits" --tom "$run/build/release/tom"
python3 tools/production-media/framework.py authority "$run/authority" --tom "$run/build/release/tom"

python3 tools/production-media/reference.py 4k60 "$run/reference-4k60"
python3 tools/production-media/reference.py audio32 "$run/reference-audio32"
python3 tools/production-media/reference.py 4k30 "$run/reference-4k30"
python3 tools/production-media/verify_reference.py "$run/reference-4k60"
python3 tools/production-media/verify_reference.py "$run/reference-audio32"
python3 tools/production-media/verify_reference.py "$run/reference-4k30"
python3 tools/production-media/preview.py "$run/reference-4k30/media/proxy.mp4" "$run/preview"
```

公开 SDK 基准只在新建工程运行。恢复用例在原始媒体暂存开始后终止自身创建的 TOM 服务器，等待进程结束，移除该测试服务器留下的 socket。重新打开工程核对媒体与历史并检查暂存回收。

原有两项 opt-in 测试用现有本机 Chromium、E04 Node 依赖和 release 配置运行。设置 `TOM_F4_CHROME` 与 `TOM_F4_NODE_MODULES` 指向本机已安装的资源。

```bash
cargo test --locked --release -p tom-sdk --test f4_cancel real_chromium_is_reaped_when_public_rust_request_is_cancelled -- --ignored --nocapture
cargo test --locked --release -p tom-sdk --test f5_continuous minute_outputs_and_twenty_minute_bounded_history -- --ignored --nocapture
```

## 比较数据

- 后端脚本生成媒体，并通过真实 FFmpeg 解码、处理、编码或混音输出。测试图案以 12 秒片段在封装层复制，独立音轨以 12 秒波形重复写入 PCM WAV，均达到完整时长。输出覆盖各任务声明的完整编辑区间。使用同一次运行的媒体文件和 SHA-256 做实现前后比较。
- 4K30 使用 3,840×2,160、30 fps、BT.709 SDR、H.264／AAC。源 91 分钟，等量裁剪首尾后导出 90 分 48 秒，执行翻转、区域覆盖与音频增益。代理同帧率，尺寸 1,280×720，使用独立流程。无界面 Sink 的帧到达时间仅反映实际数据交付。
- 4K60 主源与次源分别解码，执行翻转、两层覆盖及音频增益。完整输出 11 分钟、3,840×2,160、60 fps。
- 32 轨各有独立 PCM WAV 信号，48 kHz 两小时，通过增益、轨间延迟、混音、声道处理导出 F32 双声道。
- `*.argv.json` 固定实际命令，`*.result.json` 记录墙钟、CPU 与 wait4 RSS，`*.samples.jsonl` 记录每秒进程树 RSS、目录逻辑/物理分配和 macOS 设备级 GPU 读数。GPU 读数含系统其他活动，本轮无法用它分摊编解码器的进程级占用。输出探测记录封装中实际尺寸、时标、包数及音频样本覆盖。最终产品验收还需独立全长解码及内容对照。
- `seeks.json` 提供通过 FFmpeg 进程启动、定位、解码一帧并生成原始像素摘要的耗时和证据。系统文件缓存未人为清空。包索引用于基准规模对照。精确显示序列及跨运行后端一致性需按专项设计复验。

若要重建 [证据摘要](../../evidence/production-media/reference-summary.json)，将每个后端任务的 `evidence/` 复制到一个汇总目录，以 `reference-4k30`、`reference-4k60`、`reference-audio32` 命名，再执行 `python3 tools/production-media/summary.py 汇总目录`。该工具同时生成相对路径、字节数和 SHA-256 清单。

## 生产接口、完整工程和独立验收

以下从专项工作树运行。将 run 指向前段生成三个 reference 目录的父目录。使用同机可用的 FFmpeg、libav 和 libmp3lame 安装位置。五分钟产品对照需本机正式版 WordCut 2.0.12。

```bash
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
export TOM_FFMPEG_PREFIX=/opt/homebrew/opt/ffmpeg TOM_LAME_PREFIX=/opt/homebrew/opt/lame
bash tools/production-media/build-adapters.sh "$run/build/release"
cargo build --locked --release -p tom-sdk --example production_preview --example production_adapter
tom="$run/build/release/tom"
cli=tools/production-media/acceptance
jobs="$run/production"
mkdir "$jobs"

python3 "$cli/sources.py" "$tom" "$jobs/indexed" "$run"
python3 "$cli/seek_suite.py" "$tom" "$jobs/indexed" "$run" "$jobs/seek-pairs" --threads 4
python3 "$cli/exports.py" "$tom" "$jobs/encode60-full" "$run" video60
python3 "$cli/exports.py" "$tom" "$jobs/encode30-full" "$run" video30
python3 "$cli/exports.py" "$tom" "$jobs/audio32-full" "$run" audio32
python3 "$cli/authority.py" "$tom" "$jobs/heavy" "$run"
python3 "$cli/edit_mappings.py" "$tom" "$jobs/heavy" "$jobs/forked-mapping-check"
python3 "$cli/mixed_export.py" "$tom" "$jobs/heavy"
python3 "$cli/verify_decode.py" "$jobs/encode60-full/export.mp4" 39600 60 "$jobs/uhd60-independent"
python3 "$cli/verify_decode.py" "$jobs/encode30-full/export.mp4" 163440 30 "$jobs/uhd30-independent"
python3 "$cli/verify_decode.py" "$jobs/heavy/mixed.mp4" 163440 30 "$jobs/mixed-independent"

"$run/build/release/examples/production_preview" "$jobs/indexed" "$run/build/release/tom-frame-reader" "$jobs/preview-surface"
python3 "$cli/program_preview.py" "$tom" "$jobs/mix-preview" --mix
bash "$cli/physical-disk.sh" "$tom" "$jobs/volume-test"
bash "$cli/calibrate-wordcut.sh"
bash "$cli/full-comparisons.sh" "$tom" "$jobs" "$run" "$wordcut_fixture" "$jobs/formal"
python3 "$cli/fast_start_smoke.py" "$tom" "$wordcut_fixture/test-1080p.mp4" "$jobs/front-index"
python3 "$cli/source_pairs.py" "$tom" "$run" "$jobs/source-pairs" --repetitions 3
python3 "$cli/derived_media.py" "$tom" "$run" "$jobs/derivatives"
python3 "$cli/publication.py" "$tom" "$jobs/publication" "$wordcut_fixture/pattern.mp4"
python3 "$cli/timeline_retry.py" "$tom" "$jobs/window-retry" "$run/reference-4k60/media/original.mp4"
```

WordCut 标定脚本会打印生成目录。把该目录赋给 wordcut_fixture。完整重复对照串行执行，长时 UHD30 单侧约需 50 分钟。测量过程中保持 VideoToolbox 会话连续运行。Chromium 选配回归可使用隔离环境中的 puppeteer-core 24.31.0 和 pngjs 7.0.0。磁盘耗尽测试只挂载它创建的临时卷，结果随实际命令一并保留。

审阅包从已提交的工作树用 tools/production-media/acceptance/seal-review.sh 生成。包内包含源码、阶段报告、原始证据和复现脚本，外部索引记录每份证据的 SHA-256 及字节数。实际测试媒体由公开复现脚本重建，已输出文件的摘要和路径连同核验记录保留。

在同一混合验收工程里复跑新版发布时，可给导出和日志指定独立名称。前次完整成品与验证文件沿原路径保留。

```bash
python3 "$cli/mixed_export.py" "$tom" "$jobs/heavy" --file mixed-publication.mp4 \
  --evidence "$jobs/mixed-publication"
python3 "$cli/verify_decode.py" "$jobs/heavy/mixed-publication.mp4" 163440 30 \
  "$jobs/mixed-publication-decode"
```

## 最终定向收口复现

使用继承的已准备参考源和隔离综合工程。命令在 Apple M2／24 GB、同一套支持 VideoToolbox 的 FFmpeg 下执行，配对期间避免与另一编码测试争用。先在独立结果目录启动完整混合项目，再串行执行定向案例。

```sh
export PYTHONDONTWRITEBYTECODE=1 TOM_ACCEPT_SAVED_PROGRAM=1
t=tools/production-media/acceptance
python3 "$t/mixed_export.py" "$tom" "$project" --height 1080 \
  --file closeout-1080.mp4 --evidence "$results/mixed-1080"
python3 "$t/verify_mixed_receipt.py" "$tom" "$project" "$results/mixed-1080"
python3 "$t/verify_decode.py" "$project/closeout-1080.mp4" 163440 30 "$results/mixed-independent"
cargo build --locked --release -p tom-sdk --example production_preview
bash "$t/tier_checks.sh" "$tom" "$references" "$results/tiers" "$preview_player" "$frame_reader"
```

`project` 指已经保存且具备全部源绑定的 500 素材综合工程根目录。 `references` 指含 `reference-4k30`、`reference-4k60` 和 `reference-audio32` 的参考根目录。两个预览可执行路径指同一目标机的发布构建。执行树测量由 `observe_storage.py` 提供。已有 WordCut 数据及其复现仍见 [WordCut 产品对照](wordcut-baseline.md)。
