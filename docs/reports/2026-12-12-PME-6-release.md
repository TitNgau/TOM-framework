# PME-6 · TOM Framework v3.0.0

【用户已确定】PME-2 至 PME-5 和定向收口通过审阅。发布范围为已验收的生产媒体能力，冻结基线为 `6cce3d7079e22fa5a6a550f529aee5f878c539dd`。源码保留基线的媒体执行实现和性能证据。OCPR、项目兼容和交换格式沿用原合同。

## 交付与变更

- `Cargo.toml` 和 `Cargo.lock` 将八个工作区 crate 与两个 CLI 统一为 3.0.0。已审查待适配的 Rust 枚举及项目快照 1.4。[兼容和迁移](../3.0/api.md)
- `README.md`、`README.zh-CN.md`、`CHANGELOG.md`、`docs/3.0/` 和 `docs/production-media/public-contract.md` 提供安装、公共契约、架构、回归证据与支持分级。
- `examples/production-quickstart/run.py` 复用公开 IPC 和适配器，演示原始登记、范围、编辑、恢复、预览及 MP4／MP3 发布。独立 Rust 示例验证自定义 FLAC 执行后端。
- `tools/release/` 提供制作、安装及运行政策示例。macOS arm64 包将原生 CLI 与外部媒体依赖接在一起。安装时根据本机 FFmpeg 编译帧助手，MP3 助手动态加载外部 LAME。NOTICE、上游许可及依赖清单随发行。[第三方依赖](../third-party.md)
- 工作流以已验收的 Rust 1.89.0 运行严格 Clippy。较新的 1.100.1 在验收基线触发新增 lint，相关执行源码保留原样。

## 证据与验证边界

本机从独立发布 checkout 执行 `bash tools/check-2.0.sh`，通过格式检查、严格 Clippy、38 项工作区回归、Rust/Python 公开示例和旧交换往返。两项选配回归分别验证实际 Chromium 取消和连续媒体加有界历史。Core Audio 为编译检查。从 GitHub Release 查阅正式资产的 `release-verification.md`、原始提交、公共文件清单及哈希。

既有生产规模和 WordCut 性能证据从冻结基线继承。实际验证支持范围、媒体依赖及仍待验证的 60 fps 连续预览、物理设备同步、复杂 UHD 实时效果、部分混合帧率和重并发见[支持矩阵](../3.0/support.md)。公共媒体组件和 TOM Studio 另行授权。[GitHub Release](https://github.com/TitNgau/TOM-framework/releases/tag/v3.0.0)
