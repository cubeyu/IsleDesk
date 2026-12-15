# DComp 宿主背景刷（host backdrop）对照 spike —— 一次真机结果

- 分支 `spike/dcomp-backdrop`，基于 `4809b7d`
- 机器：Windows build **29716**（注册表 ProductName 仍是 "Windows 10 Home"，实际 build ≥ 22000），单屏 2560×1440，DPI 150%（dpi=144）
- 几何按约定写死：DIP 495×155 / 圆角 16 DIP → 物理 **743×233 / 圆角 24 px**
- 后端开关：`ISLEDESK_GLASS=dcomp|ulw`（缺省 `dcomp`）
- 二进制：`tools/spike/dcomp-glass`（独立 workspace，`windows 0.62.2` + `windows-sys 0.101`）
- 取证脚本：`tools/qa/glass-dcomp.ps1`（`SetProcessDPIAware` + `Graphics.CopyFromScreen`，不用 `cu.screenshot`）

`--diagnose` 实测：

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