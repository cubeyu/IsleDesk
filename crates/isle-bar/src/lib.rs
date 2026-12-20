//! 顶栏表面：**一个独立的分层窗口**，左右两段真玻璃，中间给岛的展开态让位。
//!
//! 架构红线（和岛同一条，别滑回去）：表面必须是独立顶层窗口，不许画进全屏叠层。
//! 没有窗口句柄就没有命中测试，鼠标点到按钮上不会有任何反应，v0.0.5 就是这么死的。
//!
//! 本模块的做法：
//! - 类名 `IsleDeskBarSurface`，`WS_POPUP`；扩展样式
//!   `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP`
//! - 几何**全部来自 `isle_core::tokens::size`**（DIP，按 DPI 换算成像素），零硬编码：
//!   `BAR_HEIGHT=36`（@144 → 54 px）、`BAR_SCREEN_MARGIN_X=12`（@144 → 18 px，窗口到
//!   屏幕边缘的距离）、`BAR_PAD_X=12`（@144 → 18 px，段内左右内边距）、
//!   `BAR_SEG_GAP=16`（@144 → 24 px）、`BAR_RADIUS=12`（@144 → 18 px）
//! - 中间让位的宽度取 `size::ISLAND_W_EXPANDED`（320 DIP → 480 px）：岛在最宽形态下
//!   也不会被顶栏压住；这一段 alpha 为 0，命中测试会穿过去（分层窗口按像素 alpha 判定）
//! - 玻璃是**采集桌面再合成**（`apps::capture_screen` → `isle_core::glass::render_plate`），
//!   左右两段各采一次；采样只在窗口**不可见**时做（先给自己一帧全透明）
//! - 交互：左段时钟 + 日期；右段「刷新」「退出」两个按钮。点按钮 → `stdout` 留行 +
//!   可观察后果（刷新 = 重采样；退出 = `WM_ISLEDESK_QUIT` → 进程消失）
//! - `WM_PAINT` 一律交 `DefWindowProcW`（本窗口只用 `UpdateLayeredWindow` 出画）

#![cfg(windows)]

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowRect, KillTimer, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, MSG, SM_CXSCREEN, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use isle_core::bar_widgets::{
    hit_rects, layout_with as widgets_layout, system_widgets_ext, Hit as WidgetHit, SystemTexts,
    WidgetRules, ID_POWER, ID_VOLUME, ID_WIFI,
};
use isle_core::dock::Rect;
use isle_core::glass::{PanelSpec, Params, Plate, Sample};
use isle_core::layout::Rect as LRect;
use isle_core::paint::{Canvas, Rgba};
use isle_core::status::power_view;
use isle_core::sysctl::{mem_percent, Brightness, Sampler};
use isle_core::tokens::{color, size, MaterialKind};
use isle_win32::sysctl::{read_cpu_times, read_memory, BrightnessReader};
use isle_win32::sysstat::VolumeMeter;
use isle_win32::text::GdiMeasurer;
use isle_win32::text::{draw_text, measure_text_px, TextAlign, TextStyle};

/// 顶层窗口类名（验收脚本按这个名字找窗口）。
pub const CLASS_NAME: &str = "IsleDeskBarSurface";

// ---- 窗口消息 / 定时器 id ----
/// 后景可能变了（本模块自己投递，不在这里抓屏）。
const WM_BAR_BACKDROP: u32 = WM_APP + 0x71;
/// 宿主（`isled-kernel`）通知"岛还在不在"：wparam=0 岛停用（中段填玻璃），非 0 岛启用（中段让位，可点穿）。
pub const WM_BAR_ISLAND: u32 = WM_APP + 0x72;
const TIMER_CLOCK: usize = 1;
const TIMER_POLL: usize = 2;
const TIMER_DEBOUNCE: usize = 3;
/// 右段三枚读数的轮询（电量 / 音量 / Wi-Fi）：值变了才重画。
const TIMER_WIDGETS: usize = 4;

const CLOCK_MS: u32 = 1000;
const WIDGET_MS: u32 = 1000;
/// 采样节拍（毫秒）= `WIDGET_MS`：顶栏读数本来就一秒刷一次，采样与刷新同一个节拍，
/// 不另起一个定时器。`Sampler` 内部还有半拍抖动保护，两次 tick 靠得太近时不出读数。
const WIDGET_INTERVAL_MS: u64 = WIDGET_MS as u64;
const POLL_MS: u32 = 400;
const DEBOUNCE_MS: u32 = 200;
const MIN_RESAMPLE_GAP_MS: u64 = 300;

/// 两个按钮之间留的间隙：直接用段间距令牌，不另造常量。
fn btn_gap(dpi: u32) -> i32 {
    scale(size::BAR_SEG_GAP, dpi)
}

/// DIP → 像素（`tokens` 里全是 DIP，文件头写明"绘制前统一乘 DPI 缩放"）。
pub fn scale(dip: i32, dpi: u32) -> i32 {
    (f64::from(dip) * f64::from(dpi) / 96.0).round() as i32
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

/// 鼠标消息 lParam 里的客户区坐标。**不读 `GetCursorPos`**：本机有别的进程在抢鼠标，
/// 读全局指针会把"别人挪的位置"当成用户位置（M3/M4 踩过）。
fn get_x_lparam(l: LPARAM) -> i32 {
    (l as u32 & 0xFFFF) as u16 as i16 as i32
}

fn get_y_lparam(l: LPARAM) -> i32 {
    ((l as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}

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
// 几何
// ---------------------------------------------------------------------------

/// 顶栏几何（窗口矩形 + 两段玻璃 + 两个按钮，全在**客户区坐标**里）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarGeom {
    pub dpi: u32,
    /// `BAR_SCREEN_MARGIN_X` 换算后的像素：窗口到屏幕边缘的距离（只管落位）。
    pub margin: i32,
    /// `BAR_PAD_X` 换算后的像素：段内左右内边距（文字离段边、按钮贴段右边）。
    pub pad: i32,
    pub height: i32,
    pub radius: i32,
    /// `BAR_SEG_GAP` 换算后的像素：段与岛之间、按钮之间的间隙。
    pub gap: i32,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
    /// 左段（客户区坐标，`x` 恒为 0）。
    pub left_w: i32,
    /// 右段起点（客户区坐标）。
    pub right_x: i32,
    pub right_w: i32,
    /// 岛展开态在本窗口里让出的区间（用于诊断与单测）。
    pub island_lo: i32,
    pub island_hi: i32,
    pub btn_w: i32,
}

impl BarGeom {
    /// 按屏幕宽与 DPI 算一遍。`screen_w` 是**物理像素**（本机 2560）。
    pub fn for_screen(screen_w: i32, dpi: u32) -> Self {
        // 两个数分开取：屏幕边距管窗口落位，段内内边距管按钮/文字离段边。
        // 现在两者都是 12 DIP（@144 → 18 px），拆开后几何与 M5 实测逐值一致。
        let margin = scale(size::BAR_SCREEN_MARGIN_X, dpi);
        let pad = scale(size::BAR_PAD_X, dpi);
        let height = scale(size::BAR_HEIGHT, dpi);
        let radius = scale(size::BAR_RADIUS, dpi);
        let gap = scale(size::BAR_SEG_GAP, dpi);
        let island_w = scale(size::ISLAND_W_EXPANDED, dpi);
        let win_x = margin;
        let win_y = margin;
        // 屏比两边距还窄时窗口宽度收到 ≥1：绝不出零/负宽度（DIB 建不出来）。
        let win_w = (screen_w - 2 * margin).max(1);
        let win_h = height;
        // 岛水平居中于屏幕 → 客户区里也让位于屏幕中心 ± island_w/2，再各让 gap。
        // 窄屏上岛让位区间夹进窗口：宁可少让几像素，也不许算出负宽度或越界坐标。
        let center_local = screen_w / 2 - win_x;
        let island_lo = (center_local - island_w / 2).clamp(0, win_w);
        let island_hi = (center_local + island_w / 2).clamp(island_lo, win_w);
        let left_w = (island_lo - gap).clamp(0, win_w);
        let right_x = (island_hi + gap).clamp(0, win_w);
        let right_w = (win_w - right_x).max(0);
        // 右段窄到塞不下「刷新 + 退出」时按钮宽退回 0：宁可这两个按钮不出现，
        // 也不许它们跑到左段上面去接管点击（`hit` 用零宽矩形，永不命中）。
        let btn_px = height + pad;
        let btn_w = if 2 * btn_px + btn_gap(dpi) + 2 * pad <= right_w {
            btn_px
        } else {
            0
        };
        Self {
            dpi,
            margin,
            pad,
            height,
            radius,
            gap,
            win_x,
            win_y,
            win_w,
            win_h,
            left_w,
            right_x,
            right_w,
            island_lo,
            island_hi,
            btn_w,
        }
    }

    /// 按岛开关给分段：岛启用时左右两段、中间让开；岛停用时是**一整条**（R1）。
    ///
    /// 为什么停用岛要连成一条：中间那 480 px 原来是 alpha=0 让点击穿到岛，
    /// 岛不在时它就是一截空洞——顶栏中间缺一块比"少一个表面"更难解释。
    pub fn segments(&self, island_gap: bool) -> Vec<Rect> {
        if island_gap {
            vec![self.left_rect(), self.right_rect()]
        } else {
            vec![Rect::new(0, 0, self.win_w, self.height)]
        }
    }

    pub fn left_rect(&self) -> Rect {
        Rect::new(0, 0, self.left_w, self.height)
    }

    pub fn right_rect(&self) -> Rect {
        Rect::new(self.right_x, 0, self.right_w, self.height)
    }

    /// 「刷新」按钮（右段内左起）。
    pub fn refresh_rect(&self) -> Rect {
        let x = self.right_x + self.right_w - self.pad - 2 * self.btn_w - btn_gap(self.dpi);
        Rect::new(x.max(self.right_x), 0, self.btn_w, self.height)
    }

    /// 「退出」按钮（贴右内边距）。
    pub fn exit_rect(&self) -> Rect {
        let x = self.right_x + self.right_w - self.pad - self.btn_w;
        Rect::new(x.max(self.right_x), 0, self.btn_w, self.height)
    }

    /// 点在哪个控件上：0 = 刷新，1 = 退出，`None` = 没命中控件。
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if y < 0 || y >= self.height {
            return None;
        }
        let inside = |r: Rect| x >= r.x && x < r.x + r.w;
        if inside(self.exit_rect()) {
            Some(1)
        } else if inside(self.refresh_rect()) {
            Some(0)
        } else {
            None
        }
    }

    /// 点在哪个玻璃段上：0 = 左段，1 = 右段，`None` = 中间让岛的那一段（可点穿）。
    pub fn seg_at(&self, x: i32) -> Option<usize> {
        if x >= 0 && x < self.left_w {
            Some(0)
        } else if x >= self.right_x && x < self.right_x + self.right_w {
            Some(1)
        } else {
            None
        }
    }
}

/// 玻璃折射取样外扩（像素）：`DOCK_SHADOW_MARGIN`（12 DIP）。
fn sample_band(dpi: u32) -> i32 {
    scale(size::DOCK_SHADOW_MARGIN, dpi)
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct BarState {
    hwnd: HWND,
    geom: BarGeom,
    dib: isle_win32::surface::Dib,
    /// 各段玻璃板，长度随 `island_gap` 变化（岛停用时只有一块整条板）
    plates: Vec<Option<Plate>>,
    glass_ok: Vec<bool>,
    /// 中间是否给岛让位（R1）。由宿主（`isled-kernel`）按 `components.toml` 投递。
    island_gap: bool,
    band: i32,
    clock: String,
    date: String,
    /// 0 = 刷新，1 = 退出
    hover: Option<usize>,
    tracking_leave: bool,
    last_resample_ms: u64,
    resample_count: u32,
    repaint_count: u32,
    click_count: u32,
    refresh_count: u32,
    last_sig: (isize, i32, i32, i32, i32),
    present_errs: u32,
    clock_font: i32,
    date_font: i32,
    btn_font: i32,
    widget_font: i32,
    /// 右段读数的文本（降级已完成：读不到的写 `—`）
    texts: SystemTexts,
    /// 采样节拍：谁管「两次 CPU 采样隔多久」「基线该不该换」
    sampler: Sampler,
    /// 屏亮度（`percent == None` = 读不到，屏上写 `—`，不当 100%）
    brightness: Brightness,
    /// 亮度的取数器：物理显示器句柄表枚举一次，之后每拍只发一个 `GetMonitorBrightness`。
    /// `WM_DISPLAYCHANGE` / `WM_SETTINGCHANGE` 时失效重枚举（见 `WndProc` 那一支）。
    brightness_reader: BrightnessReader,
    /// 这一拍的 CPU / 内存占用百分比；`None` = 这一路没有读数
    cpu: Option<f64>,
    mem: Option<f64>,
    /// 排好的挂件（客户区坐标 + 自己拥有的一份文本）；命中与绘制都看它
    placed: Vec<PlacedSnap>,
    /// 挂件带（客户区坐标）；诊断用，`None` = 段窄到没有带
    widget_band: Option<LRect>,
    /// 本轮是否真排上了字：GDI 度量器拿不到 DC 时是 `false`（不画字，不退回估算）
    widgets_ok: bool,
    /// 是否已经排过一次（首帧前要排一次，之后只在文本真的变了才重排）
    laid_out: bool,
    /// 音量端点只建一次（`VolumeMeter` 缓存 COM 端点）
    meter: VolumeMeter,
    /// GDI 真度量：顶栏右对齐，估算宽了会把字挤出段外
    measurer: Option<GdiMeasurer>,
    /// 读数变化导致的重排次数（诊断）
    widget_updates: u32,
}

/// 排好的挂件（表面侧自己拥有的一份）。`id` 是 `bar_widgets` 里的那三个常量之一。
struct PlacedSnap {
    id: &'static str,
    rect: LRect,
    text: Option<String>,
}

/// `bar_widgets` 的挂件 id → 静态常量（命中日志用；三个 id 只在那里定义一次）。
fn static_id(id: &str) -> &'static str {
    [ID_POWER, ID_VOLUME, ID_WIFI]
        .into_iter()
        .find(|k| *k == id)
        .unwrap_or("?")
}

/// 顶栏几何用 `dock::Rect`，排布用 `layout::Rect`（同一个形状，两个模块各自的类型）。
fn lrect(r: Rect) -> LRect {
    LRect::new(r.x, r.y, r.w, r.h)
}

fn greet_texts() -> (String, String) {
    let mut st = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    unsafe { GetLocalTime(&mut st) };
    let dow = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    let wd = dow.get(st.wDayOfWeek as usize).copied().unwrap_or("周?");
    let clock = format!(
        "{:02}:{:02}",
        isle_win32::clock::local_minutes_of_day() / 60,
        isle_win32::clock::local_minutes_of_day() % 60
    );
    let date = format!("{}月{}日 {}", st.wMonth, st.wDay, wd);
    (clock, date)
}

/// 段内圆角裁剪：`x`/`y` 是**段内局部坐标**，圆角矩形也必须按段内坐标建。
///
/// 拿局部坐标去比绝对矩形（`seg.x = 1526`）时，整段都会被判成"在圆角外"，
/// 于是右段（含「刷新」「退出」）被整块抹成透明 —— 既不显示也点不中。
fn corner_outside(seg: Rect, x: i32, y: i32, radius: f32) -> bool {
    let local = Rect::new(0, 0, seg.w, seg.h);
    isle_core::paint::sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, local, radius) > 0.5
}

impl BarState {
    fn size(&self) -> (i32, i32) {
        (self.geom.win_w, self.geom.win_h)
    }

    /// 采一段并合成玻璃板（覆盖该段 + 折射外扩）。
    fn capture_seg(&self, seg: Rect) -> Option<Plate> {
        let band = self.band;
        let sw = seg.w + 2 * band;
        let sh = seg.h + 2 * band;
        let x = self.geom.win_x + seg.x - band;
        let y = self.geom.win_y - band;
        let bgra = isle_win32::apps::capture_screen(x, y, sw, sh)?;
        if bgra.len() != (sw * sh) as usize {
            return None;
        }
        let sample = Sample::new(sw, sh, bgra, now_ms());
        let params = Params::resolve(MaterialKind::LiquidGlass, false, self.geom.dpi, None);
        let spec = PanelSpec {
            inset: band,
            // `tokens` 里的 `BAR_RADIUS` 本来就是 DIP，不用像岛那样从像素除回来。
            radius_dip: size::BAR_RADIUS,
        };
        isle_core::glass::render_plate(&sample, &params, &spec)
    }

    fn capture_all(&mut self) {
        let segs = self.geom.segments(self.island_gap);
        self.plates = vec![None; segs.len()];
        self.glass_ok = vec![false; segs.len()];
        for (i, seg) in segs.iter().enumerate() {
            if seg.w <= 0 {
                continue;
            }
            self.plates[i] = self.capture_seg(*seg);
            self.glass_ok[i] = self.plates[i].is_some();
        }
    }

    /// 重画并提交（`UpdateLayeredWindow`）。玻璃板按段裁切 + 重裁圆角。
    fn paint(&mut self) {
        let (dw, dh) = self.size();
        let geom = self.geom;
        let segs = geom.segments(self.island_gap);
        let seg_n = segs.len();
        let hover = self.hover;

        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }

            // 1) 贴玻璃
            let mut painted = vec![false; seg_n];
            for (i, seg) in segs.iter().enumerate() {
                if let Some(plate) = self.plates.get(i).and_then(|p| p.as_ref()) {
                    if plate.h == seg.h && plate.w == seg.w {
                        for y in 0..seg.h {
                            let src = (y * plate.w) as usize;
                            let dst = (y * dw + seg.x) as usize;
                            px[dst..dst + seg.w as usize]
                                .copy_from_slice(&plate.bgra[src..src + seg.w as usize]);
                        }
                        painted[i] = true;
                    }
                }
            }

            // 2) 裁圆角 + 降级板 + 内描边
            let r = geom.radius as f32;
            for (i, seg) in segs.iter().enumerate() {
                if seg.w <= 0 {
                    continue;
                }
                if painted[i] {
                    for y in 0..seg.h {
                        for x in 0..seg.w {
                            if corner_outside(*seg, x, y, r) {
                                px[(y * dw + seg.x + x) as usize] = 0;
                            }
                        }
                    }
                }
            }
            let mut cv = Canvas { px, w: dw, h: dh };
            for (i, seg) in segs.iter().enumerate() {
                if seg.w <= 0 {
                    continue;
                }
                if !painted[i] {
                    // 采样失败：半透明深色圆角板。明确是降级，不冒充玻璃。
                    cv.round_rect(*seg, geom.radius, Rgba::black(0.72));
                }
                cv.stroke_round_rect(*seg, geom.radius, 1, Rgba::white(0.10));
            }

            // 3) 按钮底：悬停才亮，亮的是**真命中区域**，不是装饰
            let btns = [geom.refresh_rect(), geom.exit_rect()];
            for (i, b) in btns.iter().enumerate() {
                if hover == Some(i) {
                    let a = if i == 1 { 0.22 } else { 0.16 };
                    cv.round_rect(
                        Rect::new(b.x + 2, b.y + 4, b.w - 4, b.h - 8),
                        geom.radius / 2,
                        Rgba::white(a),
                    );
                }
            }
        }

        // 4) 文字（GDI 掩码 → 预乘合成）
        let pad = geom.pad;
        let h = geom.height;
        let t1 = color::TEXT_1;
        let t2 = color::TEXT_2;
        let clock_w = measure_text_px(&self.clock, self.clock_font, false) + 4;
        draw_text(
            &mut self.dib,
            &self.clock,
            pad,
            0,
            clock_w,
            h,
            &TextStyle {
                font_px: self.clock_font,
                rgb: (t1.r, t1.g, t1.b),
                alpha: 0.96,
                align: TextAlign::Left,
                cjk: false,
            },
        );
        let date_x = pad + clock_w + geom.gap / 2;
        draw_text(
            &mut self.dib,
            &self.date,
            date_x,
            0,
            geom.left_w - date_x - pad,
            h,
            &TextStyle {
                font_px: self.date_font,
                rgb: (t2.r, t2.g, t2.b),
                alpha: 0.90,
                align: TextAlign::Left,
                cjk: true,
            },
        );
        let btns = [
            (geom.refresh_rect(), "刷新", 0usize),
            (geom.exit_rect(), "退出", 1usize),
        ];
        for (b, label, idx) in btns {
            draw_text(
                &mut self.dib,
                label,
                b.x,
                b.y,
                b.w,
                b.h,
                &TextStyle {
                    font_px: self.btn_font,
                    rgb: (t1.r, t1.g, t1.b),
                    alpha: if self.hover == Some(idx) { 1.0 } else { 0.86 },
                    align: TextAlign::Center,
                    cjk: true,
                },
            );
        }

        // 5) 右段挂件读数（宽度已由 GDI 真度量排好、文本也已截断；这里只落字）
        if self.widgets_ok {
            for p in &self.placed {
                let Some(text) = p.text.as_deref() else {
                    continue;
                };
                let cjk = isle_win32::text::is_wide_text(text);
                draw_text(
                    &mut self.dib,
                    text,
                    p.rect.x,
                    p.rect.y,
                    p.rect.w,
                    p.rect.h,
                    &TextStyle {
                        font_px: self.widget_font,
                        rgb: (t2.r, t2.g, t2.b),
                        alpha: 0.92,
                        align: TextAlign::Center,
                        cjk,
                    },
                );
            }
        }

        let err =
            isle_win32::surface::present(self.hwnd as isize, &self.dib, geom.win_x, geom.win_y);
        if let Err(e) = err {
            if self.present_errs == 0 {
                println!("顶栏: present 失败（{}×{}）：{e}", dw, dh);
            }
            self.present_errs = self.present_errs.saturating_add(1);
        }
        self.repaint_count = self.repaint_count.saturating_add(1);
    }

    /// 窗口**不可见**时的首帧：采玻璃 + 出画。
    fn first_paint(&mut self) {
        self.capture_all();
        self.last_resample_ms = now_ms();
        self.paint();
    }

    /// R1：岛开关变了 → 给顶栏换分段并重采玻璃。
    ///
    /// 不走 `resample_visible`：那条路有 300 ms 最小间隔，改配置后可能被吞掉，
    /// 留下"旧板数 + 新段数"的错配（表现是降级成深色板）。这里强制走一遍。
    fn apply_island_gap(&mut self, gap: bool) {
        self.island_gap = gap;
        let (dw, dh) = self.size();
        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
        }
        // 先交透明帧把自己从抓屏里摘掉，否则会把上一帧的自己抓进玻璃
        let _ = isle_win32::surface::present(
            self.hwnd as isize,
            &self.dib,
            self.geom.win_x,
            self.geom.win_y,
        );
        self.capture_all();
        self.paint();
        self.last_resample_ms = now_ms();
        self.last_sig = backdrop_sig();
        let segs = self.geom.segments(gap);
        let widths: Vec<i32> = segs.iter().map(|s| s.w).collect();
        println!(
            "顶栏: 岛让位切换 island_gap={gap} 分段 {} 各段宽 {widths:?} 缓冲 {dw}×{dh} 玻璃 {:?}",
            segs.len(),
            self.glass_ok
        );
    }

    /// 窗口**已经可见**时重采：先交一帧全透明把自己从抓屏里摘掉，再抓、再画回来。
    fn resample_visible(&mut self) {
        let t0 = now_ms();
        if t0.saturating_sub(self.last_resample_ms) < MIN_RESAMPLE_GAP_MS {
            return;
        }
        let (dw, dh) = self.size();
        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
        }
        let _ = isle_win32::surface::present(
            self.hwnd as isize,
            &self.dib,
            self.geom.win_x,
            self.geom.win_y,
        );
        self.capture_all();
        let t1 = now_ms();
        self.paint();
        let t2 = now_ms();
        self.resample_count = self.resample_count.saturating_add(1);
        self.last_resample_ms = t2;
        println!(
            "顶栏: 重采样 #{} 窗口 {}×{} 透明帧+抓屏+合成 {}ms 重画 {}ms（段数 {} 各段玻璃={:?}）",
            self.resample_count,
            dw,
            dh,
            t1 - t0,
            t2 - t1,
            self.glass_ok.len(),
            self.glass_ok
        );
    }

    /// 读一次系统状态（电量 / 音量 / Wi-Fi），文本真的变了才重排 + 重画。
    ///
    /// 返回 `true` = 屏上的字变了。读数轮询 1 s 一次，但**不是**每秒重画整条顶栏：
    /// 电量百分比、音量取整值、Wi-Fi 三态都没变就什么都不做（`value_compact` /
    /// `Wifi::text` 已经把「标量抖 1e-7」这种噪声四舍五入掉了）。
    fn sync_widgets(&mut self) -> bool {
        // 首帧量不到 DC 时这里每轮再试一次：GDI 恢复后挂件能自己回来。
        if self.measurer.is_none() {
            self.measurer = GdiMeasurer::new();
        }
        let power = power_view(isle_win32::sysstat::power_reading());
        let volume = self.meter.read();
        let wifi = isle_win32::sysstat::wifi_reading();
        // 三路各问一次系统：读不到就是读不到，不给 0 / 100 / 满格顶上
        self.brightness = self.brightness_reader.read();
        // CPU 要两个样本：`Sampler` 管节拍与基线，本拍算不出就是 `None`（屏上 `—`）
        self.cpu = read_cpu_times().and_then(|times| self.sampler.tick(now_ms(), times));
        self.mem = read_memory().and_then(|(avail, total)| mem_percent(avail, total));
        let texts = SystemTexts::new(power, volume, wifi)
            .with_brightness(self.brightness)
            .with_monitor(self.cpu, self.mem);
        if texts == self.texts && self.laid_out {
            return false;
        }
        self.texts = texts;
        // 屏上那三个字原样落一行（只在设了 `ISLED_READOUT_LOG` 时写）：A–D ④ 的「屏上」
        // 一侧因此不用 OCR。写失败只吞掉这一次 —— 诊断口坏掉不该影响顶栏。
        if let Some(path) = isle_core::readout::log_path() {
            let _ = isle_core::readout::append(
                &path,
                now_ms(),
                &isle_core::readout::Readout::of(&self.texts),
            );
        }
        self.layout_widgets();
        self.widget_updates = self.widget_updates.saturating_add(1);
        true
    }

    /// 按当前文本重排右段挂件（宽度一律走 GDI 真度量）。
    ///
    /// **拿不到 DC 时不退回估算**：顶栏是右对齐，估算宽了正文会挤出段外、窄了会在字上
    /// 截断（`%` 那次就是这么被裁的）。这时一个挂件都不排、只留两枚按钮，并打一条日志
    /// 说明降级原因；下一轮 `sync_widgets` 会再试着建 DC。
    fn layout_widgets(&mut self) {
        self.laid_out = true;
        let seg = lrect(self.geom.right_rect());
        let dpi = self.geom.dpi;
        let snapshot = {
            let Some(measurer) = self.measurer.as_ref() else {
                self.widgets_ok = false;
                self.placed.clear();
                self.widget_band = None;
                println!(
                    "顶栏: 挂件 无 GDI 度量器（CreateCompatibleDC 失败）→ 本轮不排字、也不退回估算，只留按钮"
                );
                return;
            };
            let ws = system_widgets_ext(&self.texts);
            let plan = widgets_layout(seg, dpi, &ws, WidgetRules::bar(), measurer);
            let placed: Vec<PlacedSnap> = plan
                .placed
                .iter()
                .map(|p| PlacedSnap {
                    id: static_id(p.id),
                    rect: p.rect,
                    text: p.text.clone(),
                })
                .collect();
            let dropped: Vec<&'static str> = plan.dropped.iter().map(|d| static_id(d.id)).collect();
            (placed, plan.band, dropped, plan.overflow)
        };
        let (placed, band, dropped, overflow) = snapshot;
        self.widgets_ok = true;
        self.placed = placed;
        self.widget_band = band;
        let summary: Vec<String> = self
            .placed
            .iter()
            .map(|p| {
                format!(
                    "{}={:?}@({},{},{}×{})",
                    p.id, p.text, p.rect.x, p.rect.y, p.rect.w, p.rect.h
                )
            })
            .collect();
        println!(
            "顶栏: 挂件 排布 {} 枚 [{}] 丢弃 {:?} 带 {:?} overflow={} 读数 电量={:?} 音量={:?} Wi-Fi={:?} 亮度={:?} CPU={:?} 内存={:?}",
            self.placed.len(),
            summary.join(" "),
            dropped,
            band,
            overflow,
            self.texts.power,
            self.texts.volume,
            self.texts.wifi,
            self.brightness.percent,
            self.cpu,
            self.mem
        );
    }

    /// 1 s 时钟：只有分钟（或日期）变了才重画——**重画≠重采样**。
    fn tick_clock(&mut self) {
        let (clock, date) = greet_texts();
        if clock != self.clock || date != self.date {
            self.clock = clock;
            self.date = date;
            self.paint();
            println!("顶栏: 时钟 {} {} 重画（不重采样）", self.clock, self.date);
        }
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

static mut STATE: *mut BarState = core::ptr::null_mut();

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
            let hit = st.geom.hit(lx, ly);
            if hit != st.hover {
                st.hover = hit;
                st.paint();
                match hit {
                    Some(0) => println!("顶栏: 指针进入「刷新」按钮 ({lx}, {ly})"),
                    Some(1) => println!("顶栏: 指针进入「退出」按钮 ({lx}, {ly})"),
                    _ => println!("顶栏: 指针离开按钮 ({lx}, {ly})"),
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            st.tracking_leave = false;
            if st.hover.is_some() {
                st.hover = None;
                st.paint();
                println!("顶栏: 指针离开窗口");
            }
            0
        }
        WM_LBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            let (lx, ly) = (get_x_lparam(lparam), get_y_lparam(lparam));
            st.click_count = st.click_count.saturating_add(1);
            // 一次命中走同一份排布：按钮优先，其后才是挂件（顺序在 `hit_rects` 里定死）
            let rects: Vec<LRect> = st.placed.iter().map(|p| p.rect).collect();
            let hit = hit_rects(
                &rects,
                Some(lrect(st.geom.refresh_rect())),
                Some(lrect(st.geom.exit_rect())),
                lx,
                ly,
            );
            match hit {
                Some(WidgetHit::Exit) => {
                    // 统一入口：先投自己（单表面 exe 就是整进程退出），再向内核控制窗补一枪
                    // —— 内核模式下只投给自己的话，另外三个表面会留在屏幕上。
                    let (own, kernel) = isle_win32::instance::request_quit(hwnd as isize);
                    println!(
                        "顶栏: 左键 #{} 命中「退出」({lx}, {ly}) → PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）",
                        st.click_count
                    );
                }
                Some(WidgetHit::Refresh) => {
                    st.refresh_count = st.refresh_count.saturating_add(1);
                    println!(
                        "顶栏: 左键 #{} 命中「刷新」({lx}, {ly}) → 立即重采样（第 {} 次）",
                        st.click_count, st.refresh_count
                    );
                    // 刷新是用户显式要求，跳过最小间隔：先把 last 清零再说。
                    st.last_resample_ms = 0;
                    st.resample_visible();
                    st.last_sig = backdrop_sig();
                }
                Some(WidgetHit::Widget(i)) => {
                    // 本批只记日志：挂件点什么都不做（动作留到有真功能那轮，别顺手加）
                    let (id, text) = match st.placed.get(i) {
                        Some(p) => (p.id, p.text.clone().unwrap_or_default()),
                        None => ("?", String::new()),
                    };
                    println!(
                        "顶栏: 左键 #{} 命中挂件「{id}」({lx}, {ly}) 读数={text:?} —— 本批只记日志，动作待接",
                        st.click_count
                    );
                }
                None => {
                    println!(
                        "顶栏: 左键 #{} 落在 ({lx}, {ly}) 无控件（段={:?}）",
                        st.click_count,
                        st.geom.seg_at(lx)
                    );
                }
            }
            0
        }
        WM_RBUTTONUP => {
            let menu = unsafe { CreatePopupMenu() };
            if !menu.is_null() {
                let text = wide("退出 IsleDesk 顶栏");
                unsafe {
                    AppendMenuW(menu, 0, 1, text.as_ptr());
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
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
                            "顶栏: 菜单「退出」→ PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）"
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
                        "顶栏: 收到 WM_ISLEDESK_QUIT → DestroyWindow（统计 重采样 {} 次 / 重画 {} 次 / 点击 {} 次 / 刷新 {} 次 / 挂件重排 {} 次）",
                        st.resample_count,
                        st.repaint_count,
                        st.click_count,
                        st.refresh_count,
                        st.widget_updates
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
            // 换屏 / 改分辨率后主显示器的物理句柄表可能整个变了：让下一拍重枚举。
            // 句柄在这里就归还（`invalidate` 内部 Destroy），不等重枚举时才还。
            if !st_ptr.is_null() {
                unsafe {
                    let st = &mut *st_ptr;
                    st.brightness_reader.invalidate();
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_BAR_BACKDROP => {
            schedule_resample(hwnd);
            0
        }
        // R1：宿主告诉顶栏"岛还在不在"。岛停用时中段填玻璃连成一条（再不透明，自然就不点穿了）。
        WM_BAR_ISLAND => {
            if st_ptr.is_null() {
                return 0;
            }
            let gap = wparam != 0;
            unsafe {
                let st = &mut *st_ptr;
                if st.island_gap != gap {
                    st.apply_island_gap(gap);
                }
            }
            0
        }
        WM_TIMER => {
            if st_ptr.is_null() {
                return 0;
            }
            match wparam {
                TIMER_CLOCK => unsafe {
                    let st = &mut *st_ptr;
                    st.tick_clock();
                    0
                },
                TIMER_POLL => unsafe {
                    let st = &mut *st_ptr;
                    let sig = backdrop_sig();
                    if sig != st.last_sig {
                        st.last_sig = sig;
                        schedule_resample(hwnd);
                    }
                    KillTimer(hwnd, TIMER_POLL);
                    SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
                    0
                },
                TIMER_WIDGETS => unsafe {
                    let st = &mut *st_ptr;
                    if st.sync_widgets() {
                        st.paint();
                    }
                    0
                },
                TIMER_DEBOUNCE => unsafe {
                    KillTimer(hwnd, TIMER_DEBOUNCE);
                    let st = &mut *st_ptr;
                    st.resample_visible();
                    st.last_sig = backdrop_sig();
                    0
                },
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_CLOCK);
                KillTimer(hwnd, TIMER_POLL);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                KillTimer(hwnd, TIMER_WIDGETS);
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

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

/// 创建顶栏独立窗口、采玻璃、出首帧，然后自己跑消息泵。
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
            eprintln!("顶栏: RegisterClassW 失败（类 {CLASS_NAME}）err={err}");
            return 1;
        }
        println!("顶栏: 类 {CLASS_NAME} 已注册→复用（热重建）");
    }

    let title = wide("IsleDesk Bar");
    // 扩展样式：`WS_EX_NOREDIRECTIONBITMAP`(0x00200000) 按 M4 的实测结论保留——
    // 它和 `UpdateLayeredWindow` 在本机可以共存（旧结论已推翻，见 docs/进度.md M4）。
    const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
    let ex = WS_EX_LAYERED
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TOPMOST
        | WS_EX_NOREDIRECTIONBITMAP;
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
        eprintln!("顶栏: CreateWindowExW 失败");
        return 1;
    }

    let dpi = isle_win32::apps::window_dpi(hwnd as isize);
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let geom = BarGeom::for_screen(screen_w, dpi);
    let band = sample_band(dpi);

    unsafe {
        SetWindowPos(
            hwnd,
            core::ptr::null_mut(),
            geom.win_x,
            geom.win_y,
            geom.win_w,
            geom.win_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    let Some(dib) = isle_win32::surface::Dib::new(geom.win_w, geom.win_h) else {
        eprintln!("顶栏: DIB 创建失败（{}×{}）", geom.win_w, geom.win_h);
        return 1;
    };

    let (clock, date) = greet_texts();
    let mut state = Box::new(BarState {
        hwnd,
        geom,
        dib,
        plates: vec![None, None],
        glass_ok: vec![false, false],
        island_gap: true,
        band,
        clock,
        date,
        hover: None,
        tracking_leave: false,
        last_resample_ms: 0,
        resample_count: 0,
        repaint_count: 0,
        click_count: 0,
        refresh_count: 0,
        last_sig: (0, 0, 0, 0, 0),
        present_errs: 0,
        clock_font: scale(size::FONT_SCALE[3], dpi),
        date_font: scale(size::FONT_SCALE[2], dpi),
        btn_font: scale(size::FONT_SCALE[2], dpi),
        widget_font: scale(WidgetRules::bar().font_dip, dpi),
        texts: SystemTexts::default(),
        sampler: Sampler::new(WIDGET_INTERVAL_MS),
        brightness: Brightness::new(None),
        brightness_reader: BrightnessReader::new(),
        cpu: None,
        mem: None,
        placed: Vec::new(),
        widget_band: None,
        widgets_ok: false,
        laid_out: false,
        meter: VolumeMeter::new(),
        measurer: GdiMeasurer::new(),
        widget_updates: 0,
    });
    unsafe {
        STATE = &mut *state as *mut BarState;
    }

    // 首帧前先取一次读数并排好挂件：第一帧屏幕上就该有值，而不是等到 1 s 后
    state.sync_widgets();
    // 首帧在窗口不可见时采（玻璃里不会出现自己）。
    state.first_paint();

    let l = geom.left_rect();
    let r = geom.right_rect();
    let rb = geom.refresh_rect();
    let eb = geom.exit_rect();
    println!(
        "顶栏: 窗口 0x{:X} 类={} 缓冲 {}×{} 屏宽 {} dpi={} 高 {}px 圆角 {}px",
        hwnd as usize, CLASS_NAME, geom.win_w, geom.win_h, screen_w, dpi, geom.height, geom.radius
    );
    println!(
        "顶栏: 几何 距边 {}px(BAR_SCREEN_MARGIN_X 12 DIP) 段内 {}px(BAR_PAD_X 12 DIP) 段间距 {}px(BAR_SEG_GAP 16 DIP) 左段 {}×{} @({},0) 岛让位 [{},{}) 右段 {}×{} @({},0)",
        geom.margin, geom.pad, geom.gap, l.w, l.h, l.x, geom.island_lo, geom.island_hi, r.w, r.h, r.x
    );
    println!(
        "顶栏: 按钮 刷新 {}×{} @({},0) 退出 {}×{} @({},0) 字体 时钟 {}px 日期 {}px 按钮 {}px",
        rb.w, rb.h, rb.x, eb.w, eb.h, eb.x, state.clock_font, state.date_font, state.btn_font
    );
    println!(
        "顶栏: 挂件 电量={:?} 音量={:?} Wi-Fi={:?} 亮度={:?} CPU={:?} 内存={:?} 字体 {}px 带 {:?} 测量器={} 轮询 {}ms",
        state.texts.power,
        state.texts.volume,
        state.texts.wifi,
        state.brightness.percent,
        state.cpu,
        state.mem,
        state.widget_font,
        state.widget_band,
        if state.measurer.is_some() {
            "GDI 真度量"
        } else {
            "不可用（不排字）"
        },
        WIDGET_MS
    );
    println!(
        "顶栏: 玻璃 各段={:?}（采样外扩 {}px）/ 后景轮询 {}ms / 去抖 {}ms / 最小间隔 {}ms / WM_PAINT→DefWindowProcW / 岛让位收发={}",
        state.glass_ok,
        band,
        POLL_MS,
        DEBOUNCE_MS,
        MIN_RESAMPLE_GAP_MS,
        state.island_gap
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    state.paint();
    state.last_sig = backdrop_sig();
    unsafe {
        SetTimer(hwnd, TIMER_CLOCK, CLOCK_MS, None);
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
        SetTimer(hwnd, TIMER_WIDGETS, WIDGET_MS, None);
    }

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

    fn g() -> BarGeom {
        BarGeom::for_screen(2560, 144)
    }

    #[test]
    fn 岛停用时顶栏是一整条不再让位() {
        let g = g();
        // 岛启用：两段，中间留出岛让位（M5 实测就是这一种）
        let two = g.segments(true);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0], g.left_rect());
        assert_eq!(two[1], g.right_rect());
        // 两段之间是岛让位：不重叠，且合起来不够整窗宽（那段空洞就是留给岛的）
        assert!(two[0].right() < two[1].x, "左右两段之间必须留出岛让位");
        assert!(
            two[0].w + two[1].w < g.win_w,
            "带让位时两段之和必须小于整窗宽（{} < {}）",
            two[0].w + two[1].w,
            g.win_w
        );
        // 岛停用：一整条盖满全窗——中段有玻璃，不再是 alpha=0，自然也不点穿
        let one = g.segments(false);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0], Rect::new(0, 0, g.win_w, g.height));
    }

    #[test]
    fn 几何全部来自令牌且与冻结几何一致() {
        let g = g();
        assert_eq!(g.height, 54, "顶栏高 = BAR_HEIGHT 36 DIP × 1.5");
        assert_eq!(
            g.margin, 18,
            "距边 = BAR_SCREEN_MARGIN_X 12 DIP × 1.5（只管窗口落位）"
        );
        assert_eq!(g.pad, 18, "段内内边距 = BAR_PAD_X 12 DIP × 1.5（只管段内）");
        assert_eq!(g.radius, 18, "圆角 = BAR_RADIUS 12 DIP × 1.5");
        assert_eq!(g.gap, 24, "段间距 = BAR_SEG_GAP 16 DIP × 1.5");
        assert_eq!(g.win_x, 18);
        assert_eq!(g.win_y, 18);
        assert_eq!(g.win_w, 2524, "窗口宽 = 2560 - 2×18");
        assert_eq!(g.win_h, 54);
    }

    #[test]
    fn 中间让开的正是岛展开宽度() {
        let g = g();
        assert_eq!(
            g.island_hi - g.island_lo,
            480,
            "让位宽度 = ISLAND_W_EXPANDED 320 DIP × 1.5"
        );
        assert_eq!(g.island_lo, 1022, "屏幕 1040 - 窗口原点 18");
        assert_eq!(g.island_hi, 1502);
        assert_eq!(g.left_w, 998, "左段 = 1022 - 24");
        assert_eq!(g.right_x, 1526, "右段起点 = 1502 + 24");
        assert_eq!(g.right_w, 998, "右段 = 2524 - 1526");
        assert_eq!(g.left_w, g.right_w, "两段等宽（对称让位）");
    }

    #[test]
    fn 按钮落在右段内且互不重叠() {
        let g = g();
        let rb = g.refresh_rect();
        let eb = g.exit_rect();
        assert_eq!(eb.w, 72, "按钮宽 = 高 54 + 内边距 18");
        assert!(rb.x > g.right_x, "刷新在右段内");
        assert!(rb.x + rb.w < eb.x, "刷新与退出不重叠");
        assert_eq!(eb.x + eb.w, g.right_x + g.right_w - g.pad, "退出贴右内边距");
        assert_eq!(g.hit(eb.x + 1, 10), Some(1));
        assert_eq!(g.hit(rb.x + 1, 10), Some(0));
        assert_eq!(g.hit(g.right_x + 2, 10), None, "段内空白不是控件");
        assert_eq!(g.hit(0, 10), None, "左段时钟区不是控件");
    }

    #[test]
    fn 命中测试不越界() {
        let g = g();
        let eb = g.exit_rect();
        assert_eq!(g.hit(eb.x, g.height), None, "下边界外不算命中");
        assert_eq!(g.hit(-1, 10), None);
        assert_eq!(g.hit(10_000, 10), None);
        assert_eq!(g.seg_at(0), Some(0));
        assert_eq!(g.seg_at(g.left_w + 1), None, "让位区不属任何段（可点穿）");
        assert_eq!(g.seg_at(g.right_x), Some(1));
    }

    #[test]
    fn 不同_dpi_按比例缩放() {
        let g96 = BarGeom::for_screen(1280, 96);
        assert_eq!(g96.height, 36);
        assert_eq!(g96.margin, 12);
        assert_eq!(g96.pad, 12);
        assert_eq!(g96.island_hi - g96.island_lo, 320);
    }

    #[test]
    fn 右段圆角裁剪不整段抹零() {
        let g = g();
        let segs = g.segments(true);
        let right = *segs.last().unwrap();
        assert!(right.x > 0, "右段必须带 x 偏移，否则这条单测测不到回归");
        assert!(
            !corner_outside(right, right.w / 2, right.h / 2, g.radius as f32),
            "段中心不能被圆角裁掉（整段抹零 = 右段既不显示也点不中）"
        );
        assert!(
            corner_outside(right, 0, 0, g.radius as f32),
            "段左上角必须裁成圆角"
        );
    }
}

#[cfg(test)]
mod dpi_matrix {
    use super::*;

    fn g(screen_w: i32, dpi: u32) -> BarGeom {
        BarGeom::for_screen(screen_w, dpi)
    }

    /// 冻结分辨率：与 M5 真机实测逐值相同。任何一个数变了就是回归。
    #[test]
    fn 冻结几何_2560x1440_144dpi() {
        let b = g(2560, 144);
        assert_eq!((b.win_x, b.win_y), (18, 18));
        assert_eq!((b.win_w, b.win_h), (2524, 54));
        assert_eq!(b.left_w, 998);
        assert_eq!((b.island_lo, b.island_hi), (1022, 1502));
        assert_eq!((b.right_x, b.right_w), (1526, 998));
        assert_eq!(b.btn_w, 72);
        assert_eq!((b.refresh_rect().x, b.refresh_rect().w), (2338, 72));
        assert_eq!((b.exit_rect().x, b.exit_rect().w), (2434, 72));
        // 段高与按钮高都等于顶栏高
        assert_eq!(b.left_rect().h, 54);
        assert_eq!(b.exit_rect().h, 54);
    }

    /// 同一块屏，四档 DPI：边距/段/按钮全按比例，岛让位仍居中。
    #[test]
    fn 四档_dpi_同屏缩放() {
        let b = g(2560, 96);
        assert_eq!((b.win_x, b.win_w, b.win_h), (12, 2536, 36));
        assert_eq!((b.island_lo, b.island_hi), (1108, 1428));
        assert_eq!((b.left_w, b.right_x, b.right_w), (1092, 1444, 1092));
        assert_eq!(
            (b.btn_w, b.refresh_rect().x, b.exit_rect().x),
            (48, 2412, 2476)
        );

        let b = g(2560, 120);
        assert_eq!((b.win_x, b.win_w, b.win_h), (15, 2530, 45));
        assert_eq!((b.island_lo, b.island_hi), (1065, 1465));
        assert_eq!((b.left_w, b.right_x, b.right_w), (1045, 1485, 1045));
        assert_eq!(
            (b.btn_w, b.refresh_rect().x, b.exit_rect().x),
            (60, 2375, 2455)
        );

        let b = g(2560, 144);
        assert_eq!((b.win_x, b.win_w, b.win_h), (18, 2524, 54));
        assert_eq!((b.left_w, b.right_x, b.right_w), (998, 1526, 998));

        let b = g(2560, 192);
        assert_eq!((b.win_x, b.win_w, b.win_h), (24, 2512, 72));
        assert_eq!((b.island_lo, b.island_hi), (936, 1576));
        assert_eq!((b.left_w, b.right_x, b.right_w), (904, 1608, 904));
        assert_eq!(
            (b.btn_w, b.refresh_rect().x, b.exit_rect().x),
            (96, 2264, 2392)
        );
    }

    /// 同一档 DPI，四种屏：窗口宽度跟着屏走，岛仍水平居中。
    #[test]
    fn 四种屏_144dpi_落位() {
        let b = g(1920, 144);
        assert_eq!((b.win_x, b.win_w), (18, 1884));
        assert_eq!((b.island_lo, b.island_hi), (702, 1182));
        assert_eq!((b.left_w, b.right_x, b.right_w), (678, 1206, 678));
        assert_eq!((b.refresh_rect().x, b.exit_rect().x), (1698, 1794));

        let b = g(2560, 144);
        assert_eq!((b.win_w, b.left_w, b.right_w), (2524, 998, 998));

        let b = g(3440, 144);
        assert_eq!((b.win_x, b.win_w), (18, 3404));
        assert_eq!((b.island_lo, b.island_hi), (1462, 1942));
        assert_eq!((b.left_w, b.right_x, b.right_w), (1438, 1966, 1438));
        assert_eq!((b.refresh_rect().x, b.exit_rect().x), (3218, 3314));

        let b = g(3840, 144);
        assert_eq!((b.win_x, b.win_w), (18, 3804));
        assert_eq!((b.island_lo, b.island_hi), (1662, 2142));
        assert_eq!((b.left_w, b.right_x, b.right_w), (1638, 2166, 1638));
        assert_eq!((b.refresh_rect().x, b.exit_rect().x), (3618, 3714));
    }

    /// 屏比内容还窄：全部夹在窗口内，按钮不越段、不出负数宽高。
    #[test]
    fn 窄屏退化夹取() {
        let b = g(640, 144);
        assert_eq!((b.win_x, b.win_w, b.win_h), (18, 604, 54));
        assert_eq!((b.island_lo, b.island_hi), (62, 542));
        assert_eq!((b.left_w, b.right_x, b.right_w), (38, 566, 38));
        assert_eq!(b.btn_w, 0, "右段塞不下两个按钮 → 宽退回 0");
        assert_eq!(b.refresh_rect().w, 0);
        assert_eq!(b.exit_rect().w, 0);
        assert!(b.refresh_rect().x >= b.right_x && b.exit_rect().x >= b.right_x);

        // 极窄 + 200%：岛让位铺满整条、两段归零
        let b = g(320, 192);
        assert_eq!((b.win_x, b.win_w, b.win_h), (24, 272, 72));
        assert_eq!((b.island_lo, b.island_hi), (0, 272));
        assert_eq!((b.left_w, b.right_x, b.right_w), (0, 272, 0));
        assert_eq!(b.btn_w, 0);
        assert_eq!(b.hit(200, 10), None, "窄屏上不该有按钮可点");
    }

    /// 不变量：DPI × 分辨率全矩阵下窗口与两段都不越界、不出负数。
    #[test]
    fn 矩阵不越界() {
        for dpi in [96_u32, 120, 144, 192] {
            for sw in [1920_i32, 2560, 3440, 3840, 1280, 1024, 640, 320] {
                let b = g(sw, dpi);
                let tag = format!("dpi={dpi} 屏宽={sw}");
                assert!(b.win_w > 0 && b.win_h > 0, "{tag} 窗口 {b:?}");
                assert!(
                    b.win_x >= 0 && b.win_x + b.win_w <= sw.max(b.win_w),
                    "{tag} 窗口越界"
                );
                assert!(
                    b.left_w >= 0 && b.right_w >= 0 && b.btn_w >= 0,
                    "{tag} 负宽"
                );
                assert!(b.island_lo <= b.island_hi, "{tag} 岛让位反向");
                assert!(b.left_w <= b.island_lo, "{tag} 左段压到岛");
                assert!(b.right_x >= b.island_hi, "{tag} 右段压到岛");
                assert!(b.right_x + b.right_w <= b.win_w, "{tag} 右段越界");
                for r in [b.refresh_rect(), b.exit_rect()] {
                    assert!(r.w >= 0 && r.h > 0, "{tag} 按钮尺寸 {r:?}");
                    assert!(r.x >= b.right_x, "{tag} 按钮跑到段外 {r:?}");
                    assert!(
                        r.w == 0 || r.x + r.w <= b.right_x + b.right_w,
                        "{tag} 按钮越右"
                    );
                }
            }
        }
    }
}
