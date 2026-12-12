# TOM Framework 生产级媒体专项进度

> 2026-12-12 · PME-6 正式发布

| 项目 | 状态 |
| --- | --- |
| 专项工作树基线 | 正式 `v2.0.0`，`7cf9fbedbe56d3f706841876074b0c18e38e96e1`。已验收对照为 `1.0.0-general.2`，`2a80f44a5508a9d4fac9d432d08d894d2eeb62fa`。 |
| 授权 | 【用户已确定】PME-1 已验收。PME-2 至 PME-5 连续实施和验证，按统一审阅交付。 |
| 当前阶段 | 已实跑长源登记、两小时 32 路 Audio、11 分钟双层 UHD60、十分钟代理预览和重型工程的事务与恢复。 |
| 专项整体 | 重型混合工程已完成完整导出和独立解码。独立 UHD30 的修复结果也已完整解码，已完成 UHD30、双层 UHD60 和 32 路音频的三轮长时配对，五分钟 WordCut 三项各五轮均达到产品线。38 项常规及 2 项选配回归已通过。新版公共提交的全长复测遇到 VideoToolbox 故障。原窗口复现及有界重试通过定向测试。按用户指示停止了最新全长复测，已完成 27 个窗口，第 28 个取消。 |

[专项授权](DECISIONS.md#d-0072-启动-tom-framework-生产级媒体专项) · [阶段报告](reports/2026-12-11-Production-Media-audit-baseline.md) · [源码审计](production-media/source-audit.md) · [候选实施](production-media/implementation-design.md) · [开放问题](OPEN_QUESTIONS.md)

[PME-2 至 PME-5 审阅索引](production-media/review.md)

[2026-12-12 验收状态报告](reports/2026-12-12-PME-2-to-PME-5-validation-status.md)

【用户已确定】最终定向收口依据 D-0077。1080p 与 2K 的定向编辑和性能、UHD 代表性兼容以及新版公共发布 1080p 全长验证已完成，提交人工验收。[最终定向收口报告](reports/2026-12-12-PME-tier-closeout.md)

【用户已确定】PME-2 至 PME-5 及定向收口审阅通过。PME-6 以 `6cce3d7079e22fa5a6a550f529aee5f878c539dd` 为冻结基线，交付 v3.0.0。正式发布后停止。应用组件和 TOM Studio 需另行授权。[阶段报告](reports/2026-12-12-PME-6-release.md)
