//! IsleDesk 宿主：**一个进程跑四个表面**（`isled-kernel.exe`）。
//!
//! 规范原文是 `docs/ADR-013-表面插件化.md`（D1–D7）。本 crate 只做四件事：
//!
//! 1. 读 `%APPDATA%\IsleDesk\components.toml` 决定哪些表面要跑。缺文件 / 缺键 = 全开；
//!    解析失败**保留上次有效值**并打日志，不崩、不退（D3）。
//! 2. 每个表面在**自己的线程**上建**自己的顶层窗**——直接复用 `isle_bar::run` /
//!    `isle_dock::run` / `isle_island::run` / `isle_stage::run_at`。停用 = 停线程，
//!    **PID 不变**（D2：插件化是开关级、同进程，不是加载器）。
//! 3. `ReadDirectoryChangesW` 守 `%APPDATA%\IsleDesk`（`LAST_WRITE|FILE_NAME`，
//!    `bWatchSubtree=false`），200 ms 去抖后 diff，**只重建变化的表面**（D4）。
//! 4. 按 `isle_core::layout` 把停用后的重排落到真实窗口（R1–R4）。
//!
//! 不碰注册表、不写自启、不碰全屏叠层：本文件里没有任何 `autostart` / `registry` 调用。

#![cfg(windows)]

pub mod ipc;

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use isle_core::components::{self, Changes, LoadOutcome, Surface};
use isle_core::layout::{reflow, Baseline, Rect, Size};
use isle_core::Components;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GetClassNameW,
    GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, PeekMessageW, PostMessageW,
    RegisterClassW, TranslateMessage, MSG, PM_REMOVE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

/// 去抖窗口（D4 定的 200 ms；验收 B 要把"含去抖"和"净处理"分开报）。
pub const DEBOUNCE_MS: u64 = 200;
/// 主循环等事件的轮询粒度：只为泵消息，不是去抖。
const PUMP_MS: u64 = 50;
/// 起一个表面后等窗口出现的上限。
const SPAWN_WAIT_MS: u64 = 5000;
/// 停一个表面后等线程退出的上限。
const STOP_WAIT_MS: u64 = 3000;

/// 控制窗类名：`isled-kernel --quit` 靠它找窗，不靠进程名。
pub const CONTROL_CLASS: &str = isle_win32::instance::KERNEL_CONTROL_CLASS;
pub const CONTROL_TITLE: &str = "IsleDesk Kernel Control";

/// 四个真表面（`Widgets` 没有实现，按 D5 只保留开关）。
pub const SURFACES: [Surface; 4] = [Surface::Bar, Surface::Dock, Surface::Island, Surface::Stage];

/// 收到 `--quit` 后置位；主循环下一轮看到就收工。
static QUIT: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// 表面 ↔ 窗口类名
// ---------------------------------------------------------------------------

/// 表面 → 顶层窗类名。`Widgets` 没有窗口，返 `None`。
pub fn class_name(surface: Surface) -> Option<&'static str> {
    Some(match surface {
        Surface::Bar => isle_bar::CLASS_NAME,
        Surface::Dock => isle_dock::CLASS_NAME,
        Surface::Island => isle_island::CLASS_NAME,
        Surface::Stage => isle_stage::CLASS_NAME,
        Surface::Widgets => return None,
    })
}

/// 类名 → 表面，**白名单**。
///
/// 为什么必须是白名单而不是"排除某几个类"：M6 之后"哪些表面在跑"要拿这个判断，
/// 而同一个进程里还有别的窗口——`IsleDeskDockPreview`（Dock 的缩略图浮层）就是典型。
/// 它一旦被算成一个表面，门控结果就会多一个幽灵项。所以只认四个类名，别的全不认。
pub fn class_to_surface(class: &str) -> Option<Surface> {
    SURFACES.into_iter().find(|s| class_name(*s) == Some(class))
}

// ---------------------------------------------------------------------------
// 枚举
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub surface: Surface,
    pub hwnd: isize,
    pub rect: Rect,
    pub visible: bool,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = &mut *(lparam as *mut Vec<WindowInfo>);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != GetCurrentProcessId() {
        return 1;
    }
    let mut buf = [0u16; 128];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
        return 1;
    }
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    let Some(surface) = class_to_surface(&class) else {
        return 1;
    };
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetWindowRect(hwnd, &mut r);
    out.push(WindowInfo {
        surface,
        hwnd: hwnd as isize,
        rect: Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
        visible: IsWindowVisible(hwnd) != 0,
    });
    1
}

/// 本进程里**算作表面**的窗口（按 `EnumWindows` 顺序）。
pub fn running_windows() -> Vec<WindowInfo> {
    let mut v: Vec<WindowInfo> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_cb), &mut v as *mut Vec<WindowInfo> as LPARAM);
    }
    v
}

pub fn window_of(surface: Surface) -> Option<WindowInfo> {
    running_windows().into_iter().find(|w| w.surface == surface)
}

// ---------------------------------------------------------------------------
// 起停一个表面（线程级）
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Slot {
    surface: Surface,
    handle: Option<JoinHandle<i32>>,
    hwnd: isize,
    rect: Rect,
}

fn spawn_surface(surface: Surface, stage_at: Option<(i32, i32)>) -> JoinHandle<i32> {
    thread::spawn(move || match surface {
        Surface::Bar => isle_bar::run(),
        Surface::Dock => isle_dock::run(),
        Surface::Island => isle_island::run(),
        Surface::Stage => isle_stage::run_at(stage_at),
        Surface::Widgets => 0,
    })
}

impl Slot {
    fn empty(surface: Surface) -> Self {
        Self {
            surface,
            handle: None,
            hwnd: 0,
            rect: Rect::new(0, 0, 0, 0),
        }
    }

    fn running(&self) -> bool {
        self.handle.is_some()
    }

    fn start(&mut self, stage_at: Option<(i32, i32)>) {
        let t0 = Instant::now();
        let handle = spawn_surface(self.surface, stage_at);
        // 窗口句柄要等表面自己的线程建完；矩形的 `SetWindowPos` 在建窗之后，
        // 所以再稳 150 ms 重读一次，别把 1×1 的首帧矩形当成实测值。
        let mut hwnd = 0isize;
        while t0.elapsed() < Duration::from_millis(SPAWN_WAIT_MS) {
            if let Some(w) = window_of(self.surface) {
                hwnd = w.hwnd;
                break;
            }
            if handle.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let mut rect = Rect::new(0, 0, 0, 0);
        if hwnd != 0 {
            thread::sleep(Duration::from_millis(150));
            if let Some(w) = window_of(self.surface) {
                rect = w.rect;
            }
        }
        let ms = t0.elapsed().as_millis();
        if hwnd == 0 {
            println!(
                "内核: 启动 {} 失败——{}ms 内没等到类 {} 的窗口",
                self.surface.as_str(),
                SPAWN_WAIT_MS,
                class_name(self.surface).unwrap_or("-")
            );
        } else {
            println!(
                "内核: 启动 {} 类 {} 窗 0x{hwnd:X} ({},{}) {}×{} 用时 {ms}ms",
                self.surface.as_str(),
                class_name(self.surface).unwrap_or("-"),
                rect.x,
                rect.y,
                rect.w,
                rect.h
            );
        }
        self.handle = Some(handle);
        self.hwnd = hwnd;
        self.rect = rect;
    }

    fn stop(&mut self) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        if self.hwnd != 0 {
            unsafe {
                PostMessageW(
                    self.hwnd as HWND,
                    isle_win32::instance::WM_ISLEDESK_QUIT,
                    0,
                    0,
                );
            }
        }
        let deadline = Instant::now() + Duration::from_millis(STOP_WAIT_MS);
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if !handle.is_finished() {
            println!(
                "内核: 停用 {} 超时——{STOP_WAIT_MS}ms 内线程没退（窗口已收到 WM_ISLEDESK_QUIT）",
                self.surface.as_str()
            );
            self.hwnd = 0;
            return;
        }
        match handle.join() {
            Ok(code) => println!("内核: 停用 {} 完成 code={code}", self.surface.as_str()),
            Err(_) => println!("内核: 停用 {} 线程 panic", self.surface.as_str()),
        }
        self.hwnd = 0;
        self.rect = Rect::new(0, 0, 0, 0);
        if let Some(w) = window_of(self.surface) {
            println!(
                "内核: 警告 {} 停用后窗口仍在 0x{:X}",
                self.surface.as_str(),
                w.hwnd
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 宿主
// ---------------------------------------------------------------------------

pub struct Kernel {
    comp: Components,
    slots: Vec<Slot>,
    dpi: u32,
    screen_w: i32,
    screen_h: i32,
}

impl Kernel {
    pub fn new(comp: Components, dpi: u32, screen_w: i32, screen_h: i32) -> Self {
        Self {
            comp,
            slots: SURFACES.into_iter().map(Slot::empty).collect(),
            dpi,
            screen_w,
            screen_h,
        }
    }

    /// 现在这份开关。IPC 线程要照着它答 `Seats`，而且是**落实之后**的那一份。
    pub fn components(&self) -> Components {
        self.comp
    }

    fn slot(&mut self, surface: Surface) -> &mut Slot {
        let i = SURFACES.iter().position(|s| *s == surface).unwrap_or(0);
        &mut self.slots[i]
    }

    fn pad_px(&self) -> i32 {
        isle_stage::scale(isle_core::tokens::size::BAR_SCREEN_MARGIN_X, self.dpi)
    }

    /// 基准几何：四个表面**各自 crate 里的规范几何函数**，与开关无关。
    ///
    /// 为什么必须与开关无关：`reflow` 用 `baseline` 算"全开时那条可用带"，再算"现在这条带"，
    /// 两者的中心差就是舞台位移。停用的表面若拿零矩形当基准，全开带会塌成一条线，
    /// 舞台会跳到屏幕下半截（本机实测过：停 dock 后舞台 y 算成 909 而不是 262）。
    fn baseline(&self) -> Baseline {
        let bar = isle_bar::BarGeom::for_screen(self.screen_w, self.dpi);
        let stage = isle_stage::StageGeom::for_screen(self.screen_w, self.dpi);
        let (dx, dy, dw, dh) = isle_dock::nominal_rect(self.screen_w, self.screen_h, self.dpi);
        let (ix, iy, iw, ih) = isle_island::nominal_rect(self.screen_w, self.dpi);
        Baseline {
            bar: Rect::new(bar.win_x, bar.win_y, bar.win_w, bar.win_h),
            dock: Rect::new(dx, dy, dw, dh),
            island: Rect::new(ix, iy, iw, ih),
            stage: Rect::new(stage.win_x, stage.win_y, stage.win_w, stage.win_h),
        }
    }

    /// 按当前 `comp` 起停表面，然后把重排结果落到窗口上。`reason` 进日志。
    pub fn realize(&mut self, reason: &str) {
        println!(
            "内核: 落实配置（{reason}） bar={} dock={} island={} stage={} widgets={}（widgets 未实现，无表面）",
            self.comp.bar.enabled,
            self.comp.dock.enabled,
            self.comp.island.enabled,
            self.comp.stage.enabled,
            self.comp.widgets.enabled
        );

        // 1) 起停（舞台先不启，位置要等其它三面到位才算得出来）
        for s in [Surface::Bar, Surface::Dock, Surface::Island] {
            let want = self.comp.enabled(s);
            let slot = self.slot(s);
            match (want, slot.running()) {
                (true, false) => slot.start(None),
                (false, true) => slot.stop(),
                _ => {}
            }
        }

        // 2) 顶栏的岛让位（R1）
        if self.comp.enabled(Surface::Bar) {
            if let Some(hwnd) = window_of(Surface::Bar).map(|w| w.hwnd) {
                let gap = self.comp.enabled(Surface::Island);
                unsafe {
                    PostMessageW(hwnd as HWND, isle_bar::WM_BAR_ISLAND, gap as usize, 0);
                }
                println!(
                    "内核: 顶栏岛让位 island_gap={gap}（投递 WM_BAR_ISLAND=WM_APP+0x72 到 0x{hwnd:X}）"
                );
            }
        }

        // 3) 舞台：先算目标位置，再决定是启、是挪、还是停
        let base = self.baseline();
        let screen = Size::new(self.screen_w, self.screen_h);
        let place = reflow(&base, &self.comp, screen, self.pad_px());
        let target = place.stage;
        println!(
            "内核: 重排 基准 bar=({},{}){}×{} dock=({},{}){}×{} island=({},{}){}×{} stage=({},{}){}×{} → 舞台目标 {:?}",
            base.bar.x, base.bar.y, base.bar.w, base.bar.h,
            base.dock.x, base.dock.y, base.dock.w, base.dock.h,
            base.island.x, base.island.y, base.island.w, base.island.h,
            base.stage.x, base.stage.y, base.stage.w, base.stage.h,
            target.map(|r| (r.x, r.y, r.w, r.h))
        );

        let stage_slot = self.slot(Surface::Stage);
        match (target, stage_slot.running()) {
            (None, true) => stage_slot.stop(),
            (Some(t), false) => stage_slot.start(Some((t.x, t.y))),
            (Some(t), true) => {
                let now = stage_slot.rect;
                if now.w > 1 && (now.x != t.x || now.y != t.y) {
                    println!(
                        "内核: 舞台重排 ({},{}) → ({},{}) 位移 dx={} dy={}（停线程再起，PID 不变）",
                        now.x,
                        now.y,
                        t.x,
                        t.y,
                        t.x - now.x,
                        t.y - now.y
                    );
                    stage_slot.stop();
                    stage_slot.start(Some((t.x, t.y)));
                }
            }
            (None, false) => {}
        }

        self.dump("after-realize");
    }

    /// 把当前枚举到的表面窗口打成一份可核对的清单。
    pub fn dump(&self, tag: &str) {
        let live = running_windows();
        let list: Vec<String> = live
            .iter()
            .map(|w| {
                format!(
                    "{}:{}@0x{:X}({},{}){}×{}{}",
                    w.surface.as_str(),
                    class_name(w.surface).unwrap_or("-"),
                    w.hwnd,
                    w.rect.x,
                    w.rect.y,
                    w.rect.w,
                    w.rect.h,
                    if w.visible { "" } else { " 隐藏" }
                )
            })
            .collect();
        println!(
            "内核: 窗口集合[{tag}] 共 {} 个 {}",
            list.len(),
            list.join(" | ")
        );
    }

    /// 配置变了：重新读、diff、只动变化的表面，再重排。
    ///
    /// 时延三个数分开打：`t_event`（监听线程收到通知的时刻）→ 去抖结束 → 应用完成。
    /// 验收 B 要的就是「含去抖」和「净处理」两个数，含糊合并成一个不算。
    pub fn reload(&mut self, path: &Path, t_event: Instant, t_debounce_end: Instant) {
        let (next, desc) = load_components(path, &self.comp);
        println!("内核: 配置重读 → {desc}（{}）", self.comp_summary(&next));
        let changes = Changes::between(&self.comp, &next);
        if changes.is_empty() {
            println!("内核: 配置重读后表面集合没变，不重建任何表面");
        } else {
            println!(
                "内核: 表面变化 开={:?} 关={:?}",
                changes
                    .turned_on
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>(),
                changes
                    .turned_off
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
            );
        }
        self.comp = next;
        self.realize("配置变化");
        let t_done = Instant::now();
        println!(
            "内核: 时延 事件→去抖结束 {}ms（DEBOUNCE_MS={DEBOUNCE_MS}） 去抖结束→应用完成 {}ms 事件→应用完成 {}ms",
            t_debounce_end.duration_since(t_event).as_millis(),
            t_done.duration_since(t_debounce_end).as_millis(),
            t_done.duration_since(t_event).as_millis()
        );
    }

    fn comp_summary(&self, c: &Components) -> String {
        format!(
            "bar={} dock={} island={} stage={} widgets={}",
            c.bar.enabled, c.dock.enabled, c.island.enabled, c.stage.enabled, c.widgets.enabled
        )
    }

    pub fn stop_all(&mut self) {
        for s in SURFACES {
            self.slot(s).stop();
        }
        self.dump("after-stop-all");
    }
}

/// 读配置。第三个返回值是一句人话，直接进日志。
///
/// 三态的处理（D3）：
/// - 读到 → 用它；
/// - 缺文件 → 全开（缺键也按 `true`，那一层的 default 在 `isle_core::components` 里）；
/// - 解析失败 → **保留 `last`**，不崩、不退、不重置成全开。启动时 `last` 是全开，
///   那是"还没有上一次值"时唯一说得过去的选择，日志里会写明。
pub fn load_components(path: &Path, last: &Components) -> (Components, String) {
    match components::load(path) {
        LoadOutcome::Loaded(c) => (c, "读到配置".to_string()),
        LoadOutcome::Missing => (
            Components::all_enabled(),
            "缺文件→全开（缺键也按 true）".to_string(),
        ),
        LoadOutcome::Invalid(e) => {
            println!("内核: components.toml 解析失败（{e:?}）→ 保留上一次有效值");
            (*last, format!("解析失败→保留上次有效值（{e:?}）"))
        }
    }
}

// ---------------------------------------------------------------------------
// 目录监听
// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn open_dir(dir: &str) -> Option<HANDLE> {
    let w = wide(dir);
    let h = CreateFileW(
        w.as_ptr(),
        FILE_LIST_DIRECTORY,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        std::ptr::null(),
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        std::ptr::null_mut(),
    );
    if h.is_null() {
        None
    } else {
        Some(h)
    }
}

/// 守目录的线程：每有一条变更就 `send(Instant::now())`。
///
/// 打不开句柄不退出（目录可能还没建出来），500 ms 后重试；读失败就重开句柄。
/// 这样"监听坏了"最多是不热重建，不会把整个宿主带走。
pub fn spawn_watcher(dir: String, tx: Sender<Instant>) -> JoinHandle<()> {
    thread::spawn(move || loop {
        let Some(h) = (unsafe { open_dir(&dir) }) else {
            println!("内核: 监听目录打不开（{dir}），500ms 后重试");
            thread::sleep(Duration::from_millis(500));
            continue;
        };
        println!(
            "内核: 监听 {dir}（FILE_NOTIFY_CHANGE_LAST_WRITE|FILE_NOTIFY_CHANGE_FILE_NAME，bWatchSubtree=false）"
        );
        let mut buf = [0u8; 4096];
        loop {
            let mut got: u32 = 0;
            let ok = unsafe {
                ReadDirectoryChangesW(
                    h,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    0,
                    FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
                    &mut got,
                    std::ptr::null_mut(),
                    None,
                )
            };
            if ok == 0 {
                println!("内核: ReadDirectoryChangesW 失败，重开句柄");
                break;
            }
            if tx.send(Instant::now()).is_err() {
                unsafe { CloseHandle(h) };
                return;
            }
        }
        unsafe { CloseHandle(h) };
        thread::sleep(Duration::from_millis(500));
    })
}

/// 等事件 + 200 ms 去抖。返回 (事件时刻, 去抖结束时刻, 期间又攒到几条)。
pub fn wait_debounced(rx: &Receiver<Instant>, first: Instant) -> (Instant, Instant, u32) {
    let mut extra = 0u32;
    let mut t_event = first;
    loop {
        match rx.recv_timeout(Duration::from_millis(DEBOUNCE_MS)) {
            Ok(t) => {
                extra += 1;
                t_event = t;
            }
            Err(RecvTimeoutError::Timeout) => break,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // 从**最后**一条事件算去抖结束更准；对外的"事件→去抖结束"用最后一条。
    (t_event, Instant::now(), extra)
}

// ---------------------------------------------------------------------------
// 控制窗 / 主循环
// ---------------------------------------------------------------------------

unsafe extern "system" fn control_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        m if m == isle_win32::instance::WM_ISLEDESK_QUIT => {
            QUIT.store(true, Ordering::Relaxed);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// message-only 控制窗：只收 `WM_ISLEDESK_QUIT`，不出现在屏幕上、不进表面枚举
/// （类名不在白名单里）。
pub fn create_control_window() -> Option<isize> {
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = wide(CONTROL_CLASS);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(control_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    unsafe {
        if RegisterClassW(&wc) == 0 {
            return None;
        }
    }
    let title = wide(CONTROL_TITLE);
    // HWND_MESSAGE = -3
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            (-3isize) as HWND,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null::<c_void>(),
        )
    };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as isize)
    }
}

/// 别的进程调 `isled-kernel --quit`：找控制窗投一枪。
pub fn request_quit() -> bool {
    let class = wide(CONTROL_CLASS);
    let hwnd = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class.as_ptr(), std::ptr::null())
    };
    if hwnd.is_null() {
        return false;
    }
    unsafe { PostMessageW(hwnd, isle_win32::instance::WM_ISLEDESK_QUIT, 0, 0) != 0 }
}

fn pump_messages() {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn screen_size() -> (i32, i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// 主循环。返回进程退出码。
pub fn run() -> i32 {
    // 必须**在建任何窗口之前**声明 DPI 感知：迟了的话进程按 96 DPI 虚拟化，
    // 内核读到的是 1707×960 + DPI 96，舞台基准会算成 (381,132)944×190，
    // 四表面的实测几何跟 M5 就对不上。
    isle_win32::apps::enable_dpi_awareness();
    let control = match create_control_window() {
        Some(h) => h,
        None => {
            eprintln!("内核: 控制窗建不起来，退出");
            return 1;
        }
    };
    let dpi = isle_win32::apps::window_dpi(control);
    let (sw, sh) = screen_size();
    let dir = isle_core::paths::app_data_dir();
    let path = isle_core::paths::components_path();
    let _ = isle_core::paths::ensure_dir(&dir);
    println!(
        "内核: PID {} 屏幕 {sw}×{sh} DPI {dpi} 配置 {} 监听 {}",
        std::process::id(),
        path.display(),
        dir.display()
    );

    let (comp, desc) = load_components(&path, &Components::all_enabled());
    println!(
        "内核: 启动读配置 → {desc}（bar={} dock={} island={} stage={} widgets={}）",
        comp.bar.enabled,
        comp.dock.enabled,
        comp.island.enabled,
        comp.stage.enabled,
        comp.widgets.enabled
    );

    let mut kernel = Kernel::new(comp, dpi, sw, sh);
    kernel.realize("启动");

    // IPC 线程排在 `realize` 之后起：它照 `components` 答 `Seats`，拿的必须是**落实完**
    // 的那一份。建不起来也只是少一条通路，四个表面照跑（见 `ipc` 模块第 1 条）。
    let mut ipc = ipc::KernelIpc::spawn(kernel.components());

    let (tx, rx) = channel::<Instant>();
    let _watcher = spawn_watcher(dir.to_string_lossy().to_string(), tx);

    loop {
        pump_messages();
        if QUIT.load(Ordering::Relaxed) {
            println!("内核: 收到退出 → 停全部表面");
            break;
        }
        match rx.recv_timeout(Duration::from_millis(PUMP_MS)) {
            Ok(first) => {
                let (t_event, t_debounce_end, extra) = wait_debounced(&rx, first);
                println!("内核: 监听到变更，去抖窗口内又收到 {extra} 条");
                kernel.reload(&path, t_event, t_debounce_end);
                // 落实完了才回灌：顺序反了，`Seats` 会在表面其实没起来时说它起来了。
                ipc.update(kernel.components());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(200)),
        }
    }

    ipc.stop();
    kernel.stop_all();
    unsafe {
        DestroyWindow(control as HWND);
    }
    println!("内核: 已退出（窗口集合为空、进程退出码 0）");
    0
}

// ---------------------------------------------------------------------------
// 单测（纯逻辑：类名白名单 + 规范几何）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 缩略图浮层不是表面() {
        // Dock 的预览浮层（1×1 / 悬停才建）绝不能被算成"在跑的表面"。
        assert_eq!(class_to_surface("IsleDeskDockPreview"), None);
    }

    #[test]
    fn 四个表面类名都认得() {
        for s in SURFACES {
            let c = class_name(s).expect("四个表面都要有类名");
            assert_eq!(class_to_surface(c), Some(s), "{c} 应当映射回 {s:?}");
        }
        assert_eq!(
            class_to_surface("IsleDeskIslandSurface"),
            Some(Surface::Island)
        );
        assert_eq!(class_to_surface("IsleDesk.KernelControl"), None);
        assert_eq!(class_to_surface(""), None);
    }

    #[test]
    fn widgets_没有窗口也没有类名() {
        assert_eq!(class_name(Surface::Widgets), None);
        assert!(!Surface::Widgets.implemented());
    }

    #[test]
    fn 舞台规范几何就是_m5_实测() {
        // 内核把「全开时舞台原地不动」建立在这一点上：`StageGeom::for_screen` 必须
        // 给出 M5 实测的 (572,198) 1416×285，否则全开组合会差几像素。
        let g = isle_stage::StageGeom::for_screen(2560, 144);
        assert_eq!((g.win_x, g.win_y), (572, 198));
        assert_eq!((g.win_w, g.win_h), (1416, 285));
    }

    #[test]
    fn 全开时舞台目标等于规范几何() {
        let mut c = Components::all_enabled();
        c.widgets.enabled = false;
        assert!(!c.active().contains(&Surface::Widgets));
        let g = isle_stage::StageGeom::for_screen(2560, 144);
        let base = Baseline {
            bar: Rect::new(18, 18, 2524, 54),
            dock: Rect::new(770, 1294, 1020, 136),
            island: Rect::new(1184, 12, 192, 72),
            stage: Rect::new(g.win_x, g.win_y, g.win_w, g.win_h),
        };
        let pad = isle_stage::scale(isle_core::tokens::size::BAR_PAD_X, 144);
        assert_eq!(pad, 18);
        let p = reflow(&base, &c, Size::new(2560, 1440), pad);
        assert_eq!(p.stage, Some(base.stage), "全开：舞台必须原地不动");
    }

    #[test]
    fn 关顶栏舞台按带上移() {
        let g = isle_stage::StageGeom::for_screen(2560, 144);
        let base = Baseline {
            bar: Rect::new(18, 18, 2524, 54),
            dock: Rect::new(770, 1294, 1020, 136),
            island: Rect::new(1184, 12, 192, 72),
            stage: Rect::new(g.win_x, g.win_y, g.win_w, g.win_h),
        };
        let mut c = Components::all_enabled();
        c.bar.enabled = false;
        let p = reflow(&base, &c, Size::new(2560, 1440), 18);
        let stage = p.stage.expect("舞台还在");
        assert_eq!(stage.y, 162, "关顶栏后舞台上移，量级与布局模块一致");
        assert_eq!(stage.x, 572, "横向一律不动");
    }
}
