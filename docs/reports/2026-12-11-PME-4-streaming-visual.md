# PME-4 Visual 配置和流式编码阶段记录

【用户已确定】同一工程定义、输入关系和配置应能在重开后继续编辑和执行。长片工作链按流式读取、变换、合成和编码验证。

- 公共计算记录保存 Definition、实现版本、配置内容及 SHA-256、作用范围、输入版本和布局参数。已在工程重开后读取原记录，将旋转参数修改为新版本，重跑原版本，又在另外一个工程重新绑定相同摘要的素材，导入并输出 120 帧 FFV1。两个独立工程的 BGRA 顺序解码摘要一致。[快照、交换与解码证据](../../evidence/production-media/pme-4/compressed-fixtures/)
- 使用小型 CFR 分数帧率、带非零起点的 VFR B 帧、长 GOP、ProRes 和 HEVC 输入核对顺序显示 PTS、排他边界和多个逆序随机目标帧。逐帧抽查 RGB24 摘要与独立 FFmpeg 顺序解码一致，并复测 S24 右声道样本区间。
- 真实素材补测用 Blender Foundation《Tears of Steel》的实拍／合成片段。媒体镜像给出的源容器只下载到开头可读范围。实测使用其 4 到 10 秒的区间转码为 HEVC；仓库只保存命令、部分源的 SHA-256 和实际核验记录。[来源与 CC BY 3.0 许可](https://mango.blender.org/about/) · [Xiph 镜像](https://media.xiph.org/tearsofsteel/) · [素材证据](../../evidence/production-media/pme-4/live-fixture/)
- MP4 VideoToolbox 的长时生产验收继续以 UHD 原始素材和配对性能门槛为准。格式、透明图像、旋转和交换检查的短片独立于长时任务。本阶段长时性能和完整质量结果随专项汇总。
- 修改包括流式编码和样本范围读取、版本化配置的公开接口与复现程序，以及项目物理读取与发布边界。有关快照、交换、能力和实际限制见 [公共接口](../production-media/public-contract.md)。
