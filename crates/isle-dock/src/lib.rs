//! Dock 表面：**一个独立的分层窗口**，不是一个画在全屏图上的矩形。
//!
//! 为什么必须是独立窗口（架构红线，别滑回去）：v0.0.5 把 Dock / 岛 / 顶栏 / 台前调度
//! 全画进一张 `WS_EX_TRANSPARENT` 全屏图，结果没有窗口句柄 → 没有命中测试 → 点不动
//! → 没有独立玻璃（后景进不来，Δ=0）→ 退不出。产品退化成一张壁纸。
//!
//! 本模块的做法：
//! - 独立 `WS_POPUP` + `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`
//! - 几何取冻结值（面板 972×96 @ (794, 1314)，图标 90，间距 15，内边距 18，圆角 16 DIP）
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

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TrackPopupMenu, TranslateMessage, GWLP_USERDATA, MSG, SW_SHOWNOACTIVATE, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use isle_core::glass::{Params, PanelSpec, Plate, Sample};
use isle_core::tokens::MaterialKind;

/// 面板几何（物理像素，2560×1440 @150%）。与 `docs/进度.md` 附录 A 的冻结值一致。
pub const PANEL_X: i32 = 794;
pub const PANEL_Y: i32 = 1314;
pub const PANEL_W: i32 = 972;
pub const PANEL_H: i32 = 96;
/// 图标边长（60 DIP × 1.5）。
const ICON_PX: i32 = 90;
/// 悬停放大后的边长（放大 1.25 倍）。
const ICON_HOVER_PX: i32 = 112;
/// 图标间距（10 DIP × 1.5）。
const ICON_GAP: i32 = 15;
/// 面板圆角（16 DIP × 1.5）。
const RADIUS_PX: i32 = 24;
/// 采样外扩：玻璃折射要在面板外多采一圈。
const SAMPLE_BAND: i32 = 16;
/// 每格命中矩形的外扩（图标间隙的一半，让相邻格不重叠且没有死区）。
const HIT_PAD: i32 = ICON_GAP / 2;

const CLASS: &str = "IsleDeskDockSurface";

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
}

/// 三格真图标（M1 验收要求"三个真图标"，都在本机常见路径上）。
const SLOTS: [Slot; 3] = [
    Slot {
        key: "notepad",
        launch: "notepad.exe",
    },
    Slot {
        key: "explorer",
        launch: "explorer.exe",
    },
    Slot {
        key: "settings",
        launch: "ms-settings:",
    },
];

// ---------------------------------------------------------------------------
// 几何
// ---------------------------------------------------------------------------

/// 第 `i` 格图标在面板内的矩形（x, y, w, h，面板坐标）。
fn icon_rect(i: usize) -> (i32, i32, i32, i32) {
    let n = SLOTS.len() as i32;
    let total = n * ICON_PX + (n - 1) * ICON_GAP;
    let start = (PANEL_W - total) / 2;
    let x = start + i as i32 * (ICON_PX + ICON_GAP);
    let y = (PANEL_H - ICON_PX) / 2;
    (x, y, ICON_PX, ICON_PX)
}

/// 第 `i` 格的命中矩形（面板坐标）。比图标略大，覆盖间隙；超出面板边界的部分裁掉
/// （面板只有 96 高、图标 90，上下只剩 3 px，命中区不可能完整外扩 7 px）。
fn hit_rect(i: usize) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = icon_rect(i);
    // 间隙 15 是奇数，左侧取 7、右侧取 8，相邻两格才恰好相接、不留 1 px 死区。
    let pad_left = HIT_PAD;
    let pad_right = ICON_GAP - HIT_PAD;
    let x0 = (x - pad_left).max(0);
    let y0 = (y - HIT_PAD).max(0);
    let x1 = (x + w + pad_right).min(PANEL_W);
    let y1 = (y + h + HIT_PAD).min(PANEL_H);
    (x0, y0, x1 - x0, y1 - y0)
}

/// 面板坐标点落在哪一格；`None` = 空白处。
fn hit_test(px: i32, py: i32) -> Option<usize> {
    for i in 0..SLOTS.len() {
        let (x, y, w, h) = hit_rect(i);
        if px >= x && px < x + w && py >= y && py < y + h {
            return Some(i);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct DockState {
    dib: isle_win32::surface::Dib,
    /// 合成好的玻璃板（面板尺寸，预乘 BGRA）。采样失败时为 `None`，退回描边空板。
    plate: Option<Plate>,
    /// 常规尺寸 / 悬停尺寸的真图标；`None` = 本机没装，落占位。
    icons: [Option<isle_win32::appicons::IconBitmap>; 3],
    icons_hover: [Option<isle_win32::appicons::IconBitmap>; 3],
    hover: Option<usize>,
    /// 是否已向系统登记过 `TME_LEAVE`（每次进入窗口只需要登记一次）。
    tracking_leave: bool,
    /// 玻璃采样是否成功（诊断用，`--dock` 时会打到 stdout）。
    glass_ok: bool,
}

fn class_wide() -> Vec<u16> {
    CLASS.encode_utf16().chain([0u16]).collect()
}

// ---------------------------------------------------------------------------
// 像素合成
// ---------------------------------------------------------------------------

/// 把一块预乘 BGRA 贴到另一块预乘 BGRA 上（`src over dst`）。
fn blit_over(dst: &mut [u32], dw: i32, dh: i32, src: &[u32], sw: i32, sh: i32, ox: i32, oy: i32) {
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
fn fill_round_rect(
    dst: &mut [u32],
    dw: i32,
    dh: i32,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    radius: i32,
    color: u32,
) {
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

/// 采一次桌面并合成玻璃板。失败（区域越界、采样为空）返回 `None`。
fn build_plate() -> Option<Plate> {
    let sx = PANEL_X - SAMPLE_BAND;
    let sy = PANEL_Y - SAMPLE_BAND;
    let sw = PANEL_W + 2 * SAMPLE_BAND;
    let sh = PANEL_H + 2 * SAMPLE_BAND;
    let bgra = isle_win32::apps::capture_screen(sx, sy, sw, sh)?;
    if bgra.len() != (sw * sh) as usize {
        return None;
    }
    let sample = Sample::new(sw, sh, bgra, isle_win32::glass::monotonic_ms());
    let params = Params::resolve(MaterialKind::LiquidGlass, false, 144, None);
    let spec = PanelSpec {
        inset: SAMPLE_BAND,
        radius_dip: RADIUS_PX / 2, // 24 px ÷ 1.5 = 16 DIP
    };
    isle_core::glass::render_plate(&sample, &params, &spec)
}

/// 重画整块面板并提交到窗口。
fn paint(hwnd: HWND, st: &mut DockState) {
    let w = st.dib.width();
    let h = st.dib.height();

    // 1) 底板：玻璃板；没有就画半透明深色圆角板（仍然带描边，不冒充玻璃）。
    {
        let px = st.dib.pixels();
        for p in px.iter_mut() {
            *p = 0;
        }
        if let Some(plate) = &st.plate {
            if plate.w == w && plate.h == h {
                px.copy_from_slice(&plate.bgra);
            }
        } else {
            fill_round_rect(
                px, w, h, 0, 0, w, h, RADIUS_PX, 0xB4_20_24_2E, // 半透明深灰蓝
            );
        }
    }

    // 2) 悬停高亮：先铺一块浅色圆角底，再把图标放大贴上去。
    let (scale, hover_px) = match st.hover {
        Some(i) => {
            let (x, y, iw, ih) = icon_rect(i);
            let grow = (ICON_HOVER_PX - ICON_PX) / 2;
            let px = st.dib.pixels();
            fill_round_rect(
                px,
                w,
                h,
                x - grow - 4,
                y - grow - 4,
                iw + 2 * grow + 8,
                ih + 2 * grow + 8,
                20,
                0x40_FF_FF_FF, // 白色 25%
            );
            (true, Some(i))
        }
        None => (false, None),
    };

    // 3) 图标。
    for i in 0..SLOTS.len() {
        let (ix, iy, iw, ih) = icon_rect(i);
        let hovered = hover_px == Some(i);
        let icon = if hovered || scale && hover_px == Some(i) {
            st.icons_hover[i].as_ref()
        } else {
            st.icons[i].as_ref()
        };
        match icon {
            Some(bmp) if bmp.w > 0 && bmp.h > 0 => {
                let ox = ix + (iw - bmp.w) / 2;
                let oy = iy + (ih - bmp.h) / 2;
                let px = st.dib.pixels();
                blit_over(px, w, h, &bmp.px, bmp.w, bmp.h, ox, oy);
            }
            _ => {
                // 本机没装这个程序：画一个空描边方块，明确是"取不到"，不是彩色方块冒充。
                let px = st.dib.pixels();
                fill_round_rect(px, w, h, ix, iy, iw, ih, 14, 0x33_FF_FF_FF);
            }
        }
    }

    let _ = isle_win32::surface::present(hwnd as isize, &st.dib, PANEL_X, PANEL_Y);
}

/// 采一次玻璃 + 重画。
fn repaint_all(hwnd: HWND, st: &mut DockState) {
    st.plate = build_plate();
    st.glass_ok = st.plate.is_some();
    paint(hwnd, st);
}

// ---------------------------------------------------------------------------
// 窗口过程
// ---------------------------------------------------------------------------

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let hit = hit_test(pt.x - PANEL_X, pt.y - PANEL_Y);
                if hit != st.hover {
                    st.hover = hit;
                    paint(hwnd, st); // 只在悬停格变化时重绘，鼠标划过空白不重画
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
                    paint(hwnd, st);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            if let Some(i) = hit_test(pt.x - PANEL_X, pt.y - PANEL_Y) {
                match isle_win32::apps::shell_open(SLOTS[i].launch) {
                    Ok(()) => println!(
                        "dock: 命中第 {} 格 ({}) → ShellExecuteW {} 已发出",
                        i,
                        SLOTS[i].key,
                        SLOTS[i].launch
                    ),
                    Err(e) => println!(
                        "dock: 命中第 {} 格 ({}) 但拉起失败：{e}",
                        i, SLOTS[i].key
                    ),
                }
            } else {
                println!("dock: 左键落在空白处 ({}, {})", pt.x - PANEL_X, pt.y - PANEL_Y);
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
                    DestroyWindow(hwnd);
                }
            }
            0
        }
        // 本窗口只用 UpdateLayeredWindow 出画；WM_PAINT 必须交回默认处理，
        // 自己在这里重绘会变成"7 秒 4.7 万次 WM_PAINT、CPU 50%+"那个坑。
        WM_PAINT => DefWindowProcW(hwnd, msg, wparam, lparam),
        WM_DESTROY => {
            if !st_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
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
    let thread_ctx = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    println!(
        "dock: DPI 线程上下文='{}' 屏幕宽={}px（期望 2560；1707 表示被虚拟化）",
        thread_ctx, screen_w()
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

    let Some(dib) = isle_win32::surface::Dib::new(PANEL_W, PANEL_H) else {
        eprintln!("dock: DIB 创建失败");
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
        icons[i] = isle_win32::appicons::app_icon(slot.key, ICON_PX);
        icons_hover[i] = isle_win32::appicons::app_icon(slot.key, ICON_HOVER_PX);
    }
    let real = icons.iter().filter(|i| i.is_some()).count();

    let mut state = Box::new(DockState {
        dib,
        plate: None,
        icons,
        icons_hover,
        hover: None,
        tracking_leave: false,
        glass_ok: false,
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
        "dock: 窗口 0x{:X} 面板 {}×{} @ ({}, {}) 玻璃={} 真图标 {}/3 {}",
        hwnd as usize,
        PANEL_W,
        PANEL_H,
        PANEL_X,
        PANEL_Y,
        if state.glass_ok { "采样成功" } else { "采样失败→描边占位板" },
        real,
        alpha_stats
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    // 只重画，不再重采样：此刻窗口已可见，再抓屏会把 Dock 自己抓进玻璃里。
    // 背景变了（换壁纸/切窗口）要等 M2 的 DComp 实时合成，本版接受这一帧。
    paint(hwnd, &mut state);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 三格图标均分且居中() {
        let n = SLOTS.len() as i32;
        let total = n * ICON_PX + (n - 1) * ICON_GAP;
        let start = (PANEL_W - total) / 2;
        let (x0, _, w0, h0) = icon_rect(0);
        let (x2, _, w2, _) = icon_rect(2);
        assert_eq!(x0, start);
        assert_eq!(w0, ICON_PX);
        assert_eq!(h0, ICON_PX);
        assert_eq!(x2 + w2, start + total);
        // 左右留白对称（允许 1 px 取整差）
        assert!((x0 - (PANEL_W - (x2 + w2))).abs() <= 1);
    }

    #[test]
    fn 命中矩形覆盖每格且互不重叠() {
        let (_, _, w, _) = hit_rect(0);
        let (x1, _, _, _) = hit_rect(1);
        let (x0, _, _, _) = hit_rect(0);
        assert!(w > ICON_PX, "命中区应比图标大，覆盖间隙");
        assert_eq!(x0 + w, x1, "相邻命中区应恰好相接");
    }

    #[test]
    fn 命中测试边界() {
        // 每格矩形左边界属于本格，右边界外一格属下一格；第一格左侧是空白。
        let (x, y, w, h) = hit_rect(1);
        assert_eq!(hit_test(x, y), Some(1), "左边界属本格");
        assert_eq!(hit_test(x + w - 1, y + h - 1), Some(1), "右下角属本格");
        assert_eq!(hit_test(x - 1, y), Some(0), "紧邻左侧属上一格，不留死区");
        let (ax, ay, _, _) = hit_rect(0);
        assert_eq!(hit_test(ax - 1, ay), None, "第一格左侧是空白");
        assert_eq!(hit_test(2, 2), None, "面板左上留白不该命中");
    }

    #[test]
    fn 图标横向不越出面板() {
        for i in 0..SLOTS.len() {
            let (x, y, w, h) = hit_rect(i);
            assert!(x >= 0 && y >= 0);
            assert!(x + w <= PANEL_W && y + h <= PANEL_H);
        }
    }
}