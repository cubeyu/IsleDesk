//! 灵动岛表面：**一个独立的分层窗口**，不是一个画在全屏图上的圆角矩形。
//!
//! 为什么必须是独立窗口（架构红线，别滑回去）：v0.0.5 把 Dock / 岛 / 顶栏 / 台前调度
//! 全画进一张 `WS_EX_TRANSPARENT` 全屏图，结果没有窗口句柄 → 没有命中测试（鼠标移过去
//! 岛不理人）→ 没有独立玻璃（后景进不来）→ 只能靠定时器轮转姿态冒充"动画"，
//! 和 Dock 是同一种死法。
//!
//! 本模块的做法：
//! - 类名 `IsleDeskIslandSurface`，独立 `WS_POPUP`；扩展样式
//!   `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`
//! - 几何与动画参数**全部来自 `isle_core::tokens` 与 `island::Metrics`**：
//!   收起 128 DIP（192 px）/ 展开 320 DIP（480 px）/ 高 48 DIP（72 px）/ 圆角 24 DIP（36 px），
//!   水平居中于屏幕（2560 宽时展开态左边界正好 1040、中心 1280）
//! - 宽度由弹簧推：`x'' = -k(x - target) - c·x'`，`k = ω²`、`c = 2ζω`（`tokens::motion::SPRING_*`），
//!   每帧按 `tokens::motion::ISLAND_STEP_HZ`（480 Hz）定步长推进
//! - 悬停进入 / 离开都有延迟（`ISLAND_HOVER_DELAY_MS` / `ISLAND_LEAVE_DELAY_MS`），
//!   由 `WM_MOUSEMOVE` / `WM_MOUSELEAVE` 驱动，**不是定时轮转姿态**
//! - 背景是**采集桌面再合成**的玻璃（`apps::capture_screen` → `isle_core::glass::render_plate`），
//!   不是壁纸模糊、不是纯色块；采样只在窗口**不可见**时做（给自己一帧全透明），
//!   因此不需要 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`——那个 API 会把窗口
//!   从截图/录屏里整块抹掉，验收取不到证据
//! - `WM_PAINT` 一律交 `DefWindowProcW`（本窗口只用 `UpdateLayeredWindow` 出画；
//!   自己处理 WM_PAINT 会变成 7 秒 4.7 万次重绘、CPU 50%+ 的那个坑）
//!
//! 关于 `WS_EX_NOREDIRECTIONBITMAP`：M3 之前的注释写过"它要求由 DirectComposition
//! 提供内容，和 `UpdateLayeredWindow` 不共存"——这条结论**已被 M4 实测推翻**。本机
//! （Win11 26200 级）设了该位之后窗口 rect / 可见性 / `WindowFromPoint` / 画面全正常
//! （对照截图 `review/m4/A-noredir-crop.png` ↔ `B-ulw-crop.png`，岛内 y=40 平均亮度
//! 都是 80.56）。本版**保留**该位，与 Dock / 顶栏 / 舞台三个表面的扩展样式对齐。

#![cfg(windows)]

use core::ffi::c_void;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowRect, KillTimer, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenu, TranslateMessage, MSG, SM_CXSCREEN, SW_SHOWNOACTIVATE,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use isle_core::dock::{Rect, Spring};
use isle_core::glass::{PanelSpec, Params, Plate, Sample};
use isle_core::island::{EngineKind, Metrics};
use isle_core::paint::{Canvas, Rgba};
use isle_core::tokens::{motion, size, MaterialKind};

/// 顶层窗口类名（验收脚本按这个名字找窗口）。
pub const CLASS_NAME: &str = "IsleDeskIslandSurface";

// ---- 窗口消息 / 定时器 id ----
/// 后景可能变了（本模块自己投递，不在这里抓屏）。
const WM_ISLAND_BACKDROP: u32 = WM_APP + 0x61;
const TIMER_HOVER: usize = 1;
const TIMER_LEAVE: usize = 2;
const TIMER_FRAME: usize = 3;
const TIMER_POLL: usize = 4;
const TIMER_DEBOUNCE: usize = 5;

/// 帧定时器周期（ms）。这只是"动画期间催一帧"，步长由 `ISLAND_STEP_HZ` 决定。
const FRAME_MS: u32 = 8;
/// 后景签名轮询：只比前台窗口句柄 + 矩形，**不抓屏**（抓屏在去抖定时器里做）。
const POLL_MS: u32 = 400;
const DEBOUNCE_MS: u32 = 200;
const MIN_RESAMPLE_GAP_MS: u64 = 300;

/// 玻璃折射取样外扩（像素）：取 `tokens::size::DOCK_SHADOW_MARGIN`（12 DIP → 18 px）。
fn sample_band(dpi: u32) -> i32 {
    ((size::DOCK_SHADOW_MARGIN as f64) * f64::from(dpi) / 96.0).round() as i32
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

/// 鼠标消息 lParam 里的客户区坐标（低 16 位 x、高 16 位 y，各自按有符号 16 位解释）。
/// **不读 `GetCursorPos`**：本机有别的进程在抢鼠标，读全局指针会把"别人挪的位置"当成用户位置。
fn get_x_lparam(l: LPARAM) -> i32 {
    (l as u32 & 0xFFFF) as u16 as i16 as i32
}

fn get_y_lparam(l: LPARAM) -> i32 {
    ((l as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// `TrackMouseEvent`：只要 `WM_MOUSELEAVE` 一件事，为一个函数开 feature 门不划算，这里直接声明。
#[repr(C)]
struct TrackMouseEventIn {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: HWND,
    dw_hover_time: u32,
}

const TME_LEAVE: u32 = 0x0000_0002;

#[link(name = "user32")]
extern "system" {
    fn TrackMouseEvent(lpevent: *mut TrackMouseEventIn) -> i32;
}

fn track_leave(hwnd: HWND) -> bool {
    let mut t = TrackMouseEventIn {
        cb_size: std::mem::size_of::<TrackMouseEventIn>() as u32,
        dw_flags: TME_LEAVE,
        hwnd_track: hwnd,
        dw_hover_time: 0,
    };
    unsafe { TrackMouseEvent(&mut t) != 0 }
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct IslandState {
    hwnd: HWND,
    /// 物理像素度量：`w_capsule=192`、`w_expanded=480`、`height=72`、`radius_capsule=36`
    metrics: Metrics,
    /// 最宽缓冲（480×72），每帧只换 `psize`/`pptSrc`，不重建 DIB
    dib: isle_win32::surface::Dib,
    plate: Option<Plate>,
    glass_ok: bool,
    band: i32,
    /// 宽度弹簧（高度固定，不需要第二条）
    w: Spring,
    engine: EngineKind,
    expanded: bool,
    /// 左键切换：固定展开（离开也不收）
    pinned: bool,
    hovering: bool,
    animating: bool,
    anim_target_ms: u64,
    anim_reason: &'static str,
    last_frame_ms: u64,
    screen_w: i32,
    origin_y: i32,
    last_resample_ms: u64,
    resample_count: u32,
    last_backdrop_sig: (isize, i32, i32, i32, i32),
    tracking_leave: bool,
    click_count: u32,
    hover_count: u32,
    leave_count: u32,
    expand_ms: u64,
    collapse_ms: u64,
    present_errs: u32,
}

impl IslandState {
    fn width(&self) -> i32 {
        (self.w.x.round() as i32).clamp(self.metrics.w_capsule, self.metrics.w_expanded)
    }

    fn height(&self) -> i32 {
        self.metrics.height
    }

    /// 目标宽：展开或固定展开 → 480，否则 192。
    fn target_w(&self) -> i32 {
        if self.expanded || self.pinned {
            self.metrics.w_expanded
        } else {
            self.metrics.w_capsule
        }
    }

    /// 窗口左上角：水平居中、顶边 `metrics.top_margin`（屏比岛窄时贴左，不出负 x）。
    fn origin(&self) -> (i32, i32) {
        let w = self.width();
        ((self.screen_w - w).max(0) / 2, self.origin_y)
    }

    /// 采一次桌面并合成玻璃板（覆盖最宽形态 + 折射外扩）。
    fn capture_plate(&self) -> Option<Plate> {
        let band = self.band;
        let w = self.metrics.w_expanded;
        let h = self.metrics.height;
        let x = ((self.screen_w - w).max(0) / 2 - band).max(0);
        let y = self.origin_y - band;
        let sw = w + 2 * band;
        let sh = h + 2 * band;
        let bgra = isle_win32::apps::capture_screen(x, y, sw, sh)?;
        if bgra.len() != (sw * sh) as usize {
            return None;
        }
        let sample = Sample::new(sw, sh, bgra, now_ms());
        let params = Params::resolve(MaterialKind::LiquidGlass, false, self.metrics.dpi, None);
        let spec = PanelSpec {
            inset: band,
            // `radius_dip` 是 DIP 不是像素：`metrics` 里是 DPI 换算后的像素，这里除回 DPI。
            radius_dip: ((self.metrics.radius_capsule as f64) * 96.0 / f64::from(self.metrics.dpi))
                .round() as i32,
        };
        isle_core::glass::render_plate(&sample, &params, &spec)
    }

    /// 重画并提交。玻璃板按**最宽**形态采，这里按当前宽度居中裁切再重裁圆角。
    fn paint(&mut self) {
        let w = self.width();
        let h = self.height();
        let radius = self.metrics.radius_capsule;
        let (ox, oy) = self.origin();
        let dw = self.dib.width();
        let painted_glass = {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
            let mut ok = false;
            if let Some(plate) = self.plate.as_ref() {
                if plate.h == h && plate.w >= w {
                    let src_x = (plate.w - w) / 2;
                    for y in 0..h {
                        let src_row = (y * plate.w + src_x) as usize;
                        let dst_row = (y * dw) as usize;
                        px[dst_row..dst_row + w as usize]
                            .copy_from_slice(&plate.bgra[src_row..src_row + w as usize]);
                    }
                    ok = true;
                }
            }
            ok
        };

        let pad = self.metrics.pad_capsule.max(6);
        let pinned = self.pinned;
        let capsule_w = self.metrics.w_capsule;
        let expanded_w = self.metrics.w_expanded;
        let dh = self.dib.height();
        {
            let px = self.dib.pixels();
            // 裁四角：玻璃板是按**最宽**形态合成的，按当前宽度居中裁出来的左右边是平口，
            // 必须按圆角把四角抹成透明，否则胶囊是"方头"的。
            let body = Rect::new(0, 0, w, h);
            if painted_glass {
                let r = radius as f32;
                for y in 0..h {
                    for x in 0..w {
                        if isle_core::paint::sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, body, r)
                            > 0.5
                        {
                            px[(y * dw + x) as usize] = 0;
                        }
                    }
                }
            }
            let mut cv = Canvas { px, w: dw, h: dh };
            let body = Rect::new(0, 0, w, h);
            if !painted_glass {
                // 采样失败：半透明深色圆角板（明确是降级，不冒充玻璃；诊断行会写"采样失败"）。
                cv.round_rect(body, radius, Rgba::black(0.72));
            }
            // 内描边：让胶囊有边界，别糊成一团。
            cv.stroke_round_rect(body, radius, 1, Rgba::white(0.10));
            // 状态点：固定展开 = 更亮更大。这是**可观察**的点击结果（不是只打日志）。
            let dot_r = (pad as f32 / 3.0).max(2.0);
            let dot_a = if pinned { 0.95 } else { 0.45 };
            cv.circle(
                w as f32 - pad as f32 - dot_r,
                h as f32 / 2.0,
                dot_r,
                Rgba::white(dot_a),
            );
            // 左侧三条"呼吸条"：随弹簧进度变宽变亮（用宽度说话，不是写死几像素的假高亮）。
            let grow = (w - capsule_w) as f32 / (expanded_w - capsule_w).max(1) as f32;
            for i in 0..3 {
                let bw = 6.0 + 18.0 * grow;
                let bh = 3.0;
                let bx = pad as f32 + 4.0;
                let by = h as f32 / 2.0 - 7.0 + (i as f32) * 7.0;
                cv.round_rect(
                    Rect::new(bx as i32, by as i32, bw as i32, bh as i32),
                    2,
                    Rgba::white(0.28 + 0.5 * grow),
                );
            }
        }

        let err = isle_win32::surface::present_rect(
            self.hwnd as isize,
            &self.dib,
            ox,
            oy,
            isle_win32::surface::SrcRect { x: 0, y: 0, w, h },
        );
        if let Err(e) = err {
            // 出画失败只有第一次值得喊（每帧喊会刷屏），但绝不许静默——静默会让
            // "看得见窗口却什么都没有"变成查不出来的悬案。
            if self.present_errs == 0 {
                println!("岛: present_rect 失败（宽 {w}px 高 {h}px）：{e}");
            }
            self.present_errs = self.present_errs.saturating_add(1);
        }
    }

    /// 窗口**不可见**时的首帧：采玻璃 + 出画。
    fn first_paint(&mut self) {
        self.plate = self.capture_plate();
        self.glass_ok = self.plate.is_some();
        self.last_resample_ms = now_ms();
        self.paint();
    }

    /// 窗口**已经可见**时重采一帧：先交一帧全透明把自己从抓屏里摘掉，再抓、再画回来。
    fn resample_visible(&mut self) {
        let t0 = now_ms();
        if t0.saturating_sub(self.last_resample_ms) < MIN_RESAMPLE_GAP_MS {
            return;
        }
        let w = self.width();
        let h = self.height();
        let (ox, oy) = self.origin();
        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
        }
        let _ = isle_win32::surface::present_rect(
            self.hwnd as isize,
            &self.dib,
            ox,
            oy,
            isle_win32::surface::SrcRect { x: 0, y: 0, w, h },
        );
        self.plate = self.capture_plate();
        self.glass_ok = self.plate.is_some();
        let t1 = now_ms();
        self.paint();
        let t2 = now_ms();
        self.resample_count += 1;
        self.last_resample_ms = t2;
        println!(
            "岛: 重采样 #{} 宽={}px 透明帧+抓屏+合成 {}ms 重画 {}ms（玻璃={}）",
            self.resample_count,
            w,
            t1 - t0,
            t2 - t1,
            if self.glass_ok {
                "采样成功"
            } else {
                "采样失败，保留上一帧"
            }
        );
    }

    /// 推进弹簧一帧（480 Hz 子步）。返回是否还需要继续。
    fn step_spring(&mut self) -> bool {
        let now = now_ms();
        let dt = ((now.saturating_sub(self.last_frame_ms)) as f32 / 1000.0).clamp(0.0, 0.05);
        self.last_frame_ms = now;
        let target = self.target_w() as f32;
        let step = 1.0 / motion::ISLAND_STEP_HZ;
        let mut left = dt;
        while left > 0.0 {
            let d = left.min(step);
            self.w.step(d, target);
            left -= d;
        }
        let done = (self.w.x - target).abs() < 0.5 && self.w.v.abs() < 5.0;
        if done {
            self.w.settle(target);
        }
        done
    }
}

// ---------------------------------------------------------------------------
// 后景签名（只比句柄 + 矩形，不抓屏）
// ---------------------------------------------------------------------------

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

fn schedule_resample(hwnd: HWND) {
    unsafe {
        SetTimer(hwnd, TIMER_DEBOUNCE, DEBOUNCE_MS, None);
    }
}

// ---------------------------------------------------------------------------
// 消息处理
// ---------------------------------------------------------------------------

static mut STATE: *mut IslandState = core::ptr::null_mut();

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_ptr = STATE;
    match msg {
        WM_MOUSEMOVE => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            if !st.tracking_leave {
                st.tracking_leave = track_leave(hwnd);
            }
            let (lx, ly) = (get_x_lparam(lparam), get_y_lparam(lparam));
            let inside = lx >= 0 && ly >= 0 && lx < st.width() && ly < st.height();
            if inside && !st.hovering {
                st.hovering = true;
                st.hover_count += 1;
                unsafe {
                    KillTimer(hwnd, TIMER_LEAVE);
                    SetTimer(
                        hwnd,
                        TIMER_HOVER,
                        motion::ISLAND_HOVER_DELAY_MS as u32,
                        None,
                    );
                }
                println!(
                    "岛: 指针进入 ({lx}, {ly}) 宽={}px 悬停延迟 {}ms",
                    st.width(),
                    motion::ISLAND_HOVER_DELAY_MS
                );
            }
            0
        }
        WM_MOUSELEAVE => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            st.tracking_leave = false;
            st.hovering = false;
            st.leave_count += 1;
            unsafe {
                KillTimer(hwnd, TIMER_HOVER);
                if !st.pinned {
                    SetTimer(
                        hwnd,
                        TIMER_LEAVE,
                        motion::ISLAND_LEAVE_DELAY_MS as u32,
                        None,
                    );
                }
            }
            println!(
                "岛: 指针离开 宽={}px 离开延迟 {}ms（固定展开={}）",
                st.width(),
                motion::ISLAND_LEAVE_DELAY_MS,
                st.pinned
            );
            0
        }
        WM_LBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            let (lx, ly) = (get_x_lparam(lparam), get_y_lparam(lparam));
            if lx >= 0 && ly >= 0 && lx < st.width() && ly < st.height() {
                st.click_count += 1;
                let was = st.expanded;
                st.pinned = !st.pinned;
                // 点一下 = 切换"固定展开"；不固定时是否展开完全由指针在不在于决定。
                st.expanded = st.pinned || st.hovering;
                println!(
                    "岛: 左键 #{} 命中岛体 ({lx}, {ly}) → 固定展开={} 展开={}→{} 目标={}px",
                    st.click_count,
                    st.pinned,
                    was,
                    st.expanded,
                    st.target_w()
                );
                unsafe { start_anim(hwnd) };
            } else {
                println!("岛: 左键落在岛外 ({lx}, {ly})");
            }
            0
        }
        WM_RBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let menu = unsafe { CreatePopupMenu() };
            if !menu.is_null() {
                let text = wide("退出 IsleDesk 岛");
                unsafe {
                    AppendMenuW(menu, 0, 1, text.as_ptr());
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    // NOACTIVATE 窗口要先拿前台，否则菜单点外面不消失。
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
                        let (own, kernel) = isle_win32::instance::request_quit(hwnd as isize);
                        println!(
                            "岛: 菜单「退出」→ PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）"
                        );
                    }
                }
            }
            0
        }
        isle_win32::instance::WM_ISLEDESK_QUIT => {
            unsafe {
                if !st_ptr.is_null() {
                    let st = &*st_ptr;
                    println!(
                        "岛: 收到 WM_ISLEDESK_QUIT → DestroyWindow（统计 悬停进入 {} 次 / 离开 {} 次 / 点击 {} 次 / 展开 {}ms / 收回 {}ms / 重采样 {} 次 / 动画中={}）",
                        st.hover_count,
                        st.leave_count,
                        st.click_count,
                        st.expand_ms,
                        st.collapse_ms,
                        st.resample_count,
                        st.animating
                    );
                }
                DestroyWindow(hwnd);
            }
            0
        }
        // 本窗口只用 UpdateLayeredWindow 出画；WM_PAINT 必须交回默认处理。
        WM_PAINT => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            schedule_resample(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ISLAND_BACKDROP => {
            schedule_resample(hwnd);
            0
        }
        WM_TIMER => {
            if st_ptr.is_null() {
                return 0;
            }
            match wparam {
                TIMER_HOVER => unsafe {
                    KillTimer(hwnd, TIMER_HOVER);
                    let st = &mut *st_ptr;
                    if st.hovering && !st.expanded {
                        st.expanded = true;
                        println!(
                            "岛: 悬停 {}ms 到期 → 展开（目标 {}px）",
                            motion::ISLAND_HOVER_DELAY_MS,
                            st.target_w()
                        );
                        start_anim(hwnd);
                    }
                    0
                },
                TIMER_LEAVE => unsafe {
                    KillTimer(hwnd, TIMER_LEAVE);
                    let st = &mut *st_ptr;
                    if !st.hovering && !st.pinned && st.expanded {
                        st.expanded = false;
                        println!(
                            "岛: 离开 {}ms 到期 → 收回（目标 {}px）",
                            motion::ISLAND_LEAVE_DELAY_MS,
                            st.target_w()
                        );
                        start_anim(hwnd);
                    }
                    0
                },
                TIMER_FRAME => unsafe {
                    let st = &mut *st_ptr;
                    let done = st.step_spring();
                    st.paint();
                    if done {
                        KillTimer(hwnd, TIMER_FRAME);
                        st.animating = false;
                        let elapsed = now_ms().saturating_sub(st.anim_target_ms);
                        if st.target_w() == st.metrics.w_expanded {
                            st.expand_ms = elapsed;
                        } else {
                            st.collapse_ms = elapsed;
                        }
                        println!(
                            "岛: {} 到位 宽={}px 用时 {}ms（{}）",
                            st.anim_reason,
                            st.width(),
                            elapsed,
                            if st.glass_ok {
                                "玻璃=真"
                            } else {
                                "玻璃=降级"
                            }
                        );
                    }
                    0
                },
                TIMER_POLL => unsafe {
                    let st = &mut *st_ptr;
                    let sig = backdrop_sig();
                    if sig != st.last_backdrop_sig {
                        st.last_backdrop_sig = sig;
                        schedule_resample(hwnd);
                    }
                    KillTimer(hwnd, TIMER_POLL);
                    SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
                    0
                },
                TIMER_DEBOUNCE => unsafe {
                    KillTimer(hwnd, TIMER_DEBOUNCE);
                    let st = &mut *st_ptr;
                    st.resample_visible();
                    st.last_backdrop_sig = backdrop_sig();
                    0
                },
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_HOVER);
                KillTimer(hwnd, TIMER_LEAVE);
                KillTimer(hwnd, TIMER_FRAME);
                KillTimer(hwnd, TIMER_POLL);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                if !st_ptr.is_null() {
                    drop(Box::from_raw(st_ptr));
                }
                STATE = core::ptr::null_mut();
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 开始/继续一段弹簧动画：对齐时间戳、起帧定时器。
unsafe fn start_anim(hwnd: HWND) {
    let st = &mut *STATE;
    st.animating = true;
    st.anim_target_ms = now_ms();
    st.last_frame_ms = now_ms();
    st.anim_reason = if st.target_w() == st.metrics.w_expanded {
        "展开"
    } else {
        "收回"
    };
    SetTimer(hwnd, TIMER_FRAME, FRAME_MS, None);
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

/// 创建岛独立窗口、采玻璃、出首帧，然后自己跑消息泵。
/// 规范几何（收起态，物理像素）：`isled-kernel` 算重排基准用。
/// 用同一套 `Metrics`，不复制公式。
pub fn nominal_rect(screen_w: i32, dpi: u32) -> (i32, i32, i32, i32) {
    let m = Metrics::for_dpi(dpi);
    // 屏比胶囊还窄（拆屏/竖屏）时宽度收到屏宽、原点贴左：不出负坐标、不出负宽度。
    let w = m.w_capsule.min(screen_w.max(1));
    ((screen_w - w).max(0) / 2, m.top_margin, w, m.height)
}

pub fn run() -> i32 {
    isle_win32::apps::enable_dpi_awareness();
    let hinstance = unsafe { GetModuleHandleW(core::ptr::null_mut()) };
    let class = wide(CLASS_NAME);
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
    if unsafe { RegisterClassW(&wc) } == 0 {
        // 同进程内热重建（停线程再起）第二次起会走到这里：类已经注册过（1410）。
        // 类注册是进程级的、线程退出不会撤销它，所以"已存在"该复用，不是失败。
        const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
        let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            eprintln!("岛: RegisterClassW 失败（类 {CLASS_NAME}）err={err}");
            return 1;
        }
        println!("岛: 类 {CLASS_NAME} 已注册→复用（热重建）");
    }

    // 扩展样式按 M4 要求带 `WS_EX_NOREDIRECTIONBITMAP`(0x00200000)。
    // 之前 Dock 的注释里写过"它和 `UpdateLayeredWindow` 不共存"——本机（Win11 26200 级）
    // 实测是**可以共存**的：设了该位之后窗口 rect / 可见性 / `WindowFromPoint` / 画面
    // 全正常（对照截图 review/m4/A-noredir-crop.png ↔ B-ulw-crop.png，岛内 y=40
    // 平均亮度都是 80.56）。所以这里按 M4 要求保留该位，不再沿用旧结论。
    const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
    let ex = WS_EX_LAYERED
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TOPMOST
        | WS_EX_NOREDIRECTIONBITMAP;
    let title = wide("IsleDesk Island");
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
        eprintln!("岛: CreateWindowExW 失败");
        return 1;
    }

    let dpi = isle_win32::apps::window_dpi(hwnd as isize);
    let metrics = Metrics::for_dpi(dpi);
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let band = sample_band(dpi);

    let Some(dib) = isle_win32::surface::Dib::new(metrics.w_expanded, metrics.height) else {
        eprintln!("岛: DIB 创建失败");
        return 1;
    };

    let engine = EngineKind::default();
    let (omega, zeta) = engine.spring_params();
    let mut w = Spring::new();
    w.omega = omega;
    w.zeta = zeta;
    w.settle(metrics.w_capsule as f32);

    let mut state = Box::new(IslandState {
        hwnd,
        metrics,
        dib,
        plate: None,
        glass_ok: false,
        band,
        w,
        engine,
        expanded: false,
        pinned: false,
        hovering: false,
        animating: false,
        anim_target_ms: 0,
        anim_reason: "静止",
        last_frame_ms: 0,
        screen_w,
        origin_y: metrics.top_margin,
        last_resample_ms: 0,
        resample_count: 0,
        last_backdrop_sig: (0, 0, 0, 0, 0),
        tracking_leave: false,
        click_count: 0,
        hover_count: 0,
        leave_count: 0,
        expand_ms: 0,
        collapse_ms: 0,
        present_errs: 0,
    });
    unsafe {
        STATE = &mut *state as *mut IslandState;
    }

    // 首帧在窗口不可见时采（所以玻璃里不会出现自己）。
    state.first_paint();
    let (ox, oy) = state.origin();
    println!(
        "岛: 窗口 0x{:X} 类={} 缓冲 {}×{} 收起 {}×{} 展开 {}×{} @ ({}, {}) dpi={} 圆角 {}px 顶边 {}px 居中中心 x={}",
        hwnd as usize,
        CLASS_NAME,
        state.dib.width(),
        state.dib.height(),
        metrics.w_capsule,
        metrics.height,
        metrics.w_expanded,
        metrics.height,
        ox,
        oy,
        dpi,
        metrics.radius_capsule,
        metrics.top_margin,
        screen_w / 2
    );
    println!(
        "岛: 引擎={} 弹簧 ω={} ζ={} 子步 {}Hz 悬停延迟 {}ms 离开延迟 {}ms 标称展开 {}ms 玻璃={}",
        state.engine.name(),
        omega,
        zeta,
        motion::ISLAND_STEP_HZ,
        motion::ISLAND_HOVER_DELAY_MS,
        motion::ISLAND_LEAVE_DELAY_MS,
        motion::ISLAND_EXPAND_MS,
        if state.glass_ok {
            "采样成功"
        } else {
            "采样失败→降级深色板"
        }
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    state.paint();
    state.last_backdrop_sig = backdrop_sig();
    unsafe {
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
    }
    println!(
        "岛: 后景轮询 {}ms（只比前台窗口句柄+矩形，不抓屏）/ 去抖 {}ms / 最小间隔 {}ms / WM_PAINT→DefWindowProcW",
        POLL_MS, DEBOUNCE_MS, MIN_RESAMPLE_GAP_MS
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
        STATE = core::ptr::null_mut();
    }
    0
}

/// 窗口是否在（诊断用）。
pub fn is_open() -> bool {
    unsafe { !STATE.is_null() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> Metrics {
        Metrics::for_dpi(144)
    }

    #[test]
    fn 度量与令牌一致() {
        let m = metrics();
        assert_eq!(m.w_capsule, 192, "收起 = 128 DIP × 1.5");
        assert_eq!(m.w_expanded, 480, "展开 = 320 DIP × 1.5");
        assert_eq!(m.height, 72, "高 = 48 DIP × 1.5");
        assert_eq!(m.radius_capsule, 36, "圆角 = 24 DIP × 1.5");
    }

    #[test]
    fn 居中时展开态左边界是一零四零() {
        // 2560 宽屏幕上：展开 480 → x = 1040；收起 192 → x = 1184，两者中心都是 1280。
        let m = metrics();
        let screen = 2560;
        assert_eq!((screen - m.w_expanded) / 2, 1040);
        assert_eq!((screen - m.w_capsule) / 2, 1184);
        assert_eq!((screen - m.w_expanded) / 2 + m.w_expanded / 2, screen / 2);
    }

    #[test]
    fn 弹簧在标称时长内到位() {
        // 与 `docs/进度.md` M4 的判据同源：192 → 480 应该在 ISLAND_EXPAND_MS 量级内到位。
        let m = metrics();
        let (omega, zeta) = EngineKind::default().spring_params();
        let mut s = Spring::new();
        s.omega = omega;
        s.zeta = zeta;
        s.settle(m.w_capsule as f32);
        let target = m.w_expanded as f32;
        let step = 1.0 / motion::ISLAND_STEP_HZ;
        let mut elapsed_ms = 0.0_f32;
        let mut reached = None;
        while elapsed_ms < 800.0 {
            s.step(step, target);
            elapsed_ms += step * 1000.0;
            if reached.is_none() && (s.x - target).abs() < 2.4 {
                reached = Some(elapsed_ms);
            }
        }
        let reached = reached.expect("弹簧 800 ms 内必须到 480");
        let nominal = motion::ISLAND_EXPAND_MS as f32;
        assert!(
            (reached - nominal).abs() < nominal * 0.5,
            "到位时间 {reached:.0} ms 与标称 {nominal:.0} ms 差太多"
        );
        assert!((s.x - target).abs() < 2.4, "最终宽 {} 应贴近 480", s.x);
    }

    #[test]
    fn 引擎名可回读() {
        for n in EngineKind::NAMES {
            assert_eq!(EngineKind::from_name(n).map(|e| e.name()), Some(n));
        }
        assert_eq!(EngineKind::from_name("不存在"), None);
        assert_eq!(EngineKind::default().name(), "daozai");
    }
}

#[cfg(test)]
mod dpi_matrix {
    use super::*;

    /// 冻结分辨率：收起态 192×72 @ (1184, 12)，与 M5 真机实测一致。
    #[test]
    fn 冻结几何_2560x1440_144dpi() {
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        let m = Metrics::for_dpi(144);
        assert_eq!(m.w_expanded, 480);
        assert_eq!((2560 - m.w_expanded) / 2, 1040, "展开态仍居中");
    }

    /// 四档 DPI：宽度与顶边距按比例。
    #[test]
    fn 四档_dpi_宽度与顶边距() {
        assert_eq!(nominal_rect(2560, 96), (1216, 8, 128, 48));
        assert_eq!(nominal_rect(2560, 120), (1200, 10, 160, 60));
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        assert_eq!(nominal_rect(2560, 192), (1152, 16, 256, 96));
    }

    /// 四种屏：稳定水平居中，y 只跟 DPI 走。
    #[test]
    fn 四种屏_144dpi_居中() {
        assert_eq!(nominal_rect(1920, 144), (864, 12, 192, 72));
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        assert_eq!(nominal_rect(3440, 144), (1624, 12, 192, 72));
        assert_eq!(nominal_rect(3840, 144), (1824, 12, 192, 72));
    }

    /// 屏比胶囊还窄：宽度收到屏宽、原点归零，不出负数。
    #[test]
    fn 窄屏夹取() {
        assert_eq!(nominal_rect(200, 144), (4, 12, 192, 72));
        assert_eq!(nominal_rect(100, 144), (0, 12, 100, 72));
        assert_eq!(nominal_rect(100, 192), (0, 16, 100, 96));
        for sw in [1920_i32, 640, 320, 100, 40] {
            for dpi in [96_u32, 120, 144, 192] {
                let (x, y, w, h) = nominal_rect(sw, dpi);
                assert!(x >= 0 && y >= 0, "原点为负 sw={sw} dpi={dpi}");
                assert!(w > 0 && h > 0, "尺寸非正 sw={sw} dpi={dpi}");
                assert!(x + w <= sw.max(w), "越界 sw={sw} dpi={dpi}");
            }
        }
    }
}
