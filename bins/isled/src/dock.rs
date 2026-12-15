//! Dock 表面：分层窗口、逐像素合成、鱼眼放大、命中测试、右键菜单。
//!
//! 分工：
//! - 几何与状态机在 `isle_core::dock`（纯逻辑、可单测）
//! - DIB / `UpdateLayeredWindow` 在 `isle_win32::surface`
//! - 图标、Shell 启动、工作区在 `isle_win32::apps`
//! - 本模块只负责"把这几块拼成一个窗口"，以及绘制像素
//!
//! 分层窗口约定：整张 BGRA 预乘 alpha 位图，圆角、描边、高光、阴影全部
//! 在像素层算，**不做实时模糊**（液态玻璃按设计稿的降级参数铺底）。

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use isle_appearance::Theme;
use isle_core::config::{Config, DockConfig};
use isle_core::dock as geom;
use isle_core::dock::{AutoHide, DockMaterial, Hover, Layout, Metrics, Rect};
use isle_core::glass as glassc;
use isle_core::input::Slot;
use isle_core::surface::{kind_of, Appearance};
use isle_core::tokens;

use isle_win32::apps;
use isle_win32::clock;
use isle_win32::glass as glassw;
use isle_win32::input::{InputEvent, PointerInput};
use isle_win32::surface::{present, Dib};
use isle_win32::vblank as vb;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetForegroundWindow, PostMessageW, RegisterClassW, SetForegroundWindow,
    SetWindowPos, ShowWindow, TrackPopupMenu, UnregisterClassW, HTTRANSPARENT, HWND_TOPMOST,
    MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
// `WM_MOUSELEAVE` 只在 Controls 里导出，不在 WindowsAndMessaging（踩过一次）。
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;

/// 窗口类名。
const DOCK_CLASS: &str = "IsleDesk.Dock.Window";
/// 自投递的帧消息（不是 `WM_TIMER`：定时器消息是合成出来的低优先级消息，
/// 队列里只要还有别的消息就会被无限推后，实测会整段"一帧都不跑"。
/// 自投递消息进队即被处理，配合"最多一条在途"不会堆积）。
const WM_DOCK_FRAME: u32 = WM_APP + 0x21;
/// 设置台 / 托盘改完 config.toml 后投这条：Dock 重读配置并立刻重绘（不重启进程）。
// 注意：WM_APP + 1 已被 instance::WM_ISLEDESK_QUIT 占用（那是发给内核窗口的），
// Dock 窗口用 +0x41，两者绝不重叠。
const WM_APP_CONFIG_RELOAD: u32 = WM_APP + 0x41;
/// 帧间隔的默认值（60 Hz 屏，≈16.7 ms）。实际节奏按所在屏刷新率算，见 `frame_period_ms`。
const FRAME_MS_FALLBACK: u64 = tokens::motion::FRAME_BUDGET_MS as u64;
/// 本机主屏快门周期（毫秒），启动时按刷新率算一次（144 Hz → 6 ms，60 Hz → 16 ms）。
///
/// 开发文档 §10 要求"per-display 帧节拍 + 最多一条在途"，不接受写死 16 ms 定时器：
/// 高刷屏上 16 ms 会掉成 62.5 fps，出现成组 16.7/33 ms 的间隔；低刷屏上定得太快只是白烧 CPU。
static FRAME_PERIOD_MS: AtomicU32 = AtomicU32::new(FRAME_MS_FALLBACK as u32);
/// 帧驱动线程是否继续运行。
static FRAME_RUNNING: AtomicBool = AtomicBool::new(false);
/// 帧驱动线程句柄：退出时要 join，日志里要证明"线程真的没了"，不能只置个标志就走。
static FRAME_HANDLE: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
/// 是否已有一条帧消息在途（保证最多一条，避免排队雪崩）。
static FRAME_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 动画推进的固定步长：`token.motion.step_hz` 的倒数（令牌值 240 Hz → 4.1667 ms）。
/// 低刷屏上由 `accum_ms` 攒够再走，曲线形状与帧率解耦（§10.4）。
const STEP_MS: f32 = 1000.0 / tokens::motion::STEP_HZ;
/// 单帧最多追补的步数：卡顿后不补一大串（避免弹簧一步冲过目标）
const MAX_STEPS: u32 = 8;
/// 全屏避让的采样间隔（帧数）：4 ms 一帧时约 0.5 s 查一次前台窗口
const FULLSCREEN_CHECK_FRAMES: u64 = 120;

// 菜单项 ID
const MENU_ITEM_BASE: usize = 9200;
const MENU_TOGGLE: usize = 9104;
const MENU_OPEN_CONFIG: usize = 9103;
const MENU_RELOAD: usize = 9102;
const MENU_QUIT: usize = 9101;

/// 一个 Dock 图标。
struct Item {
    label: String,
    target: String,
    icon: isize,
}

/// Dock 运行态。
struct Dock {
    hwnd: isize,
    kernel: isize,
    cfg: DockConfig,
    metrics: Metrics,
    theme: Theme,
    /// 连续亮度 0..1（0 = 正午最亮，1 = 夜里最暗）。主题是它的量化结果。
    luminance: f32,
    /// 本帧的外观快照：面板底、渐变罩、描边、指示点全读这一份，不许各自再解析。
    app: Appearance,
    items: Vec<Item>,
    layout: Layout,
    /// 正在放大的格（动画结束后变回 `None`）
    hover_index: Option<usize>,
    /// 放大进度：欠阻尼弹簧闭式解（§6.1.2），取值 0–1 即放大权重
    hover_spring: geom::Spring,
    /// 系统关了动画（`SPI_GETCLIENTAREAANIMATION`）：所有过渡直落目标
    reduced_motion: bool,
    /// 指针当前所在格
    hover_target: Option<usize>,
    /// 单调起点：动画与自动隐藏都按它的 elapsed 走（秒级时间源会让动画卡成 1 Hz）
    started: Instant,
    last_frame: Instant,
    surface: Option<Dib>,
    /// 图标位图缓存：`(HICON, 目标边长) -> (预乘像素, 边长)`
    icon_cache: HashMap<(isize, i32), (Vec<u32>, i32)>,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    /// 自动隐藏收起态
    collapsed: bool,
    /// 用户手动隐藏（热键 / 菜单）
    user_hidden: bool,
    autohide: AutoHide,
    /// QA 钩子：`ISLEDESK_DOCK_FORCE_HOVER=<n>` 强制指定悬停格。
    /// 真机冒烟脚本要靠它断言放大效果——物理鼠标随时会被用户挪走，
    /// 用真实指针做断言既不稳也没法在无人值守时跑。
    force_hover: Option<usize>,
    /// QA 钩子：`ISLEDESK_DOCK_MAGNIFY=legacy` 走旧算法（权重表），
    /// 只用来出 A/B 像素对照；生产默认是闭式解弹性带。
    magnify_legacy: bool,
    /// 固定步长累加器（毫秒）：攒够了才推进弹簧
    accum_ms: f32,
    /// 全屏避让的采样计数
    fs_tick: u64,
    /// 是否因前台全屏而临时隐藏（与 `user_hidden` 分开，全屏结束要自动恢复）
    fs_hidden: bool,
    /// 「放大到位」只打一次日志
    settled_logged: bool,
    /// 外观总线的取证日志只打一次（每帧都打会把日志刷爆，一帧就能说明问题）。
    app_logged: bool,
    /// 指针采样的首次诊断（命中失败时，日志里必须能看清坐标换算）。
    pointer_logged: bool,
    /// `present` 累计帧数（日志节流 + 自证用）
    present_count: u64,
    /// 身后的桌面（已模糊），用于"真玻璃"。必须在 Dock 不可见时采。
    backdrop: Option<Vec<u32>>,
    /// 这份快照是什么时候采的（超过 `motion.backdrop_max_age_ms` 必须重采）
    backdrop_at: Option<Instant>,
    /// 上次采快照时的前台窗口：前台一换，玻璃底下的东西就变了
    last_fg: isize,
    /// 指针输入接线器（`#3` 的 `isle_win32::input`）：`WM_MOUSEMOVE` 驱动，
    /// 帧循环里 `poll()` 只做兜底。悬停目标从此有"消息"这条真正的入口。
    input: PointerInput,
    /// 桌面样本缓存（`#3` 的 `isle_win32::glass`）：自排除捕获 + 过期/节流判定都在里面。
    glass: glassw::Backdrop,
    /// 悬停预览：源窗口经 DWM 缩略图贴进分层置顶小窗（移植自 Muelle，MIT）。
    preview: crate::preview::Preview,
    verbose: bool,
}

static DOCK: OnceLock<Mutex<Option<Dock>>> = OnceLock::new();

fn dock_lock() -> Option<MutexGuard<'static, Option<Dock>>> {
    DOCK.get()?.lock().ok()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------
// 对外接口
// ---------------------------------------------------------------------------

/// 创建 Dock 窗口并开始绘制。失败返回错误描述（调用方只写日志，不阻断内核）。
pub fn create(cfg: &Config, kernel: isize, theme: Theme, verbose: bool) -> Result<(), String> {
    let class = wide(DOCK_CLASS);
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

    let title = wide("IsleDesk Dock");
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
    let luminance = luminance_of(theme);
    let app = Appearance::resolve(kind_of(cfg.dock.material), luminance);
    let metrics = Metrics::for_dpi(dpi, cfg.dock.material, cfg.dock.scale);
    let items = build_items(&cfg.dock);
    let item_count = items.len();
    let layout = Layout::compute(item_count, &metrics, None);
    let now = clock::now_unix() * 1000;
    let started = Instant::now();

    let state = Dock {
        hwnd: hwnd as isize,
        kernel,
        cfg: cfg.dock.clone(),
        metrics,
        theme,
        luminance,
        app,
        items,
        layout,
        hover_index: None,
        hover_spring: geom::Spring::new(),
        reduced_motion: !apps::animations_enabled(),
        hover_target: None,
        started,
        last_frame: started,
        surface: None,
        icon_cache: HashMap::new(),
        win_x: 0,
        win_y: 0,
        win_w: 0,
        win_h: 0,
        collapsed: false,
        user_hidden: false,
        autohide: AutoHide::new(false, now),
        force_hover: std::env::var("ISLEDESK_DOCK_FORCE_HOVER")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|i| *i < item_count),
        magnify_legacy: matches!(
            std::env::var("ISLEDESK_DOCK_MAGNIFY")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "legacy" | "old" | "weight"
        ),
        accum_ms: 0.0,
        fs_tick: 0,
        fs_hidden: false,
        settled_logged: false,
        app_logged: false,
        pointer_logged: false,
        present_count: 0,
        backdrop: None,
        backdrop_at: None,
        last_fg: 0,
        input: PointerInput::new(),
        glass: glassw::Backdrop::new(),
        preview: crate::preview::Preview::new(),
        verbose,
    };
    DOCK.get_or_init(|| Mutex::new(None));
    if let Some(mut slot) = dock_lock() {
        *slot = Some(state);
    } else {
        let _ = unsafe { DestroyWindow(hwnd) };
        return Err("Dock 状态初始化失败".to_string());
    }

    if let Some(mut guard) = dock_lock() {
        if let Some(d) = guard.as_mut() {
            show_and_present(d);
        }
    }

    start_frame_clock(hwnd as isize);
    log(
        &format!(
            "Dock 已创建（{item_count} 个图标，DPI {dpi}，材质 {:?}，放大={}，缩放={}，icon={} hover={}，ratio={:.2}）",
            cfg.dock.material,
            cfg.dock.magnify,
            cfg.dock.scale,
            metrics.icon,
            metrics.icon_hover,
            metrics.max_scale()
        ),
        verbose,
    );
    Ok(())
}

/// 配置变更后重建图标与度量，并按需显示 / 隐藏。
pub fn apply(cfg: &Config, theme: Theme) {
    let Some(mut guard) = dock_lock() else { return };
    let Some(d) = guard.as_mut() else { return };

    d.cfg = cfg.dock.clone();
    d.theme = theme;
    d.luminance = luminance_of(theme);
    d.app = Appearance::resolve(kind_of(d.cfg.material), d.luminance);
    d.metrics = Metrics::for_dpi(d.metrics.dpi, d.cfg.material, d.cfg.scale);

    let next = build_items(&d.cfg);
    for item in &d.items {
        apps::destroy_icon(item.icon);
    }
    d.items = next;
    d.hover_index = None;
    d.hover_spring.settle(0.0);
    d.hover_target = None;
    d.preview.hide();
    d.layout = Layout::compute(d.items.len(), &d.metrics, None);

    if d.cfg.enabled {
        d.user_hidden = false;
        show_and_present(d);
    } else {
        hide(d);
    }
}

/// 重读 `%APPDATA%\IsleDesk\config.toml` 并立刻生效（设置台 / 托盘改完配置后调用）。
///
/// 读失败不改现状：宁可维持旧外观，也不要把用户正在看的 Dock 弄成默认样式。
fn reload_from_disk() {
    let path = isle_core::paths::config_path();
    let loaded = isle_core::config::load(&path);
    let theme = loaded
        .config
        .theme
        .start
        .resolve(isle_win32::registry::system_theme());
    apply(&loaded.config, theme);
    log(
        &format!(
            "配置已重载：{} 个图标（材质 {:?}，自动隐藏 {}）",
            dock_lock()
                .and_then(|g| g.as_ref().map(|d| d.items.len()))
                .unwrap_or(0),
            loaded.config.dock.material,
            loaded.config.dock.auto_hide
        ),
        true,
    );
}

/// 只换配色（主题切换）。
pub fn set_theme(theme: Theme) {
    let Some(mut guard) = dock_lock() else { return };
    let Some(d) = guard.as_mut() else { return };
    if d.theme == theme {
        return;
    }
    d.theme = theme;
    d.luminance = luminance_of(theme);
    d.app = Appearance::resolve(kind_of(d.cfg.material), d.luminance);
    repaint(d);
}

/// 热键 / 托盘菜单切换显示。
pub fn toggle() {
    let Some(mut guard) = dock_lock() else { return };
    let Some(d) = guard.as_mut() else { return };
    if d.user_hidden {
        d.user_hidden = false;
        show_and_present(d);
    } else {
        d.user_hidden = true;
        hide(d);
    }
}

/// Dock 当前是否显示（供托盘菜单打勾）。
pub fn is_visible() -> bool {
    dock_lock()
        .and_then(|g| g.as_ref().map(|d| !d.user_hidden))
        .unwrap_or(false)
}

/// 最近一帧已落屏次数（首帧自检用：> 0 才说明分层窗口真的 presenting）。
pub fn present_count() -> u64 {
    dock_lock()
        .and_then(|g| g.as_ref().map(|d| d.present_count))
        .unwrap_or(0)
}

/// Dock 当前窗口矩形 `(x, y, w, h)`；未创建 / 尚未落屏返回 `None`。
pub fn window_rect() -> Option<(i32, i32, i32, i32)> {
    dock_lock().and_then(|g| {
        g.as_ref().and_then(|d| {
            if d.win_w > 0 && d.win_h > 0 {
                Some((d.win_x, d.win_y, d.win_w, d.win_h))
            } else {
                None
            }
        })
    })
}

/// 销毁 Dock（进程退出时调用）。逐条打点，便于 `--quit` 之后核对有没有残留。
pub fn destroy() {
    let Some(mut guard) = dock_lock() else {
        log("[quit] Dock 未创建，跳过", false);
        return;
    };
    let Some(mut d) = guard.take() else {
        log("[quit] Dock 状态为空，跳过", false);
        return;
    };
    d.preview.shutdown();
    let joined = stop_frame_thread();
    log(
        &format!(
            "[quit] 1/4 帧线程：{}",
            if joined {
                "已 join 退出"
            } else {
                "join 失败"
            }
        ),
        false,
    );
    unsafe {
        let _ = DestroyWindow(d.hwnd as HWND);
    }
    log("[quit] 2/4 Dock 窗口已销毁", false);
    for item in &d.items {
        apps::destroy_icon(item.icon);
    }
    d.surface = None;
    d.icon_cache.clear();
    log("[quit] 3/4 Dock 图标与离屏位图已释放", false);
    let class = wide(DOCK_CLASS);
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    if !hinstance.is_null() {
        let _ = unsafe { UnregisterClassW(class.as_ptr(), hinstance) };
    }
    log(&format!("[quit] 4/4 窗口类已注销（{DOCK_CLASS}）"), false);
}

/// 启动帧驱动线程：按 `FRAME_MS` 的节奏向 Dock 窗口自投递一条 `WM_DOCK_FRAME`，
/// **同一时刻最多一条在途**（收到消息的窗口过程负责把在途标志清掉）。
///
/// 为什么不用 `SetTimer`：定时器消息是系统合成的低优先级消息，只要队列里还有别的
/// 消息就会被一直推后——实测出现过"整段一帧都不跑、鱼眼压根不动"的假故障，
/// 而进程明明还活着、窗口也在。自投递消息进队即被取出，配合在途闸门不会堆积。
fn start_frame_clock(hwnd: isize) {
    FRAME_RUNNING.store(true, Ordering::Release);
    FRAME_IN_FLIGHT.store(false, Ordering::Release);
    // 按所在屏刷新率定节拍：240 Hz → 4 ms，144 Hz → 6 ms，60 Hz → 16 ms。取不到就退 60 Hz。
    let hz = apps::refresh_hz().clamp(50, 360);
    let period = ((1000.0 / hz as f64).round() as u64).clamp(2, 20);
    FRAME_PERIOD_MS.store(period as u32, Ordering::Release);

    // 帧节拍**只用 deadline 推进**（v0.0.4 的关键修复）：v0.0.3 把 `WaitForVBlank`
    // 放在帧线程最前面，首次等待在本机阻塞过 37 s，整条 UI 循环被它掐住——
    // 指针采样 / 命中 / 重绘全不跑，表现就是"真鼠标停上去 Dock 一点反应都没有"，
    // 而 `ISLEDESK_DOCK_FORCE_HOVER` 因为不依赖指针反而看着是好的。
    //
    // vblank 只留作**旁路统计**：独立线程、有界采样、丢前 2 个样本（首次等待
    // 往往异常长，样本里第一个间隔根本不是 vblank），采完就退，绝不参与节拍。
    let wr = work_rect_for(hwnd);
    match vb::VblankWaiter::open_for((wr.x, wr.y, wr.w, wr.h)) {
        Ok(w) => {
            log(
                &format!(
                    "vblank 统计：已绑定 {}（{hz} Hz，每帧 {period} ms；旁路采样，不参与节拍）",
                    w.label()
                ),
                true,
            );
            let spawned = std::thread::Builder::new()
                .name("isled-vblank-stats".to_string())
                .spawn(move || vblank_stats_probe(w, period));
            if spawned.is_err() {
                log("vblank 统计线程启动失败（不影响帧节拍）", true);
            }
        }
        Err(e) => log(
            &format!("vblank 统计不可用（帧节拍按刷新率推导：{hz} Hz → {period} ms）：{e}"),
            true,
        ),
    }

    let spawned = std::thread::Builder::new()
        .name("isled-dock-frame".to_string())
        .spawn(move || frame_loop_deadline(hwnd, period));
    match spawned {
        Ok(handle) => {
            if let Ok(mut slot) = FRAME_HANDLE.lock() {
                *slot = Some(handle);
            }
        }
        Err(_) => log("帧驱动线程启动失败，Dock 不会动", true),
    }
}

/// 停止帧线程并 join（退出清理的第 3 步）。返回是否真的等到线程结束。
fn stop_frame_thread() -> bool {
    FRAME_RUNNING.store(false, Ordering::Release);
    FRAME_IN_FLIGHT.store(false, Ordering::Release);
    let handle = FRAME_HANDLE.lock().ok().and_then(|mut slot| slot.take());
    match handle {
        Some(h) => h.join().is_ok(),
        None => true,
    }
}

/// vblank 旁路采样：只回答"这台机器等到的到底是不是真 vblank"，**不驱动任何东西**。
///
/// 有界（最多 60 次等待）+ 丢前 2 个样本：首次等待常被 DWM 首次合成拉到几十秒，
/// 那个间隔既不代表刷新率也不代表抖动，留着只会让统计说假话（P2-1）。
fn vblank_stats_probe(waiter: vb::VblankWaiter, period: u64) {
    let mut stamps: Vec<Instant> = Vec::with_capacity(60);
    while stamps.len() < 60 && FRAME_RUNNING.load(Ordering::Acquire) {
        match waiter.wait() {
            Ok(()) => stamps.push(Instant::now()),
            Err(e) => {
                log(&format!("vblank 统计中途失败：{e}"), true);
                return;
            }
        }
    }
    if stamps.len() > 2 {
        stamps.drain(..2);
    }
    if stamps.len() >= 8 {
        log_vblank_stats(&stamps, period);
    }
}

fn log_vblank_stats(stamps: &[Instant], period: u64) {
    let deltas: Vec<f64> = stamps
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1000.0)
        .collect();
    if deltas.len() < 2 {
        return;
    }
    let n = deltas.len() as f64;
    let mean = deltas.iter().sum::<f64>() / n;
    let var = deltas.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / n;
    let sd = var.sqrt();
    let pct = sd / mean * 100.0;
    let first: Vec<String> = deltas.iter().take(8).map(|d| format!("{d:.2}")).collect();
    log(
        &format!(
            "vblank 实测：周期 {mean:.2} ms（名义 {period} ms），σ {sd:.2} ms = {pct:.1}%，n={}，前 8 个间隔 [{}]{}（已丢弃前 2 个样本）",
            deltas.len(),
            first.join(", "),
            if pct < 20.0 { "" } else { "（抖动 >20%，疑似不是真 vblank）" }
        ),
        true,
    );
}

/// 降级路径：按截止时间推进，而不是"醒一次投一次"——既保证节拍是 period，又不会
/// 因为唤醒太灵把帧率刷到刷新率的几倍（240 Hz 屏上曾出现 500 次/秒的空投）。
fn frame_loop_deadline(hwnd: isize, period: u64) {
    let period = Duration::from_millis(period);
    let mut deadline = Instant::now();
    while FRAME_RUNNING.load(Ordering::Acquire) {
        if !FRAME_IN_FLIGHT.swap(true, Ordering::AcqRel) {
            let posted = unsafe { PostMessageW(hwnd as HWND, WM_DOCK_FRAME, 0, 0) };
            if posted == 0 {
                // 窗口没了就别再空转
                FRAME_IN_FLIGHT.store(false, Ordering::Release);
                break;
            }
        }
        deadline += period;
        let now = Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        } else {
            // 落后了就把基准拉回当下，避免补帧雪崩
            deadline = now;
        }
    }
}

fn hide(d: &mut Dock) {
    d.preview.hide();
    unsafe {
        ShowWindow(d.hwnd as HWND, SW_HIDE);
    }
}

// ---------------------------------------------------------------------------
// 图标与默认项
// ---------------------------------------------------------------------------

fn default_targets() -> Vec<String> {
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let pf86 = std::env::var("ProgramFiles(x86)")
        .unwrap_or_else(|_| "C:\\Program Files (x86)".to_string());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    // 默认集合刻意**不含 cmd.exe**：Win11 的 cmd 图标本身就是一块"黑色控制台窗口"，
    // 缩到 60 px 摆在浅色玻璃上会被看成"渲染失败的黑方块"（用户 2 倍截图里的判断）。
    // 想放命令行的用户可以在设置里自己加 `wt.exe` / `powershell.exe`。
    let candidates = [
        format!("{win}\\explorer.exe"),
        format!("{win}\\System32\\notepad.exe"),
        format!("{local}\\Microsoft\\WindowsApps\\wt.exe"),
        format!("{win}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
        format!("{pf86}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{win}\\ImmersiveControlPanel\\SystemSettings.exe"),
    ];
    candidates
        .into_iter()
        .filter(|p| Path::new(p).exists())
        .collect()
}

fn label_for(target: &str) -> String {
    Path::new(target)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| target.to_string())
}

fn build_items(cfg: &DockConfig) -> Vec<Item> {
    let targets = if cfg.items.is_empty() {
        default_targets()
    } else {
        cfg.items.clone()
    };
    targets
        .into_iter()
        .map(|target| Item {
            label: label_for(&target),
            icon: apps::extract_icon(&target).unwrap_or(0),
            target,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

/// 非预乘 alpha 颜色（0–1）。
#[derive(Clone, Copy)]
struct Rgba {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

/// 只在单测里直接搭颜色用；产品代码一律走 `tok(tokens::…)`，不留字面量。
#[cfg(test)]
const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32,
        g: g as f32,
        b: b as f32,
        a,
    }
}

fn fade(c: Rgba, a: f32) -> Rgba {
    Rgba { a: c.a * a, ..c }
}

impl Rgba {
    fn scaled(&self) -> (f32, f32, f32) {
        (self.r * self.a, self.g * self.a, self.b * self.a)
    }
}

/// 逐像素画布（BGRA 预乘）。
struct Canvas<'a> {
    px: &'a mut [u32],
    w: i32,
    h: i32,
}

fn clamp_u8(v: f32) -> u32 {
    v.clamp(0.0, 255.0) as u32
}

/// 圆角矩形的有符号距离（<0 在内部）。
fn sdf_round_rect(x: f32, y: f32, rect: Rect, radius: f32) -> f32 {
    let r = radius
        .max(0.0)
        .min(rect.w as f32 / 2.0)
        .min(rect.h as f32 / 2.0);
    let cx = rect.x as f32 + rect.w as f32 / 2.0;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let qx = (x - cx).abs() - (rect.w as f32 / 2.0 - r);
    let qy = (y - cy).abs() - (rect.h as f32 / 2.0 - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

impl<'a> Canvas<'a> {
    fn blend(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || c.a <= 0.0 {
            return;
        }
        let idx = (y * self.w + x) as usize;
        let dst = self.px[idx];
        let a = c.a.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        let (sr, sg, sb) = c.scaled();
        let db = (dst & 0xFF) as f32;
        let dg = ((dst >> 8) & 0xFF) as f32;
        let dr = ((dst >> 16) & 0xFF) as f32;
        let da = ((dst >> 24) & 0xFF) as f32;
        let out = clamp_u8(sb + db * inv)
            | (clamp_u8(sg + dg * inv) << 8)
            | (clamp_u8(sr + dr * inv) << 16)
            | (clamp_u8(255.0 * a + da * inv) << 24);
        self.px[idx] = out;
    }

    /// 圆角矩形填充（抗锯齿边缘）。
    /// 悬停贴片删掉后暂时没有调用点，留着给卡片 / 提示气泡复用。
    #[allow(dead_code)]
    fn round_rect(&mut self, rect: Rect, radius: i32, c: Rgba) {
        self.round_rect_band(rect, radius, 0, rect.h, c, c);
    }

    /// 把一张与画布同尺寸的图（预乘 BGRA，例如已模糊的桌面）裁进圆角矩形里。
    /// 边缘按圆角 SDF 做 1 px 抗锯齿，避免出现"毛边玻璃"。
    fn blit_panel(&mut self, rect: Rect, radius: i32, src: &[u32], src_w: i32, src_h: i32) {
        let y0 = rect.y.max(0);
        let y1 = rect.bottom().min(self.h);
        let x0 = rect.x.max(0);
        let x1 = rect.right().min(self.w);
        let r = radius as f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let sx = x.min(src_w - 1).max(0);
                let sy = y.min(src_h - 1).max(0);
                let idx = (sy * src_w + sx) as usize;
                let Some(p) = src.get(idx) else { continue };
                let a = ((p >> 24) & 0xFF) as f32 / 255.0 * cov;
                self.blend(
                    x,
                    y,
                    Rgba {
                        r: ((p >> 16) & 0xFF) as f32,
                        g: ((p >> 8) & 0xFF) as f32,
                        b: (p & 0xFF) as f32,
                        a,
                    },
                );
            }
        }
    }

    /// 圆角矩形，按行从 `top` 渐变到 `bottom`；`band` 用于只画某一段（相对 rect）。
    fn round_rect_band(
        &mut self,
        rect: Rect,
        radius: i32,
        band_y0: i32,
        band_y1: i32,
        top: Rgba,
        bottom: Rgba,
    ) {
        if rect.w <= 0 || rect.h <= 0 || band_y1 <= band_y0 {
            return;
        }
        let y0 = (rect.y + band_y0).max(0);
        let y1 = (rect.y + band_y1).min(self.h);
        let x0 = rect.x.max(0);
        let x1 = rect.right().min(self.w);
        let r = radius as f32;
        for y in y0..y1 {
            let t = ((y - rect.y) as f32 / rect.h as f32).clamp(0.0, 1.0);
            let row = Rgba {
                r: top.r + (bottom.r - top.r) * t,
                g: top.g + (bottom.g - top.g) * t,
                b: top.b + (bottom.b - top.b) * t,
                a: top.a + (bottom.a - top.a) * t,
            };
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, fade(row, cov));
                }
            }
        }
    }

    /// 圆角矩形描边（一笔，宽度 `width`）。
    fn stroke_round_rect(&mut self, rect: Rect, radius: i32, width: i32, c: Rgba) {
        let half = width as f32 / 2.0;
        let x0 = (rect.x - 1).max(0);
        let x1 = (rect.right() + 1).min(self.w);
        let y0 = (rect.y - 1).max(0);
        let y1 = (rect.bottom() + 1).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius as f32);
                let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, fade(c, cov));
                }
            }
        }
    }

    /// 外阴影：面板外沿按二次衰减铺一层黑。
    fn soft_shadow(&mut self, rect: Rect, radius: i32, blur: i32, c: Rgba) {
        let blur = blur.max(1) as f32;
        let x0 = (rect.x - blur as i32).max(0);
        let x1 = (rect.right() + blur as i32).min(self.w);
        let y0 = (rect.y - blur as i32).max(0);
        let y1 = (rect.bottom() + blur as i32).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius as f32);
                if d <= 0.0 {
                    continue; // 面板内部由面板底色覆盖
                }
                let t = (d / blur).clamp(0.0, 1.0);
                let cov = (1.0 - t) * (1.0 - t);
                if cov > 0.001 {
                    self.blend(x, y, fade(c, cov));
                }
            }
        }
    }

    /// 圆形（含可选径向辉光）。
    fn circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba, glow: f32) {
        let reach = radius + glow;
        let x0 = (cx - reach - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + reach + 1.0).ceil().min(self.w as f32) as i32;
        let y0 = (cy - reach - 1.0).floor().max(0.0) as i32;
        let y1 = (cy + reach + 1.0).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let core = (radius + 0.5 - d).clamp(0.0, 1.0);
                let halo = if glow > 0.0 {
                    let t = ((d - radius) / glow).clamp(0.0, 1.0);
                    if d > radius {
                        (1.0 - t) * (1.0 - t) * 0.55
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                let a = (core + halo).min(1.0);
                if a > 0.002 {
                    self.blend(x, y, fade(c, a));
                }
            }
        }
    }

    /// 把一张预乘 alpha 的图标位图贴进来。
    fn composite(&mut self, src: &[u32], src_w: i32, x0: i32, y0: i32, size: i32) {
        for row in 0..size {
            let dy = y0 + row;
            if dy < 0 || dy >= self.h {
                continue;
            }
            for col in 0..size {
                let dx = x0 + col;
                if dx < 0 || dx >= self.w {
                    continue;
                }
                let s = src[(row * src_w + col) as usize];
                let sa = (s >> 24) & 0xFF;
                if sa == 0 {
                    continue;
                }
                let idx = (dy * self.w + dx) as usize;
                let dst = self.px[idx];
                let inv = 1.0 - sa as f32 / 255.0;
                let b = ((s & 0xFF) as f32 + (dst & 0xFF) as f32 * inv).min(255.0);
                let g = (((s >> 8) & 0xFF) as f32 + ((dst >> 8) & 0xFF) as f32 * inv).min(255.0);
                let r = (((s >> 16) & 0xFF) as f32 + ((dst >> 16) & 0xFF) as f32 * inv).min(255.0);
                let a = (sa as f32 + ((dst >> 24) & 0xFF) as f32 * inv).min(255.0);
                self.px[idx] =
                    b as u32 | ((g as u32) << 8) | ((r as u32) << 16) | ((a as u32) << 24);
            }
        }
    }
}

/// 一种材质的配色方案。
struct Palette {
    fill_top: Rgba,
    fill_bottom: Rgba,
    border: Rgba,
    /// 顶部高光 / 斜向 sheen（`None` 表示该材质不做高光）
    sheen: Option<Rgba>,
    shadow: Rgba,
    shadow_blur_dip: f32,
}

/// 主题 → 连续亮度。
///
/// 调度器已经把连续亮度量化成主题（§6「过线那一刻」），Dock 侧保留端点语义：
/// 亮主题 = 正午（0.0），暗主题 = 夜里（1.0）。两者是同一条 0..1 曲线上的点，
/// 不是"两套配色"。`ISLEDESK_LUMINANCE` 可覆盖，供自检与取证复现中间态。
fn luminance_of(theme: Theme) -> f32 {
    if let Some(v) = std::env::var("ISLEDESK_LUMINANCE")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
    {
        if v.is_finite() {
            return v.clamp(0.0, 1.0);
        }
    }
    match theme {
        Theme::Dark => 1.0,
        Theme::Light => 0.0,
    }
}

/// token 颜色 → 绘制用的浮点颜色。
fn tok(c: tokens::Color) -> Rgba {
    Rgba {
        r: f32::from(c.r),
        g: f32::from(c.g),
        b: f32::from(c.b),
        a: c.a,
    }
}

fn palette(app: &Appearance) -> Palette {
    let m = app.material;
    let primary = m.shadow.first();
    Palette {
        fill_top: tok(m.fill),
        fill_bottom: tok(m.fill_2),
        border: tok(m.border.color),
        sheen: (m.sheen_top_alpha > 0.0).then(|| Rgba {
            a: m.sheen_top_alpha,
            ..tok(m.border.color)
        }),
        shadow: primary.map(|s| tok(s.color)).unwrap_or(Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }),
        shadow_blur_dip: (primary.map(|s| s.blur).unwrap_or(0) as f32)
            .max(tokens::opacity::BACKDROP_BLUR_DIP),
    }
}

/// Dock 可用的工作区：**已经扣掉任务栏**（含自动隐藏的任务栏预留带）。
///
/// v0.0.2 的教训：直接拿 `SPI_GETWORKAREA` 当底边，在"任务栏自动隐藏"的机器上
/// 返回的是整屏（任务栏不占位），Dock 贴底就正好压在任务栏带上——用户屏幕上
/// 看着就是"什么都没有"。所以底边一律取 `min(工作区底边, 屏幕底边 - 任务栏预留)`。
fn work_rect_for(hwnd: isize) -> Rect {
    let si = apps::screen_info(hwnd);
    let (x, y, w, _h) = si.work;
    let bottom = si.bottom_limit();
    Rect::new(x, y, w, (bottom - y).max(1))
}

/// Dock 的日志：**一律写进 `isled.log`**（stderr 用户永远看不到）。
/// `verbose` 只影响是否额外镜像到控制台，落盘是无条件的。
fn log(msg: &str, verbose: bool) {
    crate::app::log_event("dock", msg);
    if verbose {
        eprintln!("[dock] {msg}");
    }
}

/// present 结果打点（每 120 帧一条，避免 240 Hz 把日志刷爆）。
fn log_present(d: &mut Dock, ok: bool, x: i32, y: i32, w: i32, h: i32, err: Option<&str>) {
    d.present_count = d.present_count.wrapping_add(1);
    let first = d.present_count <= 3;
    if ok {
        if first || d.present_count % 120 == 0 {
            log(
                &format!(
                    "present ok {x},{y} {w}x{h}（第 {} 帧） app={:08x}",
                    d.present_count,
                    d.app.signature()
                ),
                false,
            );
        }
    } else {
        // 失败一条都不能漏：这是"屏幕一片空白"的直接证据
        log(
            &format!(
                "present 失败 {x},{y} {w}x{h}（第 {} 帧） app={:08x} err={}",
                d.present_count,
                d.app.signature(),
                err.unwrap_or("未知错误")
            ),
            true,
        );
    }
}

/// 最近一次 Win32 错误码（拿不到时为 0）。
fn last_error() -> u32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(0)
        .unsigned_abs()
}

fn ensure_surface(d: &mut Dock, w: i32, h: i32) {
    let rebuild = match d.surface.as_ref() {
        Some(s) => s.width() != w || s.height() != h,
        None => true,
    };
    if rebuild {
        d.surface = Dib::new(w, h);
    }
}

/// 把某个图标按目标边长渲染成预乘 BGRA 位图（带缓存）。
/// 调试用：把一帧位图写成 32bpp BMP（`ISLEDESK_DOCK_DUMP=<路径>` 时启用）。
///
/// 分层窗口在屏幕截图上不好逐像素核对，写盘后可以直接量图标尺寸、
/// 检查圆角与阴影是否真的画出来。仅调试用，不影响正常运行。
fn dump_bmp(path: &Path, dib: &mut Dib) {
    let w = dib.width();
    let h = dib.height();
    let px = dib.pixels();
    let image_bytes = (w as u32) * (h as u32) * 4;
    let mut out = Vec::with_capacity((54 + image_bytes) as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + image_bytes).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&image_bytes.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..h).rev() {
        for x in 0..w {
            out.extend_from_slice(&px[(y * w + x) as usize].to_le_bytes());
        }
    }
    let _ = std::fs::write(path, out);
}

fn icon_bitmap(d: &mut Dock, icon: isize, target: &str, size: i32) -> Option<(Vec<u32>, i32)> {
    if icon == 0 || size <= 0 || target.is_empty() {
        return None;
    }
    let key = (icon, size);
    if let Some(hit) = d.icon_cache.get(&key) {
        return Some(hit.clone());
    }
    // 取图交给 `apps::icon_frame_from_path`：`iconcache` 按目标像素挑图标自带的
    // 32bpp 原生帧（alpha 是图标作者给的，不靠双底采样反解），缺档才在预乘空间
    // 重采样；GDI 的 `StretchBlt`/HALFTONE 在 32bpp DIB 间会把 alpha 抹成 0，不走它。
    let frame = apps::icon_frame_from_path(target, size)?;
    let entry = (frame.px, frame.w);
    d.icon_cache.insert(key, entry.clone());
    Some(entry)
}

/// 往画布上画一帧 Dock。
fn paint(canvas: &mut Canvas, d: &mut Dock) {
    let pal = palette(&d.app);
    log_surfaces_once(d, &pal);
    let m = d.metrics;
    let panel = d.layout.panel;
    let blur = (pal.shadow_blur_dip * m.dpi as f32 / 96.0).round() as i32;

    canvas.soft_shadow(panel, m.radius, blur.max(2), pal.shadow);

    // ① 玻璃底：把身后那块已模糊的桌面画进面板圆角内（真透光、真模糊，
    //    不是"半透明白漆"）。采不到就跳过，退回纯半透明底板。
    if matches!(
        d.cfg.material,
        DockMaterial::LiquidGlass | DockMaterial::Acrylic
    ) {
        if let Some(back) = d.backdrop.as_ref() {
            canvas.blit_panel(panel, m.radius, back, canvas.w, canvas.h);
        }
    }

    // ② 渐变罩层：压低 alpha 让底色透出来，再叠顶部高光与描边做出玻璃边缘
    canvas.round_rect_band(panel, m.radius, 0, panel.h, pal.fill_top, pal.fill_bottom);

    if let Some(sheen) = pal.sheen {
        let band = ((panel.h as f32 * tokens::opacity::SHEEN_BAND_RATIO) as i32).max(2);
        canvas.round_rect_band(panel, m.radius, 0, band, sheen, Rgba { a: 0.0, ..sheen });
    }
    canvas.stroke_round_rect(panel, m.radius, m.border.max(1), pal.border);

    // 玻璃切边：上缘一道 1px 内亮边 + 底部一段暗角。取值来自 `material.inner_*`，
    // 不是新数字——v0.0.3 的面板只有均匀磨砂，看上去像白塑料，就差这一层。
    let inner = m.border.max(1);
    let mat = d.app.material;
    if mat.inner_top_alpha > 0.0 {
        let line = Rgba {
            a: mat.inner_top_alpha,
            ..tok(tokens::color::TEXT_1)
        };
        canvas.round_rect_band(panel, m.radius, inner, inner, line, Rgba { a: 0.0, ..line });
    }
    if mat.inner_bottom_shade_alpha > 0.0 {
        let band = ((panel.h as f32) * tokens::opacity::SHEEN_BAND_RATIO * 0.5) as i32;
        let shade = Rgba {
            a: mat.inner_bottom_shade_alpha * 0.5,
            ..tok(tokens::color::INK_900)
        };
        canvas.round_rect_band(
            panel,
            m.radius,
            (panel.h - band - inner).max(inner),
            band,
            Rgba { a: 0.0, ..shade },
            shade,
        );
    }

    // 拷一份布局：绘制过程中要可变借用 `d` 取图标缓存
    let tiles = d.layout.tiles.clone();
    let dots = d.layout.dots.clone();
    let show_dots = d.cfg.show_indicators;

    for (i, tile) in tiles.iter().enumerate() {
        if let Some(item) = d.items.get(i) {
            let icon = item.icon;
            let target = item.target.clone();
            if let Some((px, size)) = icon_bitmap(d, icon, &target, tile.w) {
                canvas.composite(&px, size, tile.x, tile.y, tile.w);
            }
        }

        if let Some(dot) = dots.get(i).filter(|_| show_dots) {
            let cx = dot.x as f32 + dot.w as f32 / 2.0;
            let cy = dot.y as f32 + dot.h as f32 / 2.0;
            let radius = (m.indicator as f32 / 2.0).max(1.0);
            let alpha = if d.hover_target == Some(i) {
                tokens::opacity::INDICATOR_HOVER
            } else {
                tokens::opacity::INDICATOR_IDLE
            };
            canvas.circle(
                cx,
                cy,
                radius,
                fade(tok(d.app.accent), alpha),
                radius * tokens::opacity::INDICATOR_GLOW,
            );
        }
    }
}

/// 把"一帧里所有表面共用同一份外观"落成日志：
/// 同一个 `app=` 签名 + 同一个 `lum=` 派生出面板填充、描边、高光带、悬停背板、指示点五套取值。
/// 这是外部可核对的凭证，不是"读代码相信它"。
fn log_surfaces_once(d: &mut Dock, pal: &Palette) {
    // 每次进程启动无条件打一条：这是外观凭证的取证行，--selftest 与用户排障都要读它，    // 不能因为没加 --verbose 就消失（v0.0.3 的教训：日志里没有的东西等于没发生）。
    if d.app_logged {
        return;
    }
    d.app_logged = true;
    log(
        &format!(
            "surface app={:08x} lum={:.3} ink={} material={:?} fill_a={:.2} border_a={:.2} sheen_a={:.2} hover_a={:.2} indicator_a={:.2}/{:.2}",
            d.app.signature(),
            d.app.luminance,
            d.app.ink,
            d.app.kind,
            pal.fill_top.a,
            pal.border.a,
            pal.sheen.map_or(0.0, |c| c.a),
            tokens::opacity::HOVER_PILL,
            tokens::opacity::INDICATOR_IDLE,
            tokens::opacity::INDICATOR_HOVER,
        ),
        false,
    );
}

/// 自动隐藏收起态：屏幕底缘一条窄条。
fn paint_collapsed(canvas: &mut Canvas, d: &Dock, sliver: i32) {
    let pal = palette(&d.app);
    let m = d.metrics;
    let bar = Rect::new(m.shadow, 0, d.layout.panel.w, sliver);
    let radius = (m.radius / 2).max(0);
    canvas.round_rect_band(bar, radius, 0, sliver, pal.fill_top, pal.fill_bottom);
    canvas.stroke_round_rect(bar, radius, m.border.max(1), pal.border);
}

/// 重新合成并提交整张位图，同时把窗口摆到位。
fn repaint(d: &mut Dock) {
    // 一帧一份外观：着色器没有，但"取参数"这件事必须只发生一次。
    d.app = Appearance::resolve(kind_of(d.cfg.material), d.luminance);
    let work = work_rect_for(d.hwnd);
    let m = d.metrics;
    let win_w = d.layout.panel.w + 2 * m.shadow;

    if d.collapsed {
        let sliver = geom::px(f64::from(tokens::opacity::COLLAPSED_SLIVER_DIP), m.dpi).max(3);
        ensure_surface(d, win_w, sliver);
        let Some(mut surf) = d.surface.take() else {
            return;
        };
        surf.clear();
        {
            let (w, h) = (surf.width(), surf.height());
            let mut canvas = Canvas {
                px: surf.pixels(),
                w,
                h,
            };
            paint_collapsed(&mut canvas, d, sliver);
        }
        let x = work.x + (work.w - win_w) / 2;
        let y = work.bottom() - sliver;
        match present(d.hwnd, &surf, x, y) {
            Ok(()) => {
                d.win_x = x;
                d.win_y = y;
                d.win_w = win_w;
                d.win_h = sliver;
                log_present(d, true, x, y, win_w, sliver, None);
            }
            Err(e) => log_present(d, false, x, y, win_w, sliver, Some(&format!("{e:?}"))),
        }
        d.surface = Some(surf);
        return;
    }

    let (win_w, win_h) = d.layout.window_size(&m);
    if win_w <= 0 || win_h <= 0 {
        return;
    }
    ensure_surface(d, win_w, win_h);
    let Some(mut surf) = d.surface.take() else {
        return;
    };
    // 先把窗口位置算出来：采桌面做玻璃要按这块矩形去采
    let (x, y) = geom::place(work, win_w, win_h, &m, geom::DockEdge::Bottom);
    if d.backdrop.is_none() {
        refresh_backdrop(d, x, y, win_w, win_h);
    }
    surf.clear();
    {
        let (w, h) = (surf.width(), surf.height());
        let mut canvas = Canvas {
            px: surf.pixels(),
            w,
            h,
        };
        paint(&mut canvas, d);
    }
    if let Some(path) = std::env::var_os("ISLEDESK_DOCK_DUMP") {
        dump_bmp(Path::new(&path), &mut surf);
    }
    match present(d.hwnd, &surf, x, y) {
        Ok(()) => {
            d.win_x = x;
            d.win_y = y;
            d.win_w = win_w;
            d.win_h = win_h;
            log_present(d, true, x, y, win_w, win_h, None);
        }
        Err(e) => log_present(d, false, x, y, win_w, win_h, Some(&format!("{e:?}"))),
    }
    d.surface = Some(surf);
}

/// 采身前的桌面并模糊，作为"真玻璃"的底色。
///
/// 分层窗口（ULW）**拿不到** DWM 的亚克力/blur——那是两套东西。想要液态玻璃，
/// 只能自己把身后那块桌面采下来、自己模糊、再叠半透明渐变（ADR-009 §6.8.7 的思路，
/// 这里用 GDI 实现，不引 WinRT）。采集必须在窗口不可见时做，否则采到自己。
fn refresh_backdrop(d: &mut Dock, x: i32, y: i32, w: i32, h: i32) {
    let was_visible = d.win_x != 0 || d.win_y != 0;
    if was_visible {
        unsafe {
            ShowWindow(d.hwnd as HWND, SW_HIDE);
        }
        // 让 DWM 完成一次合成，别采到"正在消失"的帧
        std::thread::sleep(std::time::Duration::from_millis(24));
    }
    d.backdrop_at = Some(Instant::now());
    d.last_fg = unsafe { GetForegroundWindow() } as isize;
    let captured = apps::capture_screen(x, y, w, h);
    d.backdrop = match captured {
        Some(mut px) => {
            let radius = ((d.metrics.dpi as f32) * tokens::opacity::BACKDROP_BLUR_DIP / 96.0)
                .round()
                .max(4.0) as i32;
            blur_rgba(&mut px, w, h, radius);
            // 真玻璃会把身后颜色"提亮提鲜"（`material.<kind>.saturate`，玻璃 1.6 / 亚克力 1.3）。
            // 不做这一步，重模糊后的桌面就是一片灰雾——正是 v0.0.2"面板平灰"的观感来源。
            saturate_rgba(&mut px, app_saturate(d));
            log(
                &format!("玻璃底色：已采集身后桌面 {w}x{h} 并模糊半径 {radius} px"),
                false,
            );
            Some(px)
        }
        None => {
            log("玻璃底色采集失败，退回纯色半透明底板", true);
            None
        }
    };
    if was_visible {
        unsafe {
            ShowWindow(d.hwnd as HWND, SW_SHOWNOACTIVATE);
        }
    }
}

/// 当前材质实例的饱和度系数（token `material.<kind>.saturate`）。
fn app_saturate(d: &Dock) -> f32 {
    Appearance::resolve(kind_of(d.cfg.material), d.luminance)
        .material
        .saturate
        .clamp(1.0, 2.0)
}

/// 环绕亮度的饱和度提升：`c' = luma + (c - luma) * k`。k = 1 时原样返回。
fn saturate_rgba(px: &mut [u32], k: f32) {
    if (k - 1.0).abs() < 0.01 {
        return;
    }
    for p in px.iter_mut() {
        let r = ((*p >> 16) & 0xFF) as f32;
        let g = ((*p >> 8) & 0xFF) as f32;
        let b = (*p & 0xFF) as f32;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let clamp = |v: f32| v.clamp(0.0, 255.0) as u32;
        let (nr, ng, nb) = (
            clamp(luma + (r - luma) * k),
            clamp(luma + (g - luma) * k),
            clamp(luma + (b - luma) * k),
        );
        *p = (*p & 0xFF00_0000) | (nr << 16) | (ng << 8) | nb;
    }
}

/// 按需重采玻璃底色，**不靠隐藏窗口**（隐藏会闪一下）。
///
/// 手法：先给同一矩形提交一帧全透明位图——分层窗口 alpha 全 0 时 DWM 不合成它，
/// 于是下一次 `capture_screen` 抓到的就是"身后真实内容"，再模糊、提饱和、存起来。
fn recapture_backdrop(d: &mut Dock, reason: &str) {
    let m = d.metrics;
    let win_w = d.layout.panel.w + 2 * m.shadow;
    let win_h = d.layout.panel.h + 2 * m.shadow + m.overflow;
    if win_w <= 0 || win_h <= 0 {
        return;
    }
    let rect = glassw::Rect::new(d.win_x, d.win_y, win_w, win_h);
    // 采样本体交给 `isle_win32::glass`：它先用 `WDA_EXCLUDEFROMCAPTURE` 把自己排除出捕获
    // （拿不到这条才退回"隐藏窗口 + 等 DWM 合成"），失败计数也在里面。
    if !d.glass.sync(d.hwnd, rect, m.dpi, glassw::monotonic_ms()) {
        log(
            &format!(
                "玻璃重采未成：{reason}（累计失败 {} 次，沿用上一份快照）",
                d.glass.failures()
            ),
            d.verbose,
        );
        return;
    }
    let Some(sample) = d.glass.sample().cloned() else {
        return;
    };
    // 模糊/饱和度/色调全部来自 tokens 的 `glass` 段（`Params::resolve` 已按 DPI 与候选倍数算好）。
    let app = Appearance::resolve(kind_of(d.cfg.material), d.luminance);
    let params = glassc::Params::resolve(app.kind, app.ink, m.dpi, None);
    let toned = glassc::blur_and_tone(&sample, &params);
    if toned.bgra.len() != (win_w * win_h) as usize {
        return;
    }
    d.backdrop = Some(toned.bgra);
    d.backdrop_at = Some(Instant::now());
    d.last_fg = unsafe { GetForegroundWindow() } as isize;
    log(
        &format!(
            "玻璃重采：{reason}（{win_w}x{win_h}，sigma {:.1} px，自排除捕获）",
            params.sigma_px
        ),
        d.verbose,
    );
}

/// 两遍可分离盒式模糊 ≈ 高斯（半径越大越接近）。只处理颜色，alpha 一律置满。
fn blur_rgba(px: &mut [u32], w: i32, h: i32, radius: i32) {
    if radius <= 0 || w <= 0 || h <= 0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let len = wu * hu;
    if px.len() < len {
        return;
    }
    let mut tmp = vec![0u32; len];
    for _ in 0..2 {
        // 横向
        for y in 0..hu {
            for x in 0..wu {
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                let x0 = (x as i32 - radius).max(0) as usize;
                let x1 = (x as i32 + radius).min(wu as i32 - 1) as usize;
                for sx in x0..=x1 {
                    let p = px[y * wu + sx];
                    r += (p >> 16) & 0xFF;
                    g += (p >> 8) & 0xFF;
                    b += p & 0xFF;
                    n += 1;
                }
                let n = n.max(1);
                tmp[y * wu + x] = 0xFF00_0000 | ((r / n) << 16) | ((g / n) << 8) | (b / n);
            }
        }
        // 纵向
        for x in 0..wu {
            for y in 0..hu {
                let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
                let y0 = (y as i32 - radius).max(0) as usize;
                let y1 = (y as i32 + radius).min(hu as i32 - 1) as usize;
                for sy in y0..=y1 {
                    let p = tmp[sy * wu + x];
                    r += (p >> 16) & 0xFF;
                    g += (p >> 8) & 0xFF;
                    b += p & 0xFF;
                    n += 1;
                }
                let n = n.max(1);
                px[y * wu + x] = 0xFF00_0000 | ((r / n) << 16) | ((g / n) << 8) | (b / n);
            }
        }
    }
}

/// 显示 + 重新合成 + 重申 TOPMOST。
/// `SW_SHOWNOACTIVATE` 出来时 DWM 那份表面可能已经失效——实机抓到过
/// 「隐藏→再显示」后整窗变空（截图 4,944 B ≈ 空桌面）的样本。
/// 所以每次显示都必须**显示之后再 present 一次**，并重申 TOPMOST（任务栏会抢 Z 序）。
fn show_and_present(d: &mut Dock) {
    unsafe {
        ShowWindow(d.hwnd as HWND, SW_SHOWNOACTIVATE);
        SetWindowPos(
            d.hwnd as HWND,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
    d.collapsed = false;
    d.autohide = AutoHide::new(false, d.started.elapsed().as_millis() as i64);
    repaint(d);
}

/// 每帧推进：指针检测、放大动画、自动隐藏、全屏避让。
/// 把当前布局喂给指针输入层（槽位为窗口内坐标、原点为窗口屏幕坐标，全部物理像素）。
fn sync_input_geometry(d: &mut Dock) {
    let slots: Vec<Slot> = d
        .layout
        .tiles
        .iter()
        .map(|t| Slot::new(t.x, t.y, t.w, t.h))
        .collect();
    let p = d.layout.panel;
    d.input
        .set_geometry((d.win_x, d.win_y), slots, Slot::new(p.x, p.y, p.w, p.h));
}

/// 把一次输入事件落到 Dock 状态上，并**自投递一帧**。
///
/// 不投这一帧是不行的：帧循环在「无脏区 + 弹簧到位」后会停摆（这是 v0.0.3
/// 悬停不放大的一半原因），消息到了却不投帧，画面要等到下一次别的原因重绘才更新。
fn apply_input_event(d: &mut Dock, ev: InputEvent) {
    let changed = match ev {
        InputEvent::Hover(t) => {
            if d.hover_target == t {
                false
            } else {
                d.hover_target = t;
                log(&format!("指针消息 → 悬停 {t:?}"), d.verbose);
                true
            }
        }
        InputEvent::Leave => {
            let had = d.hover_target.is_some() || d.hover_index.is_some();
            d.hover_target = None;
            if had {
                log("指针离开 Dock（WM_MOUSELEAVE）", d.verbose);
            }
            had
        }
        // 点击走 `click()`，这里不重复触发（否则一次点击开两个实例）
        InputEvent::Press => false,
    };
    if changed {
        unsafe {
            let _ = PostMessageW(d.hwnd as HWND, WM_DOCK_FRAME, 0, 0);
        }
    }
}

fn advance(d: &mut Dock) {
    if d.user_hidden {
        d.preview.hide();
        return;
    }
    let now = d.started.elapsed().as_millis() as i64;
    let period = FRAME_PERIOD_MS.load(Ordering::Acquire) as f32;
    let raw = (d.last_frame.elapsed().as_secs_f32() * 1000.0).clamp(0.0, 3.0 * period);
    d.last_frame = Instant::now();

    // 固定步长推进（§10.4）：把"这一帧过了多久"折算成整数个 STEP_MS 再喂弹簧，
    // 高刷屏上 vblank 间隔忽长忽短不会让弹簧一步大一步小地抖。
    d.accum_ms = (d.accum_ms + raw).min(4.0 * period);
    let mut steps = (d.accum_ms / STEP_MS).floor() as u32;
    if steps > MAX_STEPS {
        steps = MAX_STEPS;
        d.accum_ms = 0.0;
    } else {
        d.accum_ms -= steps as f32 * STEP_MS;
    }

    // 全屏 / 独占应用避让：每 ~0.5 s 查一次前台窗口，别每帧都问系统
    d.fs_tick += 1;
    if d.fs_tick % FULLSCREEN_CHECK_FRAMES == 0 {
        let fullscreen = apps::foreground_is_fullscreen(std::process::id());
        if fullscreen != d.fs_hidden {
            d.fs_hidden = fullscreen;
            if fullscreen {
                hide(d);
                log("前台全屏，Dock 暂时隐藏", d.verbose);
            } else {
                show_and_present(d);
                log("退出全屏，Dock 恢复", d.verbose);
            }
        }
    }
    if d.fs_hidden {
        d.preview.hide();
        return;
    }

    let (cx, cy) = apps::cursor_pos().unwrap_or((-1, -1));
    let work = work_rect_for(d.hwnd);

    if d.collapsed {
        let sliver = geom::px(
            f64::from(tokens::opacity::COLLAPSED_SLIVER_DIP),
            d.metrics.dpi,
        )
        .max(3);
        let hot = cy >= work.bottom() - sliver - d.metrics.hot_zone
            && cy <= work.bottom()
            && cx >= d.win_x
            && cx <= d.win_x + d.layout.panel.w + 2 * d.metrics.shadow;
        if hot {
            d.collapsed = false;
            d.autohide = AutoHide::new(false, now);
            repaint(d);
        }
        d.preview.hide();
        return;
    }

    let (win_w, win_h) = d.layout.window_size(&d.metrics);
    let inside = cx >= d.win_x && cx < d.win_x + win_w && cy >= d.win_y && cy < d.win_y + win_h;
    let lx = cx - d.win_x;
    let ly = cy - d.win_y;
    // 悬停目标不再在这里"自己算"：交给 `PointerInput`（`WM_MOUSEMOVE` + `TrackMouseEvent` 驱动，
    // 移出窗口一定收得到 `WM_MOUSELEAVE`）。这里每帧把当前布局喂进去——放大动画期间槽位
    // 每帧都在动，几何不刷新的话指针停在放大后的图标边缘会判定不到；
    // 然后 `poll()` 兜底一次：合成器/远程桌面下消息会漏，只认消息会「指针进去了画面不更新」。
    sync_input_geometry(d);
    let _ = d.input.poll();
    let target = match d.force_hover {
        Some(i) => Some(i),
        None => d.input.target(),
    };
    let over_panel = inside && d.layout.hit_panel(lx, ly);

    if d.verbose && !d.pointer_logged {
        d.pointer_logged = true;
        let (ww, wh) = d.layout.window_size(&d.metrics);
        log(
            &format!(
                "指针采样（首次）：cursor=({cx},{cy}) win=({},{}) size={ww}x{wh} 本地=({lx},{ly}) inside={inside} hit={target:?}",
                d.win_x, d.win_y
            ),
            true,
        );
    }

    let mut dirty = false;
    let prev_hover = d.hover_target;
    d.hover_target = target;
    if d.verbose && prev_hover != target {
        log(
            &format!(
                "指针 ({cx},{cy}) → 命中 {target:?}（窗口原点 {},{}）",
                d.win_x, d.win_y
            ),
            d.verbose,
        );
    }

    // 悬停预览：同一格 ≥300 ms 弹出，离开 / 换图标 150 ms 后收；源窗口关闭 / 最小化即收起。
    let targets: Vec<String> = d.items.iter().map(|it| it.target.clone()).collect();
    let now_instant = Instant::now();
    d.preview.update(
        target,
        &targets,
        &d.layout,
        d.win_x,
        d.win_y,
        &d.app,
        now_instant,
    );
    d.preview.tick(now_instant);

    // 弹簧推进（§6.1.2）：换目标只改 target，位置与速度延续，不重置、不重新起。
    // 跨格时先让当前格收到 0 再切到新格，避免一个格子瞬间接管另一个格子的位移。
    // 推进量按固定步长 STEP_MS 累加（见上），这里只跑 `steps` 次，每次都是同样的 dt。
    let reduced = d.reduced_motion;
    if reduced {
        // 系统关了动画：直落目标，不插值
        if let Some(t) = target {
            d.hover_index = Some(t);
            d.hover_spring.settle(1.0);
        } else {
            d.hover_index = None;
            d.hover_spring.settle(0.0);
        }
        dirty = true;
    } else {
        let step_s = STEP_MS / 1000.0;
        for _ in 0..steps {
            match target {
                Some(t) if d.hover_index == Some(t) => {
                    // 到位之后必须停止标脏：否则指针停在图标上会 240 Hz 重绘一整晚，
                    // 实测这样一个"静止的悬停"能吃掉近一个核（3 s 增量 2812 ms）。
                    if d.hover_spring.at_rest(1.0, 0.005) {
                        d.hover_spring.settle(1.0);
                        if !d.settled_logged {
                            d.settled_logged = true;
                            log(&format!("放大到位：第 {t} 格"), d.verbose);
                        }
                    } else {
                        d.hover_spring.step(step_s, 1.0);
                        dirty = true;
                    }
                }
                Some(t) => {
                    d.settled_logged = false;
                    if d.hover_index.is_some() {
                        // 先收回再切格
                        d.hover_spring.step(step_s, 0.0);
                        if d.hover_spring.at_rest(0.0, 0.02) {
                            d.hover_index = Some(t);
                            d.hover_spring.settle(0.0);
                        }
                    } else {
                        d.hover_index = Some(t);
                        d.hover_spring.settle(0.0);
                        if d.verbose {
                            log(&format!("开始放大第 {t} 格"), d.verbose);
                        }
                    }
                    dirty = true;
                }
                None => {
                    d.settled_logged = false;
                    if d.hover_index.is_some() {
                        d.hover_spring.step(step_s, 0.0);
                        if d.hover_spring.at_rest(0.0, 0.02) {
                            d.hover_spring.settle(0.0);
                            d.hover_index = None;
                        }
                        dirty = true;
                    }
                }
            }
        }
    }

    // 关闭放大时只保留悬停高亮，图标不随指针变形
    let eased = if d.cfg.magnify {
        d.hover_spring.x.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let hover = d.hover_index.map(|i| {
        // 指针在窗口内就把真实横坐标喂进弹性带：拉伸中心跟着光标走，
        // 而不是钉在那格的静止中心（用户要的"邻居跟着动"就靠这个）。
        if d.force_hover.is_some() || !inside {
            Hover::new(i, eased)
        } else {
            Hover::at(i, eased, f64::from(lx))
        }
    });
    let next = if d.magnify_legacy {
        Layout::compute_legacy(d.items.len(), &d.metrics, hover)
    } else {
        Layout::compute(d.items.len(), &d.metrics, hover)
    };
    if next != d.layout {
        d.layout = next;
        dirty = true;
    }

    if d.cfg.auto_hide {
        let hot_zone = cy >= work.bottom() - d.metrics.hot_zone
            && cy <= work.bottom()
            && cx >= d.win_x + d.metrics.shadow
            && cx <= d.win_x + d.metrics.shadow + d.layout.panel.w;
        let flipped = d
            .autohide
            .update(over_panel, hot_zone, now, geom::dip::AUTO_HIDE_DELAY_MS);
        if flipped && d.autohide.hidden() {
            d.collapsed = true;
            d.hover_index = None;
            d.hover_spring.settle(0.0);
            repaint(d);
            log("Dock 自动隐藏", d.verbose);
            return;
        }
    } else if d.autohide.hidden() {
        d.autohide = AutoHide::new(false, now);
    }

    // 玻璃底色不许是"启动那一瞬的快照"。两件事分开：
    //   ① 前台窗口换了 —— 事件，显式 `glass.mark(Foreground)`（玻璃底下的东西变了）
    //   ② 样本过期 / 区域或 DPI 变了 / 上次采失败 —— 由 `Backdrop::needs_capture` 判
    if !d.collapsed && d.backdrop.is_some() {
        let fg = unsafe { GetForegroundWindow() } as isize;
        let own = fg == d.hwnd;
        if !own && fg != d.last_fg {
            d.glass.mark(glassw::RefreshTrigger::Foreground);
        }
        let m = d.metrics;
        let rw = d.layout.panel.w + 2 * m.shadow;
        let rh = d.layout.panel.h + 2 * m.shadow + m.overflow;
        let rect = glassw::Rect::new(d.win_x, d.win_y, rw, rh);
        if !own && d.glass.needs_capture(glassw::monotonic_ms(), rect, m.dpi) {
            let reason = if fg != d.last_fg {
                "前台窗口切换"
            } else {
                "样本过期/区域变化"
            };
            recapture_backdrop(d, reason);
            dirty = true;
        }
    }

    if dirty {
        repaint(d);
    }
}

// ---------------------------------------------------------------------------
// 交互
// ---------------------------------------------------------------------------

fn click() {
    let target = {
        let Some(guard) = dock_lock() else { return };
        let Some(d) = guard.as_ref() else { return };
        if d.collapsed || d.user_hidden {
            return;
        }
        let (cx, cy) = apps::cursor_pos().unwrap_or((0, 0));
        let hit = d.layout.hit(cx - d.win_x, cy - d.win_y);
        match hit.and_then(|i| d.items.get(i)).map(|it| it.target.clone()) {
            Some(t) => t,
            None => return,
        }
    };
    match apps::shell_open(&target) {
        Ok(()) => {}
        Err(e) => log(&format!("启动 {target} 失败：{e:?}"), true),
    }
}

fn open_config_dir() {
    let dir = isle_core::paths::config_path()
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    if dir.is_empty() {
        return;
    }
    if let Err(e) = apps::shell_open(&dir) {
        log(&format!("打开配置目录失败：{e:?}"), true);
    }
}

fn show_menu() {
    let (hwnd, kernel, entries) = {
        let Some(guard) = dock_lock() else { return };
        match guard.as_ref() {
            Some(d) => (
                d.hwnd,
                d.kernel,
                d.items
                    .iter()
                    .map(|it| (it.label.clone(), it.target.clone()))
                    .collect::<Vec<_>>(),
            ),
            None => return,
        }
    };

    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    unsafe {
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_TOGGLE,
            wide("显示 / 隐藏 Dock").as_ptr(),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        for (i, (label, _)) in entries.iter().enumerate() {
            let text = wide(&format!("启动 {label}"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_ITEM_BASE + i, text.as_ptr());
        }
        if !entries.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        }
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_OPEN_CONFIG,
            wide("打开配置目录").as_ptr(),
        );
        let _ = AppendMenuW(menu, MF_STRING, MENU_RELOAD, wide("重新加载配置").as_ptr());
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, wide("退出 IsleDesk").as_ptr());
    }

    let mut pt = POINT { x: 0, y: 0 };
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd as HWND);
    }
    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd as HWND,
            std::ptr::null(),
        )
    } as usize;
    unsafe {
        let _ = PostMessageW(hwnd as HWND, WM_NULL, 0, 0);
        let _ = DestroyMenu(menu);
    }

    match cmd {
        MENU_TOGGLE => toggle(),
        MENU_OPEN_CONFIG => open_config_dir(),
        MENU_RELOAD => unsafe {
            let _ = PostMessageW(
                kernel as HWND,
                isle_win32::instance::WM_ISLEDESK_RELOAD,
                0,
                0,
            );
        },
        MENU_QUIT => unsafe {
            let _ = PostMessageW(kernel as HWND, isle_win32::instance::WM_ISLEDESK_QUIT, 0, 0);
        },
        c if c >= MENU_ITEM_BASE => {
            if let Some((_, target)) = entries.get(c - MENU_ITEM_BASE) {
                if let Err(e) = apps::shell_open(target) {
                    log(&format!("启动 {target} 失败：{e:?}"), true);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 窗口过程
// ---------------------------------------------------------------------------

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_DOCK_FRAME => {
            FRAME_IN_FLIGHT.store(false, Ordering::Release);
            if let Some(mut guard) = dock_lock() {
                if let Some(d) = guard.as_mut() {
                    advance(d);
                }
            }
            0
        }
        WM_APP_CONFIG_RELOAD => {
            reload_from_disk();
            0
        }
        WM_MOUSEMOVE => {
            // v0.0.3 这里是 `=> 0`——消息到了直接丢掉，悬停只能靠帧循环轮询，
            // 而帧循环在静止时会停摆，于是"真鼠标不动、FORCE_HOVER 能动"。
            if let Some(mut guard) = dock_lock() {
                if let Some(d) = guard.as_mut() {
                    if let Some(ev) = d.input.handle(hwnd as isize, msg, wparam, lparam) {
                        apply_input_event(d, ev);
                    }
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if let Some(mut guard) = dock_lock() {
                if let Some(d) = guard.as_mut() {
                    if let Some(ev) = d.input.handle(hwnd as isize, msg, wparam, lparam) {
                        apply_input_event(d, ev);
                    }
                }
            }
            0
        }
        WM_LBUTTONUP => {
            click();
            0
        }
        WM_RBUTTONUP => {
            show_menu();
            0
        }
        WM_NCHITTEST => {
            let sx = (lparam & 0xFFFF) as u16 as i16 as i32;
            let sy = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
            // 面板内必须答 `HTCLIENT`，否则悬停消息永远进不来；面板外答穿透。
            let (panel, origin, hidden) = dock_lock()
                .and_then(|guard| {
                    guard.as_ref().map(|d| {
                        let p = d.layout.panel;
                        (
                            Slot::new(p.x, p.y, p.w, p.h),
                            (d.win_x, d.win_y),
                            d.collapsed || d.user_hidden,
                        )
                    })
                })
                .unwrap_or((Slot::new(0, 0, 0, 0), (0, 0), true));
            if hidden {
                return HTTRANSPARENT as LRESULT;
            }
            isle_win32::input::hit_test(hwnd as isize, sx, sy, panel, origin) as LRESULT
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as u32;
            if let Some(mut guard) = dock_lock() {
                if let Some(d) = guard.as_mut() {
                    d.metrics = Metrics::for_dpi(dpi, d.cfg.material, d.cfg.scale);
                    d.layout = Layout::compute(d.items.len(), &d.metrics, None);
                    d.hover_index = None;
                    d.hover_spring.settle(0.0);
                    d.surface = None;
                    repaint(d);
                }
            }
            0
        }
        // 换分辨率 / 换显示器 / 改主屏：工作区与 DPI 都可能变，必须重新算度量并重新摆位，
        // 否则窗口还停在旧坐标上（第二个屏幕上会直接飘到屏幕外）。
        WM_DISPLAYCHANGE => {
            if let Some(mut guard) = dock_lock() {
                if let Some(d) = guard.as_mut() {
                    let dpi = apps::window_dpi(d.hwnd);
                    d.metrics = Metrics::for_dpi(dpi, d.cfg.material, d.cfg.scale);
                    d.layout = Layout::compute(d.items.len(), &d.metrics, None);
                    d.hover_index = None;
                    d.hover_target = None;
                    d.hover_spring.settle(0.0);
                    d.surface = None;
                    repaint(d);
                    let (w, h) = d.layout.window_size(&d.metrics);
                    log(
                        &format!(
                            "显示器变化：DPI {dpi}，Dock 重新摆到 {}x{} @ {},{}",
                            w, h, d.win_x, d.win_y
                        ),
                        true,
                    );
                }
            }
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------------------
// 单测：只覆盖可脱离窗口运行的纯逻辑（配色与像素合成）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas_of(w: i32, h: i32) -> Vec<u32> {
        vec![0u32; (w * h) as usize]
    }

    #[test]
    fn blend_composites_premultiplied_alpha() {
        let mut px = canvas_of(2, 2);
        let mut c = Canvas {
            px: &mut px,
            w: 2,
            h: 2,
        };
        c.blend(0, 0, rgba(255, 0, 0, 0.5));
        // 预乘：R=127, A=127
        let v = px[0];
        assert_eq!(v & 0xFF, 0, "蓝通道应为 0");
        assert!((120..=135).contains(&((v >> 16) & 0xFF)), "红通道约 127");
        assert!((120..=135).contains(&((v >> 24) & 0xFF)), "alpha 约 127");
    }

    #[test]
    fn blend_ignores_out_of_bounds() {
        let mut px = canvas_of(2, 2);
        let mut c = Canvas {
            px: &mut px,
            w: 2,
            h: 2,
        };
        c.blend(-1, 0, rgba(255, 255, 255, 1.0));
        c.blend(2, 0, rgba(255, 255, 255, 1.0));
        c.blend(0, 9, rgba(255, 255, 255, 1.0));
        assert!(px.iter().all(|v| *v == 0));
    }

    #[test]
    fn round_rect_fills_centre_and_clears_corner() {
        let mut px = canvas_of(40, 40);
        let mut c = Canvas {
            px: &mut px,
            w: 40,
            h: 40,
        };
        let r = Rect::new(4, 4, 32, 32);
        c.round_rect(r, 12, rgba(255, 255, 255, 1.0));
        let centre = px[(20 * 40 + 20) as usize];
        assert!(centre >> 24 > 200, "中心应不透明，实际 {centre:#x}");
        let corner = px[(4 * 40 + 4) as usize];
        assert!(corner >> 24 < 60, "圆角外应接近透明，实际 {corner:#x}");
    }

    #[test]
    fn stroke_draws_on_edge_only() {
        let mut px = canvas_of(40, 40);
        let mut c = Canvas {
            px: &mut px,
            w: 40,
            h: 40,
        };
        let r = Rect::new(4, 4, 32, 32);
        c.stroke_round_rect(r, 10, 1, rgba(255, 255, 255, 1.0));
        let edge = px[(4 * 40 + 20) as usize]; // 上边
        let centre = px[(20 * 40 + 20) as usize];
        assert!(edge >> 24 > 100, "描边应可见");
        assert_eq!(centre, 0, "内部不该被描边填充");
    }

    #[test]
    fn composite_overwrites_with_source_alpha() {
        let mut px = canvas_of(2, 1);
        let mut c = Canvas {
            px: &mut px,
            w: 2,
            h: 1,
        };
        // 预乘不透明绿
        let src = [0xFF00_FF00u32, 0];
        c.composite(&src, 1, 0, 0, 2);
        assert_eq!(px[0], 0xFF00_FF00);
        assert_eq!(px[1], 0, "源 alpha 为 0 的位置保持不变");
    }

    #[test]
    fn palette_differs_between_theme_and_material() {
        let dark_app = Appearance::resolve(kind_of(DockMaterial::LiquidGlass), 1.0);
        let light_app = Appearance::resolve(kind_of(DockMaterial::LiquidGlass), 0.0);
        let dark = palette(&dark_app);
        let light = palette(&light_app);
        assert!(
            (dark.fill_top.a - light.fill_top.a).abs() > 0.05,
            "昼夜面板不透明度必须有肉眼可见差"
        );
        let pixel = palette(&Appearance::resolve(kind_of(DockMaterial::Pixel), 1.0));
        assert!(pixel.sheen.is_none(), "像素材质不做柔和高光");
        assert!(dark.sheen.is_some(), "玻璃材质有顶部高光");
    }

    /// 同一份外观取两次必须一模一样：同帧所有表面共用一个 `Appearance` 的凭证。
    #[test]
    fn appearance_signature_is_stable_within_frame() {
        let a = Appearance::resolve(kind_of(DockMaterial::LiquidGlass), 0.62);
        let b = Appearance::resolve(kind_of(DockMaterial::LiquidGlass), 0.62);
        assert_eq!(a.signature(), b.signature());
        assert_ne!(
            a.signature(),
            Appearance::resolve(kind_of(DockMaterial::LiquidGlass), 0.63).signature(),
            "亮度变了签名必须变，否则一致性探针是假的"
        );
    }

    /// 主题是连续亮度的两个端点，不是两套配色。
    #[test]
    fn theme_maps_to_luminance_endpoints() {
        assert_eq!(luminance_of(Theme::Dark), 1.0);
        assert_eq!(luminance_of(Theme::Light), 0.0);
    }

    #[test]
    fn shadow_never_paints_inside_panel() {
        let mut px = canvas_of(40, 40);
        let mut c = Canvas {
            px: &mut px,
            w: 40,
            h: 40,
        };
        let r = Rect::new(10, 10, 20, 20);
        c.soft_shadow(r, 0, 6, rgba(0, 0, 0, 1.0));
        assert_eq!(px[(20 * 40 + 20) as usize], 0, "面板内部不铺阴影");
        assert!(
            px[(20 * 40 + 29) as usize] == 0,
            "面板内仍是空的（未填底色）"
        );
        assert!(px[(20 * 40 + 32) as usize] >> 24 > 0, "面板外沿应有阴影");
    }
}
