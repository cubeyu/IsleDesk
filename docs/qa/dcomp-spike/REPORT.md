# DComp 宿主背景刷（host backdrop）对照 spike —— 一次真机结果

- 分支 `spike/dcomp-backdrop`，基于 `4809b7d`
- 机器：Windows build **29716**（注册表 ProductName 仍是 "Windows 10 Home"，实际 build ≥ 22000），单屏 2560×1440，DPI 150%（dpi=144）
- 几何按约定写死：DIP 495×155 / 圆角 16 DIP → 物理 **743×233 / 圆角 24 px**
- 后端开关：`ISLEDESK_GLASS=dcomp|ulw`（缺省 `dcomp`）
- 二进制：`tools/spike/dcomp-glass`（独立 workspace，`windows 0.62.2` + `windows-sys 0.101`）
- 取证脚本：`tools/qa/glass-dcomp.ps1`（`SetProcessDPIAware` + `Graphics.CopyFromScreen`，不用 `cu.screenshot`）

> **§1–§5 是自研 DComp 版的一次结果，已被 §0 取代。** 自研版有三个红点（取证失效、65% 空转、QUIT 不退出）；
> §0 是移植 Muelle 之后的同一套三判据，三个红点全部清掉。看结论只需看 §0，§1 之后保留作为对照与踩坑记录。

## 0. 移植 Muelle 之后：玻璃活了、CPU 归零、能被关（本轮最新）

二进制：`tools/spike/dcomp-glass/src/bin/muelle_glass.rs`（独立 `[[bin]]`，与自研的 `main.rs` 并存）；
上游 `spikes/src/bin/spike_glass.rs` 逐段移植，几何换成我们的 495×155 DIP / 圆角 16 DIP（150% → 743×233 px / 24 px），
去掉上游的 9 个演示图标与 40×40 红方块，加 `WM_ISLEDESK_QUIT`。取证脚本 `cap.ps1` / `cap2.ps1` / `evidence.ps1`，
宿主窗口 `white-host.ps1`（DPI aware，独立进程 + 真消息循环），WGC 抓帧 `tools/spike/wgcap`。

| 项 | 上一版（自研 DComp） | 本版（移植 Muelle） | ULW 对照 |
| --- | --- | --- | --- |
| 判据一 亮度：暗底 `#0D0D0D` → 白底 `#FFFFFF` | 取证失效 0.00 → 0.00 | **57.14 → 215.97，Δ = +158.83** | 44.48 → 44.48，**Δ = 0.00**（死快照） |
| 判据一 第二组：已亮底 → 白底 | — | **207.81 → 252.75，Δ = +44.94** | — |
| 判据二 空闲 10 s CPU | 65.16% | **0.00%** | 1.72% |
| 判据二 悬停 5 s CPU（光标停在面板中心 1280,1264） | 52.50% | **0.00%** | 1.88% |
| WS（工作集） | 13.4 MB | 13.7 / 13.96 / 15.02 MB（三次采样） | 11.5 MB |
| 判据三 `SetWindowPos` | ✅ | ✅ `GetWindowRect` = 1068,1087,1811,1320（请求 1068,1087,743,233） | ✅ |
| 判据三 命中 | ✅ | ⚠ 本会话取不到：`WindowFromPoint(1440,1204)` 返回覆盖该区域的**全屏聊天窗**（`Chrome_WidgetWin_1`），不是本窗 | ✅ |
| 判据三 `WM_ISLEDESK_QUIT` | ❌ `PostMessageW` true 但进程不退 | **✅ `posted=True`，进程 4 s 内退出（`exited=True`）** | ❌ |

原始取值（脚本直出，未修饰）：

```
dark   mean=57.14  max=60
white  mean=215.97 max=255
CRITERION1 delta=158.83  (57.14 -> 215.97)
CRITERION2 idle10s cpu=0% ws=13.7 MB
CRITERION3 setwindowpos=True rect=1068,1087,1811,1320
CRITERION3 quit posted=True exited=True
CRITERION2 hover cpu=0% ws=13.96 MB
WGC --monitor: {"ok":true,"source":"monitor","w":2560,"h":1440,"mean_brightness":119.37,...}
```

### 三个红点的真因（都有实测支撑，不是推测）

1. **65% 空转的根因是 WM_PAINT 风暴，且与 brush / 视觉树 / target 全无关。**
   自研版在 `wndproc` 里自己 `BeginPaint/EndPaint`，实测 7 s 内收到 **47,327 次 `WM_PAINT`（0x000F）**，另 1,463 次 `WM_NCHITTEST`/`WM_SETCURSOR`；
   二分四组 CPU：默认 53.52%、`NONOREDIRECT` 69.14%、`NONOREDIRECT+NOCAPTURE`（纯色刷）71.68%、`NONOREDIRECT+EMPTY`（空视觉树）55.66%——
   **挂不挂 `DesktopWindowTarget` 也一样（71.88% vs 68.49%，`WM_PAINT` 53,638 vs 47,222）**。
   移植版把 `WM_PAINT` 全部交给 `DefWindowProcW`、窗口类不设背景刷后，风暴消失，CPU 0.00%。
   → 上一版"怀疑每帧重建 `CreateHostBackdropBrush`"的判断**被证伪**，那是废码自身的写法问题。
2. **QUIT 不退出是同一个根因的并发症**：`WM_QUIT` 排在数万条 `WM_PAINT` 之后，永远轮不到。风暴消除后 `0x8001` 立即生效。
3. **DComp 窗口的 GDI 截图并非天生全黑**：上一版黑，是因为 opt-in 顺序与 `is_topmost` 参数不对（`DWMWA_USE_HOSTBACKDROPBRUSH` 在 compositor 之后、`CreateDesktopWindowTarget(hwnd,false)`），
   合成树里根本没有可显示的 host backdrop 层。按移植版顺序（DWM 属性 → `Compositor::new()` → `CreateDesktopWindowTarget(hwnd,true)`）后，
   `Graphics.CopyFromScreen` 直接抓到玻璃，`wgcap --monitor` 的 WGC 帧同样能抓到（亮度 119.37，非 0）。

### 移植的四处差异（就是"墙后的答案"）

1. `DwmSetWindowAttribute(DWMWA_USE_HOSTBACKDROPBRUSH, TRUE)` 必须在建 compositor / target **之前**；
2. `CreateDesktopWindowTarget(hwnd, true)` —— 第二参 `is_topmost` 取 **true**（上一版传了 false）；
3. 不需要显式 STA `CoInitializeEx`，`CreateDispatcherQueueController(DQTYPE_THREAD_CURRENT, DQTAT_COM_NONE)` 就够；
   上一版的 `0x80070005 The caller must initialize DispatcherQueue on this thread` 是**顺序**问题，不是 apartment 问题；
4. `WM_PAINT` 一律 `DefWindowProcW`；另用 `SetWindowRgn(CreateRoundRectRgn(...))` 把输入区收成面板形状。

### 验收（用户口径）：白窗铺到 Dock 后面，Δ ≠ 0

一次干净复测，玻璃区域取 743×233 原图、内部 660×153 采样：

| 状态 | 玻璃区域亮度（0.299R+0.587G+0.114B 均值） | 截图 |
| --- | --- | --- |
| 底层窗口 `#0D0D0D`（暗） | **57.00** | `accept-dark-57.00.png` |
| 底层窗口 `#FFFFFF`（白） | **255.00** | `accept-white-255.00.png` |
| **Δ** | **+198.00** | — |

脚本直出：`dark inner mean=57` / `white inner mean=255` / `DELTA = 198`。
暗态截图里圆角 24 px 与 1 px 亮边可见，说明是合成出来的玻璃而不是"窗口不存在"。
ULW 对照在同口径下是 44.48 → 44.48（Δ=0.00），即"启动死快照"。
### 视觉证据

- `port-c1-glass-live.png` —— 面板 743×233、圆角 24 可见；**玻璃内文字被糊开，玻璃外同一行文字仍是清晰的**（同为一次 WGC 全屏帧裁剪），这就是"实时合成"的直接证据；
- `port-c1-dark-57.14.png` / `port-c1-white-215.97.png` —— 暗底 / 白底两态原图；
- `port-fullscreen-wgc.png` —— 全屏上下文（1280×720 缩放版）；
- `port-c3-moved.png` —— `SetWindowPos` 之后的新位置。

### 我为什么这么选（复盘用）

自研 DComp 已经撞了两天，且二分证明**空转与玻璃无关、与视觉树无关**——它消耗的是我自己的写法；
继续在废码上修，等价于把"我的写法"当产品。Muelle 是 MIT、同栈（Rust + `windows 0.62` + `CreateHostBackdropBrush` + `DWMWA_USE_HOSTBACKDROPBRUSH`），
已经出货，抄它等于直接拿走"墙后答案"，风险只在许可与观感两处——许可已用 `THIRD_PARTY_NOTICES.md` 落定（仓库根 LICENSE 已是 MIT），
观感由我们自己的 tokens 重做。Seelen-UI（AGPL）与 MyDockFinder（闭源）只观察行为、不碰代码。

### 自研 spike 代码处置

`tools/spike/dcomp-glass/src/main.rs`（双后端 + 二分开关）**保留但不再作为产品路径**：
它的 ULW 分支仍是"死快照"的对照证据（Δ=0.00），DComp 分支仅作反例记录。产品接线以 `muelle_glass.rs` 为底本。

`--diagnose` 实测（自研版，保留作对照）：

```
glass: dcomp (host backdrop) avail=1 host_opted_in=1 build=29716 dpi=144 panel=743x233 radius=24 energy_saver=0
```

## 对照表（一次真机采样，全部原始值，未修饰）

| 路径 | 起窗 | 判据一 白窗后玻璃是否变白 | 判据二 空闲 10 s CPU / WS | 判据二 悬停 5 s CPU / WS | 判据三 `SetWindowPos` | 判据三 命中 | 判据三 `WM_ISLEDESK_QUIT` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| DComp host backdrop | ✅ | ❌ **无法判定**（截图全黑，见 §2） | 65.16% / 13.4 MB | 52.50% / 13.5 MB | ✅ moved → (1068,1087) | ✅ `WindowFromPoint` == 本窗 | ❌ `PostMessageW` 返回 true 但进程不退出 |
| ULW 抓屏快照 | ✅ | ✅ **PASS（死快照证据成立）**：白窗前 44.48 → 白窗后 44.48，Δ=0 | 1.72% / 11.5 MB | 1.88% / 11.5 MB | ✅ moved → (1068,1087) | ✅ | ❌ 同上 |

原始 JSON：`target/qa-dcomp/dcomp-spike-report.json`；截图：`target/qa-dcomp/c1-*`、`c2-*`、`c3-*`。

## 结论（能说什么、不能说什么）

**能说的**

1. DComp 路线在本机能建窗、能挂 `DesktopWindowTarget`、`DWMWA_USE_HOSTBACKDROPBRUSH` 申请成功（`host_opted_in=1`），**没有崩**。关键前置是 `CreateDispatcherQueueController`（`DQTYPE_THREAD_CURRENT` + `DQTAT_COM_STA`）+ STA `CoInitializeEx`，缺了直接 `0x80070005 The caller must initialize DispatcherQueue on this thread`。
2. 工厂不在 `DesktopWindowTarget` 的静态方法上，走 `ICompositorDesktopInterop::CreateDesktopWindowTarget(hwnd, is_topmost)`（`windows::Win32::System::WinRT::Composition`）。
3. ULW 路径的「启动死快照」被**定量**证实：白窗铺到后面后玻璃区域亮度 44.48 → 44.48，**Δ = 0.00**（图像未变）。
4. 交互三条里两条过：`SetWindowPos` 移动后 `GetWindowRect` 精确到位 (1068,1087)；`WindowFromPoint` 命中的就是本窗（没穿透）。

**不能说 / 卡住的**

1. **判据一在 DComp 路径上无法用既定截图方式判定**：`WS_EX_NOREDIRECTIONBITMAP` 的窗口不进 GDI 截屏管线，`CopyFromScreen` 抓到的是一整片黑（亮度 0.0，前后都是 0）。这不是"玻璃没跟随"，是**取证手段失效**。要判它只能换 `Windows.Graphics.Capture`（DWM 合成后的帧）或 DWM 缩略图。
2. **判据二 DComp 的 CPU 数不可信**：空闲 65% 与我预期（静止不应占 CPU）不符。已排除"无条件 16 ms 定时器"这一条（改成只在悬停时 `SetTimer`、离开 `KillTimer`），改完复测仍 65%，说明还有别的空转源没定位（怀疑 `CreateHostBackdropBrush` 的 backdrop 层在 `WS_EX_NOREDIRECTIONBITMAP` 下每帧重合成，或我 16 ms 定时器在悬停残留后没彻底停）。**这个数不能拿去比性能**。
3. **`WM_ISLEDESK_QUIT` 两条路径都不退出**：`PostMessageW(hwnd, 0x8001)` 返回 true，但进程既不退出也没有打日志里的 `quit:` 分支（说明消息没进到我的 `wndproc` 分支），原因未定位。
4. 白窗用的是脚本内 WinForms 白 Form（不是 mspaint/看图），因为本机 `mspaint` 按进程名轮询句柄不稳定。

## 若要接进产品（接口级）

```rust
// 新增（isle-win32）
pub enum GlassBackend { Dcomp, Ulw }
pub struct GlassSession { /* compositor / target / root / dq / snapshot */ }
impl GlassSession {
    pub fn init(hwnd: isle_win32::RawHandle, panel_dip: (f32, f32), corner_dip: f32, backend: GlassBackend) -> Result<Self, GlassError>;
    pub fn on_move(&mut self, x: i32, y: i32);       // ULW 才需要重贴；dcomp 走合成
    pub fn downgrade_if_disabled(&mut self) -> bool; // 节能模式 / 系统透明关闭 → 回落
}
```

- 窗口样式：dcomp 需要 `WS_EX_NOREDIRECTIONBITMAP`，**不能** `WS_EX_LAYERED`；两者都不要 `WS_EX_TRANSPARENT`（否则命中测试穿透）。
- Cargo feature：`UI_Composition`、`UI_Composition_Desktop`、`Win32_System_WinRT_Composition`、`Win32_System_WinRT`（DispatcherQueue）、`Win32_Graphics_Dwm`、`System`。
- 降级判据：`GetSystemPowerStatus().SystemStatusFlag == 1`（节能模式）或 `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency == 0`。
- Muelle 的两个坑：节能模式会禁掉 host backdrop brush（必须降级）；Win10 在活 composition HWND 上重复调 `SetWindowCompositionAttribute` 会 AV 崩 `dwmcore.dll`（本 spike 的 dcomp 路径完全不调它）。

## 复现

```powershell
$env:RUSTUP_TOOLCHAIN='stable-x86_64-pc-windows-gnu'
$env:PATH="C:\Users\cubeyu\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:USERPROFILE\.cargo\bin;$env:PATH"
cd tools\spike\dcomp-glass; cargo build --release
pwsh -NoProfile -File tools\qa\glass-dcomp.ps1 -OutDir target\qa-dcomp
```