# PME-4 Visual 配置和流式编码阶段记录

【用户已确定】同一工程定义、输入关系和配置应能在重开后继续编辑和执行。长片工作链按流式读取、变换、合成和编码验证。

- 公共计算记录保存 Definition、实现版本、配置内容及 SHA-256、作用范围、输入版本和布局参数。已在工程重开后读取原记录，将旋转参数修改为新版本，重跑原版本，又在另外一个工程重新绑定相同摘要的素材，导入并输出 120 帧 FFV1。两个独立工程的 BGRA 顺序解码摘要一致。[快照、交换与解码证据](../../evidence/production-media/pme-4/compressed-fixtures/)
- 使用小型 CFR 分数帧率、带非零起点的 VFR B 帧、长 GOP、ProRes 和 HEVC 输入核对顺序显示 PTS、排他边界和多个逆序随机目标帧。逐帧抽查 RGB24 摘要与独立 FFmpeg 顺序解码一致，并复测 S24 右声道样本区间。
- 真实素材补测用 Blender Foundation《Tears of Steel》的实拍／合成片段。媒体镜像给出的源容器只下载到开头可读范围。实测使用其 4 到 10 秒的区间转码为 HEVC；仓库只保存命令、部分源的 SHA-256 和实际核验记录。[来源与 CC BY 3.0 许可](https://mango.blender.org/about/) · [Xiph 镜像](https://media.xiph.org/tearsofsteel/) · [素材证据](../../evidence/production-media/pme-4/live-fixture/)
- MP4 VideoToolbox 的长时生产验收继续以 UHD 原始素材和配对性能门槛为准。格式、透明图像、旋转和交换检查的短片独立于长时任务。本阶段长时性能和完整质量结果随专项汇总。
- 修改包括流式编码和样本范围读取、版本化配置的公开接口与复现程序，以及项目物理读取与发布边界。有关快照、交换、能力和实际限制见 [公共接口](../production-media/public-contract.md)。

11 分钟 4K60 原始主源及次源通过保存重开的版本化合成配置完成输出，实际为 39,600 帧、3,840×2,160、60 fps。编码和发布实测 712.18 秒、55.60 fps，进程树观察峰值 1.78 GiB，控制面 P95 0.59 ms。PME-1 单次同语义参考为 700.15 秒，首次实跑占参考吞吐 98.31%。两轮之间的负载不同，此数值用于观察，正式配对单独登记。[完整编码、命令和时格](../../evidence/production-media/pme-4/uhd60-full/)

独立执行完整解码确认全部 39,600 帧。音轨从 −1,024 样本起始，首包的 1,024 个样本跳过。最后一包覆盖 512 个有效样本及 512 个填充样本。最终准确解码 31,680,000 个有效样本／声道，抽样画面也与同语义的后端输出核对。[全量解码及 AAC 核验](../../evidence/production-media/pme-4/uhd60-decode/)

另以独立的 example.flac.1 配置通过统一公共执行契约完成保存、重开、解码和 72,000 样本逐值对照。首次样本不一致来自默认 FLAC 采用 24 位而参考按 16 位取样，明确把此示例的精度与原始 PCM16 对齐后完整匹配。[独立适配器记录](../../evidence/production-media/pme-4/alternate-adapter/)

实测 ProRes 10 位 4:2:2 MOV 和 HEVC MP4 的 60 帧输出。通过独立探测和全段解码登记实际编码、分辨率、帧率、位深、摘要及输出范围。真实摄制片段、VFR、长 GOP、编辑列表、B 帧和无损 Matroska 的原有证据分别保留。[实际编码规格](../../evidence/production-media/pme-4/encoded-formats/) [摄制片段](../../evidence/production-media/pme-4/live-fixture/)
