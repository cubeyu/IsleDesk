//! 台前调度表面：**一个独立的分层窗口**，里面一排卡片，每张卡里是真窗口缩略图。
//!
//! 架构红线（和 Dock / 岛 / 顶栏同一条）：表面必须是独立顶层窗口，不许画进全屏叠层。
//! v0.0.5 的台前调度是全屏图上的几何色块：点不到、没有命中测试、缩略图是画出来的框，
//! 和"假 Dock / 假岛"是同一种死法。
//!
//! 本模块的做法：
//! - 类名 `IsleDeskStageSurface`，`WS_POPUP`；扩展样式
//!   `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP`
//! - 几何**全部来自 `isle_core::tokens::size`**（DIP，按 DPI 换算）：`STAGE_CARD_W=300`、
//!   `STAGE_CARD_H=190`、`STAGE_CARD_GAP=22`、`STAGE_CARD_PAD=10`、`STAGE_CARD_RADIUS=16`、
//!   `STAGE_TITLE_H=24`、`STAGE_TOP=132`（@144 → 450×285 / 间隔 33 / 内边距 15 / 圆角 24 / 标题 36 / 顶边 198）
//! - 缩略图是**真缩略图**：`wincap::list_stage_windows` 挑真窗口 → `wincap::capture_thumbnail`
//!   （PrintWindow(PW_RENDERFULLCONTENT) → DWM 边界 + BitBlt 回退）。抓不到就降级写日志，
//!   **绝不**画个框写标题冒充缩略图
//! - 卡片玻璃是**采集桌面再合成**（`apps::capture_screen` → `isle_core::glass::render_plate`），
//!   每张卡各采一次；采样只在窗口**不可见**时做
//! - 点卡片 → `SetForegroundWindow(目标 hwnd)` + `stdout` 留行
//! - 缩略图按 `motion::STAGE_REFRESH_MS`（真源 `design/tokens.json` 的 `motion.stage.refresh_ms`）重抓；**重抓缩略图 ≠ 重采样玻璃**，
//!   两个计数器分开统计（验收 E 说的"空闲 10 s 重采样 0 次"指的是玻璃）
//! - `WM_PAINT` 一律交 `DefWindowProcW`（本窗口只用 `UpdateLayeredWindow` 出画）

#![cfg(windows)]

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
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

use isle_core::dock::Rect;
use isle_core::glass::{PanelSpec, Params, Plate, Sample};
use isle_core::paint::{Canvas, Rgba};
use isle_core::tokens::{color, motion, size, MaterialKind};
use isle_win32::text::{draw_text, TextAlign, TextStyle};
use isle_win32::wincap::{capture_thumbnail, list_stage_windows, StageWindow};

/// 顶层窗口类名（验收脚本按这个名字找窗口）。
pub const CLASS_NAME: &str = "IsleDeskStageSurface";

/// 同时显示几张卡（超过就不显示，宁可得三张真卡也不要一排糊成一片的假卡）。
pub const SLOTS: usize = 3;

// ---- 窗口消息 / 定时器 id ----
const WM_STAGE_BACKDROP: u32 = WM_APP + 0x81;
const TIMER_POLL: usize = 1;
const TIMER_DEBOUNCE: usize = 2;
const TIMER_REFRESH: usize = 3;
/// 悬停缓动帧定时器（16 ms 一帧）。
const TIMER_HOVER: usize = 4;
const HOVER_FRAME_MS: u32 = 16;

const POLL_MS: u32 = 400;
const DEBOUNCE_MS: u32 = 200;
const MIN_RESAMPLE_GAP_MS: u64 = 300;

/// DIP → 像素（`tokens` 里全是 DIP）。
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

/// 鼠标消息 lParam 里的客户区坐标（**不读 `GetCursorPos`**，本机有别的进程抢鼠标）。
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

/// 舞台几何（窗口矩形 + 每张卡 + 缩略图内框，全在**客户区坐标**里）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageGeom {
    pub dpi: u32,
    pub card_w: i32,
    pub card_h: i32,
    pub gap: i32,
    pub pad: i32,
    pub radius: i32,
    pub title_h: i32,
    pub win_x: i32,
    pub win_y: i32,
    pub win_w: i32,
    pub win_h: i32,
}

impl StageGeom {
    /// 按屏幕宽与 DPI 算一遍。`screen_w` 是物理像素（本机 2560）。
    pub fn for_screen(screen_w: i32, dpi: u32) -> Self {
        let card_w = scale(size::STAGE_CARD_W, dpi);
        let card_h = scale(size::STAGE_CARD_H, dpi);
        let gap = scale(size::STAGE_CARD_GAP, dpi);
        let pad = scale(size::STAGE_CARD_PAD, dpi);
        let radius = scale(size::STAGE_CARD_RADIUS, dpi);
        let title_h = scale(size::STAGE_TITLE_H, dpi);
        let top = scale(size::STAGE_TOP, dpi);
        let content_w = SLOTS as i32 * card_w + (SLOTS as i32 - 1) * gap;
        // 屏比三张卡还窄：窗口收缩进屏幕（超出的卡被窗口裁掉），绝不出负坐标/负宽度。
        let win_w = content_w.min(screen_w.max(1));
        let win_h = card_h;
        Self {
            dpi,
            card_w,
            card_h,
            gap,
            pad,
            radius,
            title_h,
            win_x: (screen_w - win_w).max(0) / 2,
            win_y: top,
            win_w,
            win_h,
        }
    }

    /// 第 `i` 张卡（客户区坐标）。
    pub fn card_rect(&self, i: usize) -> Rect {
        Rect::new(
            i as i32 * (self.card_w + self.gap),
            0,
            self.card_w,
            self.card_h,
        )
    }

    /// 第 `i` 张卡的缩略图内框（客户区坐标）：标题之下、内边距之上。
    pub fn thumb_rect(&self, i: usize) -> Rect {
        let c = self.card_rect(i);
        Rect::new(
            c.x + self.pad,
            c.y + self.title_h,
            c.w - 2 * self.pad,
            c.h - self.title_h - self.pad,
        )
    }

    /// 第 `i` 张卡的标题栏（客户区坐标）。
    pub fn title_rect(&self, i: usize) -> Rect {
        let c = self.card_rect(i);
        Rect::new(c.x + self.pad, c.y, c.w - 2 * self.pad, self.title_h)
    }

    /// 点在哪张卡上。
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        if y < 0 || y >= self.card_h {
            return None;
        }
        (0..SLOTS).find(|i| {
            let c = self.card_rect(*i);
            x >= c.x && x < c.x + c.w
        })
    }
}

/// 玻璃折射取样外扩（像素）：`DOCK_SHADOW_MARGIN`（12 DIP）。
fn sample_band(dpi: u32) -> i32 {
    scale(size::DOCK_SHADOW_MARGIN, dpi)
}

// ---------------------------------------------------------------------------
// 缩略图统计（验收 C 要看数字：平均亮度、唯一颜色数、8×8 指纹）
// ---------------------------------------------------------------------------

/// `(平均亮度, 唯一颜色数, 8×8 指纹位)`
pub fn thumb_stats(thumb: &[u32], w: i32, h: i32) -> (f32, u32, u64) {
    if thumb.is_empty() || w <= 0 || h <= 0 {
        return (0.0, 0, 0);
    }
    let mut sum = 0.0f64;
    let mut seen = std::collections::HashSet::new();
    for p in thumb {
        let r = ((p >> 16) & 0xFF) as f64;
        let g = ((p >> 8) & 0xFF) as f64;
        let b = (p & 0xFF) as f64;
        sum += (r * 0.299 + g * 0.587 + b * 0.114) / 255.0 * 100.0;
        seen.insert(*p);
    }
    let mean = (sum / thumb.len() as f64) as f32;

    // 8×8 指纹：先算 64 格的归一化平均亮度，阈值取"格均值的均值的一半"。
    //
    // 为什么不用固定 50%：本机这些真实窗口平均亮度只有 13~15%，固定 0.5 会让整张
    // 指纹全是 0，内容换了也看不出变化；按本图自适应取阈值，暗窗口一样能出结构。
    let mut cells = [0.0f64; 64];
    let mut bit = 0;
    for gy in 0..8 {
        for gx in 0..8 {
            let x0 = gx * w / 8;
            let x1 = ((gx + 1) * w / 8).max(x0 + 1);
            let y0 = gy * h / 8;
            let y1 = ((gy + 1) * h / 8).max(y0 + 1);
            let mut s = 0.0f64;
            let mut n = 0u32;
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let p = thumb[(y * w + x) as usize];
                    let r = ((p >> 16) & 0xFF) as f64;
                    let g = ((p >> 8) & 0xFF) as f64;
                    let b = (p & 0xFF) as f64;
                    s += (r * 0.299 + g * 0.587 + b * 0.114) / 255.0;
                    n += 1;
                }
            }
            cells[bit] = if n > 0 { s / f64::from(n) } else { 0.0 };
            bit += 1;
        }
    }
    let cell_avg = cells.iter().sum::<f64>() / 64.0;
    let thr = (cell_avg * 0.5).max(1e-6);
    let mut fp = 0u64;
    for (i, c) in cells.iter().enumerate() {
        if *c >= thr && *c > 0.0 {
            fp |= 1 << i;
        }
    }
    (mean, seen.len() as u32, fp)
}

/// 抓回来的帧能不能当真缩略图用。
///
/// 单色（唯一颜色数 ≤ 1）说明 `PrintWindow` 只拿到一张空白帧——DirectComposition /
/// 分层窗口经常这样回全黑。这种帧统计出来平均亮度 0、指纹全 0，贴在卡上就是一块黑玻璃，
/// 等于用假图冒充缩略图，所以一律按"抓不到→降级"处理。
pub fn thumb_usable(px: &[u32], w: i32, h: i32) -> bool {
    !px.is_empty() && thumb_stats(px, w, h).1 > 1
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct Card {
    win: StageWindow,
    thumb: Option<Vec<u32>>,
}

type ThumbBatch = Vec<(StageWindow, Option<Vec<u32>>)>;

struct StageState {
    hwnd: HWND,
    geom: StageGeom,
    dib: isle_win32::surface::Dib,
    plates: [Option<Plate>; SLOTS],
    cards: Vec<Card>,
    band: i32,
    hover: Option<usize>,
    /// 悬停缓动幅度（0 = 静止态描边，1 = 悬停态描边）；只乘在"那一份加强"上。
    hover_amp: f32,
    hover_from: f32,
    hover_to: f32,
    hover_t0: u64,
    tracking_leave: bool,
    last_resample_ms: u64,
    resample_count: u32,
    thumb_round: u32,
    repaint_count: u32,
    click_count: u32,
    last_sig: (isize, i32, i32, i32, i32),
    present_errs: u32,
    title_font: i32,
    /// 缩略图抓取走后台线程：PrintWindow 抓一个 2560×1440 的窗口要 ~0.5 s，
    /// 卡在消息泵里会让悬停/点击全部失灵（这是 M5 自测发现的真问题，不是理论担忧）。
    tx: std::sync::mpsc::Sender<ThumbBatch>,
    rx: std::sync::mpsc::Receiver<ThumbBatch>,
    pending: bool,
}

/// 卡内圆角裁剪：`x`/`y` 是**卡内局部坐标**，圆角矩形也必须按卡内坐标建。
///
/// 用局部坐标去比绝对矩形（卡 0 的 `card.x = 0` 侥幸无事，卡 1/2 依次 +483 px）时
/// 整张卡都会被判成"在圆角外"而抹成透明 —— 与顶栏右段同一处错位，这里一并锁死。
fn corner_outside(card: Rect, x: i32, y: i32, radius: f32) -> bool {
    let local = Rect::new(0, 0, card.w, card.h);
    isle_core::paint::sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, local, radius) > 0.5
}

/// 卡玻璃加厚：在合成好的玻璃板上再压一层同色墨。
///
/// `LiquidGlass` 的填充 token 是 `fill #161D2E @0.12` → `fill_2 @0.30`（整屏共用的
/// 液态玻璃配方，改 token 会连带顶栏 / Dock / 岛一起变）。卡面下沿与四角会露出大片
/// 纯壁纸，白壁纸下卡内亮度接近 255 时白字标题直接糊掉，所以**只给卡**补一层墨：
/// `out = ink * a + plate * (1 - a)`，`a = CARD_GLASS_EXTRA_ALPHA`。
///
/// 这是「观感统一轮 ①」的唯一改动点：把 `CARD_GLASS_EXTRA_ALPHA` 调回 `0.0` 即
/// 逐像素回到 M5 的卡玻璃，可单独回滚。
const CARD_GLASS_EXTRA_ALPHA: f32 = 0.38;

fn thicken_card_plate(plate: &mut Plate) {
    if CARD_GLASS_EXTRA_ALPHA <= 0.0 {
        return;
    }
    let ink = isle_core::tokens::Color::rgba(22, 29, 46, CARD_GLASS_EXTRA_ALPHA);
    for px in plate.bgra.iter_mut() {
        // 圆角外是 alpha=0 的透明像素：over 一层半透明墨会把它染成"半透明墨点"，
        // 屏幕上是圆角上一圈脏边，必须跳过。
        if (*px >> 24) == 0 {
            continue;
        }
        isle_core::glass::blend_premul(px, ink, 1.0);
    }
}

impl StageState {
    /// 采一张卡并合成玻璃板。
    fn capture_card(&self, card: Rect) -> Option<Plate> {
        let band = self.band;
        let sw = card.w + 2 * band;
        let sh = card.h + 2 * band;
        let x = self.geom.win_x + card.x - band;
        let y = self.geom.win_y - band;
        let bgra = isle_win32::apps::capture_screen(x, y, sw, sh)?;
        if bgra.len() != (sw * sh) as usize {
            return None;
        }
        let sample = Sample::new(sw, sh, bgra, now_ms());
        let params = Params::resolve(MaterialKind::LiquidGlass, false, self.geom.dpi, None);
        let spec = PanelSpec {
            inset: band,
            radius_dip: size::STAGE_CARD_RADIUS,
        };
        let mut plate = isle_core::glass::render_plate(&sample, &params, &spec)?;
        thicken_card_plate(&mut plate);
        Some(plate)
    }

    fn capture_all(&mut self) {
        for i in 0..SLOTS {
            self.plates[i] = self.capture_card(self.geom.card_rect(i));
        }
    }

    /// 当前该抓哪些窗口（真窗口，过滤最小化）。
    fn targets(&self) -> Vec<StageWindow> {
        list_stage_windows(SLOTS * 2)
            .into_iter()
            .filter(|w| !w.minimized)
            .take(SLOTS)
            .collect()
    }

    /// 把一批抓好的缩略图装进卡槽、打日志、重画。
    fn apply_thumbs(&mut self, batch: ThumbBatch) {
        let tw = self.geom.card_w - 2 * self.geom.pad;
        let th = self.geom.card_h - self.geom.title_h - self.geom.pad;
        self.cards.clear();
        for (w, thumb) in batch {
            let (mean, colors, fp) = match thumb.as_ref() {
                Some(t) => thumb_stats(t, tw, th),
                None => (0.0, 0, 0),
            };
            println!(
                "舞台: 卡 0x{:X} 《{}》 pid={} 缩略图={} 平均亮度 {:.2} 唯一颜色 {} 指纹 {:016X}",
                w.hwnd,
                w.title,
                w.pid,
                if thumb.is_some() {
                    "真"
                } else {
                    "抓不到→降级"
                },
                mean,
                colors,
                fp
            );
            self.cards.push(Card { win: w, thumb });
        }
        let failed = (0..self.cards.len())
            .filter(|i| {
                self.cards
                    .get(*i)
                    .map(|c| c.thumb.is_none())
                    .unwrap_or(false)
            })
            .count();
        let empty = SLOTS.saturating_sub(self.cards.len());
        println!(
            "舞台: 缩略图刷新 #{} 窗口 {} 张（抓不到 {} / 空位 {}）",
            self.thumb_round,
            self.cards.len(),
            failed,
            empty
        );
        self.paint();
    }

    /// 启动时同步抓一轮（窗口还不可见，慢一点没关系）。
    fn refresh_thumbs_sync(&mut self) {
        let tw = self.geom.card_w - 2 * self.geom.pad;
        let th = self.geom.card_h - self.geom.title_h - self.geom.pad;
        let t0 = now_ms();
        self.thumb_round = self.thumb_round.saturating_add(1);
        let batch: ThumbBatch = self
            .targets()
            .into_iter()
            .map(|w| {
                let t = match capture_thumbnail(w.hwnd, tw, th) {
                    Some(px) if thumb_usable(&px, tw, th) => Some(px),
                    Some(px) => {
                        println!(
                            "舞台: 卡 0x{:X} 抓到的帧是单色空白帧（{} 像素）→ 按抓不到降级",
                            w.hwnd,
                            px.len()
                        );
                        None
                    }
                    None => None,
                };
                (w, t)
            })
            .collect();
        let t1 = now_ms();
        println!("舞台: 首轮缩略图 {}ms", t1 - t0);
        self.apply_thumbs(batch);
    }

    /// 运行期异步抓一轮（不阻塞消息泵）。
    fn spawn_refresh(&mut self) {
        if self.pending {
            return;
        }
        let list = self.targets();
        if list.is_empty() {
            return;
        }
        let tw = self.geom.card_w - 2 * self.geom.pad;
        let th = self.geom.card_h - self.geom.title_h - self.geom.pad;
        self.thumb_round = self.thumb_round.saturating_add(1);
        self.pending = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let batch: ThumbBatch = list
                .into_iter()
                .map(|w| {
                    let t = match capture_thumbnail(w.hwnd, tw, th) {
                        Some(px) if thumb_usable(&px, tw, th) => Some(px),
                        _ => None,
                    };
                    (w, t)
                })
                .collect();
            let _ = tx.send(batch);
        });
    }

    /// 收后台抓好的结果（非阻塞）。
    fn drain_refresh(&mut self) {
        if let Ok(batch) = self.rx.try_recv() {
            self.pending = false;
            let t0 = now_ms();
            self.apply_thumbs(batch);
            println!("舞台: 缩略图落地+重画 {}ms", now_ms().saturating_sub(t0));
        }
    }

    /// 悬停缓动：把"轮廓那一份加强"按 0→1 的幅度在 `motion::HOVER_MS` 内 ease-out 走完。
    ///
    /// 与 Dock 同一套口径：进度按真实流逝时间算（16 ms 一帧只是驱动），到 1 时逐像素等于
    /// 缓动前的悬停态，所以"接了缓动"和"没接"的稳态画面完全一样。
    fn start_hover_ease(&mut self, hwnd: HWND) {
        let target = if self.hover.is_some() { 1.0 } else { 0.0 };
        if (target - self.hover_amp).abs() > f32::EPSILON {
            self.hover_from = self.hover_amp;
            self.hover_to = target;
            self.hover_t0 = isle_win32::glass::monotonic_ms();
            unsafe { SetTimer(hwnd, TIMER_HOVER, HOVER_FRAME_MS, None) };
        }
    }

    /// 重画并提交（`UpdateLayeredWindow`）。
    fn paint(&mut self) {
        let (dw, dh) = (self.geom.win_w.max(1), self.geom.win_h.max(1));
        let geom = self.geom;
        let hover = self.hover;
        let hover_amp = self.hover_amp;

        // 1) 玻璃 + 圆角 + 描边 + 缩略图降级底板
        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }

            let mut painted = [false; SLOTS];
            for i in 0..SLOTS {
                let card = geom.card_rect(i);
                if let Some(plate) = self.plates[i].as_ref() {
                    if plate.w == card.w && plate.h == card.h {
                        for y in 0..card.h {
                            let src = (y * plate.w) as usize;
                            let dst = (y * dw + card.x) as usize;
                            px[dst..dst + card.w as usize]
                                .copy_from_slice(&plate.bgra[src..src + card.w as usize]);
                        }
                        painted[i] = true;
                    }
                }
            }

            // 裁圆角
            let r = geom.radius as f32;
            for (i, &ok) in painted.iter().enumerate() {
                if !ok {
                    continue;
                }
                let card = geom.card_rect(i);
                for y in 0..card.h {
                    for x in 0..card.w {
                        if corner_outside(card, x, y, r) {
                            px[(y * dw + card.x + x) as usize] = 0;
                        }
                    }
                }
            }

            let mut cv = Canvas { px, w: dw, h: dh };
            for (i, &ok) in painted.iter().enumerate() {
                let card = geom.card_rect(i);
                if !ok {
                    // 采样失败：半透明深色圆角板（明确降级，不冒充玻璃）。
                    cv.round_rect(card, geom.radius, Rgba::black(0.72));
                }
                // 悬停：卡片轮廓亮一点（真命中区域，不是装饰）。
                // 强度按缓动幅度插值：`amp == 0` 逐像素等于静止态（1px / 0.10），
                // `amp == 1` 逐像素等于缓动前的悬停态（2px / 0.42）。
                if hover == Some(i) {
                    let w = if hover_amp >= 0.5 { 2 } else { 1 };
                    cv.stroke_round_rect(
                        card,
                        geom.radius,
                        w,
                        Rgba::white(0.10 + 0.32 * hover_amp),
                    );
                } else {
                    cv.stroke_round_rect(card, geom.radius, 1, Rgba::white(0.10));
                }
                // 缩略图底板：真图会盖上面；盖不上就说明是降级，文字会直说
                let tr = geom.thumb_rect(i);
                cv.round_rect(tr, geom.radius / 2, Rgba::black(0.55));
            }
        }

        // 2) 真缩略图（BGRA 预乘，尺寸已在 `refresh_thumbs` 里对齐）
        {
            let px = self.dib.pixels();
            for i in 0..SLOTS {
                let tr = geom.thumb_rect(i);
                let Some(t) = self.cards.get(i).and_then(|c| c.thumb.as_ref()) else {
                    continue;
                };
                if t.len() != (tr.w * tr.h) as usize {
                    continue;
                }
                for y in 0..tr.h {
                    let src = (y * tr.w) as usize;
                    let dst = (y * dw + tr.x) as usize;
                    px[dst..dst + tr.w as usize].copy_from_slice(&t[src..src + tr.w as usize]);
                }
            }
        }

        // 标题 + 降级说明（GDI 掩码 → 预乘合成）
        let t1 = color::TEXT_1;
        let t3 = color::TEXT_2;
        for i in 0..SLOTS {
            let tr = geom.title_rect(i);
            let label = self
                .cards
                .get(i)
                .map(|c| c.win.title.clone())
                .unwrap_or_else(|| "（空位）".to_string());
            draw_text(
                &mut self.dib,
                &label,
                tr.x,
                tr.y,
                tr.w,
                tr.h,
                &TextStyle {
                    font_px: self.title_font,
                    rgb: (t1.r, t1.g, t1.b),
                    alpha: 0.94,
                    align: TextAlign::Left,
                    cjk: true,
                },
            );
            if self
                .cards
                .get(i)
                .map(|c| c.thumb.is_none())
                .unwrap_or(false)
            {
                let th = geom.thumb_rect(i);
                draw_text(
                    &mut self.dib,
                    "缩略图抓不到（降级）",
                    th.x,
                    th.y,
                    th.w,
                    th.h,
                    &TextStyle {
                        font_px: self.title_font,
                        rgb: (t3.r, t3.g, t3.b),
                        alpha: 0.85,
                        align: TextAlign::Center,
                        cjk: true,
                    },
                );
            }
        }

        let err =
            isle_win32::surface::present(self.hwnd as isize, &self.dib, geom.win_x, geom.win_y);
        if let Err(e) = err {
            if self.present_errs == 0 {
                println!("舞台: present 失败（{}×{}）：{e}", dw, dh);
            }
            self.present_errs = self.present_errs.saturating_add(1);
        }
        self.repaint_count = self.repaint_count.saturating_add(1);
    }

    fn first_paint(&mut self) {
        self.capture_all();
        self.last_resample_ms = now_ms();
        self.paint();
    }

    /// 玻璃重采样（窗口已可见：先交一帧全透明把自己从抓屏里摘掉）。
    fn resample_visible(&mut self) {
        let t0 = now_ms();
        if t0.saturating_sub(self.last_resample_ms) < MIN_RESAMPLE_GAP_MS {
            return;
        }
        let (dw, dh) = (self.geom.win_w, self.geom.win_h);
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
            "舞台: 重采样 #{} 窗口 {}×{} 透明帧+抓屏+合成 {}ms 重画 {}ms（玻璃 {}/{} 张）",
            self.resample_count,
            dw,
            dh,
            t1 - t0,
            t2 - t1,
            self.plates.iter().filter(|p| p.is_some()).count(),
            SLOTS
        );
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

static mut STATE: *mut StageState = core::ptr::null_mut();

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
                st.start_hover_ease(hwnd);
                st.paint();
                match hit {
                    Some(i) => println!("舞台: 指针进入卡 {} ({lx}, {ly})", i),
                    None => println!("舞台: 指针离开卡片 ({lx}, {ly})"),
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
                st.start_hover_ease(hwnd);
                st.paint();
                println!("舞台: 指针离开窗口");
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
            match st.geom.hit(lx, ly) {
                Some(i) => {
                    if let Some(card) = st.cards.get(i) {
                        let hwnd_target = card.win.hwnd;
                        let title = card.win.title.clone();
                        let ok = unsafe { SetForegroundWindow(hwnd_target as HWND) } != 0;
                        println!(
                            "舞台: 左键 #{} 命中卡 {} ({lx}, {ly}) → SetForegroundWindow(0x{:X} 《{}》)={}",
                            st.click_count,
                            i,
                            hwnd_target,
                            title,
                            if ok { "成功" } else { "被系统拒绝" }
                        );
                    } else {
                        println!("舞台: 左键 #{} 命中空位 {} ({lx}, {ly})", st.click_count, i);
                    }
                }
                None => println!("舞台: 左键 #{} 落在卡外 ({lx}, {ly})", st.click_count),
            }
            0
        }
        WM_RBUTTONUP => {
            let menu = unsafe { CreatePopupMenu() };
            if !menu.is_null() {
                let text = wide("退出 IsleDesk 台前调度");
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
                            "舞台: 菜单「退出」→ PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）"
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
                        "舞台: 收到 WM_ISLEDESK_QUIT → DestroyWindow（统计 玻璃重采样 {} 次 / 缩略图刷新 {} 轮 / 重画 {} 次 / 点击 {} 次）",
                        st.resample_count, st.thumb_round, st.repaint_count, st.click_count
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
        WM_STAGE_BACKDROP => {
            schedule_resample(hwnd);
            0
        }
        WM_TIMER => {
            if st_ptr.is_null() {
                return 0;
            }
            match wparam {
                TIMER_POLL => unsafe {
                    let st = &mut *st_ptr;
                    // 顺手收后台抓好的缩略图（非阻塞）
                    st.drain_refresh();
                    let sig = backdrop_sig();
                    if sig != st.last_sig {
                        st.last_sig = sig;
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
                    st.last_sig = backdrop_sig();
                    0
                },
                TIMER_REFRESH => unsafe {
                    let st = &mut *st_ptr;
                    st.spawn_refresh();
                    0
                },
                TIMER_HOVER => unsafe {
                    let st = &mut *st_ptr;
                    let elapsed = isle_win32::glass::monotonic_ms().saturating_sub(st.hover_t0);
                    let p = isle_core::anim::progress(elapsed, motion::HOVER_MS) as f32;
                    st.hover_amp = st.hover_from + (st.hover_to - st.hover_from) * p;
                    if p >= 1.0 {
                        st.hover_amp = st.hover_to;
                        KillTimer(hwnd, TIMER_HOVER);
                    }
                    st.paint();
                    println!(
                        "舞台: 缓动 t={}ms amp={:.2} 悬停={:?}",
                        elapsed, st.hover_amp, st.hover
                    );
                    0
                },
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_POLL);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                KillTimer(hwnd, TIMER_REFRESH);
                KillTimer(hwnd, TIMER_HOVER);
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

/// 单表面调试入口：位置按规范几何算（M5 行为，一字不改）。
pub fn run() -> i32 {
    run_at(None)
}

/// 宿主（`isled-kernel`）入口：`place` 由 `isle_core::layout::reflow` 算好后传进来。
///
/// 只改**窗口位置**，不改卡片布局：卡片全在客户区坐标里，挪窗口不影响命中测试。
/// 全开组合下宿主传的就是规范几何，与 `run()` 逐值相同。
pub fn run_at(place: Option<(i32, i32)>) -> i32 {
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
            eprintln!("舞台: RegisterClassW 失败（类 {CLASS_NAME}）err={err}");
            return 1;
        }
        println!("舞台: 类 {CLASS_NAME} 已注册→复用（热重建）");
    }

    // 扩展样式：`WS_EX_NOREDIRECTIONBITMAP`(0x00200000) 按 M4 实测结论保留（与 ULW 可共存）。
    const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
    let ex = WS_EX_LAYERED
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TOPMOST
        | WS_EX_NOREDIRECTIONBITMAP;
    let title = wide("IsleDesk Stage");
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
        eprintln!("舞台: CreateWindowExW 失败");
        return 1;
    }

    let dpi = isle_win32::apps::window_dpi(hwnd as isize);
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let geom = {
        let mut g = StageGeom::for_screen(screen_w, dpi);
        if let Some((x, y)) = place {
            g.win_x = x;
            g.win_y = y;
        }
        g
    };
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
        eprintln!("舞台: DIB 创建失败（{}×{}）", geom.win_w, geom.win_h);
        return 1;
    };

    let (tx, rx) = std::sync::mpsc::channel::<ThumbBatch>();
    let mut state = Box::new(StageState {
        hwnd,
        geom,
        dib,
        plates: [None, None, None],
        cards: Vec::new(),
        band,
        hover: None,
        hover_amp: 0.0,
        hover_from: 0.0,
        hover_to: 0.0,
        hover_t0: 0,
        tracking_leave: false,
        last_resample_ms: 0,
        resample_count: 0,
        thumb_round: 0,
        repaint_count: 0,
        click_count: 0,
        last_sig: (0, 0, 0, 0, 0),
        present_errs: 0,
        title_font: scale(size::FONT_SCALE[2], dpi),
        tx,
        rx,
        pending: false,
    });
    unsafe {
        STATE = &mut *state as *mut StageState;
    }

    // 先列真窗口抓真缩略图（窗口还不可见，抓里不会出现自己），再采玻璃出首帧。
    state.refresh_thumbs_sync();
    state.first_paint();

    println!(
        "舞台: 窗口 0x{:X} 类={} 缓冲 {}×{} @({}, {}) dpi={} 卡 {}×{} 间距 {}px 内边距 {}px 圆角 {}px 标题 {}px",
        hwnd as usize,
        CLASS_NAME,
        geom.win_w,
        geom.win_h,
        geom.win_x,
        geom.win_y,
        dpi,
        geom.card_w,
        geom.card_h,
        geom.gap,
        geom.pad,
        geom.radius,
        geom.title_h
    );
    println!(
        "舞台: 缩略图刷新周期 {}ms（motion::STAGE_REFRESH_MS）/ 后景轮询 {}ms / 去抖 {}ms / 最小间隔 {}ms / WM_PAINT→DefWindowProcW",
        motion::STAGE_REFRESH_MS, POLL_MS, DEBOUNCE_MS, MIN_RESAMPLE_GAP_MS
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    state.paint();
    state.last_sig = backdrop_sig();
    unsafe {
        SetTimer(hwnd, TIMER_REFRESH, motion::STAGE_REFRESH_MS, None);
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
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

    fn g() -> StageGeom {
        StageGeom::for_screen(2560, 144)
    }

    #[test]
    fn 几何全部来自令牌() {
        let g = g();
        assert_eq!(g.card_w, 450, "卡宽 = STAGE_CARD_W 300 DIP × 1.5");
        assert_eq!(g.card_h, 285, "卡高 = STAGE_CARD_H 190 DIP × 1.5");
        assert_eq!(g.gap, 33, "间距 = STAGE_CARD_GAP 22 DIP × 1.5");
        assert_eq!(g.pad, 15, "内边距 = STAGE_CARD_PAD 10 DIP × 1.5");
        assert_eq!(g.radius, 24, "圆角 = STAGE_CARD_RADIUS 16 DIP × 1.5");
        assert_eq!(g.title_h, 36, "标题 = STAGE_TITLE_H 24 DIP × 1.5");
        assert_eq!(g.win_h, 285);
        assert_eq!(g.win_w, 1416, "三张卡 + 两个间距 = 3×450 + 2×33");
        assert_eq!(g.win_y, 198, "顶边 = STAGE_TOP 132 DIP × 1.5");
        assert_eq!(g.win_x, (2560 - 1416) / 2, "水平居中");
    }

    #[test]
    fn 卡片与缩略图内框不越界() {
        let g = g();
        for i in 0..SLOTS {
            let c = g.card_rect(i);
            let t = g.thumb_rect(i);
            assert_eq!(c.x, i as i32 * (g.card_w + g.gap), "第 {i} 张卡的左边界");
            assert!(t.x >= c.x + g.pad, "缩略图在内边距之内");
            assert!(t.x + t.w <= c.x + c.w - g.pad, "缩略图右侧不越界");
            assert!(t.y >= c.y + g.title_h, "缩略图在标题之下");
            assert!(t.y + t.h <= c.y + c.h, "缩略图底部不越界");
        }
        assert_eq!(
            g.card_rect(SLOTS - 1).x + g.card_w,
            g.win_w,
            "最后一张卡贴右边"
        );
    }

    #[test]
    fn 命中测试按卡分区() {
        let g = g();
        assert_eq!(g.hit(5, 5), Some(0));
        assert_eq!(g.hit(g.card_w + g.gap + 5, 5), Some(1));
        assert_eq!(
            g.hit(g.card_w + 1, 5),
            None,
            "卡之间的间距不是控件（不空手激活隔壁卡）"
        );
        assert_eq!(g.hit(-1, 5), None);
        assert_eq!(g.hit(5, -1), None);
        assert_eq!(g.hit(5, g.card_h), None);
        assert_eq!(g.hit(g.win_w - 1, 5), Some(SLOTS - 1));
    }

    #[test]
    fn 指纹与统计对纯色有确定结果() {
        let w = 16;
        let h = 16;
        let white = vec![0x00FF_FFFFu32; (w * h) as usize];
        let (mean, colors, fp) = thumb_stats(&white, w, h);
        assert!(
            (mean - 100.0).abs() < 0.01,
            "全白平均亮度应为 100，实际 {mean}"
        );
        assert_eq!(colors, 1, "纯色只有一种颜色");
        assert_eq!(fp, u64::MAX, "全白 8×8 指纹全 1");

        let black = vec![0x0000_0000u32; (w * h) as usize];
        let (mean, colors, fp) = thumb_stats(&black, w, h);
        assert!(mean < 0.01);
        assert_eq!(colors, 1);
        assert_eq!(fp, 0, "全黑 8×8 指纹全 0");
    }

    #[test]
    fn 指纹能区分左右半屏() {
        let w = 16;
        let h = 16;
        let mut px = vec![0x0000_0000u32; (w * h) as usize];
        for y in 0..h {
            for x in w / 2..w {
                px[(y * w + x) as usize] = 0x00FF_FFFF;
            }
        }
        let (_, _, fp) = thumb_stats(&px, w, h);
        // 左半 4 列（gx 0..4）应为 0，右半 4 列应为 1
        let mut left_half = 0u64;
        for gy in 0..8 {
            for gx in 0..4 {
                left_half |= 1 << (gy * 8 + gx);
            }
        }
        assert_eq!(fp & left_half, 0, "左半格必须是 0");
        assert_eq!(fp | left_half, u64::MAX, "右半格必须是 1");
    }

    #[test]
    fn 单色空白帧不许当缩略图() {
        let (w, h) = (8, 8);
        // PrintWindow 对 DirectComposition / 分层窗口常回一张全黑帧：统计看着"成功"，
        // 贴到卡上是块黑玻璃。这种帧必须被判为不可用（走降级），不许冒充真缩略图。
        let black = vec![0x0000_0000u32; (w * h) as usize];
        assert!(!thumb_usable(&black, w, h), "全黑帧必须降级");
        let white = vec![0x00FF_FFFFu32; (w * h) as usize];
        assert!(!thumb_usable(&white, w, h), "单色帧必须降级");
        assert!(!thumb_usable(&[], w, h), "空帧必须降级");

        // 有真实结构的帧才可用：右下角一块白
        let mut px = vec![0x0010_1010u32; (w * h) as usize];
        for y in 4..8 {
            for x in 4..8 {
                px[(y * w + x) as usize] = 0x00F0_F0F0;
            }
        }
        assert!(thumb_usable(&px, w, h), "有结构的帧必须可用");
    }

    #[test]
    fn 卡圆角裁剪不整卡抹零() {
        let geom = StageGeom::for_screen(2560, 144);
        assert!(
            geom.card_rect(1).x > 0,
            "卡 1/2 必须带 x 偏移，否则这条单测测不到回归"
        );
        for i in 0..SLOTS {
            let card = geom.card_rect(i);
            assert!(
                !corner_outside(card, card.w / 2, card.h / 2, geom.radius as f32),
                "卡中心不能被圆角裁掉（整卡抹零 = 卡不显示也点不中），第 {i} 张"
            );
            assert!(
                corner_outside(card, 0, 0, geom.radius as f32),
                "卡左上角必须裁成圆角，第 {i} 张"
            );
        }
    }

    #[test]
    fn 卡玻璃加厚把白底压暗且不动圆角外像素() {
        // 白底不透明像素 + 一个圆角外的透明像素。
        let mut plate = Plate {
            w: 4,
            h: 4,
            bgra: vec![0xFFFF_FFFF; 16],
        };
        plate.bgra[0] = 0;
        thicken_card_plate(&mut plate);
        assert_eq!(plate.bgra[0], 0, "圆角外的透明像素不许被染色成半透明墨点");
        let a = CARD_GLASS_EXTRA_ALPHA;
        let expect = (46.0 * a + 255.0 * (1.0 - a)).round() as i32;
        for (i, px) in plate.bgra.iter().enumerate().skip(1) {
            let b = (*px & 0xFF) as i32;
            assert!(
                (b - expect).abs() <= 1,
                "第 {i} 个像素：白底加厚后应压到 {expect} 附近，实际 {b}"
            );
            assert_eq!(*px >> 24, 255, "不透明像素加厚后仍必须不透明");
        }
    }
}

#[cfg(test)]
mod dpi_matrix {
    use super::*;

    /// 冻结分辨率：三格 1416×285 @ (572, 198)，与 M5 真机实测一致。
    #[test]
    fn 冻结几何_2560x1440_144dpi() {
        let s = StageGeom::for_screen(2560, 144);
        assert_eq!((s.win_x, s.win_y), (572, 198));
        assert_eq!((s.win_w, s.win_h), (1416, 285));
        assert_eq!((s.card_w, s.card_h), (450, 285));
        assert_eq!((s.gap, s.pad), (33, 15));
        assert_eq!(s.thumb_rect(0), Rect::new(15, 36, 420, 234));
        assert_eq!(s.card_rect(2).x, 966);
    }

    /// 四档 DPI：卡、间距、内边距、标题带全部按比例。
    #[test]
    fn 四档_dpi_同屏缩放() {
        let s = StageGeom::for_screen(2560, 96);
        assert_eq!((s.win_x, s.win_y, s.win_w, s.win_h), (808, 132, 944, 190));
        assert_eq!((s.card_w, s.gap, s.pad), (300, 22, 10));

        let s = StageGeom::for_screen(2560, 120);
        assert_eq!((s.win_x, s.win_y, s.win_w, s.win_h), (689, 165, 1181, 238));
        assert_eq!((s.card_w, s.gap, s.pad), (375, 28, 13));

        let s = StageGeom::for_screen(2560, 144);
        assert_eq!((s.win_x, s.win_y, s.win_w, s.win_h), (572, 198, 1416, 285));

        let s = StageGeom::for_screen(2560, 192);
        assert_eq!((s.win_x, s.win_y, s.win_w, s.win_h), (336, 264, 1888, 380));
        assert_eq!((s.card_w, s.gap, s.pad), (600, 44, 20));
    }

    /// 四种屏：稳定居中。
    #[test]
    fn 四种屏_144dpi_居中() {
        assert_eq!(StageGeom::for_screen(1920, 144).win_x, 252);
        assert_eq!(StageGeom::for_screen(2560, 144).win_x, 572);
        assert_eq!(StageGeom::for_screen(3440, 144).win_x, 1012);
        assert_eq!(StageGeom::for_screen(3840, 144).win_x, 1212);
    }

    /// 屏比三张卡还窄：窗口收到屏宽、贴左，不出负数。
    #[test]
    fn 窄屏夹取() {
        let s = StageGeom::for_screen(1200, 144);
        assert_eq!((s.win_x, s.win_w), (0, 1200));
        let s = StageGeom::for_screen(300, 192);
        assert_eq!((s.win_x, s.win_w), (0, 300));
        for dpi in [96_u32, 120, 144, 192] {
            for sw in [1920_i32, 2560, 3440, 3840, 1280, 1024, 300, 100] {
                let s = StageGeom::for_screen(sw, dpi);
                assert!(s.win_x >= 0 && s.win_y >= 0, "原点为负 dpi={dpi} sw={sw}");
                assert!(s.win_w > 0 && s.win_h > 0, "尺寸非正 dpi={dpi} sw={sw}");
                assert!(
                    s.win_x + s.win_w <= sw.max(s.win_w),
                    "越界 dpi={dpi} sw={sw}"
                );
            }
        }
    }
}
