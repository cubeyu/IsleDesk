> 归属：IsleDesk 参考仓库解剖系列。本文为只读解剖结论，代码库快照 1.1.7（commit f1711d7，导出于 2026-12-13）。
> 结论一句话：**这是我们目前找到的最强参考——同一条技术路线（原生 Win32 + D3D11 + 合成）、七个我们想做的表面它都做了；但它仍然没有"一套外观状态驱动全部表面"，也没有把太阳当输入。**

# 参考解剖：haloweem/lume-desktop

## English summary

Lume Desktop is a shipped Windows desktop-customization client whose source was released under AGPL-3.0. It is native C++ (Win32 + DirectComposition + D3D11 + Windows Graphics Capture) with WebView2 for page-level UI, built with CMake/Ninja on VS2022. 5,804 files, 484,056 lines of TS/TSX/C++/CSS. It implements Dock, Dynamic Island, taskbar beautification, wallpaper, desktop widgets, calendar/clock/weather/todo and a music surface.

For IsleDesk it is the single most useful reference: it independently arrived at our surface model (`WS_EX_NOREDIRECTIONBITMAP` + DirectComposition), it has a real frame clock and real spring physics, and its glass is done by capturing the desktop with Windows Graphics Capture rather than by asking DWM to blur. What it does **not** have is the thing we are betting on: one continuous appearance value (solar luminance) driving every surface. Read it for technique, do not copy its code — AGPL-3.0 is viral.

## 一、硬事实（已核实，非估算）

| 项 | 值 | 核实方式 |
| --- | --- | --- |
| 版本 | 1.1.7（客户端源码快照） | `SOURCE-REVISION.txt` |
| 快照 commit | `f1711d705f760070d8e2162026c8114359aaddac` | 同上 |
| 文件数 | 5,804 | `git ls-files \| wc -l` |
| 代码行 | 484,056（ts/tsx/js/jsx/rs/css/scss/html/json/md 口径） | `wc -l` |
| 语言构成 | TS 2,508 文件、TSX 727、C++ 616、头文件 415、JS 423 | 扩展名统计 |
| 许可 | **AGPL-3.0**（含商标条款：不得使用 Lume 名称与图标） | `LICENSE`、`README.md` |
| 构建 | 仅 Windows x64；CMake 3.25+ / Ninja / VS2022 14.44 / **Windows SDK 10.0.26100** / WebView2 SDK 1.0.2903.40（NuGet 拉取并校验 SHA-256） | `BUILDING.md` |
| 结构 | `native-rebuild/`（apps / core / platform / vendor / ui / tests / packaging） | 目录树 |
| 测试 | `tests/{unit,fixtures,scripts,tools}` | 目录树 |

## 二、模块与代码量（与我们的六个表面一一对应）

| Lume 模块 | 行数 | 对应我们的 | 说明 |
| --- | --- | --- | --- |
| `platform/windows/dock/` | 6,285 | §6.1 Dock | `dock_window` / `dock_sources` / `dock_spring` / `frame_clock` / `dock_desktop_layer` / `dock_summon_edge` / `dock_reflection` / `launchpad_window` |
| `platform/windows/dynamic_island/` | 6,175（30 文件） | §6.3 桌面岛 | 卡片体系：时钟、日历、性能、工具；`island_shape_mask` 管形变 |
| `platform/windows/material/` | 4,792（27 文件） | §6.8 材质 | 丙烯 + 液态玻璃，含 `glass-capture`、`glass-scene`、`acrylic-background/foreground` |
| `platform/windows/taskbar/` | 1,708 | 我们不做的部分 | 基于 TranslucentTB 2026.1 的 runtime 进程 |
| `platform/windows/performance/` | — | §10 性能预算 | 采样与视图分离 |
| `platform/windows/desktop_icons/` | — | 我们没规划 | 桌面图标层接管 |
| `platform/windows/widget_ui/` | 35 文件 | 通用表面基座 | `layered_surface` / `desktop_level` / `direct_write_*` / `icon_art` |

## 三、五个可以直接借的技术点（附文件位置）

### 1. 帧时钟：按显示器 vblank 投递消息，不用定时器

`dock/frame_clock.h`。它起一条线程，**只为窗口所在那块屏的刷新节拍**向窗口投递一条自定消息，最多一条在途；窗口处理完调用 `Consumed()` 才允许下一帧。文件里的注释直接点明两个坑：

- `GetTickCount64` 15.6 ms 一步，快刷屏上会出现"冻一帧、跳一帧"；
- `DwmFlush` 在多刷新率混插时跟的是最快的屏，60 Hz 屏上会一帧走三步。

**对我们的影响**：§10 的 16.6 ms 帧预算要改写成"vblank 驱动 + 每帧只处理一条"，否则 120/165 Hz 屏上我们的 Dock 放大和岛形变一定会抖。这条比我们文档里写的"16 ms 定时器"更正确。

### 2. 弹簧：闭式解 + 重定向保速 + 减少动效直落

`dock/dock_spring.h`，结构体 30 行。`Step(target, dt, omega, zeta, epsilon, reducedMotion)` 用欠阻尼闭式解一步到位（不积分），**换目标时保留速度**，所以拖拽和悬停可以在任意帧改目标；`reducedMotion` 时直接落到目标。`AnimationSeconds()` 用 `QueryPerformanceFrequency/Counter`。

**对我们的影响**：§6.1 Dock 放大曲线、§6.3 岛展开（220 ms / 260 ms）、台前调度入场全部用同一个弹簧，参数化 `omega/zeta`，不要再写"三次贝塞尔近似"。

### 3. 玻璃：用 Windows Graphics Capture 抓桌面，喂给 D3D11 着色器

`material/glass-capture.h` + `glass-scene.h`。`GlassCaptureRegistry` 进程内单例：**抓取会话与可着色帧按 HWND 共享**，但每个玻璃场景有自己的 composition target 和场景纹理；用 `Windows.Graphics.Capture` 的 `Direct3D11CaptureFramePool` + `GraphicsCaptureSession`，配 `capture_access` 申请权限、`capture_compatibility` 判断能否抓。

**对我们的影响**：这是最硬的一条。我们文档里液态玻璃"八层"默认用 DWM 模糊做背景，**DWM 给不了真实折射与背景色采样**——Lume 选择自己抓屏再采样，才做出"液体"感。§6.8 必须补一节"玻璃背景来源"，并接受代价：需要屏幕捕获权限、每帧一次 GPU 复制、以及对 DRM 保护内容的降级策略。

### 4. 岛形遮罩：几何缓存 + 逐像素覆盖率

`dynamic_island/island_shape_mask.h`。`Apply(bitmap, width, height, radius, mix, scale)`：以 `(w,h,r,mix,scale)` 为 key 缓存"哪些像素被覆盖、覆盖率多少"，**只重画几何，不保留内容与不透明度**，所以悬停重绘时每个 BGRA 位都不损失。带 `MaxPixels`、`isfinite` 与 8192 边界校验。

**对我们的影响**：岛的 128×48 → 320 → 360 形变按这个思路做（我们现在的计划是重绘整张位图 + 蒙版，成本高且边缘会糊）。`mix` 参数正好对应"胶囊→展开"的插值态。

### 5. 表面基座：圆角 + 分层 + 无重定向位图

`rounded_window_surface.cpp`（75 行）、`win32_window_backend.cpp`（132 行）；全库 4 个文件用 `WS_EX_NOREDIRECTIONBITMAP`，5 个文件引用 DirectComposition。**和我们 §5 Surface 契约的判断完全一致**：原生分层窗口 + DComp 视觉树，不套 WebView。

**对我们的影响**：`Surface` 契约里的 `reserve/apply/hit_rects/health` 四项不用改；可以补一项 `shape_mask`（对应上面第 4 点）。

## 四、我们最纠结的三件事，他们怎么处理

| 我们原来的判断 | Lume 的做法 | 我们是否跟随 |
| --- | --- | --- |
| 不注入任何进程 | 任务栏：**vendor 一份 TranslucentTB 2026.1（GPL-3.0）作为独立 runtime 进程**，不改 explorer | 跟随（独立进程）。但注意 GPL-3.0 传染，vendor 进来就要按 GPL 处理 |
| 不注入任何进程 | 最小化动画：`minimize_animation/upstream/macos-minimize-animation.wh.cpp` —— 这是 **Windhawk 模组，本质是注入 explorer** | **不跟随**。我们的 §6.7 三档标题栏方案与"零注入"红线保持不变 |
| 屏幕边缘由 AppBar 单消费者仲裁 | 全库 **0 处 `ABM_NEW/ABM_QUERYPOS/ABM_SETPOS`**（只有 taskbar 恢复逻辑里调过 `SHAppBarMessage`），靠窗口定位与 z 序解决 | 仍走我们的 AppBar 仲裁。他们没有仲裁意味着多表面共存时靠人为避让，正是我们要解决的 |

## 五、他们没有、而我们有的（差异点仍然成立）

1. **没有 luminance 总线**：全库只有 `material/materials/liquid-glass.h` 和一处测试提到 luminance，指的是材质亮度，不是"整机外观连续量"。
2. **没有太阳驱动**：`sunrise/solar` 只出现在日历与岛卡片（显示日出日落），不参与外观调度。
3. **没有 AppBar 仲裁**（见上）。
4. **没有"一套状态驱动全部表面"**：材质、Dock、岛、壁纸各自持有一套设置与刷新时机。

所以我们原来的三原则（外观是连续量、边缘单消费者、停放下沉内核）**没有被回答，也没有被否定**——Lume 恰好证明了这条路没人走过。

## 六、许可红线（必须先决定，再动手）

Lume 是 **AGPL-3.0**。AGPL 的关键在于：**通过网络提供服务也算分发**。对我们的实际含义：

- 只要**复制任何一段 `.cpp/.h`** 进 IsleDesk，整个 IsleDesk 就必须按 AGPL-3.0 发布并公开全部源码；MIT 不可保留。
- 仅**阅读并重写**（只看行为、算法、参数，代码自己写）不构成衍生作品，可以维持 MIT。数学公式（弹簧闭式解）、API 用法（WGC 流程）、参数（阻尼比）属于思想与事实，不受版权保护。
- 例外：`vendor/taskbar-runtime/` 是 TranslucentTB（GPL-3.0），`native-rebuild` 里还有 Folia（AGPL）与 Mineradio（GPL）代码，**这些更不能碰**。

三条可选路线，需要产品决策：

1. **纯行为参考，代码自写，维持 MIT**（推荐，默认）。我们把上面五个技术点写成规格，由 Rust 侧实现。
2. **选择性复用（如玻璃管线），整体转 AGPL-3.0**：换来更快的材质落地，代价是 IsleDesk 全库开源且不可闭源商业化。
3. **双许可**：核心 MIT、`glass` 特性 AGPL 独立 crate（技术上可行，法律上需谨慎评估 AGPL 与 MIT 混链的边界）。

## 七、岛仔：功能全对齐，界面走我们的（本轮新增决策）

用户 2026-12-15 的决定，取代此前"只做行为观察"的宽松表述：

- **功能面：以岛仔为基线做全量对齐**——胶囊常驻、展开态、多任务态、通知聚合、媒体控制、日历/时钟/待办卡片、拖拽与吸附、快捷键唤起，逐条列进 §6.3 的验收清单，允许"先对齐再优化"。
- **界面面：不跟岛仔**。形态、圆角、材质、动效参数一律以 `design/` 里的 token（岛 128×48 / 320 / 360，切换 220 ms，多任务 260 ms，6 s 回落）为准。
- **实现面：不借鉴岛仔的渲染方式**（它靠截屏模糊），也不看它的内存模型（常驻 796 MB 是我们的反面教材）。
- 边界：功能对齐不等于视觉复刻，评审时以"能力清单逐条可演示 + 视觉走我们的 token"两条同时成立为准。

## 八、待入册（需要并进正文的改动）

- **ADR-009**：Lume 采用策略——只读行为参考，代码自写，维持 MIT（待用户确认是否走路线 2/3）。
- **ADR-010**：岛仔功能全对齐 + 视觉自有。
- §10 帧预算：定时器改为 per-display vblank 帧时钟（第 1 点）。
- §6.1/§6.3/§6.4：动画统一用欠阻尼弹簧闭式解（第 2 点）。
- §6.8 材质：新增"玻璃背景来源"一节，评估 WGC 采桌面（第 3 点），并写明权限与 DRM 降级。
- §6.3 岛：形变改用几何遮罩缓存（第 4 点）。
- 附录 C：新增第 7 行（本仓库）。