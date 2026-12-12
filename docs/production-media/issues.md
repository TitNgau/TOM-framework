# PME-2 至 PME-5 问题登记

| 编号／阶段／归类 | 证据与影响 | 根因与处理 | 状态 |
| --- | --- | --- | --- |
| PME-I01／PME-2／夹具 | 首轮代理实播在开始前返回 `identity`，原始文件长度和内容未变 | 给已核验的文件新增硬链接会更新 ctime。改用 APFS 写时复制或普通文件复制生成独立夹具，用同一摘要重新绑定并读取。保留保守的失效判断 | 已定位，重绑定后可读 |
| PME-I02／PME-5／实现 | 编译首轮所用的时间索引字段未定义 | 比较已经声明的时基、区间和首 PTS，并核对相对帧映射 | 已修复并复编译 |
| PME-I03／回归／环境 | 首轮沙箱内 `f2_06_long_bounded_and_cancel` 在调用 `ps` 时得到 EPERM | macOS 沙箱拦截进程树观测。保留失败结果，在独立目录按原测试权限复跑 | 新构建的 38 项常规与两项选配测试已按原标准通过。[日志](../../evidence/production-media/pme-5/regression/) |
| PME-I04／PME-5／实时 | 180 帧冒烟由服务交付全部帧，宿主一次交付晚过 1 帧时长 | 记录服务时钟及真实宿主消费的差别。短冒烟保留原报告，正式负载对 18,000 帧计量 | 独立呈现宿主实收 18,000 帧、零丢帧、1 帧迟到。[最终实测](../../evidence/production-media/pme-5/preview-final-clock/) |
| PME-I05／性能／环境 | 并行启动第二个 VideoToolbox 输出后，双方瞬时吞吐明显波动 | 竞争共享硬件资源。并行调试单独保留，正式配对使用串行起跑及一致的测量范围 | 生产时长 UHD 与五分钟产品对照均完成串行配对，记录各轮实际波动。[性能实测](performance-results.md) |
| PME-I06／PME-5／恢复 | 真正发出 SIGKILL 后，端点恢复初次遇到陈旧套接字；修复后复测仍有编码进程存活超过 5 秒 | 加入活性检查和进程组生命周期监护，宿主消失后终止所拥有的进程组 | 实际硬终止复测在 1.142 秒内恢复并确认进程退出 |
| PME-I07／PME-3／性能 | 两小时 32 路时变增益首次逐样本一致，实测 178.85 秒并有进程内存上涨 | 通用逐样本表达式和混合处理竞争资源。加入可流式传送的增益平面和同采样率 PCM16 块混音路径 | 首轮未达标。新路径三轮中位数 13.765 秒且逐样本相同。[三轮配对](../../evidence/production-media/pme-3/formal-three-pairs/) |
| PME-I08／PME-5／客户端 | 综合工程首轮时间格式不符合既有可移植操作；重开后等值分数比较失败 | SDK 逐项反序列化有符号整数文本，Time 会规范化分数。脚本按接口规则编码并比较已化简值 | 复测覆盖所有规模项并保存重开 |
| PME-I09／PME-4—5／测量 | 为隔离五分钟视频产品配对，曾暂停正在编码的 4K30 及混合工程。恢复后 VideoToolbox 报 `-17691`。4K30 此时约 122,792 帧，混合工程完成 15 个窗口 | 暂停破坏了持续编码会话。保留完整失败轨迹，确认暂存清理，重跑时不再暂停编码工作进程 | 全长 UHD30 与混合工程已重新连续完成。[4K30 失败](../../evidence/production-media/pme-4/4k30-interrupted/) [混合工程失败](../../evidence/production-media/pme-5/mixed-interrupted/) |
| PME-I10／补充性能／后端 | 初轮两条 MP3 路径低于 WordCut 2.0.12 | 消除重复格式处理，单流解码时把样本直接交给 libmp3lame；经过核验的 PCM16 WAV 可按文件区间读取，原始编码和输出规格保持 | 默认部署完成五轮隔离配对，WAV 和 MP4 吞吐分别为 WordCut 的 102.60% 和 107.06%。[产品对照](wordcut-baseline.md) |
| PME-I11／PME-5／测试宿主 | 后续十分钟 IPC 交付完整 18,000 帧，宿主仍迟到 26 帧 | 调度延迟主要出现在 IPC 返回后到消费。独立宿主直接消费像素，并保留呈现时钟和服务时钟的独立测量 | 两轮 IPC 实播超门槛。直接像素宿主的连续十分钟实测达到要求。[逐帧数据](../../evidence/production-media/pme-5/preview-clocked/) |
| PME-I12／PME-5／复现脚本 | 直接复制权威目录后被写入者路径校验拒绝，公开 fork 复跑后首次读取映射页的格式解析错误 | 使用公开 fork 保留原权威，按公共映射分页记录格式更改音频端点，再通过原子提交应用 | 复测更改全部 100,000 条，重开后核对采样区间和冲突行为。[首跑与复测](../../evidence/production-media/pme-5/authority/) |
| PME-I13／回归／环境 | 初次选配 Chromium 复跑时，旧临时环境缺少 Puppeteer 包清单，恢复 Puppeteer 后还缺 PNG 模块 | 使用隔离依赖环境补齐 puppeteer-core 24.31.0 与 pngjs 7.0.0，保持原项目测试及断言 | 真 Chromium 已启动、取消并清理。[回归记录](../../evidence/production-media/pme-5/regression/) |
| PME-I14／PME-2／性能 | 两段完整 UHD 源固定 40 点的首轮，冷读 P95 为 581.91／741.48 ms。对照按软件解码为 343.18／422.32 ms | 首轮仍有初始化探测、输出行复制和临时 RGB 分配。复用转换缓冲，以相同线程设置重复读取，在命中时复用不可变像素的已计算摘要 | 首轮相对比例未达要求。等条件复测的冷读 P95 比例为 1.151／1.057，均在 1.25 倍以内。[等条件复测](../../evidence/production-media/pme-2/seek-pairs-packed/) [首轮原始配对](../../evidence/production-media/pme-2/seek-pairs-first/) |
| PME-I15／PME-3—5／读取 | 同一个已授权 PCM16 输入在多次使用时，默认文件描述符克隆共享游标 | 精确读取已解析数据区的独立偏移，使多个使用可以并行或交错读取。已实际比较同源重叠的多轨图和完整 32 路结果 | 两小时逐值核对无差异。[多轨](../../evidence/production-media/pme-5/preview-mix/) [两小时复测](../../evidence/production-media/pme-3/native-reviewed/) |
| PME-I16／PME-5／负载与实时 | 紧随读帧优化的十分钟复测，在同时构建、编码及回归的压力下丢帧 323、宿主迟到 81，大部分集中在两分钟内 | 像素读出采用直接缓冲传输，并把交互解码线程标为低调度延迟。在持续后台负载一致的时窗重新实测。保留所有失败数据 | 该压力轮未通过。减少像素搬运后持续单路 UHD 后台负载的最终复测通过，零丢帧、1 帧迟到。[压力首跑](../../evidence/production-media/pme-5/preview-packed-stress/) |
| PME-I17／PME-4／同步 | 90 分 48 秒 4K30 初轮实际视频 163,440 帧。AAC 有效范围多出 768 个样本 | 仅依靠封装侧时长停止不足以限定 PCM 有效样本数。编码前按实际样本时格裁切并调整起点，直接后端以同样语义复测 | 8 秒模拟同源裁切独立解码精确到 384,000 样本／声道，修复后 90 分 48 秒的成品已全长独立解码，每声道有效样本恰好 261,504,000。[修复后完整实跑](../../evidence/production-media/pme-4/uhd30-paired-first/)[实际首轮](../../evidence/production-media/pme-4/uhd30-initial/) [修复核验](../../evidence/production-media/pme-4/uhd30-audio-trim-smoke/) |
| PME-I18／PME-5／AAC 定位 | 对完整混合音轨使用常规 AAC 输入快查时，1 秒点的样本相对连续解码偏移 128 个样本 | 保留原始时间戳，从定位点之前解码，按样本时基裁切至实际开始和结束。重型工程核验的样本以独立连续解码定位 | AAC 和 PCM 预览均在四处定位上与独立导出逐样本匹配。重型音轨六段与独立 32 路混音符合容差。[AAC 预览](../../evidence/production-media/pme-5/preview-aac-seek/) [实际混合窗口](../../evidence/production-media/pme-5/mixed-live-witness/) |
| PME-I19／产品性能／封装 | 五分钟视频五轮隔离复测中位数比 WordCut 多 64.4 ms | FFmpeg 快速启动会在编码后移动媒体数据，按压缩文件结构、预计包数与任务预算预留索引，避免编码后搬移成品数据 | 优化后隔离五轮的中位数为 43.505 对 43.646 秒，达到产品线。[前次失败](../../evidence/production-media/wordcut-2.0.12/paired-five-before-fast-start/) [最终五轮](../../evidence/production-media/wordcut-2.0.12/paired-five-final/) |
| PME-I20／PME-5／公开适配器 | 原版滚动合成先查询权威修订，再另行发布最终成品。两步之间可插入合法编辑 | 采用宿主拥有的暂存槽和公共结果接入。最终发布由同一控制面检查输入与修订，收据沿用耐久提交 | 已实现，等待专门的冲突、重启和全长复测。 |
| PME-I21／补充性能／验证 | 快启预检第一帧的 H.264 包摘要不同，严格逐包断言失败 | 定位为编码器自动生成的非注册用户数据 SEI。分别校验实际图像切片、所有 AAC 包、PTS／DTS 及独立解码画面，并保存 SEI 差异 | 60 秒复跑所有编码图像切片和 1,800 个解码画面匹配。[快启核验](../../evidence/production-media/pme-4/fast-start-final/) |
| PME-I22／性能／计时 | 第一组基准通过采样循环轮询直接后端的退出，对短负载最多约半秒的观测差 | 将实际进程退出和资源采样分开。八种视频场景均重新按新计时各执行三轮，记录两组数据 | UHD 四种短场景复测达到 95% 目标。[正式矩阵](../../evidence/production-media/pme-4/matrix-final-three-pairs/) |
| PME-I23／PME-5／编码后端 | 新版公共发布的第一次全长复测完成 21 个窗口后，VideoToolbox 报 -12912，输出帧数不完整 | 本机 VTErrors.h 将其登记为 kVTVideoEncoderMalfunctionErr。拒绝缺帧结果且回收暂存。对同一失败窗口用原始输入和原参数重新运行，独立解码得到全部 1,800 帧。增加一次有界硬件重试，并记录失败的实际帧数及最终结果 | 原窗口同条件复测通过，最新全长复测继续验证。[系统错误码](https://developer.apple.com/documentation/videotoolbox/1490398-error-code-constants?changes=_2_3_2&language=objc) [实际故障及同窗复现](../../evidence/production-media/pme-5/mixed-vt-malfunction/) |
