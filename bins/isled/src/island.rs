//! 岛表面（Island）：分层窗口、逐像素合成、命中测试、拖动落位、右键菜单。
//!
//! 分工：
//! - 形态 / 尺寸 / 事项队列 / 落位在 `isle_core::island`（纯逻辑、可单测）
//! - 媒体会话在 `isle_win32::media`，电量与音量在 `isle_win32::sysstat`
//! - DIB 与 `UpdateLayeredWindow` 在 `isle_win32::surface`
//! - 本模块只负责"把这几块拼成一个窗口"以及画像素、收消息
//!
//! 几何一律来自 `tokens`（128×48 胶囊 / 320 展开 / 360 多任务），
//! 不在绘制代码里写字面量；文字走 GDI 画到灰度蒙版再按覆盖率合成（分层窗口的
//! 32 位 DIB 里 GDI 不写 alpha，直接 `DrawTextW` 会得到全透明文字）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use isle_appearance::Theme;
use isle_core::config::{Config, IslandConfig};
use isle_core::dock::Rect;
use isle_core::input::Slot;
use isle_core::island::{self as model, Action, Hit, Island, Item, Kind, Origin};
use isle_core::paint::{Canvas, Rgba};
use isle_core::surface::kind_of;
use isle_core::tokens;

use isle_win32::apps;
use isle_win32::clock;
use isle_win32::input::track_leave;
use isle_win32::media;
use isle_win32::surface::{present, Dib};
use isle_win32::sysstat;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DrawTextW, SelectObject, SetBkColor, SetBkMode, SetTextColor, ANTIALIASED_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HDC, HGDIOBJ, OPAQUE,
    OUT_TT_PRECIS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, PostMessageW, RegisterClassW, SetForegroundWindow, ShowWindow, TrackPopupMenu,
    UnregisterClassW, HTCLIENT, HTTRANSPARENT, MF_SEPARATOR, MF_STRING, SW_HIDE, SW_SHOWNOACTIVATE,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
// `WM_MOUSELEAVE` 只在 Controls 里导出，不在 WindowsAndMessaging（Dock 那边踩过一次）。
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;

/// 窗口类名。
const ISLAND_CLASS: &str = "IsleDesk.Island.Window";
/// 自投递帧消息（理由同 Dock：`WM_TIMER` 会被队列里的其它消息无限推后）。
const WM_ISLAND_FRAME: u32 = WM_APP + 0x51;
/// 后台媒体线程喊"数据变了，重同步一次"。
const WM_ISLAND_SYNC: u32 = WM_APP + 0x52;

/// 右键菜单命令。
const MENU_TOGGLE_FORM: usize = 1;
const MENU_TOGGLE_VISIBLE: usize = 2;
const MENU_OPEN_CONFIG: usize = 3;
const MENU_RELOAD: usize = 4;

/// 媒体轮询周期（毫秒）：§6.3.5 要求事件驱动 + 2 s 兜底。
const MEDIA_POLL_MS: u64 = 2_000;
/// 数据源（电量 / 音量 / 待办）同步周期（毫秒）。
const SOURCE_SYNC_MS: u64 = 1_000;
/// 拖动判定：超过 4 DIP 才算拖，否则按点击处理（§6.3.3）。
const DRAG_THRESHOLD_DIP: i32 = 4;

static ISLAND: Mutex<Option<IslandSurface>> = Mutex::new(None);
static FRAME_RUNNING: AtomicBool = AtomicBool::new(false);
static FRAME_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static FRAME_HANDLE: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static MEDIA_RUNNING: AtomicBool = AtomicBool::new(false);
/// 后台线程读到的媒体快照，UI 线程只取副本。
static MEDIA_SLOT: Mutex<Option<media::NowPlaying>> = Mutex::new(None);

fn island_lock() -> Option<MutexGuard<'static, Option<IslandSurface>>> {
    ISLAND.lock().ok()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// DIP → 物理像素（统一走 `apps::px_dip`，别再各写一份换算）。
fn dip(v: i32, dpi: u32) -> i32 {
    apps::px_dip(f64::from(v), dpi.max(96))
}

// ---------------------------------------------------------------------------
// 颜色与画布
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 文字：GDI 画进灰度蒙版，再按覆盖率合进画布
// ---------------------------------------------------------------------------

/// 一个已创建的字体（按像素高度 + 字重缓存）。
type FontKey = (i32, i32);

fn font_for(fonts: &mut Vec<(FontKey, isize)>, px: i32, weight: i32) -> isize {
    let key = (px, weight);
    if let Some((_, h)) = fonts.iter().find(|(k, _)| *k == key) {
        return *h;
    }
    let face = wide("Segoe UI");
    let hf = unsafe {
        CreateFontW(
            -px.max(6),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            u32::from(OUT_TT_PRECIS),
            u32::from(CLIP_DEFAULT_PRECIS),
            u32::from(ANTIALIASED_QUALITY),
            u32::from(DEFAULT_PITCH | FF_DONTCARE),
            face.as_ptr(),
        )
    };
    fonts.push((key, hf as isize));
    hf as isize
}

/// 岛的绘制目标：一块 32 位画布 + 一张文字蒙版 + 字体缓存，外加这张板上固定的
/// 几何与配色（`plate` / `dpi` / `pal`）。
///
/// 这六样在 `paint_content` / `paint_capsule` / `paint_card` / `text` 四处总是一起
/// 出现、一起 `&mut` 传，真正的差异只有「这次画什么」。于是收成一个结构，参数从
/// 8 / 10 / 10 / 9 落到 3 / 5 / 5 / 7，四处 `#[allow(clippy::too_many_arguments)]` 一并撤掉。
struct Painter<'a, 'd> {
    canvas: &'a mut Canvas<'d>,
    mask: &'a mut Option<Dib>,
    fonts: &'a mut Vec<(FontKey, isize)>,
    plate: Rect,
    dpi: u32,
    pal: &'a Palette,
}

impl<'a, 'd> Painter<'a, 'd> {
    /// 在 `rect` 里画一行文字（左对齐或右对齐，超出用省略号）。
    ///
    /// 蒙版约定：GDI 在 32 位 DIB 上只写 BGR、不写 alpha，所以把文字画成"黑底白字"，
    /// 取 RGB 最大值当覆盖率，再按目标颜色预乘合成——这样 ClearType 灰度过渡也能保住。
    fn text(
        &mut self,
        rect: Rect,
        text: &str,
        px: i32,
        weight: i32,
        color: Rgba,
        align_right: bool,
    ) {
        if text.is_empty() || rect.w <= 2 || rect.h <= 2 || color.a <= 0.0 {
            return;
        }
        let Some(mask) = self.mask.as_mut() else {
            return;
        };
        let (mw, mh) = (mask.width(), mask.height());
        // 只画完全落在蒙版内的文字，跨界直接放弃（避免半行字被裁成锯齿块）。
        if rect.x < 0 || rect.y < 0 || rect.right() > mw || rect.bottom() > mh {
            return;
        }
        {
            let px_slice = mask.pixels();
            for row in rect.y..rect.bottom() {
                let base = row * mw;
                for col in rect.x..rect.right() {
                    px_slice[(base + col) as usize] = 0;
                }
            }
        }
        let font = font_for(self.fonts, px, weight);
        let hdc = mask.hdc() as HDC;
        unsafe {
            let old = SelectObject(hdc, font as HGDIOBJ);
            SetBkMode(hdc, OPAQUE as i32);
            SetBkColor(hdc, 0);
            SetTextColor(hdc, 0x00FF_FFFF);
            let mut rc = RECT {
                left: rect.x,
                top: rect.y,
                right: rect.right(),
                bottom: rect.bottom(),
            };
            let mut units: Vec<u16> = text.encode_utf16().collect();
            let mut flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
            if align_right {
                flags |= DT_RIGHT;
            } else {
                flags |= DT_LEFT;
            }
            DrawTextW(hdc, units.as_mut_ptr(), units.len() as i32, &mut rc, flags);
            SelectObject(hdc, old);
        }

        //  coverage → 合成
        let cov: Vec<u8> = {
            let px_slice = mask.pixels();
            let mut v = Vec::with_capacity((rect.w * rect.h) as usize);
            for row in rect.y..rect.bottom() {
                let base = row * mw;
                for col in rect.x..rect.right() {
                    let p = px_slice[(base + col) as usize];
                    let r = (p >> 16) & 0xFF;
                    let g = (p >> 8) & 0xFF;
                    let b = p & 0xFF;
                    v.push(r.max(g).max(b) as u8);
                }
            }
            v
        };
        for row in 0..rect.h {
            for col in 0..rect.w {
                let a = cov[(row * rect.w + col) as usize] as f32 / 255.0;
                if a > 0.004 {
                    self.canvas.blend(rect.x + col, rect.y + row, color.fade(a));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 表面状态
// ---------------------------------------------------------------------------

struct Drag {
    start_cursor: (i32, i32),
    start_plate: (i32, i32),
    moved: bool,
}

struct IslandSurface {
    hwnd: isize,
    kernel: isize,
    cfg: IslandConfig,
    theme: Theme,
    state: Island,
    dpi: u32,
    plate_x: i32,
    plate_y: i32,
    /// 用户拖过之后位置就钉住，不再自动居中。
    pinned: bool,
    dib: Option<Dib>,
    text_dib: Option<Dib>,
    fonts: Vec<(FontKey, isize)>,
    drag: Option<Drag>,
    press_hit: Option<Hit>,
    last_frame: Instant,
    last_sync: Instant,
    last_minute: u32,
    visible: bool,
    present_count: u64,
    verbose: bool,
}

fn with_state<F: FnOnce(&mut IslandSurface)>(f: F) {
    if let Some(mut guard) = island_lock() {
        if let Some(s) = guard.as_mut() {
            f(s);
        }
    }
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

/// 创建岛窗口。配置里 `island.enabled = false` 时由调用方跳过。
pub fn create(cfg: &Config, kernel: isize, theme: Theme, verbose: bool) -> Result<(), String> {
    let class = wide(ISLAND_CLASS);
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    if hinstance.is_null() {
        return Err("GetModuleHandleW 返回空".to_string());
    }
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(format!("RegisterClassW 失败（{}）", last_error()));
    }

    let title = wide("IsleDesk Island");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        let _ = unsafe { UnregisterClassW(class.as_ptr(), hinstance) };
        return Err(format!("CreateWindowExW 失败（{}）", last_error()));
    }

    let dpi = apps::window_dpi(hwnd as isize);
    let mut state = Island::new(!apps::animations_enabled());
    let now_ms = clock::now_unix() * 1000;
    state.set_dpi(dpi, now_ms);
    state.set_hidden(!cfg.island.enabled);

    let started = Instant::now();
    let mut surface = IslandSurface {
        hwnd: hwnd as isize,
        kernel,
        cfg: cfg.island.clone(),
        theme,
        state,
        dpi,
        plate_x: 0,
        plate_y: 0,
        pinned: false,
        dib: None,
        text_dib: None,
        fonts: Vec::new(),
        drag: None,
        press_hit: None,
        last_frame: started,
        last_sync: started - Duration::from_secs(5),
        last_minute: u32::MAX,
        visible: false,
        present_count: 0,
        verbose,
    };
    // 落位：先看运行期保存的位置，再看配置里的 DIP 偏移，都没有就居中贴上沿。
    if let Some((sx, sy)) = model::load_layout(&model::layout_path()) {
        surface.pinned = true;
        if let Some((wx, wy, _, _)) = apps::work_area() {
            surface.plate_x = wx + dip(sx, dpi);
            surface.plate_y = wy + dip(sy, dpi);
        }
    } else if let (Some(x), Some(y)) = (cfg.island.position_x, cfg.island.position_y) {
        surface.pinned = true;
        if let Some((wx, wy, _, _)) = apps::work_area() {
            surface.plate_x = wx + dip(x, dpi);
            surface.plate_y = wy + dip(y, dpi);
        }
    }

    *island_lock().ok_or("岛状态锁不可用")? = Some(surface);
    with_state(|s| {
        sync_sources(s);
        repaint(s);
        show(s);
    });

    start_frame_clock(hwnd as isize);
    start_media_poll(hwnd as isize);
    log(
        &format!(
            "岛已创建（DPI {dpi}，胶囊 {}×{} @ {},{}，pinned={}）",
            s_size().0,
            s_size().1,
            s_pos().0,
            s_pos().1,
            s_pinned()
        ),
        verbose,
    );
    Ok(())
}

fn s_size() -> (i32, i32) {
    island_lock()
        .and_then(|g| g.as_ref().map(|s| s.state.size()))
        .unwrap_or((0, 0))
}

fn s_pos() -> (i32, i32) {
    island_lock()
        .and_then(|g| g.as_ref().map(|s| (s.plate_x, s.plate_y)))
        .unwrap_or((0, 0))
}

fn s_pinned() -> bool {
    island_lock()
        .and_then(|g| g.as_ref().map(|s| s.pinned))
        .unwrap_or(false)
}

/// 配置重载：换配置、换主题、按新开关重同步内容。
pub fn apply(cfg: &Config, theme: Theme) {
    with_state(|s| {
        let was_enabled = !s.state.hidden();
        s.cfg = cfg.island.clone();
        s.theme = theme;
        if !cfg.island.enabled {
            s.state.set_hidden(true);
            hide(s);
        } else if !was_enabled {
            s.state.set_hidden(false);
            show(s);
        }
        if !s.pinned {
            if let (Some(x), Some(y)) = (s.cfg.position_x, s.cfg.position_y) {
                if let Some((wx, wy, _, _)) = apps::work_area() {
                    s.plate_x = wx + dip(x, s.dpi);
                    s.plate_y = wy + dip(y, s.dpi);
                }
            }
        }
        s.last_sync = Instant::now() - Duration::from_secs(5);
        sync_sources(s);
        repaint(s);
    });
}

/// 热键 / 菜单：显示或隐藏岛。
pub fn toggle() {
    with_state(|s| {
        if s.visible {
            s.visible = false;
            hide(s);
        } else {
            s.visible = true;
            s.state.set_hidden(false);
            show(s);
        }
    });
}

/// 岛当前是否显示（托盘菜单打勾用）。
pub fn is_visible() -> bool {
    island_lock()
        .and_then(|g| g.as_ref().map(|s| s.visible))
        .unwrap_or(false)
}

/// 外部推送一条通知（`isled.exe --island-notify`）。
///
/// 安全敏感来源（UAC / 安全警告 / 凭据）应当由调用方标 `Sensitive` 拦在门外；
/// 这里走的是普通应用来源。
pub fn push_note(title: &str, body: &str) {
    let title = title.trim();
    if title.is_empty() {
        return;
    }
    with_state(|s| {
        let now = clock::now_unix() * 1000;
        let mut item = Item::new(Kind::Notification, title.to_string()).at(now);
        if !body.trim().is_empty() {
            item = item.detail(body.trim());
        }
        if s.state.push(item, Origin::App) && s.cfg.auto_expand {
            s.state.expand(now);
            if !s.visible {
                s.visible = true;
                s.state.set_hidden(false);
                show(s);
            }
        }
        repaint(s);
    });
    log(&format!("岛收到通知：{title}"), true);
}

/// 销毁岛（进程退出时调用）。
pub fn destroy() {
    let Some(mut guard) = island_lock() else {
        return;
    };
    let Some(mut s) = guard.take() else {
        log("[quit] 岛未创建，跳过", false);
        return;
    };
    FRAME_RUNNING.store(false, Ordering::Release);
    FRAME_IN_FLIGHT.store(false, Ordering::Release);
    MEDIA_RUNNING.store(false, Ordering::Release);
    let joined = FRAME_HANDLE
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .map(|h| h.join().is_ok())
        .unwrap_or(true);
    log(
        &format!(
            "[quit] 岛：帧线程{}，present {} 次",
            if joined {
                "已 join 退出"
            } else {
                "join 失败"
            },
            s.present_count
        ),
        false,
    );
    for (_, hf) in s.fonts.drain(..) {
        if hf != 0 {
            unsafe {
                let _ = windows_sys::Win32::Graphics::Gdi::DeleteObject(hf as HGDIOBJ);
            }
        }
    }
    unsafe {
        let _ = DestroyWindow(s.hwnd as HWND);
        let class = wide(ISLAND_CLASS);
        let hinstance = GetModuleHandleW(std::ptr::null_mut());
        if !hinstance.is_null() {
            let _ = UnregisterClassW(class.as_ptr(), hinstance);
        }
    }
    s.dib = None;
    s.text_dib = None;
    log("[quit] 岛窗口与位图已释放", false);
}

// ---------------------------------------------------------------------------
// 帧驱动与后台采样
// ---------------------------------------------------------------------------

fn start_frame_clock(hwnd: isize) {
    FRAME_RUNNING.store(true, Ordering::Release);
    FRAME_IN_FLIGHT.store(false, Ordering::Release);
    let hz = apps::refresh_hz().clamp(50, 360);
    let period = ((1000.0 / hz as f64).round() as u64).clamp(2, 20);
    let spawned = std::thread::Builder::new()
        .name("isled-island-frame".to_string())
        .spawn(move || frame_loop(hwnd, period));
    match spawned {
        Ok(h) => {
            if let Ok(mut slot) = FRAME_HANDLE.lock() {
                *slot = Some(h);
            }
        }
        Err(_) => log("岛帧线程启动失败，形变不会动", true),
    }
    log(&format!("岛帧节拍：{hz} Hz → {period} ms"), true);
}

fn frame_loop(hwnd: isize, period_ms: u64) {
    let period = Duration::from_millis(period_ms);
    let mut deadline = Instant::now();
    while FRAME_RUNNING.load(Ordering::Acquire) {
        if !FRAME_IN_FLIGHT.swap(true, Ordering::AcqRel) {
            let posted = unsafe { PostMessageW(hwnd as HWND, WM_ISLAND_FRAME, 0, 0) };
            if posted == 0 {
                FRAME_IN_FLIGHT.store(false, Ordering::Release);
                break;
            }
        }
        deadline += period;
        let now = Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        } else {
            deadline = now;
        }
    }
}

/// 媒体读取是阻塞调用（WinRT 异步转同步），单独一条线程，绝不占 UI 线程。
fn start_media_poll(hwnd: isize) {
    MEDIA_RUNNING.store(true, Ordering::Release);
    let spawned = std::thread::Builder::new()
        .name("isled-island-media".to_string())
        .spawn(move || {
            while MEDIA_RUNNING.load(Ordering::Acquire) {
                let snapshot = media::snapshot();
                let changed = if let Ok(mut slot) = MEDIA_SLOT.lock() {
                    let changed = slot.as_ref() != snapshot.as_ref();
                    *slot = snapshot;
                    changed
                } else {
                    false
                };
                if changed && unsafe { PostMessageW(hwnd as HWND, WM_ISLAND_SYNC, 0, 0) } == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(MEDIA_POLL_MS));
            }
        });
    if spawned.is_err() {
        log("媒体轮询线程启动失败，媒体卡将保持隐藏", true);
    }
}

fn sync_sources(s: &mut IslandSurface) {
    let now = clock::now_unix() * 1000;
    let mut items: Vec<Item> = Vec::new();

    if s.cfg.show_media {
        if let Some(np) = MEDIA_SLOT.lock().ok().and_then(|g| g.clone()) {
            let mut item = Item::new(Kind::Media, np.title.clone())
                .detail(np.subtitle())
                .playing(np.playing)
                .at(now);
            if let Some(p) = np.progress() {
                item = item.progress(p);
            }
            items.push(item);
        }
    }
    if s.cfg.show_power {
        if let Some((pct, ac)) = sysstat::power() {
            items.push(
                Item::new(Kind::Power, format!("{pct}%"))
                    .detail(if ac { "正在充电" } else { "电池供电" })
                    .progress(f32::from(pct) / 100.0)
                    .at(now),
            );
        }
    }
    if s.cfg.show_volume {
        if let Some(v) = sysstat::volume_percent() {
            let muted = sysstat::muted().unwrap_or(false);
            items.push(
                Item::new(Kind::Volume, format!("{v}%"))
                    .detail(if muted { "已静音" } else { "系统音量" })
                    .progress(f32::from(v) / 100.0)
                    .at(now),
            );
        }
    }
    let total = s.cfg.todos.len();
    for (i, t) in s.cfg.todos.iter().take(6).enumerate() {
        items.push(
            Item::new(Kind::Todo, t.clone())
                .detail(format!("待办 {} / {total}", i + 1))
                .at(now),
        );
    }
    s.state.set_items(items);
}

fn advance(s: &mut IslandSurface) {
    let now = Instant::now();
    let dt = now
        .duration_since(s.last_frame)
        .as_secs_f32()
        .clamp(0.0, 0.05);
    s.last_frame = now;
    let now_ms = clock::now_unix() * 1000;

    if now.duration_since(s.last_sync) >= Duration::from_millis(SOURCE_SYNC_MS) {
        s.last_sync = now;
        sync_sources(s);
    }

    let mut dirty = s.state.tick(now_ms, dt);

    // 胶囊上有时钟：跨分钟必须重画，否则停在打开那一刻。
    let minute = clock::local_minutes_of_day();
    if minute != s.last_minute {
        s.last_minute = minute;
        dirty = true;
    }

    if dirty {
        repaint(s);
    }
}

// ---------------------------------------------------------------------------
// 落位 / 显隐
// ---------------------------------------------------------------------------

fn place_now(s: &mut IslandSurface) {
    let (w, h) = s.state.size();
    let m = *s.state.metrics();
    let Some((wx, wy, ww, wh)) = apps::work_area() else {
        return;
    };
    let work = Rect::new(wx, wy, ww, wh);
    if s.pinned {
        let (x, y) = model::place(work, w, h, Some((s.plate_x, s.plate_y)), m.top_margin);
        s.plate_x = x;
        s.plate_y = y;
    } else {
        let (x, y) = model::place(work, w, h, None, m.top_margin);
        s.plate_x = x;
        s.plate_y = y;
    }
}

fn show(s: &mut IslandSurface) {
    s.visible = true;
    repaint(s);
    unsafe {
        let _ = ShowWindow(s.hwnd as HWND, SW_SHOWNOACTIVATE);
    }
}

fn hide(s: &mut IslandSurface) {
    s.visible = false;
    unsafe {
        let _ = ShowWindow(s.hwnd as HWND, SW_HIDE);
    }
}

// ---------------------------------------------------------------------------
// 合成
// ---------------------------------------------------------------------------

fn repaint(s: &mut IslandSurface) {
    let (pw, ph) = s.state.size();
    let m = *s.state.metrics();
    let margin = m.shadow.max(1);
    let ww = pw + margin * 2;
    let wh = ph + margin * 2;
    if s.dib.as_ref().map(|d| (d.width(), d.height())) != Some((ww, wh)) {
        s.dib = Dib::new(ww, wh);
    }
    if s.text_dib.as_ref().map(|d| (d.width(), d.height())) != Some((ww, wh)) {
        s.text_dib = Dib::new(ww, wh);
    }
    place_now(s);
    let (ox, oy) = (s.plate_x - margin, s.plate_y - margin);

    let material_kind = kind_of(s.cfg.material);
    let ink = s.theme == Theme::Dark;
    let mat = material_kind.material(ink);
    let palette = Palette::from_material(mat);

    let IslandSurface {
        dib,
        text_dib,
        fonts,
        state,
        dpi,
        ..
    } = s;
    let dpi = *dpi;
    let Some(dib) = dib.as_mut() else { return };
    {
        let mut canvas = Canvas {
            px: dib.pixels(),
            w: ww,
            h: wh,
        };
        canvas.clear();
        let plate = Rect::new(margin, margin, pw, ph);
        let radius = state.layout().radius;
        paint_plate(&mut canvas, plate, radius, &palette, margin);
        let show_clock = s.cfg.show_clock;
        let mut painter = Painter {
            canvas: &mut canvas,
            mask: text_dib,
            fonts,
            plate,
            dpi,
            pal: &palette,
        };
        paint_content(&mut painter, state, show_clock);
    }

    match present(s.hwnd, dib, ox, oy) {
        Ok(()) => {
            s.present_count += 1;
        }
        Err(e) => log(
            &format!("岛 present 失败：{e:?}（{},{} {}x{}）", ox, oy, ww, wh),
            s.verbose,
        ),
    }
}

/// 正文与强调两档字重（`FW_*` 在 windows-sys 里是 u32，GDI 要 i32）。
const W_BODY: i32 = FW_NORMAL as i32;
const W_STRONG: i32 = FW_SEMIBOLD as i32;

struct Palette {
    fill_top: Rgba,
    fill_bottom: Rgba,
    border: Rgba,
    shadow: Rgba,
    rim: Rgba,
    sheen: Rgba,
    card: Rgba,
    card_border: Rgba,
    text_1: Rgba,
    text_2: Rgba,
    text_3: Rgba,
    accent: Rgba,
    accent_2: Rgba,
    ok: Rgba,
    warn: Rgba,
}

impl Palette {
    fn from_material(mat: &'static tokens::Material) -> Self {
        Self {
            fill_top: Rgba::from_token(mat.fill),
            fill_bottom: Rgba::from_token(mat.fill_2),
            border: Rgba::from_token(mat.border.color),
            shadow: mat
                .shadow
                .first()
                .map(|s| Rgba::from_token(s.color))
                .unwrap_or_else(|| Rgba::black(0.28)),
            rim: Rgba::white(mat.inner_top_alpha.max(0.40)),
            sheen: Rgba::white(mat.sheen_top_alpha),
            card: Rgba::white(0.06),
            card_border: Rgba::white(0.08),
            text_1: Rgba::from_token(tokens::color::TEXT_1),
            text_2: Rgba::from_token(tokens::color::TEXT_2),
            text_3: Rgba::from_token(tokens::color::TEXT_3),
            accent: Rgba::from_token(tokens::color::ACCENT_1),
            accent_2: Rgba::from_token(tokens::color::ACCENT_2),
            ok: Rgba::from_token(tokens::color::OK),
            warn: Rgba::from_token(tokens::color::WARN),
        }
    }
}

fn paint_plate(canvas: &mut Canvas, plate: Rect, radius: i32, pal: &Palette, margin: i32) {
    canvas.soft_shadow(plate, radius, margin, pal.shadow);
    // 完全遮蔽：`UpdateLayeredWindow` 提交的像素不会被合成器模糊，token 里那点
    // 玻璃透明度只会让桌面文字"漏"上来（实测 0.95 仍能看到下面的正文）。色相、
    // 渐变、rim、柔光全部照用 token，靠这几层表达材质，不靠透光。
    canvas.round_rect_band(
        plate,
        radius,
        pal.fill_top.at_least(1.0),
        pal.fill_bottom.at_least(1.0),
    );
    canvas.stroke_round_rect(plate, radius, 1, pal.border);
    // 顶部 1 px rim：玻璃"有厚度"的第一信号（§6.8.1）。
    let rim = Rect::new(plate.x + radius / 2, plate.y + 1, plate.w - radius, 1);
    canvas.round_rect(rim, 0, pal.rim);
    // 斜向柔光：上 55% 渐隐，避免整块发白。
    let sheen = Rect::new(plate.x + 1, plate.y + 1, plate.w - 2, plate.h / 2);
    canvas.round_rect_band(sheen, 0, pal.sheen, Rgba::TRANSPARENT);
}

fn paint_content(p: &mut Painter<'_, '_>, state: &Island, show_clock: bool) {
    let layout = state.layout();
    let now_min = clock::local_minutes_of_day();
    if !layout.form.is_expanded() {
        paint_capsule(p, state, &layout, now_min, show_clock);
        return;
    }

    // 标题行：左边类别标，右边时钟
    let header = layout.header;
    p.text(
        Rect::new(
            p.plate.x + header.x,
            p.plate.y + header.y,
            header.w / 2,
            header.h,
        ),
        "灵动岛",
        dip(11, p.dpi),
        W_STRONG,
        p.pal.text_3,
        false,
    );
    p.text(
        Rect::new(
            p.plate.x + header.x + header.w / 2,
            p.plate.y + header.y,
            header.w / 2,
            header.h,
        ),
        &header_label(now_min, show_clock),
        dip(13, p.dpi),
        W_BODY,
        p.pal.text_2,
        true,
    );

    let hover = state.hover();
    let hover_t = state.hover_t();
    for (i, card) in layout.cards.iter().enumerate() {
        let item = state.items().get(i);
        let rect = Rect::new(p.plate.x + card.x, p.plate.y + card.y, card.w, card.h);
        let lift = if hover == Some(i) { hover_t } else { 0.0 };
        paint_card(p, rect, item, &layout.actions[i], lift);
    }
}

fn paint_capsule(
    p: &mut Painter<'_, '_>,
    state: &Island,
    layout: &model::Layout,
    now_min: u32,
    show_clock: bool,
) {
    let inner = Rect::new(
        p.plate.x + layout.capsule.x,
        p.plate.y + layout.capsule.y,
        layout.capsule.w,
        layout.capsule.h,
    );
    let cover = dip(28, p.dpi).min(inner.h);
    let cx = inner.x;
    let cy = inner.y + (inner.h - cover) / 2;
    // 左：封面位（没有专辑图时用强调色圆角块 + 图形）
    p.canvas.round_rect(
        Rect::new(cx, cy, cover, cover),
        dip(6, p.dpi),
        p.pal.accent_2.fade(0.22),
    );
    let primary = state.primary();
    paint_kind_glyph(
        p.canvas,
        primary.map(|i| i.kind).unwrap_or(Kind::Notification),
        primary.map(|i| i.playing).unwrap_or(false),
        Rect::new(cx, cy, cover, cover),
        p.dpi,
        p.pal,
    );

    let text_x = cx + cover + dip(8, p.dpi);
    // 128 宽减去左右内边距只有 108 DIP：封面 + 两行字已经用满，
    // 胶囊态不再塞右侧时钟（时钟留在空胶囊与展开态标题行）。
    let text_w = (inner.right() - text_x).max(0);
    match primary {
        Some(item) => {
            let detail = if item.detail.is_empty() {
                item.kind.label().to_string()
            } else {
                item.detail.clone()
            };
            // 胶囊只有 128 DIP：封面 28 + 间距 8 剩下 72 DIP 放字。两行都放得下才
            // 用"标题 + 详情"，放不下就只留一行信息量更大的那句，不要靠省略号硬截。
            let fit_both = est_text(&item.title, dip(13, p.dpi)) <= text_w
                && est_text(&detail, dip(11, p.dpi)) <= text_w;
            if fit_both {
                p.text(
                    Rect::new(text_x, cy, text_w, cover / 2),
                    &item.title,
                    dip(13, p.dpi),
                    W_STRONG,
                    p.pal.text_1,
                    false,
                );
                p.text(
                    Rect::new(text_x, cy + cover / 2, text_w, cover / 2),
                    &detail,
                    dip(11, p.dpi),
                    W_BODY,
                    p.pal.text_2,
                    false,
                );
            } else {
                let only = if item.detail.is_empty() {
                    item.title.as_str()
                } else {
                    detail.as_str()
                };
                p.text(
                    Rect::new(text_x, cy, text_w, cover),
                    only,
                    dip(13, p.dpi),
                    W_STRONG,
                    p.pal.text_1,
                    false,
                );
            }
        }
        None => {
            let label = if show_clock {
                model::clock_label(now_min)
            } else {
                model::date_label(clock::now_unix(), clock::local_offset_minutes())
            };
            p.text(
                Rect::new(text_x, cy, text_w, cover),
                &label,
                dip(15, p.dpi),
                W_STRONG,
                p.pal.text_1,
                false,
            );
        }
    }
}

/// 标题行右侧那格字：按时钟开关回退成日期。
fn header_label(now_min: u32, show_clock: bool) -> String {
    if show_clock {
        model::clock_label(now_min)
    } else {
        model::date_label(clock::now_unix(), clock::local_offset_minutes())
    }
}

/// 粗略字宽估算（物理像素）：CJK/全角按 1 em、其余按 0.56 em。
///
/// 只用来回答"这行字放不放得下"，不需要精确排版宽度——精确测量要靠
/// `DrawTextW` 的 `DT_CALCRECT`，而它每次都要建 DC，胶囊每帧都量不划算。
fn est_text(s: &str, px: i32) -> i32 {
    let em: f32 = s.chars().map(|c| if is_wide(c) { 1.0 } else { 0.56 }).sum();
    (em * px as f32).round() as i32
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6)
}

/// 胶囊左侧的类别图标：同一块方形底上按 `Kind` 画不同形状。
///
/// 画的是形状而不是图标字体：分层窗口的 32 位 DIB 里 GDI 不写 alpha，
/// 文字/图标都得自己按覆盖率合成，形状比字形更好控。
fn paint_kind_glyph(
    canvas: &mut Canvas,
    kind: Kind,
    playing: bool,
    cover: Rect,
    dpi: u32,
    pal: &Palette,
) {
    let cx = cover.x as f32 + cover.w as f32 / 2.0;
    let cy = cover.y as f32 + cover.h as f32 / 2.0;
    let s = cover.w as f32 * 0.26;
    let thin = (dip(2, dpi)).max(1) as f32;
    let tint = match kind {
        Kind::Media => pal.accent,
        Kind::Notification => pal.accent_2,
        Kind::Power => pal.warn,
        Kind::Volume => pal.ok,
        _ => pal.text_2,
    };
    match kind {
        Kind::Media if playing => {
            // 均衡器三根柱
            let bar_w = (dip(2, dpi)).max(2);
            for (k, h) in [0.5f32, 1.0, 0.7].iter().enumerate() {
                let bh = s * 2.0 * h;
                canvas.round_rect(
                    Rect::new(
                        (cx - s * 0.6) as i32 + k as i32 * (bar_w + dip(2, dpi)),
                        (cy + s - bh) as i32,
                        bar_w,
                        bh as i32,
                    ),
                    bar_w / 2,
                    tint,
                );
            }
        }
        Kind::Media => {
            canvas.triangle(
                (cx - s * 0.5, cy - s * 0.9),
                (cx - s * 0.5, cy + s * 0.9),
                (cx + s * 0.9, cy),
                tint,
            );
        }
        Kind::Power => {
            // 电池：外框 + 正极小凸起 + 内部电量条
            let body = Rect::new(
                (cx - s * 1.1) as i32,
                (cy - s * 0.7) as i32,
                (s * 2.0) as i32,
                (s * 1.4) as i32,
            );
            canvas.stroke_round_rect(body, dip(3, dpi), dip(1, dpi), tint);
            canvas.round_rect(
                Rect::new(
                    body.right() + dip(1, dpi),
                    (cy - s * 0.3) as i32,
                    (dip(2, dpi)).max(1),
                    (s * 0.6) as i32,
                ),
                1,
                tint,
            );
            canvas.round_rect(
                Rect::new(
                    body.x + dip(2, dpi),
                    body.y + dip(2, dpi),
                    (body.w - dip(4, dpi)).max(1) * 3 / 5,
                    (body.h - dip(4, dpi)).max(1),
                ),
                dip(2, dpi),
                tint.fade(0.9),
            );
        }
        Kind::Volume => {
            // 喇叭：方块 + 三角 + 两条斜线当声波
            canvas.round_rect(
                Rect::new(
                    (cx - s * 1.1) as i32,
                    (cy - s * 0.35) as i32,
                    (s * 0.8) as i32,
                    (s * 0.7) as i32,
                ),
                1,
                tint,
            );
            canvas.triangle(
                (cx - s * 0.4, cy - s * 0.9),
                (cx - s * 0.4, cy + s * 0.9),
                (cx + s * 0.35, cy),
                tint,
            );
            canvas.line(
                cx + s * 0.5,
                cy - s * 0.7,
                cx + s * 1.1,
                cy,
                thin,
                tint.fade(0.7),
            );
            canvas.line(
                cx + s * 0.5,
                cy + s * 0.7,
                cx + s * 1.1,
                cy,
                thin,
                tint.fade(0.7),
            );
        }
        Kind::Download => {
            canvas.line(cx, cy - s, cx, cy + s * 0.5, thin, tint);
            canvas.triangle(
                (cx - s * 0.8, cy + s * 0.2),
                (cx + s * 0.8, cy + s * 0.2),
                (cx, cy + s * 1.2),
                tint,
            );
            canvas.line(
                cx - s,
                cy + s * 1.3,
                cx + s,
                cy + s * 1.3,
                thin,
                tint.fade(0.8),
            );
        }
        Kind::Todo => {
            canvas.line(
                cx - s * 0.9,
                cy,
                cx - s * 0.2,
                cy + s * 0.7,
                thin * 1.4,
                tint,
            );
            canvas.line(
                cx - s * 0.2,
                cy + s * 0.7,
                cx + s * 1.0,
                cy - s * 0.8,
                thin * 1.4,
                tint,
            );
        }
        Kind::Notification => {
            canvas.circle(cx, cy - s * 0.2, s * 0.55, tint);
            canvas.round_rect(
                Rect::new(
                    (cx - s * 0.9) as i32,
                    (cy + s * 0.6) as i32,
                    (s * 1.8) as i32,
                    (dip(2, dpi)).max(1),
                ),
                1,
                tint.fade(0.75),
            );
        }
    }
}

fn paint_card(
    p: &mut Painter<'_, '_>,
    rect: Rect,
    item: Option<&Item>,
    actions: &[(Action, Rect)],
    lift: f32,
) {
    let radius = dip(12, p.dpi);
    p.canvas
        .round_rect(rect, radius, p.pal.card.fade(1.0 + lift * 0.7));
    p.canvas
        .stroke_round_rect(rect, radius, 1, p.pal.card_border.fade(1.0 + lift * 0.5));

    // 左侧类别色条
    let bar = Rect::new(
        rect.x + dip(10, p.dpi),
        rect.y + dip(12, p.dpi),
        (dip(3, p.dpi)).max(2),
        rect.h - dip(24, p.dpi),
    );
    let tint = match item.map(|i| i.kind) {
        Some(Kind::Media) => p.pal.accent,
        Some(Kind::Notification) => p.pal.accent_2,
        Some(Kind::Power) => p.pal.warn,
        Some(Kind::Volume) => p.pal.ok,
        _ => p.pal.text_3,
    };
    p.canvas.round_rect(bar, bar.w / 2, tint);

    let Some(item) = item else { return };
    let text_x = bar.right() + dip(8, p.dpi);
    let buttons_w = if actions.is_empty() {
        0
    } else {
        actions.len() as i32 * (dip(28, p.dpi) + dip(6, p.dpi))
    };
    let text_w = (rect.right() - dip(10, p.dpi) - buttons_w - text_x).max(0);

    // 卡片高度由 `Kind::card_dip` 决定（媒体 64 / 通知 56 / 下载 48 / 待办 44 /
    // 电量与音量 40）。两行放不下就只留标题——宁可少一行字，也不能让文字压到
    // 进度条或溢出到下一张卡。
    let title_h = dip(17, p.dpi);
    let detail_h = dip(13, p.dpi);
    let bar_zone = if item.progress.is_some() {
        dip(9, p.dpi)
    } else {
        dip(4, p.dpi)
    };
    let room = rect.h - dip(11, p.dpi) - title_h - bar_zone;
    let show_detail = !item.detail.is_empty() && room >= detail_h;

    p.text(
        Rect::new(text_x, rect.y + dip(5, p.dpi), text_w, title_h),
        &item.title,
        dip(13, p.dpi),
        W_STRONG,
        p.pal.text_1,
        false,
    );
    if show_detail {
        p.text(
            Rect::new(text_x, rect.y + dip(5, p.dpi) + title_h, text_w, detail_h),
            &item.detail,
            dip(11, p.dpi),
            W_BODY,
            p.pal.text_2,
            false,
        );
    }
    if let Some(progress) = item.progress {
        let track = Rect::new(
            text_x,
            rect.bottom() - dip(6, p.dpi),
            text_w,
            (dip(3, p.dpi)).max(2),
        );
        p.canvas
            .progress_bar(track, progress, p.pal.text_3.fade(0.35), tint);
    }

    // 按钮
    for (action, r) in actions {
        let bx = p.plate.x + r.x;
        let by = p.plate.y + r.y;
        let c = Rgba {
            r: bx as f32 + r.w as f32 / 2.0,
            g: by as f32 + r.h as f32 / 2.0,
            b: 0.0,
            a: 0.0,
        };
        p.canvas
            .circle(c.r, c.g, r.w as f32 / 2.0, Rgba::white(0.06 + lift * 0.04));
        p.canvas
            .circle_stroke(c.r, c.g, r.w as f32 / 2.0, 1.0, Rgba::white(0.10));
        paint_glyph(
            p.canvas,
            *action,
            c.r,
            c.g,
            p.dpi,
            p.pal.text_1,
            p.pal.accent,
        );
    }
}

fn paint_glyph(
    canvas: &mut Canvas,
    action: Action,
    cx: f32,
    cy: f32,
    dpi: u32,
    tint: Rgba,
    accent: Rgba,
) {
    let s = dip(4, dpi) as f32;
    match action {
        Action::TogglePlay => {
            canvas.triangle(
                (cx - s * 0.6, cy - s),
                (cx - s * 0.6, cy + s),
                (cx + s * 0.9, cy),
                tint,
            );
        }
        Action::Next => {
            canvas.triangle((cx - s, cy - s), (cx - s, cy + s), (cx + s * 0.1, cy), tint);
            let w = (dip(2, dpi)).max(2) as f32;
            canvas.round_rect(
                Rect::new(
                    (cx + s * 0.35) as i32,
                    (cy - s) as i32,
                    w as i32,
                    (s * 2.0) as i32,
                ),
                1,
                tint,
            );
        }
        Action::Previous => {
            canvas.triangle((cx + s, cy - s), (cx + s, cy + s), (cx - s * 0.1, cy), tint);
            let w = (dip(2, dpi)).max(2) as f32;
            canvas.round_rect(
                Rect::new(
                    (cx - s * 0.35) as i32 - w as i32,
                    (cy - s) as i32,
                    w as i32,
                    (s * 2.0) as i32,
                ),
                1,
                tint,
            );
        }
        Action::Dismiss => {
            let w = (dip(2, dpi)).max(1) as f32;
            canvas.line(cx - s, cy - s, cx + s, cy + s, w, accent.fade(0.85));
            canvas.line(cx + s, cy - s, cx - s, cy + s, w, accent.fade(0.85));
        }
    }
}

// ---------------------------------------------------------------------------
// 交互
// ---------------------------------------------------------------------------

fn local_point(lparam: LPARAM) -> (i32, i32) {
    let lp = lparam as u32;
    (
        (lp & 0xFFFF) as u16 as i16 as i32,
        ((lp >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

fn hit_at(s: &IslandSurface, wx: i32, wy: i32) -> Hit {
    let margin = s.state.metrics().shadow;
    s.state.layout().hit(wx - margin, wy - margin)
}

fn on_move(s: &mut IslandSurface, wx: i32, wy: i32) {
    // 拖动中：窗口跟手，出屏就停在最后一个有效位置
    if let Some(drag) = s.drag.as_mut() {
        if let Some((cx, cy)) = apps::cursor_pos() {
            let dx = cx - drag.start_cursor.0;
            let dy = cy - drag.start_cursor.1;
            if !drag.moved
                && (dx.abs() > dip(DRAG_THRESHOLD_DIP, s.dpi)
                    || dy.abs() > dip(DRAG_THRESHOLD_DIP, s.dpi))
            {
                drag.moved = true;
            }
            if drag.moved {
                let (w, h) = s.state.size();
                let nx = drag.start_plate.0 + dx;
                let ny = drag.start_plate.1 + dy;
                let works: Vec<Rect> = apps::work_area()
                    .map(|(x, y, ww, hh)| vec![Rect::new(x, y, ww, hh)])
                    .unwrap_or_default();
                if model::on_screen(&works, nx, ny, w, h) {
                    s.plate_x = nx;
                    s.plate_y = ny;
                    repaint(s);
                }
                return;
            }
        }
    }

    let hit = hit_at(s, wx, wy);
    let idx = match hit {
        Hit::Card(i) | Hit::Action(i, _) => Some(i),
        _ => None,
    };
    let mut dirty = false;
    if idx != s.state.hover() {
        s.state
            .hover_at(wx - s.state.metrics().shadow, wy - s.state.metrics().shadow);
        dirty = true;
    }
    if dirty {
        repaint(s);
    }
}

fn on_down(s: &mut IslandSurface, wx: i32, wy: i32) {
    let now = clock::now_unix() * 1000;
    let hit = hit_at(s, wx, wy);
    s.press_hit = Some(hit);
    if !matches!(hit, Hit::None) {
        if let Some((cx, cy)) = apps::cursor_pos() {
            s.drag = Some(Drag {
                start_cursor: (cx, cy),
                start_plate: (s.plate_x, s.plate_y),
                moved: false,
            });
        }
        s.state.touch(now);
    }
    repaint(s);
}

fn on_up(s: &mut IslandSurface) {
    let now = clock::now_unix() * 1000;
    let drag = s.drag.take();
    let hit = s.press_hit.take().unwrap_or(Hit::None);
    let moved = drag.as_ref().map(|d| d.moved).unwrap_or(false);

    if moved {
        s.pinned = true;
        if let (Some((wx, wy, _, _)), true) = (apps::work_area(), s.dpi > 0) {
            let sx = ((s.plate_x - wx) as f64 * 96.0 / f64::from(s.dpi)).round() as i32;
            let sy = ((s.plate_y - wy) as f64 * 96.0 / f64::from(s.dpi)).round() as i32;
            match model::save_layout(&model::layout_path(), sx, sy) {
                Ok(()) => log(&format!("岛落位已保存：({sx}, {sy}) DIP"), true),
                Err(e) => log(&format!("岛落位保存失败：{e}"), true),
            }
        }
        repaint(s);
        return;
    }

    s.state.set_pressed(None);
    match hit {
        Hit::Capsule => {
            s.state.toggle(now);
            if s.state.is_expanded() {
                s.state.touch(now);
            }
            repaint(s);
        }
        Hit::Action(i, action) => {
            act(s, i, action);
        }
        Hit::Card(_) => {
            s.state.touch(now);
        }
        Hit::None => {}
    }
}

/// 把这一手记进 `ISLED_TRANSPORT_LOG`（变量未设 → 不记）。与 `isle-island` 同一份词表、
/// 同一个时钟（`monotonic_ms`）—— ② 要把这行与 `ISLED_MEDIA_LOG` 里点前点后那两行按时间对起来，
/// 两个表面用两套时钟，对账就对不上。
fn log_transport(cmd: isle_core::media::Transport, outcome: isle_core::media::TransportOutcome) {
    let Some(path) = isle_core::transport_log::log_path() else {
        return;
    };
    let (result, hr) = isle_core::transport_log::from_outcome(outcome);
    let line = isle_core::transport_log::Line::new(cmd.into(), result, hr);
    let ms = isle_win32::glass::monotonic_ms();
    let _ = isle_core::transport_log::append(&path, ms, &line);
}

fn act(s: &mut IslandSurface, index: usize, action: Action) {
    let now = clock::now_unix() * 1000;
    s.state.touch(now);
    match action {
        Action::TogglePlay => {
            std::thread::spawn(|| {
                let outcome = media::control(media::Transport::TogglePlayPause);
                log_transport(media::Transport::TogglePlayPause, outcome);
                log(
                    &format!("媒体指令 TogglePlayPause → {}", outcome.describe()),
                    true,
                );
            });
        }
        Action::Next => {
            std::thread::spawn(|| {
                let outcome = media::control(media::Transport::Next);
                log_transport(media::Transport::Next, outcome);
                log(&format!("媒体指令 Next → {}", outcome.describe()), true);
            });
        }
        Action::Previous => {
            std::thread::spawn(|| {
                let outcome = media::control(media::Transport::Previous);
                log_transport(media::Transport::Previous, outcome);
                log(&format!("媒体指令 Previous → {}", outcome.describe()), true);
            });
        }
        Action::Dismiss => {
            s.state.remove_index(index);
        }
    }
    repaint(s);
}

fn on_leave(s: &mut IslandSurface) {
    if s.state.clear_hover() {
        repaint(s);
    }
}

fn show_menu(s: &IslandSurface) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let form_label = if s.state.is_expanded() {
        "收起为胶囊"
    } else {
        "展开岛"
    };
    let visible_label = if s.visible { "隐藏岛" } else { "显示岛" };
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_FORM, wide(form_label).as_ptr());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_TOGGLE_VISIBLE,
            wide(visible_label).as_ptr(),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_OPEN_CONFIG,
            wide("打开配置目录").as_ptr(),
        );
        let _ = AppendMenuW(menu, MF_STRING, MENU_RELOAD, wide("重新加载配置").as_ptr());
    }
    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(s.hwnd as HWND);
    }
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            s.hwnd as HWND,
            std::ptr::null(),
        )
    } as usize;
    unsafe {
        let _ = PostMessageW(s.hwnd as HWND, WM_NULL, 0, 0);
        let _ = DestroyMenu(menu);
    }
    match cmd {
        MENU_TOGGLE_FORM => {
            let now = clock::now_unix() * 1000;
            with_state(|st| {
                st.state.toggle(now);
                repaint(st);
            });
        }
        MENU_TOGGLE_VISIBLE => toggle(),
        MENU_OPEN_CONFIG => {
            let dir = isle_core::paths::app_data_dir();
            let _ = isle_core::paths::ensure_dir(&dir);
            if let Err(e) = apps::shell_open(&dir.to_string_lossy()) {
                log(&format!("打开配置目录失败：{e:?}"), true);
            }
        }
        MENU_RELOAD => unsafe {
            let _ = PostMessageW(
                s.kernel as HWND,
                isle_win32::instance::WM_ISLEDESK_RELOAD,
                0,
                0,
            );
        },
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ISLAND_FRAME => {
            FRAME_IN_FLIGHT.store(false, Ordering::Release);
            with_state(advance);
            0
        }
        WM_ISLAND_SYNC => {
            with_state(|s| {
                s.last_sync = Instant::now() - Duration::from_secs(5);
                sync_sources(s);
                repaint(s);
            });
            0
        }
        WM_MOUSEMOVE => {
            let _ = track_leave(hwnd as isize);
            let (wx, wy) = local_point(lparam);
            with_state(|s| on_move(s, wx, wy));
            0
        }
        WM_MOUSELEAVE => {
            with_state(on_leave);
            0
        }
        WM_LBUTTONDOWN => {
            let (wx, wy) = local_point(lparam);
            with_state(|s| on_down(s, wx, wy));
            0
        }
        WM_LBUTTONUP => {
            with_state(on_up);
            0
        }
        WM_RBUTTONUP => {
            if let Some(guard) = island_lock() {
                if let Some(s) = guard.as_ref() {
                    show_menu(s);
                }
            }
            0
        }
        WM_NCHITTEST => {
            let sx = (lparam & 0xFFFF) as u16 as i16 as i32;
            let sy = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
            let ok = island_lock()
                .and_then(|g| {
                    g.as_ref().map(|s| {
                        let (w, h) = s.state.size();
                        let margin = s.state.metrics().shadow;
                        let panel = Slot::new(0, 0, w + margin * 2, h + margin * 2);
                        isle_win32::input::hit_test(
                            s.hwnd,
                            sx,
                            sy,
                            panel,
                            (s.plate_x - margin, s.plate_y - margin),
                        )
                    })
                })
                .unwrap_or(HTTRANSPARENT as isize);
            if ok == HTCLIENT as isize {
                HTCLIENT as LRESULT
            } else {
                HTTRANSPARENT as LRESULT
            }
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as u32;
            with_state(|s| {
                if s.state.set_dpi(dpi, clock::now_unix() * 1000) {
                    s.dpi = dpi;
                    s.dib = None;
                    s.text_dib = None;
                    for (_, hf) in s.fonts.drain(..) {
                        unsafe {
                            let _ = windows_sys::Win32::Graphics::Gdi::DeleteObject(hf as HGDIOBJ);
                        }
                    }
                    repaint(s);
                    log(&format!("岛 DPI 变化 → {dpi}"), true);
                }
            });
            0
        }
        WM_DISPLAYCHANGE => {
            with_state(|s| {
                s.pinned = s.pinned && model::load_layout(&model::layout_path()).is_some();
                repaint(s);
            });
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn last_error() -> u32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(0)
        .unsigned_abs()
}

fn log(msg: &str, verbose: bool) {
    let line = format!(
        "[{}] {} island: {msg}",
        clock::now_unix(),
        if verbose { "info" } else { "debug" }
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(isle_core::paths::log_path())
    {
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }
    if verbose {
        println!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_point_decodes_signed_coordinates() {
        let lp = ((5i32 as isize) | ((7i32 as isize) << 16)) as LPARAM;
        assert_eq!(local_point(lp), (5, 7));
        let neg = (((-3i32) as u16 as isize) | (((-4i32) as u16 as isize) << 16)) as LPARAM;
        assert_eq!(local_point(neg), (-3, -4));
    }

    #[test]
    fn est_text_treats_cjk_as_full_width() {
        // 72 DIP @96dpi = 72 px：7 个汉字估算 91 px，放不下；3 个汉字 39 px 放得下。
        assert!(est_text("排版遮挡已修", 13) > 72);
        assert!(est_text("正在充电", 13) <= 60);
        assert!(est_text("69%", 13) < 30, "ASCII 与数字按半角估");
    }
}
