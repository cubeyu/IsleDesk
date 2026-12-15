> 归属：《桌面美化套件（IsleDesk）开发文档 v1.0》（定稿 v1.0 按章拆分，正文未作改动）

## 附录 D 参数总表

> 本表是全项目参数的**唯一来源**（实现期调参必须回写本表并升版本文档）。单位：`DIP`=逻辑像素，`ms`=毫秒，`s`=秒，`°`=度。

| 键/标识 | 默认值 | 单位 | 范围 | 生效方式 | 定义于 |
| --- | --- | --- | --- | --- | --- |
| `appearance.latitude` / `longitude` | 未设置 | ° | −90–90 / −180–180 | 即时 | §4.2 |
| `appearance.sample_interval_sec` | 10 | s | 5–60 | 重启内核 | §4.2 |
| `appearance.lowpass_tau_sec` | 60 | s | 10–300 | 即时 | §4.2 |
| `appearance.emit_epsilon` | 0.002 | — | 0.0005–0.01 | 即时 | §4.2 |
| 暮光带阈值 | ±6 | ° | 固定 | 编译期常量 | §4.2 |
| 自有表面 lerp 时间常数 | 0.35 | s | 0.1–1.0 | 即时 | §4.2、§6.8 |
| 壁纸交叉淡入时长 | 2.5 | s | 1.0–6.0 | 即时 | §4.2、§6.5 |
| 主题切换阈值 | 0.5 | — | 固定 | 编译期常量 | §4.2 |
| 主题去抖 | 8000 | ms | 3000–30000 | 即时 | §4.2 |
| 夜灯色温（日/夜） | 6500 / 3400 | K | 2500–6500 | 即时 | §4.2、§6.6 |
| 夜灯 ramp 时长 | 20 | min | 5–60 | 即时 | §4.2、§6.6 |
| `journal.flush_every_records` | 20 | 条 | 1–100 | 即时 | §4.3 |
| `journal.flush_interval_sec` | 2 | s | 1–30 | 即时 | §4.3 |
| `watchdog.heartbeat_sec` | 3 | s | 1–10 | 即时 | §4.3、§7.1 |
| `watchdog.hang_timeout_sec` | 15 | s | 6–60 | 即时 | §4.3、§7.1 |
| `appbar.commit_throttle_ms` | 150 | ms | 50–500 | 即时 | §4.4 |
| `appbar.max_fixed_per_edge` | 1 | 个 | 固定 | 编译期常量 | §4.4 |
| AppBar 优先级 | 用户4 > Dock3 > 台前2 > 顶栏1 | — | 固定 | 编译期常量 | §4.4 |
| `hotkey.hook_queue_capacity` | 64 | 条 | 16–512 | 重启内核 | §4.5 |
| 钩子回调预算 | 2 | ms | 固定 | 编译期常量 | §4.5 |
| 钩子重挂退避 | 1 / 2 / 4 / 8 / 16 | s | 固定 | 编译期常量 | §4.5 |
| z-band 分带 | Z0 0–9 / Z1 10–19 / Z2 20–29 / Z3 30–39 / Z4 40–49 / Z5 50–59 / Z6 60 | — | 固定 | 编译期常量 | §4.6 |
| 事件去抖（WinEvent→表面） | 16 | ms | 8–50 | 即时 | §3.4、§6.4 |
| 全屏自动隐藏去抖 | 800 | ms | 200–2000 | 即时 | §6.2 |
| 弹簧 `omega`（`isle-core::Spring`） | 22.0 | rad/s | 8.0–40.0 | 编译期常量 | §6.1.2 |
| 弹簧 `zeta`（`isle-core::Spring`） | 0.80 | — | 0.40–1.00 | 编译期常量 | §6.1.2 |
| 弹簧单帧 `dt` 上限 | 50 | ms | 固定 | 编译期常量 | §6.1.2、§10.4 |
| Dock 帧周期 | 按显示器刷新率 | ms | 60/120/144/165/240 Hz 分档 | 启动时读 `EnumDisplaySettingsW` | §10.4 |
| 缩略图刷新 / 节流周期（卡片） | 500 | ms | 100–1000 | 即时 | §6.4 |
| Tier C 同时代理上限 | 6 | 个窗口 | 1–16 | 重启内核 | §6.7、§7.2.8 |
| `ipc.request_timeout_ms` | 2000 | ms | 500–10000 | 即时 | §5.6、§7.5 |
| `ipc.rate_limit_per_sec` | 200 | 条/s | 50–1000 | 重启内核 | §5.6 |
| IPC 重连退避 | 200 / 1000 / 5000 | ms | 固定 | 编译期常量 | §7.5 |
| 单表面 Failed 判定 | 连续失败 5 次或持续 30s | — | 固定 | 编译期常量 | §3.7 |
| SafeMode 触发 | 10 分钟内连续崩溃 3 次，或同一时刻 ≥ 2 个表面 Failed | — | 固定 | 编译期常量 | §3.7 |

## Win11 亚克力 / blur 参数区间（来源：GlassDesk 只读，待复测）

> 目的：为 v0.0.3 液态玻璃提供**可复现的参数区间**，不是抄代码。下列参数分两类标注：
> - **【读到上游】**：2026-12-15 经 `gh api` 从 `everlosttime/glassdesk-open-source`（快照 1.8.8，用户复核口径）读取，来源文件路径见行内；该文件许可归属按 `docs/licensing/FILE-LICENSES.json` 标注。
> - **【公开语义推导】**：未取到上游源码对应取值，按 Microsoft 公开文档与 Win32 公开语义给出的保守区间；上线前必须在目标构建号上真机复测。
>
> 许可前置：上游为分层许可——历史 Apache-2.0 部分可复用并保留 NOTICE；1.8.8 快照新增改动为 PolyForm Noncommercial 1.0.0，**其代码一行不进我方仓库、不进商业分发路径**；下表只取参数与行为结论。我方取值列留空，修完填回本表。

### A. 亚克力色调与阿尔法（`ACCENT_ENABLE_ACRYLICBLURBEHIND`）

| 参数 | 区间 / 取值 | 含义与观感分级 | 来源与标注 | 我们的取值 |
| --- | --- | --- | --- | --- |
| `GradientColor` 阿尔法字节（ABGR 第 1 字节） | `0x00`–`0xFF`；字节级，0 全透明、255 不透明 | `0x00`–`0x32`：几乎只留背景模糊，色调层可忽略；`0x33`–`0x7F`：中等色调叠加，适合 Dock / 岛主体；`0x80`–`0xFF`：色调压过模糊，接近实色面板 | 【公开语义推导】未公开 accent 结构的字节语义；上游 `WindowAcrylic.cs` 只把传入 `tintAlpha` 直接移位到阿尔法位，未给区间表 | 待填 |
| `GradientColor` 字节序 | **ABGR**（`alpha<<24 \| blue<<16 \| green<<8 \| red`），不是 ARGB | 写反会红蓝互换；接入时按此序组装 | 【读到上游】`src/GlassDesk.Platform/WindowAcrylic.cs`，许可 `historical-apache`（可复用，留 NOTICE） | 待填 |
| 色调不透明度（产品层 0–1） | 上游默认 `GlassTintOpacity = 0.16`；背景清晰度 `GlassBackgroundClarity = 0.5` | 色调层与清晰度是产品层归一化值，不直接等于 accent 阿尔法字节 | 【读到上游】`src/GlassDesk.Core/Models/Settings/AppearanceSettings.cs`，许可 `original-changes-noncommercial`（**只读参数，代码不进仓库**）；区间 0–1 为字段使用方式，边界未取到校验代码 | 待填 |
| 玻璃透度（产品层 0–1，分表面） | 上游默认：Dock `0.9`、Launcher `0.2`；测试样本：FrostedGlass `0.35`、PlainGlass `0.61`、控制中心 `0.73` | 高透度偏玻璃、低透度偏实体面板；不同表面可独立取值 | 【读到上游】同上 `AppearanceSettings.cs` 与 `tests/GlassDesk.Core.Tests/GlassMaterialSettingsTests.cs`，均为非商业覆盖，只读取值 | 待填 |

### B. `AccentState` 与 `AccentFlags`

| 参数 | 取值 | 含义 | 来源与标注 | 我们的取值 |
| --- | --- | --- | --- | --- |
| `AccentState = 4` | `ACCENT_ENABLE_ACRYLICBLURBEHIND` | 亚克力：真实模糊窗口背后内容，并叠加色调 | 【读到上游】`WindowAcrylic.cs`（historical-apache）；常量编号语义见公开 Win32 文档 | 待填 |
| `AccentState = 3` | `ACCENT_ENABLE_BLURBEHIND` | 仅模糊，不做色调混合；需要完全自控色调时用此变体 | 【读到上游】同上 | 待填 |
| `AccentState = 0` | `ACCENT_DISABLED` | 去除窗口上的亚克力效果 | 【读到上游】同上 | 待填 |
| `AccentFlags = 2` | 向四周延展模糊区域，避免边缘出现一圈未模糊的亮边 | 上游亚克力与仅模糊变体均取 2；其余位语义未公开，不自行拼位 | 【读到上游】`WindowAcrylic.cs`（historical-apache） | 待填 |
| `AnimationId` | `0` | 上游固定 0；未公开动画位的用途，不擅自开启 | 【读到上游】同上 | 待填 |

### C. blur radius 与 DWM 的关系

| 项 | 结论 | 来源与标注 | 我们的取值 |
| --- | --- | --- | --- |
| 模糊半径 | `SetWindowCompositionAttribute` 路径**不暴露可调半径**；模糊强度由 DWM / 系统按 acrylic 策略决定，我方不传 radius 参数 | 【公开语义推导】未公开 accent API 无 radius 字段；上游 `WindowAcrylic.cs` 也未传任何半径值 | 待填 |
| 文档化 DWM 材质 | `DWMWA_SYSTEMBACKDROP_TYPE`（Mica / 延伸边框 Acrylic / 带填充）在 WPF 非分层窗口上**调用返回成功但画面纯黑**；非分层窗口用户区渲染进重定向表面，透明像素落成不透明白 / 黑，盖住 DWM 材质 | 【读到上游】`WindowAcrylic.cs` 注释记录的四组对照结论（Mica／延伸边框 Acrylic／带填充中心像素均 `#000000`）；该文件 historical-apache | 待填 |
| 分层窗口 + 未公开 accent | 分层窗口配合 `SetWindowCompositionAttribute` 能拿到真实背景模糊；上游本机 26100 对照：亚克力中心像素 `#222222`，与"60% 深色叠在模糊后桌面上"的计算值吻合 | 【读到上游】同上注释；构建号白名单仅列 `26100`（Win11 24H2，2026-09-18 实测），未列入的构建走自绘降级 | 待填 |

### D. Win11 22H2+ 与 Win10 差异

| 项 | Win11 22H2+ | Win10 | 来源与标注 | 我们的取值 |
| --- | --- | --- | --- | --- |
| acrylic 可用性 | 未公开 accent API 自 Win10 起即被广泛使用；Win11 22H2+ 桌面壁纸 / 主题色参与背后模糊取样，但行为仍按构建号白名单验证，不以"≥22621"承诺 | 同一 accent API 可调用，但 acrylic 材质取样与合成路径不同；上游保留 Win10 材质恢复 / 降级测试 | 【读到上游】`WindowAcrylic.cs` 白名单注释 + `tests/GlassDesk.Dock.Tests/Windows10MaterialRecoveryTests.cs`、`Windows10IntegrationTests.cs`（测试文件许可归属未逐条核对，只读行为结论）；【公开语义推导】22H2 分界与取样差异按公开文档 | 待填 |
| 降级策略 | 调用失败（`DllNotFoundException` / `EntryPointNotFoundException`）安静回退自绘填充，不假定可用；未验证构建不宣称支持 | 同左；Win10 上优先自绘面板，不依赖 accent | 【读到上游】`WindowAcrylic.cs` 异常分支与 `IsSupportedOnThisBuild` 白名单逻辑 | 待填 |

### E. 分层窗口 + ULW 与 DWM blur 共存的已知限制（我方实测）

| 限制 | 说明 | 来源与标注 | 我们的取值 |
| --- | --- | --- | --- |
| 两套合成互不替代 | 分层窗口（`ULW` / `UpdateLayeredWindow`）提交的位图与 DWM blur / accent 是**两套东西**：ULW 提交的是我方位图，DWM blur 作用在窗口背后的桌面内容上；位图自身不被 DWM 二次模糊 | 【公开语义推导】结合我方实测：ULW 位图与 DWM blur 不互相接管；§6.8.7 WGC 玻璃、§5.8 shape_mask 相关 | 待填 |
| 透明像素落点 | 非分层窗口的透明像素在重定向表面落成不透明黑 / 白，会盖住 DWM 材质；要真实背景模糊，窗口须走分层表面 | 【读到上游】`WindowAcrylic.cs` 注释（historical-apache）；我方实测结论一致 | 待填 |
| 共存姿势 | 我方路径：分层表面提交自有位图（含 shape_mask 与形变缓存），acrylic / blur 只用于窗口背后桌面内容的取样；位图内部的磨砂观感由我方 shader / 缓存负责，不指望 DWM 给位图做模糊 | 【公开语义推导】 | 待填 |

> 复测要求：上表所有【公开语义推导】项，以及标「待复测」的星数 / 构建号，必须在目标 Windows 构建号上造分层窗口对照截图（套材质 / 不套材质各取中心像素），把构建号、日期、对照结果记进测试记录后，再把取值填回「我们的取值」列。

## 设计底座 v0.1 落地值（本机实测，2026-12-15）

> 取值分两类标注：「token」来自 `design/tokens.json`（生成物 `crates/isle-core/src/tokens.rs`，`gen_tokens.py --check` 复核）；「本机实测」来自本次运行日志与探针，采集口径见 §10.5。未在本机留存原始输出的实测项标「待复测」。

### A. tokens 当前生效的 Dock 相关值（来源：token）

**几何（`geometry.dock`，单位 DIP，96 DIP 为基准）**

| 键 | 值 | 备注 |
| --- | --- | --- |
| `geometry.dock.thickness` | 64 | 面板厚度（底边吸附时为高度） |
| `geometry.dock.icon` | 40 | 图标基础尺寸 |
| `geometry.dock.icon_hover` | 60 | 图标悬停尺寸（1.5×，等价于 `icon × magnify_max_scale`） |
| `geometry.dock.magnify_max_scale` | 1.5 | 悬停格目标倍率；弹性带按"指针压住那一格的格宽 = `icon × 该值`"反解振幅 |
| `geometry.dock.magnify_range` | 90 | 弹性带影响半径（DIP，按图标宽折算：`icon × 90/40`）；半径外位移进平台、不再增长 |
| `geometry.dock.gap` | 10 | 图标间距 |
| `geometry.dock.pad` | 8 | 面板内边距 |
| `geometry.dock.indicator` | 8 | 指示点直径 |
| `geometry.dock.edge_margin` | 16 | 面板与工作区边缘距离 |
| `geometry.dock.radius` | 16 | 默认圆角（acrylic） |
| `geometry.dock.shadow_margin` | 12 | 图层外扩给阴影 / 放大的余量 |
| `geometry.dock.dot_gap` | 3 | 指示点与图标底边间隙 |
| `geometry.dock.hot_zone` | 4 | 自动隐藏触发区高度 |

**圆角按材质（`material.<kind>.radius`，单位 DIP）**

| 材质 | 圆角 |
| --- | --- |
| acrylic | 16 |
| liquid_glass | 18 |
| neumorph | 20 |
| pixel | 0 |

**动效（`motion.*`）**

| 键 | 值 | 单位 | 备注 |
| --- | --- | --- | --- |
| `motion.hover_ms` | 180 | ms | 悬停放大过渡 |
| `motion.hide_ms` | 180 | ms | 收起过渡 |
| `motion.spring.omega` | 22.0 | rad/s | 弹簧角频率 |
| `motion.spring.zeta` | 0.80 | — | 弹簧阻尼比 |
| `motion.auto_hide_delay_ms` | 320 | ms | 离开去抖 |
| `motion.auto_hide_poll_ms` | 120 | ms | 轮询周期 |
| `motion.neighbor_weight` | 0.34 | — | **已废弃**：旧算法"邻居权重表"（一格 0.34、两格 0.116、三格归零）。键保留仅为兼容旧配置，生产路径走闭式解弹性带（见 `geometry.dock.magnify_*`）；`ISLEDESK_DOCK_MAGNIFY=legacy` 才会用到它 |
| `motion.step_hz` | 240 | Hz | 帧步长频率 |
| `motion.frame.budget_ms` | 16.6 | ms | 帧预算兜底 |

**透明度（`opacity.*`）**

| 键 | 值 | 单位 | 备注 |
| --- | --- | --- | --- |
| `opacity.indicator_idle` | 0.70 | — | 指示点未悬停 alpha |
| `opacity.indicator_hover` | 1.00 | — | 指示点悬停 alpha |
| `opacity.indicator_glow` | 1.60 | — | 指示点外发光半径倍率 |
| ~~`opacity.hover_pill`~~ | **已移除** | — | v0.0.4 删除悬停灰贴片，`Palette.hover` 不再消费该值 |
| `opacity.sheen_band_ratio` | 0.34 | — | 高光带高宽比 |
| `opacity.collapsed_sliver_dip` | 6 | DIP | 收起窄条高度 |
| `opacity.backdrop_blur_dip` | 12 | DIP | 玻璃模糊半径 |
| `opacity.icon_pill_ratio` | 0.20 | — | 悬停背板圆角比例 |

**亮度曲线锚点（`luminance.curve`）**

| 键 | 锚点 | 备注 |
| --- | --- | --- |
| `sun_alt_deg` | 20.0° / 0.0° / −20.0° | 正午 / 日落 / 夜间 |
| `luminance` | 0.00 / 0.50 / 1.00 | 对应亮度输出 |

### B. 与本机实测的对照（2026-12-15，DPI 144）

| 项 | 实测值 | 来源 / 判据 | 标注 |
| --- | --- | --- | --- |
| 面板窗口 rect | `1032,1207-1527,1362`（495×155） | `isled.log` 的 `present ok 1032,1207 495x155`；1032 + 495 = 1527，1207 + 155 = 1362 | 本机实测（DPI 144 见日志 `DPI 144`） |
| 任务栏顶边 | 1438 | 探针 `above_taskbar` 读 `Shell_TrayWnd` 矩形 | 本机实测；本次 probe 输出未留存于克隆，坐标待复测 |
| Dock 可用底边 | 1392 | `work_rect_for` / `work_area` 工作区底边 | 本机实测；待复测 |
| 首帧像素延迟 | 419–580 ms | 探针 `visible_within_2s`，判据 ≤2000 ms | 本机实测；本次范围待复测 |
| 与基线像素差 | 68.6%–76.1% | 探针 `diff_ratio_gt_30pct`，阈值 30% | 本机实测；本次比例待复测 |
| 空闲 CPU | 16 ms / 3 s | `Get-Counter` 口径见 §10.5 | 本机实测；待复测 |
| 工作集 | 25 MB | `Get-Process` 的 `WorkingSet64`；预算 ≤40 MB 见 §10.5 | 本机实测；待复测 |
| 外观凭证 | `app=85c44dd1` | `surface` 行与 `present` 行 `app=` 一致 | 本机实测（`isled.log` 取证样例） |

> 备注：`shadow_margin` 按 token 取 12 DIP 后，144 DPI 下窗口外扩余量随之缩小；上表 495×155 为 v0.0.4 实测读数（改造前的旧读数是 501×161，已作废）。
