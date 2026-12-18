//! Dock 表面：**一个独立的分层窗口**，不是一个画在全屏图上的矩形。
//!
//! 为什么必须是独立窗口（架构红线，别滑回去）：v0.0.5 把 Dock / 岛 / 顶栏 / 台前调度
//! 全画进一张 `WS_EX_TRANSPARENT` 全屏图，结果没有窗口句柄 → 没有命中测试 → 点不动
//! → 没有独立玻璃（后景进不来，Δ=0）→ 退不出。产品退化成一张壁纸。
//!
//! 本模块的做法：
//! - 独立 `WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`
//! - 几何全部由「实际屏幕尺寸 + 实际 DPI」算（`isle_core::dock::Shell`），本文件不再持有像素常量；
//!   2560×1440@144 DPI 下与 M3/M5 实测逐值相同（`isle-core` 的 `shell_tests` 钉死）
//! - 背景是**采集桌面再合成**的玻璃（`apps::capture_screen` → `glass::render_plate`），
//!   不是壁纸模糊，也不是纯色块；**只在窗口不可见时采**（首帧前那一次），所以玻璃里
//!   不会出现自己，也就不需要用 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` 把自己
//!   从抓屏里摘掉——那个 API 会让窗口在截图/录屏里整块消失，验收根本取不到证据
//! - 图标走 `appicons::app_icon`，取不到真图标才落占位，且占位**画成描边方块而不是彩色块**
//! - 命中：按几何算每格矩形（不写死单点），`WM_LBUTTONUP` 起进程，`WM_RBUTTONUP` 弹菜单
//! - `WM_PAINT` 一律交 `DefWindowProcW`：本窗口只用 `UpdateLayeredWindow` 出画，
//!   自己处理 WM_PAINT 会变成 7 秒 4.7 万次重绘、CPU 50%+ 的那个坑
//!
//! 关于 `WS_EX_NOREDIRECTIONBITMAP`：它和 `UpdateLayeredWindow` 不共存（没有重定向表面
//! 就没有 ULW 的目标位图），本版走 ULW，故不设该位；等 M2 换 DComp 背景刷时再加上，
//! 那时玻璃才是"后景实时进面板"的 DComp 合成，而不是采样式。

#![cfg(windows)]

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, ShowWindow, TrackPopupMenu, TranslateMessage, GWLP_USERDATA, MSG,
    SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DESTROY, WM_DISPLAYCHANGE, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use isle_core::dock::elastic::Band;
use isle_core::glass::{PanelSpec, Params, Plate, Sample};
use isle_core::pix::{Img, ImgMut};
use isle_core::tokens::MaterialKind;

mod preview;
pub use preview::Preview;

/// Dock 外观的运行时几何：屏幕尺寸 + DPI → 窗口 / 底板 / 图标行 / 玻璃采样板。
///
/// 以前这里是十来个 144 DPI 的像素常量（`PANEL_X = 794`、`DIB_W = 1020`…）：换块屏或换个
/// 缩放比例全错，而且每个新表面只能照着抄一遍同样的硬编码。现在几何只有一个源 ——
/// `isle_core::dock::Shell::for_screen(屏宽, 屏高, DPI)`；2560×1440@144 DPI 下它与
/// M3/M5 真机实测逐值相同。本文件里剩下的数字只有「DIP 定义」和单测里的期望值。
type Dims = isle_core::dock::Shell;

// ---------------------------------------------------------------------------
// 鱼眼：闭式解弹性带
//
// 数学部分已经在 `isle_core::dock::elastic` 里（`falloff` = 1−3u²+2u³、
// `falloff_integral` = u−u³+u⁴/2、`Band::with_focus` 用二分反解幅度），
// 这里只做"把冻结几何喂给它、把结果画出来"。
//
// 旧做法是"给悬停格乘一个倍率、以**静止中心**为锚点长大"——邻居中心不动，
// 那不是鱼眼，是"中间那格变胖"。现在整行当成绕指针拉伸的橡皮带：
// 指针处局部倍率最大，邻居被**推开**，半径外的位移保留（橡皮带不回缩），
// 行被拉长 → 底板跟着变宽并居中。
// ---------------------------------------------------------------------------

// 图标行宽（3 格 + 2 间距）、行在底板内的居中位置、鱼眼半径与峰值倍率都在 `Dims` 里
// （`row_w` / `row_left()` / `magnify_range` / `magnify_max_scale()`），这里不再重复定义。
/// 规范几何（窗口矩形，物理像素）：`isled-kernel` 算重排基准用。
/// 与开窗时用的是同一个 `Dims`，不另写公式。
pub fn nominal_rect(screen_w: i32, screen_h: i32, dpi: u32) -> (i32, i32, i32, i32) {
    Dims::for_screen(screen_w, screen_h, dpi).window_rect()
}

pub const CLASS_NAME: &str = "IsleDeskDockSurface";
const CLASS: &str = CLASS_NAME;

/// `TrackMouseEvent` 与 `WM_MOUSELEAVE` 在 windows-sys 里挂在未启用的 feature 下。
/// 为一个函数多开一个 feature 门不划算，这里直接声明（与 winuser.h 一致）。
#[repr(C)]
struct TrackMouseEventIn {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: HWND,
    dw_hover_time: u32,
}

#[link(name = "user32")]
extern "system" {
    fn TrackMouseEvent(lptme: *mut TrackMouseEventIn) -> i32;
}

const TME_LEAVE: u32 = 0x0000_0002;
const WM_MOUSELEAVE: u32 = 0x02A3;

// ---------------------------------------------------------------------------
// 重采样节奏（M2：玻璃要"活"）
//
// 三条硬约束，逐条对上踩过的坑：
// 1. **不做每帧/每秒重采**——那是拿 CPU 换画面，反面教材是 7 秒 47,327 次 WM_PAINT、
//    CPU 53–72%。所以只在"后景可能变了"时采，且两次采样之间有最小间隔。
// 2. **不做无脑轮询重采**——轮询只做**不看像素的廉价状态比对**（前台窗口句柄 + 它的矩形），
//    状态没变就一个像素都不抓。
// 3. **不许再用 `WDA_EXCLUDEFROMCAPTURE`**——它会把窗口从用户截图/录屏里整块抹掉。
//    采样时窗口怎么"不当自己"的见 `resample_visible`。
// ---------------------------------------------------------------------------

/// 掉帧守卫：两次重采样之间至少隔这么久（毫秒）。
const MIN_RESAMPLE_GAP_MS: u64 = 300;
/// 去抖：收到变更信号后等这么久再采，把突发变更合并成一次（毫秒）。
const DEBOUNCE_MS: u32 = 200;
/// 轮询周期：只比状态，不抓屏（毫秒）。
const POLL_MS: u32 = 400;
const TIMER_POLL: usize = 1;
const TIMER_DEBOUNCE: usize = 2;
/// 悬停缓动帧定时器（16 ms 一帧）。
const TIMER_HOVER: usize = 3;
const HOVER_FRAME_MS: u32 = 16;

/// 自定义消息：WinEvent 回调只负责 `PostMessage` 这一下，真正安排重采样在窗口线程里做。
const WM_ISLEDESK_BACKDROP: u32 = 0x0400 + 7; // WM_APP + 7

// WinEvent 钩子（不引 `Win32_UI_Accessibility` feature，直接声明，与 winuser.h 一致）
type Wineventproc = Option<
    unsafe extern "system" fn(
        hook: isize,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        thread: u32,
        time: u32,
    ),
>;

#[link(name = "user32")]
extern "system" {
    fn SetWinEventHook(
        event_min: u32,
        event_max: u32,
        module: isize,
        proc_: Wineventproc,
        pid: u32,
        tid: u32,
        flags: u32,
    ) -> isize;
    fn UnhookWinEvent(hook: isize) -> i32;
}

/// `EVENT_SYSTEM_FOREGROUND`：前台窗口换了。
const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
/// `EVENT_OBJECT_LOCATIONCHANGE`：某个窗口移动/改尺寸（拖窗口、最大化就是这个）。
const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
/// `OBJID_WINDOW`：上面那个事件的 `idObject`，只要顶层窗口本体，不关心里面的子元素。
const OBJID_WINDOW: i32 = 0;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;

// 线程级 DPI 感知：进程级 `SetProcessDpiAwarenessContext` 若早被别处设过（或被
// 清单锁死）就会静默失败，此时窗口坐标会被 DPI 虚拟化缩放——**实测过**：在 150%
// 缩放的 2560×1440 上按物理 (794, 1314)×972×96 提交，窗口实际落在
// (529, 876)、尺寸 648×64，正好是 ÷1.5，于是窗口跑到屏幕外、看不见也点不到。
// 线程级 API 可以盖过进程级默认值，所以这里显式设一次。
#[link(name = "user32")]
extern "system" {
    fn SetThreadDpiAwarenessContext(ctx: isize) -> isize;
}
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;

/// 屏幕物理宽（诊断用：虚拟化时这里会报 1707 而不是 2560）。
fn screen_w() -> i32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
    }
    const SM_CXSCREEN: i32 = 0;
    unsafe { GetSystemMetrics(SM_CXSCREEN) }
}

/// Dock 上的一格。
#[derive(Clone, Copy)]
struct Slot {
    key: &'static str,
    /// 起进程用的目标（`ShellExecuteW` 的 file 参数）。
    launch: &'static str,
    /// 悬停时要预览哪个进程的窗口（小写 exe 名）；空串 = 没有对应窗口类目标。
    exe: &'static str,
}

/// 三格真图标（M1 验收要求"三个真图标"，都在本机常见路径上）。
const SLOTS: [Slot; 3] = [
    Slot {
        key: "notepad",
        launch: "notepad.exe",
        exe: "notepad.exe",
    },
    Slot {
        key: "explorer",
        launch: "explorer.exe",
        exe: "explorer.exe",
    },
    Slot {
        key: "settings",
        launch: "ms-settings:",
        exe: "",
    },
];

// ---------------------------------------------------------------------------
// 几何
// ---------------------------------------------------------------------------

/// 一次布局的结果，坐标全部是 **DIB 坐标**（窗口坐标 = 屏幕坐标 − `Dims::win_x/win_y`）。
#[derive(Clone, Copy, Debug)]
struct Geo {
    /// 底板在 DIB 里的 x 与宽度（悬停时变宽、左右对称）
    panel_x: i32,
    panel_w: i32,
    /// 每格图标的矩形（x, y, w, h）
    tiles: [(i32, i32, i32, i32); 3],
}

impl Geo {
    /// 静止态布局（不悬停）。
    fn rest(sh: &Dims) -> Self {
        Self::compute(sh, None)
    }

    /// 悬停态布局。`hover = (格号, 指针在 **DIB** 里的 x)`。
    ///
    /// 关键约束：**指针下面那一点必须还是它自己**。底板变宽时面板左边界会往左移，所以
    /// "指针的行坐标"没法一次算准；这里用不动点迭代反解锚点：先猜锚点 → 得到 span →
    /// 用 `Band::map` 的单调性二分反解"哪个行坐标会被映射到指针对应的屏幕偏移" → 再迭代。
    /// 4 轮就收敛（每轮误差缩小一个量级）。
    fn compute(sh: &Dims, hover: Option<(usize, f64)>) -> Self {
        Self::compute_once(sh, hover, 1.0)
    }

    /// `amp` = 悬停缓动的幅度：`0` 逐值等于静止几何，`1` 逐值等于 M3 实测的悬停稳态。
    ///
    /// 缓动只乘在"相对静止态的那一份放大"上（`scale = 1 + (MAX-1)*amp`、底板多宽出来的那一份
    /// 也跟着 `amp` 走），所以到目标值后几何与缓动前**逐值相同**。
    fn compute_once(sh: &Dims, hover: Option<(usize, f64)>, amp: f64) -> Self {
        let amp = if hover.is_some() {
            amp.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let hover = if amp > 0.0 { hover } else { None };
        let icon_y = sh.pad_y + (sh.panel_h - sh.icon) / 2;
        let row_w = f64::from(sh.row_w);
        let focus = hover.map(|(i, _)| {
            let l = i as f64 * f64::from(sh.icon + sh.gap);
            (l, l + f64::from(sh.icon))
        });

        // 指针对"底板中心"的偏移（底板在屏幕居中，所以这就是屏幕上的横向偏移）
        let target = hover.map_or(0.0, |(_, px)| px - f64::from(sh.dib_w) / 2.0);
        let make = |anchor: f64| {
            Band::with_focus(
                row_w,
                anchor.clamp(0.0, row_w),
                1.0 + (sh.magnify_max_scale() - 1.0) * amp,
                f64::from(sh.magnify_range),
                focus,
            )
        };

        let mut anchor = row_w / 2.0 + target;
        let mut band = make(anchor);
        if hover.is_some() {
            for _ in 0..4 {
                let span = (band.map(row_w) - band.map(0.0)).max(1.0);
                let want = (target + span / 2.0).clamp(0.0, span);
                // map 严格单调 → 二分反解
                let (mut lo, mut hi) = (0.0_f64, row_w);
                for _ in 0..26 {
                    let mid = 0.5 * (lo + hi);
                    if band.map(mid) < want {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                anchor = 0.5 * (lo + hi);
                band = make(anchor);
            }
        }

        // 行被拉长多少，底板就宽多少（不是把邻居压小去付费），底板左右对称变宽。
        let span = (band.map(row_w) - band.map(0.0)).max(1.0);
        let panel_w = (f64::from(sh.panel_w) + span - row_w)
            .round()
            .clamp(f64::from(sh.panel_w), f64::from(sh.dib_w)) as i32;
        let panel_x = (sh.dib_w - panel_w) / 2;
        // 行在（变宽后的）底板里居中：底板多宽出来，行左端就往左挪一半。
        let row_left = f64::from(panel_x) + (f64::from(panel_w) - span) * 0.5;

        let mut tiles = [(0, 0, 0, 0); 3];
        for (i, tile) in tiles.iter_mut().enumerate() {
            let base_l = i as f64 * f64::from(sh.icon + sh.gap);
            let base_r = base_l + f64::from(sh.icon);
            // 一次闭式映射到位移后的左右边（不累加、不猜邻居权重，所以不会累积误差/重叠）。
            let l = (row_left + band.map(base_l)).round() as i32;
            let r = (row_left + band.map(base_r)).round() as i32;
            let size = (r - l).clamp(sh.icon, sh.icon_hover);
            let cx = (l + r) / 2;
            // 竖直方向：底边对齐静止态底边，放大的往上长（macOS 也是往上长）。
            let bottom = icon_y + sh.icon;
            *tile = (cx - size / 2, bottom - size, size, size);
        }

        Self {
            panel_x,
            panel_w,
            tiles,
        }
    }

    /// DIB 坐标点落在哪一格。用"离哪个格中心最近且在格宽/2 + 半间距 内"判定，
    /// 这样格宽随鱼眼变化时命中区自动跟着变，不会出现"图放大但命中区还是老位置"。
    fn hit(&self, sh: &Dims, x: i32, y: i32) -> Option<usize> {
        if !(sh.pad_y - sh.hit_pad..sh.pad_y + sh.panel_h + sh.hit_pad).contains(&y) {
            return None;
        }
        let mut best: Option<(i32, usize)> = None;
        for (i, t) in self.tiles.iter().enumerate() {
            let cx = t.0 + t.2 / 2;
            let d = (x - cx).abs();
            if d <= t.2 / 2 + sh.hit_pad && best.map_or(true, |(bd, _)| d < bd) {
                best = Some((d, i));
            }
        }
        best.map(|(_, i)| i)
    }

    /// 每格图标中心 x（诊断/取证用）。
    fn centers(&self) -> [i32; 3] {
        [
            self.tiles[0].0 + self.tiles[0].2 / 2,
            self.tiles[1].0 + self.tiles[1].2 / 2,
            self.tiles[2].0 + self.tiles[2].2 / 2,
        ]
    }
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct DockState {
    dib: isle_win32::surface::Dib,
    /// 外壳几何（窗口 / 底板 / 图标行 / 采样板）：全部由屏幕尺寸 + DPI 算出，改分辨率后就地重算。
    shell: Dims,
    /// 合成好的玻璃板（**最宽**面板尺寸，预乘 BGRA）。画的时候按当前底板宽度居中裁切，
    /// 这样悬停变宽时不需要重新抓屏/重新合成，只是换个裁切窗口。`None` = 采样失败。
    plate: Option<Plate>,
    /// 最近一次抓到的桌面原始像素 `(w, h, bgra)`，诊断与"下次不用模型直接重描"用。
    last_capture: Option<(i32, i32, Vec<u32>)>,
    /// 常规尺寸 / 悬停尺寸的真图标；`None` = 本机没装，落占位。
    icons: [Option<isle_win32::appicons::IconBitmap>; 3],
    icons_hover: [Option<isle_win32::appicons::IconBitmap>; 3],
    /// 当前悬停格 + 指针位置 → 鱼眼布局。
    hover: Option<usize>,
    /// 悬停缓动幅度（0 = 静止几何，1 = 悬停稳态）；只乘在"相对静止态的那一份放大"上。
    hover_amp: f64,
    /// 本次缓动的起点 / 终点 / 起始时刻，用于按真实时间插值。
    hover_from: f64,
    hover_to: f64,
    hover_t0: u64,
    /// 指针在面板内的 x（浮点，鱼眼要连续跟着走）。
    pointer_x: f64,
    /// 当前布局（画与命中都用它，保证"看到的"就是"点得到的"）。
    geo: Geo,
    /// 悬停缩略图（真抓窗口画面）。`None` = 没建起来，降级为不弹。
    preview: Option<Preview>,
    /// 是否已向系统登记过 `TME_LEAVE`（每次进入窗口只需要登记一次）。
    tracking_leave: bool,
    /// 玻璃采样是否成功（诊断用，`--dock` 时会打到 stdout）。
    glass_ok: bool,
    /// 上一次重采样的时刻（`monotonic_ms`），用于"两次采样至少隔 `MIN_RESAMPLE_GAP_MS`"。
    last_resample_ms: u64,
    /// 累计重采样次数（诊断用：能看出有没有变成重绘风暴）。
    resample_count: u32,
    /// 上一次轮询看到的后景状态：(前台窗口句柄, 左, 上, 宽, 高)。
    last_backdrop_sig: (isize, i32, i32, i32, i32),
    /// 两个 WinEvent 钩子（前台切换 / 窗口移动改尺寸）；0 = 没装上。
    hook_foreground: isize,
    hook_location: isize,
}

fn class_wide() -> Vec<u16> {
    CLASS.encode_utf16().chain([0u16]).collect()
}

// ---------------------------------------------------------------------------
// 像素合成
// ---------------------------------------------------------------------------

/// 把一块预乘 BGRA **缩放着**贴到另一块预乘 BGRA 上（双线性；图标要从 112 → 实际格宽）。
///
/// 缓冲与宽高走 [`Img`] / [`ImgMut`]：`ox` / `oy` 是落点，`tw` / `th` 是目标格尺寸。
pub(crate) fn blit_scaled_over(
    dst: &mut ImgMut<'_, u32>,
    src: Img<'_, u32>,
    ox: i32,
    oy: i32,
    tw: i32,
    th: i32,
) {
    let (dw, dh) = (dst.w(), dst.h());
    let dst = dst.as_px_mut();
    let (sw, sh) = (src.w(), src.h());
    let src = src.as_px();
    if sw <= 0 || sh <= 0 || tw <= 0 || th <= 0 {
        return;
    }
    for ty in 0..th {
        let dy = oy + ty;
        if dy < 0 || dy >= dh {
            continue;
        }
        let fy = (ty as f32 + 0.5) * sh as f32 / th as f32 - 0.5;
        let y0 = fy.floor().max(0.0) as i32;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        for tx in 0..tw {
            let dx = ox + tx;
            if dx < 0 || dx >= dw {
                continue;
            }
            let fx = (tx as f32 + 0.5) * sw as f32 / tw as f32 - 0.5;
            let x0 = fx.floor().max(0.0) as i32;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let p00 = src[(y0 * sw + x0) as usize];
            let p10 = src[(y0 * sw + x1) as usize];
            let p01 = src[(y1 * sw + x0) as usize];
            let p11 = src[(y1 * sw + x1) as usize];
            let mut out = 0u32;
            for ch in [0u32, 8, 16, 24] {
                let c00 = ((p00 >> ch) & 0xFF) as f32;
                let c10 = ((p10 >> ch) & 0xFF) as f32;
                let c01 = ((p01 >> ch) & 0xFF) as f32;
                let c11 = ((p11 >> ch) & 0xFF) as f32;
                let top = c00 + (c10 - c00) * wx;
                let bot = c01 + (c11 - c01) * wx;
                let v = (top + (bot - top) * wy).round().clamp(0.0, 255.0) as u32;
                out |= v << ch;
            }
            // 预乘 alpha 上做线性插值；再按 over 合成到目标。
            let sa = (out >> 24) & 0xFF;
            if sa == 0 {
                continue;
            }
            let d = &mut dst[(dy * dw + dx) as usize];
            if sa == 255 {
                *d = out;
                continue;
            }
            let inv = 255 - sa;
            let mix = |s: u32, dc: u32| (s + (dc * inv + 127) / 255).min(255);
            let r2 = mix((out >> 16) & 0xFF, (*d >> 16) & 0xFF);
            let g2 = mix((out >> 8) & 0xFF, (*d >> 8) & 0xFF);
            let b2 = mix(out & 0xFF, *d & 0xFF);
            let a2 = mix(sa, (*d >> 24) & 0xFF);
            *d = (a2 << 24) | (r2 << 16) | (g2 << 8) | b2;
        }
    }
}

/// 圆角裁剪：把矩形区域内、落在圆角之外的像素 alpha 乘 0（预乘 → 四通道一起乘）。
///
/// 为什么不用"直接渲染一块当前宽度的玻璃板"：底板宽度随指针连续变化，
/// 每变 1 px 就重新 `render_plate` 一次会把悬停拖动拖成卡顿。这里改成
/// **按最宽宽度合成一次**，画的时候居中裁切 + 圆角遮罩，成本只是拷像素。
fn clip_round_rect(dst: &mut ImgMut<'_, u32>, x0: i32, y0: i32, w: i32, h: i32, radius: i32) {
    let (dw, dh) = (dst.w(), dst.h());
    let dst = dst.as_px_mut();
    let r = radius.max(0).min(w / 2).min(h / 2);
    for y in 0..h {
        let ty = y0 + y;
        if ty < 0 || ty >= dh {
            continue;
        }
        for x in 0..w {
            // 只有四角附近需要判圆
            let in_corner_x = x < r || x >= w - r;
            let in_corner_y = y < r || y >= h - r;
            if !(in_corner_x && in_corner_y) {
                continue;
            }
            let ccx = if x < r { r } else { w - r - 1 };
            let ccy = if y < r { r } else { h - r - 1 };
            let dx = x - ccx;
            let dy = y - ccy;
            if dx * dx + dy * dy <= r * r {
                continue;
            }
            let tx = x0 + x;
            if tx < 0 || tx >= dw {
                continue;
            }
            dst[(ty * dw + tx) as usize] = 0;
        }
    }
}

/// 把一块预乘 BGRA 贴到另一块预乘 BGRA 上（`src over dst`）。
pub(crate) fn blit_over(dst: &mut ImgMut<'_, u32>, src: Img<'_, u32>, ox: i32, oy: i32) {
    let (dw, dh) = (dst.w(), dst.h());
    let dst = dst.as_px_mut();
    let (sw, sh) = (src.w(), src.h());
    let src = src.as_px();
    for y in 0..sh {
        let ty = oy + y;
        if ty < 0 || ty >= dh {
            continue;
        }
        for x in 0..sw {
            let tx = ox + x;
            if tx < 0 || tx >= dw {
                continue;
            }
            let s = src[(y * sw + x) as usize];
            let sa = (s >> 24) & 0xFF;
            if sa == 0 {
                continue;
            }
            let d = &mut dst[(ty * dw + tx) as usize];
            if sa == 255 {
                *d = s;
                continue;
            }
            let inv = 255 - sa;
            let mix = |sc: u32, dc: u32| -> u32 {
                let v = sc + (dc * inv + 127) / 255;
                v.min(255)
            };
            let r = mix((s >> 16) & 0xFF, (*d >> 16) & 0xFF);
            let g = mix((s >> 8) & 0xFF, (*d >> 8) & 0xFF);
            let b = mix(s & 0xFF, *d & 0xFF);
            let a = mix(sa, (*d >> 24) & 0xFF);
            *d = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
}

/// 圆角实心块（用于悬停高亮底板与占位图标）。
pub(crate) fn fill_round_rect(
    dst: &mut ImgMut<'_, u32>,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    radius: i32,
    color: u32,
) {
    let (dw, dh) = (dst.w(), dst.h());
    let dst = dst.as_px_mut();
    let r = radius.max(0).min(w / 2).min(h / 2);
    for y in 0..h {
        let ty = y0 + y;
        if ty < 0 || ty >= dh {
            continue;
        }
        for x in 0..w {
            let tx = x0 + x;
            if tx < 0 || tx >= dw {
                continue;
            }
            // 四角圆：到圆心的距离超过半径就跳过。
            let mut inside = true;
            let cx = if x < r {
                Some((r, r))
            } else if x >= w - r {
                Some((w - r - 1, r))
            } else {
                None
            };
            if let Some((ccx, _)) = cx {
                let cy = if y < r {
                    Some(r)
                } else if y >= h - r {
                    Some(h - r - 1)
                } else {
                    None
                };
                if let Some(cyv) = cy {
                    let dx = x - ccx;
                    let dy = y - cyv;
                    if dx * dx + dy * dy > r * r {
                        inside = false;
                    }
                }
            }
            if inside {
                let d = &mut dst[(ty * dw + tx) as usize];
                let a = (color >> 24) & 0xFF;
                if a == 255 {
                    *d = color;
                } else {
                    let inv = 255 - a;
                    let sc = |c: u32| (c * a + 127) / 255;
                    let mix = |s: u32, dc: u32| (s + (dc * inv + 127) / 255).min(255);
                    let r2 = mix(sc((color >> 16) & 0xFF), (*d >> 16) & 0xFF);
                    let g2 = mix(sc((color >> 8) & 0xFF), (*d >> 8) & 0xFF);
                    let b2 = mix(sc(color & 0xFF), *d & 0xFF);
                    let a2 = mix(a, (*d >> 24) & 0xFF);
                    *d = (a2 << 24) | (r2 << 16) | (g2 << 8) | b2;
                }
            }
        }
    }
}

/// 采一次桌面（覆盖**最宽**底板 + 折射外扩）并合成玻璃板。失败返回 `None`。
///
/// 采样区按最宽底板算：悬停时底板会变宽，如果每次变宽都重新抓屏+合成，
/// 悬停拖动就会变成"每帧十几毫秒"的卡顿。这里一次采到最宽，画的时候居中裁切。
/// 采样区左上角 + 原始 BGRA 像素（取证与调试用）。
type SampleShot = (i32, i32, Vec<u32>);

fn capture_and_build_plate(sh: &Dims) -> (Option<Plate>, Option<SampleShot>) {
    let (sx, sy, sw, bh) = sh.sample_rect();
    let Some(bgra) = isle_win32::apps::capture_screen(sx, sy, sw, bh) else {
        return (None, None);
    };
    if bgra.len() != (sw * bh) as usize {
        return (None, None);
    }
    let sample = Sample::new(sw, bh, bgra.clone(), isle_win32::glass::monotonic_ms());
    // 玻璃参数里的 DPI 以前写死 144：在 100% 的屏上这条会改折射强度与模糊核。
    let params = Params::resolve(MaterialKind::LiquidGlass, false, sh.dpi, None);
    let spec = PanelSpec {
        inset: sh.sample_band,
        // 圆角仍是设计 token（16 DIP），px 值由 Dims::radius 按 DPI 算。
        radius_dip: isle_core::tokens::size::DOCK_RADIUS,
    };
    (
        isle_core::glass::render_plate(&sample, &params, &spec),
        Some((sw, bh, bgra)),
    )
}

/// 重画整块面板并提交到窗口。所有坐标用当前布局 `st.geo`，命中测试与画面同源。
fn paint(hwnd: HWND, st: &mut DockState) {
    let sh = st.shell;
    let w = st.dib.width();
    let h = st.dib.height();
    let geo = st.geo;

    // 1) 底板：从"最宽玻璃板"里居中裁出当前宽度，再按圆角裁掉四角。
    {
        let mut cv = {
            let px = st.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
            ImgMut::new(px, w, h)
        };
        let mut drew_glass = false;
        if let Some(plate) = st.plate.as_ref() {
            let crop_w = geo.panel_w.min(plate.w);
            let ox = (plate.w - crop_w) / 2;
            if plate.h == sh.panel_h && crop_w > 0 {
                let px = cv.as_px_mut();
                for y in 0..sh.panel_h {
                    let src = (y * plate.w + ox) as usize;
                    for x in 0..crop_w {
                        let tx = geo.panel_x + x;
                        let ty = sh.pad_y + y;
                        if tx < 0 || tx >= w || ty < 0 || ty >= h {
                            continue;
                        }
                        px[(ty * w + tx) as usize] = plate.bgra[src + x as usize];
                    }
                }
                clip_round_rect(
                    &mut cv,
                    geo.panel_x,
                    sh.pad_y,
                    crop_w,
                    sh.panel_h,
                    sh.radius,
                );
                drew_glass = true;
            }
        }
        if !drew_glass {
            // 采样失败：画半透明深色圆角板（带描边感，但**不冒充玻璃**）。诊断行会写"采样失败"。
            fill_round_rect(
                &mut cv,
                geo.panel_x,
                sh.pad_y,
                geo.panel_w,
                sh.panel_h,
                sh.radius,
                0xB4_20_24_2E,
            );
        }
    }

    // 2) 图标：按鱼眼算出来的格宽缩放贴上去（格宽 >96 用 112 的位图，否则用 90 的，
    //    再双线性缩到实际格宽 —— 邻居格因此是"被推开 + 微放大"，不是"中心不动只变大"）。
    for i in 0..st.geo.tiles.len() {
        let (tx, ty, tw, th) = st.geo.tiles[i];
        let src = if tw > sh.icon + 6 {
            st.icons_hover[i].as_ref()
        } else {
            st.icons[i].as_ref()
        };
        match src {
            Some(bmp) if bmp.w > 0 && bmp.h > 0 => {
                let mut cv = ImgMut::new(st.dib.pixels(), w, h);
                blit_scaled_over(&mut cv, Img::new(&bmp.px, bmp.w, bmp.h), tx, ty, tw, th);
            }
            _ => {
                // 本机没装这个程序：画一个空描边方块，明确是"取不到"，不是彩色方块冒充。
                let mut cv = ImgMut::new(st.dib.pixels(), w, h);
                fill_round_rect(&mut cv, tx, ty, tw, th, 14, 0x33_FF_FF_FF);
            }
        }
    }

    let _ = isle_win32::surface::present(hwnd as isize, &st.dib, sh.win_x, sh.win_y);
}

/// 采一次玻璃 + 重画（窗口**不可见**时用；首帧走这条）。
fn repaint_all(hwnd: HWND, st: &mut DockState) {
    let (plate, capture) = capture_and_build_plate(&st.shell);
    st.plate = plate;
    st.last_capture = capture;
    st.glass_ok = st.plate.is_some();
    st.last_resample_ms = isle_win32::glass::monotonic_ms();
    paint(hwnd, st);
}

/// 屏幕尺寸 / DPI 变了（`WM_DISPLAYCHANGE`）：重算外壳，必要时重建 DIB 与真图标，再换回画面。
///
/// 为什么要重建 DIB：缓冲尺寸本身就随 DPI 变（144 DPI 是 1020×136，96 DPI 是 681×90），
/// 沿用旧缓冲会让 `present` 把旧尺寸的图按新窗口提交。屏幕没变时这里什么都不做。
fn regear(hwnd: HWND, st: &mut DockState) {
    let info = isle_win32::apps::screen_info(hwnd as isize);
    let sh = Dims::for_screen(info.monitor.2, info.monitor.3, info.dpi)
        .with_origin(info.monitor.0, info.monitor.1);
    if sh == st.shell {
        return;
    }
    println!(
        "dock: 屏幕/DPI 变化 → 重算外壳 屏 {}×{} dpi={} 窗口 {}×{} @ ({}, {}) 面板 {}×{} @ ({}, {})",
        info.monitor.2,
        info.monitor.3,
        info.dpi,
        sh.dib_w,
        sh.dib_h,
        sh.win_x,
        sh.win_y,
        sh.panel_w,
        sh.panel_h,
        sh.panel_screen_x,
        sh.panel_screen_y
    );
    if sh.icon != st.shell.icon || sh.icon_hover != st.shell.icon_hover {
        for (i, slot) in SLOTS.iter().enumerate() {
            st.icons[i] = isle_win32::appicons::app_icon(slot.key, sh.icon);
            st.icons_hover[i] = isle_win32::appicons::app_icon(slot.key, sh.icon_hover);
        }
    }
    if sh.dib_w != st.shell.dib_w || sh.dib_h != st.shell.dib_h {
        match isle_win32::surface::Dib::new(sh.dib_w, sh.dib_h) {
            Some(dib) => st.dib = dib,
            None => {
                eprintln!(
                    "dock: 换 DPI 后 DIB 重建失败（{}×{}），保持旧几何",
                    sh.dib_w, sh.dib_h
                );
                return;
            }
        }
    }
    st.shell = sh;
    st.hover = None;
    st.hover_amp = 0.0;
    st.pointer_x = 0.0;
    st.geo = Geo::rest(&sh);
    repaint_all(hwnd, st);
}

/// 窗口**已经可见**时重采一帧玻璃，然后把画面换回去。
///
/// 难点是"抓屏别抓到自己"，而 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` 不能用
/// （它会把窗口从用户的截图/录屏里整块抹掉，M1 验收就是被它坑过一次）。
/// 这里的办法是**给自己一帧全透明**：ULW 提交一张 alpha 全 0、同尺寸的位图，这一帧窗口
/// 对屏幕没有任何贡献，`BitBlt` 抓到的就是纯后景；抓完立刻用新玻璃板重画。
/// 两次 ULW 提交挨着发生，正常情况下合成器在一个刷新周期内只看到一个结果，肉眼是一帧都不掉；
/// 实测耗时打在 stdout 里，别猜。
fn resample_visible(hwnd: HWND, st: &mut DockState) {
    let now = isle_win32::glass::monotonic_ms();
    if now.saturating_sub(st.last_resample_ms) < MIN_RESAMPLE_GAP_MS {
        return; // 刚采过，别把事件风暴变成采样风暴
    }
    let t0 = now;

    // 1) 交一帧全透明，把自己从抓屏里摘掉（不改窗口可见性、不动亲和性设置）。
    {
        let px = st.dib.pixels();
        for p in px.iter_mut() {
            *p = 0;
        }
        let _ =
            isle_win32::surface::present(hwnd as isize, &st.dib, st.shell.win_x, st.shell.win_y);
    }

    // 2) 抓后景、合成新玻璃板。
    let (plate, capture) = capture_and_build_plate(&st.shell);
    st.plate = plate;
    st.last_capture = capture;
    st.glass_ok = st.plate.is_some();
    let t1 = isle_win32::glass::monotonic_ms();

    // 3) 立刻换回真画面（这一步同时也把悬停高亮/图标按当前状态重贴）。
    paint(hwnd, st);
    let t2 = isle_win32::glass::monotonic_ms();

    st.resample_count += 1;
    st.last_resample_ms = t2;
    println!(
        "dock: 重采样 #{} 透明帧+抓屏+合成 {}ms，重画 {}ms（玻璃={}）",
        st.resample_count,
        t1 - t0,
        t2 - t1,
        if st.glass_ok {
            "采样成功"
        } else {
            "采样失败，保留上一帧"
        }
    );
}

/// 只看"后景可能变了吗"，**不抓屏**：前台窗口句柄 + 它的屏幕矩形。
/// 换壁纸/改分辨率走 `WM_SETTINGCHANGE` / `WM_DISPLAYCHANGE`，不靠轮询。
fn backdrop_sig() -> (isize, i32, i32, i32, i32) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return (0, 0, 0, 0, 0);
        }
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(fg, &mut r) == 0 {
            return (fg as isize, 0, 0, 0, 0);
        }
        (
            fg as isize,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
        )
    }
}

/// 鼠标消息 lParam 里的客户区坐标（低 16 位 x，高 16 位 y，各自按有符号 16 位解释）。
fn get_x_lparam(l: LPARAM) -> i32 {
    (l as u32 & 0xFFFF) as u16 as i16 as i32
}

fn get_y_lparam(l: LPARAM) -> i32 {
    ((l as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// 安排一次去抖重采样。重复调用会**重置**等待时间，把突发变更合并成一次。
fn schedule_resample(hwnd: HWND) {
    unsafe {
        SetTimer(hwnd, TIMER_DEBOUNCE, DEBOUNCE_MS, None);
    }
}

/// WinEvent 回调：在别的线程上跑，**只许做一件极快的事**——往 Dock 窗口投一条消息。
/// 在这里抓屏/合成会把系统的事件分发拖住（窗口拖动会刷出成百上千个 location change）。
unsafe extern "system" fn win_event_proc(
    _hook: isize,
    event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // 位置变化只认顶层窗口本体；鼠标划过控件、光标闪动都会来一堆子对象事件，全部丢掉。
    if event == EVENT_OBJECT_LOCATIONCHANGE && id_object != OBJID_WINDOW {
        return;
    }
    let dock = DOCK;
    if dock != 0 {
        PostMessageW(dock as HWND, WM_ISLEDESK_BACKDROP, 0, 0);
    }
}

// ---------------------------------------------------------------------------
// 悬停：鱼眼布局 + 真窗口缩略图
// ---------------------------------------------------------------------------

/// 悬停/指针变化后：重算布局 → 重画 → 需要时刷新缩略图。
///
/// 只在"格号变了 / 指针在格内移动"时调用：鼠标划过面板两侧空白不重画，
/// 不然又变成"每次 WM_MOUSEMOVE 全窗重画"那种重绘风暴。
fn on_hover_change(hwnd: HWND, st: &mut DockState) {
    // 悬停缓动：把"相对静止态的放大"按 0→1 的幅度在 `motion::HOVER_MS` 内 ease-out 走完。
    // 到目标值后几何必须与缓动前逐值相同 —— 靠 `amp == 1` 时 `compute_once` 退化成原式。
    let target = if st.hover.is_some() { 1.0 } else { 0.0 };
    if (target - st.hover_amp).abs() > f64::EPSILON {
        st.hover_from = st.hover_amp;
        st.hover_to = target;
        st.hover_t0 = isle_win32::glass::monotonic_ms();
        unsafe { SetTimer(hwnd, TIMER_HOVER, HOVER_FRAME_MS, None) };
    }
    st.geo = Geo::compute_once(&st.shell, st.hover.map(|i| (i, st.pointer_x)), st.hover_amp);
    paint(hwnd, st);

    let centers = st.geo.centers();
    println!(
        "dock: 悬停 {:?} 指针DIBx={:.1} 面板={}px@{} 中心={:?} 格宽={:?}",
        st.hover,
        st.pointer_x,
        st.geo.panel_w,
        st.shell.panel_screen_x - st.shell.panel_x + st.geo.panel_x,
        centers,
        st.geo.tiles.map(|t| t.2)
    );
    update_preview(st);
}

/// 抓当前悬停格对应的真窗口画面并显示；抓不到就收起并打"降级"行。
///
/// 判据（写进 `docs/进度.md`）：缩略图必须**非全黑**（给平均亮度、唯一颜色数），
/// 内容变了再抓一次能看出差别。所以这里把这三个数字直接打到 stdout，别让验收靠眼看。
fn update_preview(st: &mut DockState) {
    // 懒建（ADR-013 D6）：不悬停就没有这个窗口。
    // 之前是启动即 `Preview::create()`，留下一个 1×1 隐藏窗在 `EnumWindows` 里，
    // 会让"哪个表面在跑"的判断多一个幽灵项；改成首次真需要时才建。
    if st.hover.is_some() && st.preview.is_none() {
        st.preview = Preview::create();
        println!(
            "dock: 缩略图浮层懒建（首次悬停）→ {}",
            if st.preview.is_some() {
                "成功"
            } else {
                "建不起来→降级"
            }
        );
    }
    let Some(p) = st.preview.as_mut() else {
        return;
    };
    let Some(i) = st.hover else {
        p.hide();
        return;
    };
    let want = SLOTS[i].exe;
    if want.is_empty() {
        p.hide();
        println!(
            "dock: 缩略图 第 {} 格（{}）没有可预览的窗口（不是进程类目标）",
            i, SLOTS[i].key
        );
        return;
    }
    let target = isle_win32::wincap::list_stage_windows(48)
        .into_iter()
        .find(|w| w.exe.eq_ignore_ascii_case(want));
    let Some(w) = target else {
        p.hide();
        println!(
            "dock: 缩略图 第 {} 格（{}）降级：没找到 {} 的可见窗口",
            i, SLOTS[i].key, want
        );
        return;
    };
    let Some(thumb) =
        isle_win32::wincap::capture_thumbnail(w.hwnd, preview::THUMB_W, preview::THUMB_H)
    else {
        p.hide();
        println!(
            "dock: 缩略图 第 {} 格（{}）降级：PrintWindow 与 BitBlt 都抓不到 hwnd=0x{:X}",
            i, SLOTS[i].key, w.hwnd
        );
        return;
    };
    let (mean, colors, fp) = thumb_stats(&thumb);
    if mean < 1.0 {
        // 全黑不算抓到：这条是 M3 的硬判据，别把黑图当缩略图。
        p.hide();
        println!(
            "dock: 缩略图 第 {} 格（{}）降级：抓到的是全黑帧（平均亮度 {mean:.2}）hwnd=0x{:X}",
            i, SLOTS[i].key, w.hwnd
        );
        return;
    }
    let (tx, ty, tw, _th) = st.geo.tiles[i];
    let cx = st.shell.win_x + tx + tw / 2;
    let top = st.shell.win_y + ty;
    let px = (cx - preview::PW / 2).clamp(0, screen_w() - preview::PW);
    let py = (top - preview::PH - 10).max(0);
    p.show(&thumb, px, py);
    println!(
        "dock: 缩略图 第 {} 格（{}）hwnd=0x{:X} \"{}\" {}×{} 平均亮度={mean:.2} 唯一颜色={colors} 指纹={fp} 位置=({px},{py})",
        i,
        SLOTS[i].key,
        w.hwnd,
        w.title,
        preview::THUMB_W,
        preview::THUMB_H
    );
}

/// 缩略图取证三元组：平均亮度、唯一颜色数、8×8 灰度指纹（内容变了指纹就变）。
fn thumb_stats(px: &[u32]) -> (f64, usize, String) {
    let mut sum = 0u64;
    let mut seen = vec![false; 1 << 12];
    let mut uniq = 0usize;
    let w = preview::THUMB_W;
    let h = preview::THUMB_H;
    let mut cell = [[0u64; 8]; 8];
    let mut cell_n = [[0u32; 8]; 8];
    for (idx, p) in px.iter().enumerate() {
        let r = (p >> 16) & 0xFF;
        let g = (p >> 8) & 0xFF;
        let b = p & 0xFF;
        let y = (r * 299 + g * 587 + b * 114) / 1000;
        sum += u64::from(y);
        // 3 位/通道 的粗量化，用来数"唯一颜色"，避免被抗锯齿抖出一堆近似色
        let key = ((r >> 5) << 6 | (g >> 5) << 3 | (b >> 5)) as usize;
        if !seen[key] {
            seen[key] = true;
            uniq += 1;
        }
        let x = (idx as i32) % w;
        let yy = (idx as i32) / w;
        if x < w && yy < h {
            let cx = (x * 8 / w) as usize;
            let cy = (yy * 8 / h) as usize;
            cell[cy][cx] += u64::from(y);
            cell_n[cy][cx] += 1;
        }
    }
    let n = px.len().max(1) as f64;
    let mean = sum as f64 / n;
    let mut fp = String::with_capacity(16);
    for row in cell.iter() {
        for (c, cnt) in row.iter().zip(cell_n.iter().flatten()) {
            let v = if *cnt == 0 {
                0
            } else {
                (*c / u64::from(*cnt)) / 16
            };
            fp.push_str(&format!("{v:x}"));
        }
    }
    (mean, uniq, fp)
}

// ---------------------------------------------------------------------------
// 窗口过程
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DockState;
    match msg {
        WM_MOUSEMOVE => {
            if !st_ptr.is_null() {
                let st = &mut *st_ptr;
                if !st.tracking_leave {
                    let mut tme = TrackMouseEventIn {
                        cb_size: core::mem::size_of::<TrackMouseEventIn>() as u32,
                        dw_flags: TME_LEAVE,
                        hwnd_track: hwnd,
                        dw_hover_time: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    st.tracking_leave = true;
                }
                // 用消息自带的客户区坐标（WM_MOUSEMOVE 的 lParam 就是客户区坐标），不再调
                // GetCursorPos：客户区原点 = 窗口原点（无边框弹窗），数值与"屏幕坐标 − WIN_X"一致，
                // 但这样坐标只属于"产生这条消息的那一次鼠标事件"，不会被别的进程挪指针带跑。
                let lx = get_x_lparam(lparam);
                let ly = get_y_lparam(lparam);
                let mut hit = st.geo.hit(&st.shell, lx, ly);
                // 缓动期间几何比稳态小，指针可能"暂时不在格内"。这时若清掉悬停，缓动会反向、
                // 几何长回来、又命中 —— 抖成一个自激环。朝悬停方向的缓动未走完前不清。
                if hit.is_none() && st.hover.is_some() && st.hover_amp < 1.0 && st.hover_to > 0.5 {
                    hit = st.hover;
                }
                // 指针的 DIB 坐标：鱼眼连续跟着走（面板左边界会随变宽而移动，所以这里存 DIB 坐标）
                let pointer = f64::from(lx);
                let moved = (pointer - st.pointer_x).abs() >= 1.0;
                if hit != st.hover || (hit.is_some() && moved) {
                    st.hover = hit;
                    st.pointer_x = pointer;
                    on_hover_change(hwnd, st);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if !st_ptr.is_null() {
                let st = &mut *st_ptr;
                st.tracking_leave = false;
                if st.hover.is_some() {
                    st.hover = None;
                    on_hover_change(hwnd, st);
                } else if let Some(p) = st.preview.as_mut() {
                    p.hide();
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            let lx = get_x_lparam(lparam);
            let ly = get_y_lparam(lparam);
            if let Some(i) = st.geo.hit(&st.shell, lx, ly) {
                match isle_win32::apps::shell_open(SLOTS[i].launch) {
                    Ok(()) => println!(
                        "dock: 命中第 {} 格 ({}) → ShellExecuteW {} 已发出",
                        i, SLOTS[i].key, SLOTS[i].launch
                    ),
                    Err(e) => println!("dock: 命中第 {} 格 ({}) 但拉起失败：{e}", i, SLOTS[i].key),
                }
            } else {
                println!("dock: 左键落在空白处 ({lx}, {ly})");
            }
            0
        }
        WM_RBUTTONUP => {
            let menu = CreatePopupMenu();
            if !menu.is_null() {
                let text: Vec<u16> = "退出 IsleDesk\0".encode_utf16().collect();
                AppendMenuW(menu, 0, 1, text.as_ptr());
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                // NOACTIVATE 窗口要先拿到前台，否则菜单点外面不消失。
                SetForegroundWindow(hwnd);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    core::ptr::null(),
                );
                DestroyMenu(menu);
                if cmd == 1 {
                    // 统一入口：先投自己，再向内核控制窗补一枪。以前这里直接
                    // `DestroyWindow`，内核模式下会只剩 Dock 消失、另外三面还在。
                    let (own, kernel) = isle_win32::instance::request_quit(hwnd as isize);
                    println!(
                        "dock: 菜单「退出」→ PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）"
                    );
                }
            }
            0
        }
        // 本窗口只用 UpdateLayeredWindow 出画；WM_PAINT 必须交回默认处理，
        // 自己在这里重绘会变成"7 秒 4.7 万次 WM_PAINT、CPU 50%+"那个坑。
        WM_PAINT => DefWindowProcW(hwnd, msg, wparam, lparam),
        // 后景变更的两个系统信号：换壁纸（SPI_SETDESKWALLPAPER 会广播 WM_SETTINGCHANGE）、
        // 改分辨率/显示器增减。都只是"安排一次去抖重采样"，真正抓屏在 WM_TIMER 里做。
        WM_DISPLAYCHANGE => {
            // 换分辨率 / 换 DPI / 增减显示器：外壳几何跟着重算，窗口与 DIB 一起换。
            if !st_ptr.is_null() {
                regear(hwnd, &mut *st_ptr);
            }
            schedule_resample(hwnd);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SETTINGCHANGE => {
            schedule_resample(hwnd);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // WinEvent 钩子把"前台换了 / 有窗口移动或改尺寸"转成这条消息。
        WM_ISLEDESK_BACKDROP => {
            schedule_resample(hwnd);
            0
        }
        WM_TIMER => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            match wparam {
                TIMER_DEBOUNCE => {
                    KillTimer(hwnd, TIMER_DEBOUNCE);
                    KillTimer(hwnd, TIMER_HOVER);
                    // 采样期间把 sig 对齐，避免刚采完又被自己那次变化再触发一轮。
                    resample_visible(hwnd, st);
                    st.last_backdrop_sig = backdrop_sig();
                }
                TIMER_HOVER => {
                    // 悬停缓动：按真实流逝时间算 ease-out 进度，不用"第几帧"猜（帧会被别的进程拖慢）。
                    let now = isle_win32::glass::monotonic_ms();
                    let elapsed = now.saturating_sub(st.hover_t0);
                    let p = isle_core::anim::progress(elapsed, isle_core::tokens::motion::HOVER_MS);
                    st.hover_amp = st.hover_from + (st.hover_to - st.hover_from) * p;
                    if p >= 1.0 {
                        st.hover_amp = st.hover_to;
                        KillTimer(hwnd, TIMER_HOVER);
                    }
                    st.geo = Geo::compute_once(
                        &st.shell,
                        st.hover.map(|i| (i, st.pointer_x)),
                        st.hover_amp,
                    );
                    paint(hwnd, st);
                    println!(
                        "dock: 缓动 t={}ms amp={:.3} 面板={}px 格宽={:?}",
                        now.saturating_sub(st.hover_t0),
                        st.hover_amp,
                        st.geo.panel_w,
                        st.geo.tiles.map(|x| x.2)
                    );
                }
                TIMER_POLL => {
                    // 廉价状态比对：只是前台窗口句柄 + 矩形，不碰像素。
                    let sig = backdrop_sig();
                    if sig != st.last_backdrop_sig {
                        st.last_backdrop_sig = sig;
                        schedule_resample(hwnd);
                    }
                }
                _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
            0
        }
        // 宿主（`isled-kernel`）停用 Dock：干净关窗、退消息泵，线程随之结束（PID 不变）。
        m if m == isle_win32::instance::WM_ISLEDESK_QUIT => {
            if !st_ptr.is_null() {
                let st = &*st_ptr;
                println!(
                    "dock: 收到 WM_ISLEDESK_QUIT → DestroyWindow（统计 重采样 {} 次）",
                    st.resample_count
                );
            }
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            if !st_ptr.is_null() {
                KillTimer(hwnd, TIMER_POLL);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                KillTimer(hwnd, TIMER_HOVER);
                let st = &mut *st_ptr;
                if st.hook_foreground != 0 {
                    UnhookWinEvent(st.hook_foreground);
                    st.hook_foreground = 0;
                }
                if st.hook_location != 0 {
                    UnhookWinEvent(st.hook_location);
                    st.hook_location = 0;
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if let Some(mut p) = st.preview.take() {
                    p.destroy();
                }
                drop(Box::from_raw(st_ptr));
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

/// 已创建的 Dock 窗口（0 = 没起）。
static mut DOCK: isize = 0;

/// 创建 Dock 独立窗口、采玻璃、出首帧，然后**自己跑消息泵**。
///
/// 只有独立进程模式（`isled-shell --dock`）该这么用；接进 `isled` 时它的消息
/// 由内核泵统一分发，不在这里起循环。
pub fn run() -> i32 {
    isle_win32::apps::enable_dpi_awareness();
    let thread_ctx =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    println!(
        "dock: DPI 线程上下文='{}' 屏幕宽={}px（期望 2560；1707 表示被虚拟化）",
        thread_ctx,
        screen_w()
    );

    let hinstance = unsafe { GetModuleHandleW(core::ptr::null_mut()) };
    let class = class_wide();
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: core::ptr::null_mut(),
        hCursor: core::ptr::null_mut(),
        hbrBackground: core::ptr::null_mut(),
        lpszMenuName: core::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let title: Vec<u16> = "IsleDesk Dock\0".encode_utf16().collect();
    let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
    let hwnd = unsafe {
        CreateWindowExW(
            ex,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            hinstance,
            core::ptr::null::<c_void>(),
        )
    };
    if hwnd.is_null() {
        eprintln!("dock: CreateWindowExW 失败");
        return 1;
    }
    unsafe { DOCK = hwnd as isize };

    // 几何的唯一来源：窗口所在屏的 monitor 矩形 + 该屏 DPI（进程已是 per-monitor v2，
    // 这里拿到的是物理像素，不是被 ÷1.5 的虚拟坐标）。
    let info = isle_win32::apps::screen_info(hwnd as isize);
    let shell = Dims::for_screen(info.monitor.2, info.monitor.3, info.dpi)
        .with_origin(info.monitor.0, info.monitor.1);

    let Some(dib) = isle_win32::surface::Dib::new(shell.dib_w, shell.dib_h) else {
        eprintln!("dock: DIB 创建失败（{}×{}）", shell.dib_w, shell.dib_h);
        return 1;
    };

    // 注意：**不调用** `glass::exclude_from_capture(hwnd)`。
    // 它内部是 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`，对 Win10 2004+ 的
    // 截图/录屏 API 是"该窗口整块不出现"——实测过：窗口 rect 明明在 (794,1314) 972×96、
    // IsWindowVisible=True，截图里却是空的，验收 B（悬停要有可见变化）根本取证不了。
    // 正确做法是**只在窗口不可见时采样**（见下面 repaint_all 的调用点），
    // 这样玻璃里不会出现自己，也就不需要把自己从抓屏里摘掉。

    let mut icons: [Option<isle_win32::appicons::IconBitmap>; 3] = [None, None, None];
    let mut icons_hover: [Option<isle_win32::appicons::IconBitmap>; 3] = [None, None, None];
    for (i, slot) in SLOTS.iter().enumerate() {
        icons[i] = isle_win32::appicons::app_icon(slot.key, shell.icon);
        icons_hover[i] = isle_win32::appicons::app_icon(slot.key, shell.icon_hover);
    }
    let real = icons.iter().filter(|i| i.is_some()).count();

    let mut state = Box::new(DockState {
        dib,
        shell,
        plate: None,
        last_capture: None,
        icons,
        icons_hover,
        hover: None,
        hover_amp: 0.0,
        hover_from: 0.0,
        hover_to: 0.0,
        hover_t0: 0,
        pointer_x: 0.0,
        geo: Geo::rest(&shell),
        preview: None,
        tracking_leave: false,
        glass_ok: false,
        last_resample_ms: 0,
        resample_count: 0,
        last_backdrop_sig: (0, 0, 0, 0, 0),
        hook_foreground: 0,
        hook_location: 0,
    });
    let st_ptr = &mut *state as *mut DockState;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, st_ptr as isize);
    }

    repaint_all(hwnd, &mut state);
    // 诊断：分层窗口的可见性与命中测试都取决于每像素 alpha，这里把底板 alpha 打出来。
    // （全 0 = 窗口不可见且点击穿透，正是"看得见却点不动"的根因之一。）
    let alpha_stats = {
        let px = state.dib.pixels();
        let mut zero = 0usize;
        let mut max_a = 0u32;
        for p in px.iter() {
            let a = (*p >> 24) & 0xFF;
            if a == 0 {
                zero += 1;
            }
            if a > max_a {
                max_a = a;
            }
        }
        format!("alpha0={}/{} max={}", zero, px.len(), max_a)
    };
    println!(
        "dock: 窗口 0x{:X} 屏 {}×{} dpi={} 缓冲 {}×{} @ ({}, {}) 面板 {}×{} @ ({}, {}) 玻璃={} 真图标 {}/3 {}",
        hwnd as usize,
        info.monitor.2,
        info.monitor.3,
        info.dpi,
        shell.dib_w,
        shell.dib_h,
        shell.win_x,
        shell.win_y,
        shell.panel_w,
        shell.panel_h,
        shell.panel_screen_x,
        shell.panel_screen_y,
        if state.glass_ok {
            "采样成功"
        } else {
            "采样失败→描边占位板"
        },
        real,
        alpha_stats
    );
    println!(
        "dock: 鱼眼 峰值 {:.4}× 半径 {}px 行基准 {}px（闭式解弹性带：falloff=1−3u²+2u³，位移=amp·R·F(u)） 缩略图浮层=未建（懒建：首次悬停才建，避免 1×1 隐藏窗污染表面枚举）",
        shell.magnify_max_scale(),
        shell.magnify_range,
        shell.row_w
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    // 首帧已在窗口不可见时采好，这里只重画，不重采（否则会把自己抓进玻璃里）。
    paint(hwnd, &mut state);

    // M2：从这里开始玻璃是"活"的——后景变了就重采一帧（去抖 + 最小间隔 + 廉价状态轮询，
    // 见文件头「重采样节奏」那一节）。首帧之后把 sig 对齐，避免启动瞬间自我触发。
    state.last_backdrop_sig = backdrop_sig();
    unsafe {
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
        // 事件钩子：窗口换前台 / 被拖动或改尺寸。它们只投消息，不在这里干活。
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        state.hook_foreground = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            0,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        state.hook_location = SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            0,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
    }
    println!(
        "dock: 玻璃激活 轮询 {}ms（只看前台窗口句柄+矩形，不抓屏）/ 去抖 {}ms / 最小间隔 {}ms / 钩子 fore={} loc={}",
        POLL_MS,
        DEBOUNCE_MS,
        MIN_RESAMPLE_GAP_MS,
        state.hook_foreground != 0,
        state.hook_location != 0
    );

    // 进消息泵前把 `state` 的所有权交给 `WM_DESTROY`（那边是 `drop(Box::from_raw(..))`）。
    // 不 forget 的话，`state` 在 run() 结尾会再 free 一次 —— 堆损坏（0xC0000374），
    // 单表面 exe 只在退进程那一瞬间踩到，一进程多表面时会把整个宿主带走。
    core::mem::forget(state);

    unsafe {
        let mut msg: MSG = core::mem::zeroed();
        while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    unsafe { DOCK = 0 };
    0
}

/// 窗口是否在（诊断用）。
pub fn is_open() -> bool {
    unsafe { DOCK != 0 }
}

/// 把每格的真图标单独落成 32bpp BMP（**取证用**）。
///
/// 为什么需要它：M3 的判据不是"我看着像真图标"，而是"屏幕上那一格"和"同一个 EXE 的图标本身"
/// 做像素比对。所以先把 `appicons::app_icon` 拿到的位图原样落盘，再由外部脚本截图比对。
/// 写的是**反预乘**后的 BGRA（画面上的边缘是预乘叠在玻璃上的，落盘要还原成图标本色）。
pub fn dump_icons(dir: &str) -> i32 {
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("dock: 建目录 {dir} 失败：{e}");
        return 1;
    }
    // 落盘尺寸跟着屏幕 DPI 走（以前固定 144 DPI 的 90 px）。
    let info = isle_win32::apps::screen_info(0);
    let sh = Dims::for_screen(info.monitor.2, info.monitor.3, info.dpi);
    for slot in SLOTS.iter() {
        match isle_win32::appicons::app_icon(slot.key, sh.icon) {
            Some(bmp) => {
                let path = format!("{dir}\\{}.bmp", slot.key);
                let mask = format!("{dir}\\{}-mask.bmp", slot.key);
                if let Err(e) = write_bmp(&path, bmp.w, bmp.h, &bmp.px) {
                    eprintln!("dock: 写 {path} 失败：{e}");
                    continue;
                }
                // alpha 阈值图单独落一张：BMP 的 alpha 通道 GDI+/.NET 会丢掉，比对脚本要靠它
                // 只统计"图标本体"的像素，否则透明背景和玻璃背景混算会把相似度稀释掉。
                let m: Vec<u32> = bmp
                    .px
                    .iter()
                    .map(|p| {
                        if (p >> 24) >= 128 {
                            0xFFFF_FFFF
                        } else {
                            0xFF00_0000
                        }
                    })
                    .collect();
                if let Err(e) = write_bmp(&mask, bmp.w, bmp.h, &m) {
                    eprintln!("dock: 写 {mask} 失败：{e}");
                    continue;
                }
                let opaque = bmp.px.iter().filter(|p| (*p >> 24) >= 128).count();
                println!(
                    "dock: 图标落盘 {} {}×{} 不透明像素 {}/{} 中心={:08X} → {path}",
                    slot.key,
                    bmp.w,
                    bmp.h,
                    opaque,
                    bmp.px.len(),
                    bmp.px
                        .get((bmp.w * bmp.h / 2 + bmp.w / 2) as usize)
                        .copied()
                        .unwrap_or(0)
                );
            }
            None => println!("dock: 图标落盘 {} 取不到真图标（本机没装）", slot.key),
        }
    }
    0
}

/// 写一张 32bpp BMP（自下而上；`src` 是预乘 BGRA，这里反预乘成图标本色）。
fn write_bmp(path: &str, w: i32, h: i32, src: &[u32]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    let row = (w * 4) as usize;
    let data_len = row * h as usize;
    let mut hdr = Vec::with_capacity(54);
    hdr.extend_from_slice(b"BM");
    hdr.extend_from_slice(&((54 + data_len) as u32).to_le_bytes());
    hdr.extend_from_slice(&0u32.to_le_bytes());
    hdr.extend_from_slice(&54u32.to_le_bytes());
    hdr.extend_from_slice(&40u32.to_le_bytes());
    hdr.extend_from_slice(&w.to_le_bytes());
    hdr.extend_from_slice(&h.to_le_bytes());
    hdr.extend_from_slice(&1u16.to_le_bytes());
    hdr.extend_from_slice(&32u16.to_le_bytes());
    hdr.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    hdr.extend_from_slice(&(data_len as u32).to_le_bytes());
    hdr.extend_from_slice(&2835i32.to_le_bytes());
    hdr.extend_from_slice(&2835i32.to_le_bytes());
    hdr.extend_from_slice(&0u32.to_le_bytes());
    hdr.extend_from_slice(&0u32.to_le_bytes());
    f.write_all(&hdr)?;
    for y in (0..h).rev() {
        for x in 0..w {
            let p = src[(y * w + x) as usize];
            let a = (p >> 24) & 0xFF;
            // 整格透明时 `a == 0`，除不出东西，按 0 处理。
            let un =
                |c: u32| -> u8 { (c * 255 + a / 2).checked_div(a).unwrap_or(0).min(255) as u8 };
            let b = un(p & 0xFF);
            let g = un((p >> 8) & 0xFF);
            let r = un((p >> 16) & 0xFF);
            f.write_all(&[b, g, r, a as u8])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 冻结分辨率下的外壳（2560×1440 @144 DPI）：本文件所有期望值都以它为准。
    fn m5() -> Dims {
        Dims::for_screen(2560, 1440, 144)
    }

    /// 图标中心相对**底板中心**的位置（底板在屏幕上是居中的，所以这个坐标等价于屏幕坐标）。
    fn rel(g: &Geo, i: usize) -> f64 {
        f64::from(g.centers()[i]) - (f64::from(g.panel_x) + f64::from(g.panel_w) / 2.0)
    }

    #[test]
    fn 静止态三格均分且居中() {
        let sh = m5();
        let g = Geo::rest(&sh);
        assert_eq!(g.panel_w, 972, "静止态底板就是冻结宽度");
        assert_eq!(g.panel_x, 24, "底板在缓冲里居中：(1020 − 972) / 2");
        // 图标起点 = 底板内 336（冻结值），换算成 DIB 坐标要加 panel_x
        assert_eq!(g.tiles[0].0, 360);
        assert_eq!(g.tiles[0].2, 90);
        assert_eq!(g.tiles[2].0 + g.tiles[2].2, 660);
        // 左右留白对称（相对底板边界，允许 1 px 取整差）
        let left = g.tiles[0].0 - g.panel_x;
        let right = g.panel_x + g.panel_w - (g.tiles[2].0 + g.tiles[2].2);
        assert!((left - right).abs() <= 1, "左右留白 {left} vs {right}");
    }

    #[test]
    fn 静止态命中互不重叠且覆盖每格() {
        let sh = m5();
        let g = Geo::rest(&sh);
        let cy = sh.pad_y + sh.panel_h / 2; // 68
        assert_eq!(cy, 68);
        for i in 0..3 {
            let cx = g.tiles[i].0 + g.tiles[i].2 / 2;
            assert_eq!(g.hit(&sh, cx, cy), Some(i), "格中心必须命中自己");
        }
        // 相邻两格之间：中点落在谁身上都行，但**不能同时命中两格**、也不能落到空白
        let x01 = (g.centers()[0] + g.centers()[1]) / 2;
        assert!(
            g.hit(&sh, x01, cy).is_some(),
            "两格之间必须有格可命中（不能有死区）"
        );
        assert_eq!(g.hit(&sh, g.panel_x + 2, cy), None, "底板左侧留白不该命中");
        assert_eq!(
            g.hit(&sh, g.centers()[2] + sh.icon, cy),
            None,
            "最后一格右侧留白不该命中"
        );
        // 竖直方向：底板上下各外扩 hit_pad（7）以内还算命中，再往外不算
        let top_edge = sh.pad_y + sh.panel_h + sh.hit_pad - 1; // 122（区间上界是开区间）
        let cx0 = g.centers()[0];
        assert_eq!(g.hit(&sh, cx0, top_edge), Some(0));
        assert_eq!(g.hit(&sh, cx0, top_edge + 1), None);
    }

    #[test]
    fn 鱼眼邻居被推开且底板变宽() {
        let sh = m5();
        let rest = Geo::rest(&sh);
        let mid = f64::from(rest.tiles[1].0 + rest.tiles[1].2 / 2); // 指针压在中间格中心
        let hover = Geo::compute(&sh, Some((1, mid)));
        assert!(
            hover.panel_w > rest.panel_w,
            "底板必须变宽：{} → {}",
            rest.panel_w,
            hover.panel_w
        );
        assert!(hover.tiles[1].2 > rest.tiles[1].2, "悬停格必须变大");
        assert_eq!(hover.tiles[1].2, 112, "悬停格要长到 112");
        // 邻居被推离悬停点（相对底板中心量，等价屏幕坐标）：左邻居往左、右邻居往右
        let dl = rel(&hover, 0) - rel(&rest, 0);
        let dr = rel(&hover, 2) - rel(&rest, 2);
        assert!(dl <= -2.0, "左邻居应被推向左侧，实测 Δ={dl:.1}");
        assert!(dr >= 2.0, "右邻居应被推向右侧，实测 Δ={dr:.1}");
        // 悬停格自己在屏幕上不该漂（底板对称变宽 → 屏幕位置不动，±2 px 内）
        assert!(
            (rel(&hover, 1) - rel(&rest, 1)).abs() <= 2.0,
            "悬停格屏幕位置不该漂：{} → {}",
            rel(&rest, 1),
            rel(&hover, 1)
        );
        // 不许重叠
        assert!(hover.tiles[1].0 >= hover.tiles[0].0 + hover.tiles[0].2);
        assert!(hover.tiles[2].0 >= hover.tiles[1].0 + hover.tiles[1].2);
    }

    #[test]
    fn 悬停缓动两个端点逐值等于静止态与悬停稳态() {
        let sh = m5();
        let rest = Geo::rest(&sh);
        let mid = f64::from(rest.tiles[1].0 + rest.tiles[1].2 / 2);
        let hover = Some((1, mid));
        // M3 实测的两个宽：静止 972、悬停中间格 1008。墙上钉住，改缓动不许动它们。
        assert_eq!(rest.panel_w, 972, "静止底板宽必须是 M3 实测的 972");
        let steady = Geo::compute(&sh, hover);
        assert_eq!(steady.panel_w, 1008, "悬停稳态底板宽必须是 M3 实测的 1008");
        assert_eq!(steady.tiles[1].2, 112);

        // amp == 1：逐值等于缓动前的 `compute`（稳态几何没被改坏）
        let full = Geo::compute_once(&sh, hover, 1.0);
        assert_eq!(full.panel_w, steady.panel_w);
        assert_eq!(full.panel_x, steady.panel_x);
        assert_eq!(full.tiles, steady.tiles);

        // amp == 0：逐值等于静止态（悬停第 0 帧不许"先跳一下"）
        let zero = Geo::compute_once(&sh, hover, 0.0);
        assert_eq!(zero.panel_w, rest.panel_w);
        assert_eq!(zero.panel_x, rest.panel_x);
        assert_eq!(zero.tiles, rest.tiles);

        // 中间帧：宽度单调不减、且夹在两端之间（不过冲）
        let mut prev = rest.panel_w;
        for i in 1..=20 {
            let p = isle_core::anim::ease_out_cubic(f64::from(i) / 20.0);
            let g = Geo::compute_once(&sh, hover, p);
            assert!(g.panel_w >= prev, "第 {i} 帧宽回退：{prev} → {}", g.panel_w);
            assert!(g.panel_w <= steady.panel_w, "第 {i} 帧过冲：{}", g.panel_w);
            assert!(g.tiles[1].2 <= 112, "第 {i} 帧格宽过冲");
            prev = g.panel_w;
        }
        assert_eq!(prev, steady.panel_w, "走到 1.0 必须正好落在稳态宽");
    }

    #[test]
    fn 鱼眼悬停边缘格时只有一侧邻居被推() {
        let sh = m5();
        let rest = Geo::rest(&sh);
        let first = f64::from(rest.tiles[0].0 + rest.tiles[0].2 / 2);
        let hover = Geo::compute(&sh, Some((0, first)));
        assert_eq!(hover.tiles[0].2, 112);
        let d1 = rel(&hover, 1) - rel(&rest, 1);
        let d2 = rel(&hover, 2) - rel(&rest, 2);
        assert!(d1 >= 2.0, "右邻居应被推开，实测 Δ={d1:.1}");
        assert!(
            d2 >= 1.0,
            "更远那格也应跟着位移（橡皮带不回缩），实测 Δ={d2:.1}"
        );
        assert!(hover.panel_w > rest.panel_w);
    }

    #[test]
    fn 图标与命中永不越出缓冲() {
        let sh = m5();
        for hv in [
            None,
            Some((0, 0.0)),
            Some((1, f64::from(sh.dib_w / 2))),
            Some((2, f64::from(sh.dib_w))),
        ] {
            let g = Geo::compute(&sh, hv);
            assert!(
                g.panel_x >= 0 && g.panel_x + g.panel_w <= sh.dib_w,
                "底板越界: {g:?}"
            );
            for t in g.tiles {
                assert!(t.0 >= 0 && t.0 + t.2 <= sh.dib_w, "图标横向越界: {t:?}");
                assert!(
                    t.1 >= 0 && t.1 + t.3 <= sh.dib_h,
                    "图标纵向越界（DIB 高 {}）: {t:?}",
                    sh.dib_h
                );
            }
        }
    }

    /// 换 DPI：所有几何按比例重算，不是「只在 144 上对」。
    #[test]
    fn 九十六_dpi_下几何按比例缩小() {
        let sh = Dims::for_screen(2560, 1440, 96);
        // 外壳本身
        assert_eq!((sh.dib_w, sh.dib_h), (681, 90));
        assert_eq!((sh.panel_w, sh.panel_h), (648, 64));
        assert_eq!((sh.icon, sh.icon_hover), (60, 75));
        assert_eq!((sh.pad_y, sh.hit_pad), (13, 5));
        // 布局跟着走
        let g = Geo::rest(&sh);
        assert_eq!((g.panel_w, g.panel_x), (648, 16));
        assert_eq!(g.tiles[0].0, 240); // 16 + (648 − 200) / 2
        assert_eq!(g.tiles[0].2, 60);
        assert_eq!(g.tiles[2].0 + g.tiles[2].2, 440);
        // 命中：底板中心仍然每格命中自己
        let cy = sh.pad_y + sh.panel_h / 2;
        for i in 0..3 {
            let cx = g.tiles[i].0 + g.tiles[i].2 / 2;
            assert_eq!(g.hit(&sh, cx, cy), Some(i));
        }
        // 悬停稳态：格长到 icon_hover，底板变宽但不出缓冲
        let mid = f64::from(g.tiles[1].0 + g.tiles[1].2 / 2);
        let hover = Geo::compute(&sh, Some((1, mid)));
        assert_eq!(hover.tiles[1].2, 75);
        assert!(hover.panel_w > 648 && hover.panel_w <= sh.dib_w);
    }

    /// 192 DPI（200%）：两倍缩放仍然自洽，图标行不越出底板。
    #[test]
    fn 一百九十二_dpi_下几何按比例放大() {
        let sh = Dims::for_screen(3840, 2160, 192);
        assert_eq!((sh.dib_w, sh.dib_h), (1359, 182));
        assert_eq!((sh.panel_w, sh.panel_h), (1296, 128));
        assert_eq!((sh.icon, sh.icon_hover), (120, 149));
        assert_eq!(sh.window_rect(), (1240, 1965, 1359, 182));
        let g = Geo::rest(&sh);
        assert_eq!(g.panel_x, 31);
        assert_eq!(g.tiles[0].0, 479); // 31 + (1296 − 400) / 2 = 31 + 448
        assert_eq!(g.tiles[0].2, 120);
        assert_eq!(g.tiles[2].0 + g.tiles[2].2, 879);
    }
}
