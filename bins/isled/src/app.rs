//! 桌面行为：窗口、托盘、菜单、消息泵、调度接线。
//!
//! 由 `main.rs` 通过 [`dispatch`] 调用。所有 Win32 细节留在本模块，
//! 底层能力从 `isle-win32` 取，配置与算法从 `isle-core` / `isle-appearance` 取。
//!
//! 防御式约定：任何 Win32 返回 `0`/`FALSE` 的调用都走错误分支并写日志，
//! 运行路径上不使用 `unwrap()`/`expect()`，无托盘 / 无 explorer / 热键被占用 /
//! 配置损坏四种情况都降级继续跑，不崩。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::Args;

use isle_appearance::{Decision, Theme, ThemeScheduler};
use isle_core::config::LoadedConfig;
use isle_core::{Config, HotkeySpec};

// ---------------------------------------------------------------------------
// Win32 类型与常量（本模块仅在 cfg(windows) 下被 main.rs 引入）
// ---------------------------------------------------------------------------
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, RGBQUAD,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW,
    PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer, TrackPopupMenu,
    TranslateMessage, UnregisterClassW, CW_USEDEFAULT, HICON, HMENU, ICONINFO, IDI_APPLICATION,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};

use isle_win32::autostart;
use isle_win32::clock;
use isle_win32::hotkey;
use isle_win32::instance;
use isle_win32::registry;
use isle_win32::wallpaper;

/// 托盘回调消息（避开 `WM_APP+1/2` 的退出 / 重载信号）。
const WM_ISLEDESK_TRAY: u32 = WM_APP + 3;
/// 全局热键 ID（主题切换）。
const HOTKEY_ID: i32 = 1;
/// 全局热键 ID（显示 / 隐藏 Dock）。
const HOTKEY_DOCK_ID: i32 = 2;
/// 调度定时器 ID。
const TIMER_ID: usize = 1;
/// 托盘图标 ID。
const TRAY_ID: u32 = 1;
/// 调度采样周期（毫秒）。
const TICK_MS: u32 = 10_000;

// 托盘菜单项 ID。
const MENU_LIGHT: usize = 1001;
const MENU_DARK: usize = 1002;
const MENU_AUTO: usize = 1003;
const MENU_PAUSE: usize = 1004;
const MENU_OPEN_CONFIG: usize = 1005;
const MENU_RELOAD: usize = 1006;
const MENU_QUIT: usize = 1007;
const MENU_DOCK: usize = 1008;

/// 内核运行态，挂在主消息线程上。
struct KernelState {
    config: Config,
    scheduler: ThemeScheduler,
    hwnd: isize,
    tray_active: bool,
    hicon: isize,
    /// 图标是否为本进程创建（`IDI_APPLICATION` 为系统共享图标，不能销毁）。
    icon_owned: bool,
    hotkey_registered: bool,
    dock_hotkey_registered: bool,
    verbose: bool,
    config_path: PathBuf,
}

static STATE: OnceLock<Mutex<KernelState>> = OnceLock::new();

fn state_lock() -> Option<MutexGuard<'static, KernelState>> {
    STATE.get()?.lock().ok()
}

// ---------------------------------------------------------------------------
// 命令行分发
// ---------------------------------------------------------------------------

/// 命令行分发。返回进程退出码。
pub fn dispatch(args: &Args, config_path: &Path) -> Result<i32, Box<dyn std::error::Error>> {
    // 先声明 DPI 感知，再创建任何窗口：否则 125%/150% 下整个 Dock 会被系统拉伸。
    isle_win32::apps::enable_dpi_awareness();
    if args.selftest {
        let opts = isle_selftest::Options {
            no_tray: args.no_tray,
            verbose: args.verbose,
        };
        let mut report = isle_selftest::run(config_path, &opts);
        if !args.no_tray {
            report.checks.push(tray_probe());
        }
        report.print(args.verbose);
        return Ok(if report.passed() {
            crate::exit_code::OK
        } else {
            crate::exit_code::SELFTEST_FAILED
        });
    }

    if args.diagnose {
        print!("{}", isle_selftest::diagnose(config_path));
        return Ok(crate::exit_code::OK);
    }

    if args.quit {
        return match isle_win32::instance::request_quit() {
            Ok(()) => {
                println!("已请求运行中的 IsleDesk 退出。");
                Ok(crate::exit_code::OK)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(crate::exit_code::RUNTIME)
            }
        };
    }

    if args.reload {
        return match isle_win32::instance::request_reload() {
            Ok(()) => {
                println!("已请求运行中的 IsleDesk 重新加载配置。");
                Ok(crate::exit_code::OK)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(crate::exit_code::RUNTIME)
            }
        };
    }

    run_kernel(config_path, args.no_tray, args.verbose)
}

// ---------------------------------------------------------------------------
// 日志
// ---------------------------------------------------------------------------

/// 写一行日志到 `%APPDATA%\IsleDesk\isled.log`；任何 IO 失败都静默。
/// `verbose` 为真时同时打印到 stdout。
fn log(level: &str, msg: &str, verbose: bool) {
    use std::io::Write;

    let path = isle_core::paths::log_path();
    if let Some(parent) = path.parent() {
        let _ = isle_core::paths::ensure_dir(parent);
    }

    let now = clock::now_unix();
    let offset = clock::local_offset_minutes();
    let base = isle_core::preview::format_local(now, offset); // YYYY-MM-DD HH:MM
    let secs = (now + i64::from(offset) * 60).rem_euclid(60);
    let line = format!("{base}:{secs:02} [{level}] {msg}\n");

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
    if verbose {
        print!("{line}");
    }
}

// ---------------------------------------------------------------------------
// 内核入口
// ---------------------------------------------------------------------------

/// 给 `dock` 模块用的日志入口：**必须写进 `isled.log`**，不能只进 stderr。
/// 面向最终用户的产品里，stderr 是黑洞——用户看不到 `[dock] ...`，出问题只能靠猜。
pub(crate) fn log_event(level: &str, msg: &str) {
    log(level, msg, false);
}

/// 托盘常驻模式：建单实例锁 → 加载配置 → 隐藏窗口 → 托盘 / 热键 / 自启 / 定时器 → 消息泵。
fn run_kernel(
    config_path: &Path,
    no_tray: bool,
    verbose: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    // 1. 单实例
    let _guard = match instance::acquire() {
        Ok(guard) => guard,
        Err(instance::AlreadyRunning) => {
            println!("已有实例在运行，用 --quit 让它退出");
            return Ok(crate::exit_code::ALREADY_RUNNING);
        }
    };

    // 2. 加载配置（fatal / issues 都不阻断启动，默认值继续跑）
    let loaded = isle_core::config::load(config_path);
    let initial = loaded.config.theme.start.resolve(registry::system_theme());
    report_config(&loaded, verbose);

    // 首次运行：把内置默认值落盘。
    if loaded.source.is_none() {
        match loaded.config.to_toml() {
            Ok(text) => {
                if let Some(parent) = config_path.parent() {
                    let _ = isle_core::paths::ensure_dir(parent);
                }
                if let Err(e) = std::fs::write(config_path, text) {
                    log("warn", &format!("写入默认配置失败：{e}"), verbose);
                }
            }
            Err(e) => log("warn", &format!("序列化默认配置失败：{e}"), verbose),
        }
    }

    let mut scheduler = ThemeScheduler::new(
        initial,
        loaded.config.schedule.threshold,
        loaded.config.schedule.debounce_ms,
    );
    scheduler.set_paused(loaded.config.schedule.paused);

    // 3. 注册窗口类并创建隐藏顶层窗口（不 ShowWindow，以便接收托盘 / 热键 / 设置变更消息）。
    let hwnd = match create_kernel_window() {
        Some(hwnd) => hwnd,
        None => {
            log("error", "创建内核窗口失败，无法进入消息泵", verbose);
            return Ok(crate::exit_code::RUNTIME);
        }
    };

    let state = KernelState {
        config: loaded.config.clone(),
        scheduler,
        hwnd: hwnd as isize,
        tray_active: false,
        hicon: 0,
        icon_owned: false,
        hotkey_registered: false,
        dock_hotkey_registered: false,
        verbose,
        config_path: config_path.to_path_buf(),
    };
    STATE
        .set(Mutex::new(state))
        .map_err(|_| "内核状态初始化失败")?;

    // 4. 托盘（建不出来只写日志，继续跑）。
    if no_tray {
        log("info", "按 --no-tray 跳过托盘图标", verbose);
    } else if let Err(e) = setup_tray(hwnd) {
        log("warn", &format!("tray unavailable: {e}"), verbose);
    }

    // 5. 全局热键（被占用只写日志，继续跑）。
    register_hotkeys(hwnd, &loaded.config);

    // 5.5 Dock 表面（建不出来只写日志，内核继续跑）。
    if loaded.config.dock.enabled {
        match crate::dock::create(&loaded.config, hwnd as isize, initial, verbose) {
            Ok(()) => log("info", "Dock 已启动", verbose),
            Err(e) => log("warn", &format!("Dock 创建失败：{e}"), verbose),
        }
    } else {
        log("info", "配置里 dock.enabled = false，不创建 Dock", verbose);
    }

    // 6. 开机自启。
    sync_autostart(&loaded.config, verbose);

    // 7. 调度定时器。
    let timer = unsafe { SetTimer(hwnd, TIMER_ID, TICK_MS, None) };
    if timer == 0 {
        log("warn", "调度定时器创建失败（SetTimer 返回 0）", verbose);
    }

    // 启动时把当前调度主题落到注册表，保证注册表与调度状态一致。
    if let Some(st) = state_lock() {
        apply_theme_safe(&st.config, st.scheduler.applied(), st.verbose);
    }

    // 8. 消息泵。
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break; // 0 = WM_QUIT；-1 = 出错，按退出处理
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    teardown(hwnd);
    Ok(crate::exit_code::OK)
}

/// 汇总配置问题到日志（不阻断）；有问题时另打一行摘要到 stderr。
fn report_config(loaded: &LoadedConfig, verbose: bool) {
    for issue in &loaded.issues {
        log("warn", &issue.to_string(), verbose);
    }
    if let Some(fatal) = &loaded.fatal {
        log("error", fatal, verbose);
    }
    if loaded.fatal.is_some() || !loaded.issues.is_empty() {
        eprintln!(
            "配置存在 {} 个问题（{} 致命），已按修正后默认值继续运行，详见日志。",
            loaded.issues.len(),
            loaded.fatal.is_some()
        );
    }
}

// ---------------------------------------------------------------------------
// 窗口与消息泵
// ---------------------------------------------------------------------------

/// 注册内核窗口类并创建隐藏窗口；失败返回 `None`。
fn create_kernel_window() -> Option<HWND> {
    let class_w: Vec<u16> = instance::WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let title_w: Vec<u16> = instance::WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(kernel_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };

    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        log(
            "error",
            &format!("RegisterClassW 失败（Win32 错误 {}）", last_error()),
            false,
        );
        return None;
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            title_w.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            0,
            32,
            32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        log(
            "error",
            &format!("CreateWindowExW 失败（Win32 错误 {}）", last_error()),
            false,
        );
        return None;
    }
    Some(hwnd)
}

/// 内核窗口过程。
unsafe extern "system" fn kernel_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DESTROY | instance::WM_ISLEDESK_QUIT => {
            PostQuitMessage(0);
            0
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_DOCK_ID {
                crate::dock::toggle();
            } else {
                on_hotkey();
            }
            0
        }
        WM_TIMER => {
            on_tick();
            0
        }
        instance::WM_ISLEDESK_RELOAD => {
            on_reload(hwnd);
            0
        }
        WM_RBUTTONUP => {
            show_menu(hwnd);
            0
        }
        WM_LBUTTONDBLCLK => {
            open_config();
            0
        }
        WM_ISLEDESK_TRAY => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_RBUTTONUP => show_menu(hwnd),
                WM_LBUTTONDBLCLK => open_config(),
                _ => {}
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 退出清理：销毁 Dock → 注销热键 → 删托盘 → 销毁窗口。
///
/// 每一步都 `eprintln!` 打点：`--quit` 是异步的（另一条消息诱发），真出问题时
/// 只能靠这串日志判断卡在哪一步。`tools/qa/dock-smoke.ps1` 会逐条校验这些行。
fn teardown(hwnd: HWND) {
    log("info", "[quit] 0/5 开始退出清理", false);
    crate::dock::destroy();
    if let Some(mut st) = state_lock() {
        if st.hotkey_registered {
            hotkey::unregister(st.hwnd, HOTKEY_ID);
            st.hotkey_registered = false;
            log("info", "[quit] 5/5 外观热键已注销", false);
        }
        if st.dock_hotkey_registered {
            hotkey::unregister(st.hwnd, HOTKEY_DOCK_ID);
            st.dock_hotkey_registered = false;
            log("info", "[quit] 5/5 Dock 热键已注销", false);
        }
        if st.tray_active {
            let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = hwnd;
            data.uID = TRAY_ID;
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
            st.tray_active = false;
            if st.icon_owned && st.hicon != 0 {
                let _ = unsafe { DestroyIcon(st.hicon as HICON) };
                st.hicon = 0;
            }
            log("info", "[quit] 5/5 托盘图标已删除", false);
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    log("info", "[quit] 内核窗口已销毁，退出", false);
}

// ---------------------------------------------------------------------------
// 托盘图标
// ---------------------------------------------------------------------------

/// 创建托盘图标并 `NIM_ADD`。失败返回错误描述。
fn setup_tray(hwnd: HWND) -> Result<(), String> {
    let (hicon, owned) = match create_icon() {
        Some(icon) => icon,
        None => {
            let icon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
            if icon.is_null() {
                return Err("LoadIconW(IDI_APPLICATION) 返回空".to_string());
            }
            (icon, false)
        }
    };

    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_ISLEDESK_TRAY;
    data.hIcon = hicon;
    let tip = format!("IsleDesk v{}", crate::version());
    copy_wide(&tip, &mut data.szTip);

    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    if ok == 0 {
        if owned && !hicon.is_null() {
            let _ = unsafe { DestroyIcon(hicon) };
        }
        return Err("Shell_NotifyIconW(NIM_ADD) 返回 FALSE".to_string());
    }

    if let Some(mut st) = state_lock() {
        st.tray_active = true;
        st.hicon = hicon as isize;
        st.icon_owned = owned;
    }
    Ok(())
}

/// 运行时生成 32×32 32bpp 自绘 DIB 图标：绿色圆角"岛"。
/// 返回 `(图标句柄, 是否本进程创建)`；失败返回 `None`。
fn create_icon() -> Option<(HICON, bool)> {
    const SIDE: i32 = 32;
    const RADIUS: i32 = 7;

    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: SIDE,
        biHeight: -SIDE, // 负值 = 自上而下 DIB，与填充顺序一致
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    let bmi = BITMAPINFO {
        bmiHeader: header,
        bmiColors: [RGBQUAD::default(); 1],
    };

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let color_bmp: HBITMAP = unsafe {
        CreateDIBSection(
            std::ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    if color_bmp.is_null() || bits.is_null() {
        return None;
    }

    // 填充 BGRA：岛外透明，岛内绿色渐变。
    let pixels =
        unsafe { std::slice::from_raw_parts_mut(bits as *mut u32, (SIDE * SIDE) as usize) };
    for y in 0..SIDE {
        for x in 0..SIDE {
            let idx = (y * SIDE + x) as usize;
            if rounded_inside(x, y, SIDE, RADIUS) {
                let (r, g, b) = green_at(x, y, SIDE);
                pixels[idx] = (b as u32) | ((g as u32) << 8) | ((r as u32) << 16) | (0xFF << 24);
            } else {
                pixels[idx] = 0;
            }
        }
    }

    // 单色掩码（32bpp DIB 自带 alpha，掩码全 0 = 不强制透明；用零初始化缓冲避免垃圾位）。
    let mask_bytes = vec![0u8; ((SIDE * SIDE + 7) / 8) as usize];
    let mask_bmp: HBITMAP = unsafe {
        CreateBitmap(
            SIDE,
            SIDE,
            1,
            1,
            mask_bytes.as_ptr() as *const core::ffi::c_void,
        )
    };
    if mask_bmp.is_null() {
        let _ = unsafe { DeleteObject(color_bmp) };
        return None;
    }

    let info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = unsafe { CreateIconIndirect(&info) };

    // 图标创建后源位图即可释放（系统已拷贝）。
    let _ = unsafe { DeleteObject(mask_bmp) };
    let _ = unsafe { DeleteObject(color_bmp) };

    if hicon.is_null() {
        return None;
    }
    Some((hicon, true))
}

/// 圆角矩形判定（SDF 圆角化）。
fn rounded_inside(x: i32, y: i32, side: i32, radius: i32) -> bool {
    let half = side / 2;
    let ax = (x - half).abs();
    let ay = (y - half).abs();
    let dx = (ax - (half - radius)).max(0);
    let dy = (ay - (half - radius)).max(0);
    dx * dx + dy * dy <= radius * radius
}

/// 绿色基调 `#3FB950`，顶部略提亮。
fn green_at(x: i32, y: i32, side: i32) -> (u8, u8, u8) {
    let t = y as f64 / side as f64;
    let lift = ((1.0 - t) * 18.0).round() as i32;
    let r = (63 + lift).clamp(0, 255) as u8;
    let g = (185 + lift).clamp(0, 255) as u8;
    let b = (80 + lift / 2).clamp(0, 255) as u8;
    let _ = x;
    (r, g, b)
}

/// 刷新托盘 tooltip。
fn update_tooltip(hwnd: HWND, theme: Theme) {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    data.uFlags = NIF_TIP;
    let label = if theme == Theme::Light {
        "浅色"
    } else {
        "深色"
    };
    let tip = format!("IsleDesk · {label}");
    copy_wide(&tip, &mut data.szTip);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

// ---------------------------------------------------------------------------
// 托盘菜单
// ---------------------------------------------------------------------------

/// 弹出右键菜单，按当前调度状态打勾，`TPM_RETURNCMD` 拿回选中项。
fn show_menu(hwnd: HWND) {
    let menu: HMENU = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    let (manual, paused) = match state_lock() {
        Some(st) => (st.scheduler.manual(), st.scheduler.paused()),
        None => (None, false),
    };

    let checked = |on: bool| -> windows_sys::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS {
        if on {
            MF_CHECKED
        } else {
            MF_STRING
        }
    };

    append_item(
        menu,
        checked(manual == Some(Theme::Light)),
        MENU_LIGHT,
        "浅色",
    );
    append_item(
        menu,
        checked(manual == Some(Theme::Dark)),
        MENU_DARK,
        "深色",
    );
    append_item(menu, checked(manual.is_none()), MENU_AUTO, "跟随日程");
    append_item(menu, checked(paused), MENU_PAUSE, "暂停调度");
    append_separator(menu);
    append_item(
        menu,
        checked(crate::dock::is_visible()),
        MENU_DOCK,
        "显示 Dock",
    );
    append_item(menu, MF_STRING, MENU_OPEN_CONFIG, "打开配置");
    append_item(menu, MF_STRING, MENU_RELOAD, "重新加载配置");
    append_separator(menu);
    append_item(menu, MF_STRING, MENU_QUIT, "退出");

    let mut pt: POINT = unsafe { std::mem::zeroed() };
    let _ = unsafe { GetCursorPos(&mut pt) };
    let _ = unsafe { SetForegroundWindow(hwnd) };

    let cmd = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        )
    } as usize;
    let _ = unsafe { PostMessageW(hwnd, WM_NULL, 0, 0) };
    let _ = unsafe { DestroyMenu(menu) };

    match cmd {
        MENU_LIGHT => set_manual(Some(Theme::Light)),
        MENU_DARK => set_manual(Some(Theme::Dark)),
        MENU_AUTO => set_manual(None),
        MENU_PAUSE => toggle_pause(),
        MENU_DOCK => crate::dock::toggle(),
        MENU_OPEN_CONFIG => open_config(),
        MENU_RELOAD => on_reload(hwnd),
        MENU_QUIT => {
            let _ = unsafe { PostMessageW(hwnd, instance::WM_ISLEDESK_QUIT, 0, 0) };
        }
        _ => {}
    }
}

fn append_item(
    menu: HMENU,
    flags: windows_sys::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: usize,
    text: &str,
) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let _ = unsafe { AppendMenuW(menu, flags, id, wide.as_ptr()) };
}

fn append_separator(menu: HMENU) {
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) };
}

// ---------------------------------------------------------------------------
// 调度 / 手动 / 热键 / 自启 / 重载
// ---------------------------------------------------------------------------

/// 定时器 tick：采样亮度 → 喂调度器 → 需要切换时落注册表 + 壁纸。
fn on_tick() {
    let Some(mut st) = state_lock() else { return };
    let now = clock::now_unix();
    let offset = clock::local_offset_minutes();

    let snap = match isle_core::preview::luminance_at(&st.config, now, offset) {
        Some(snap) => snap,
        None => {
            log("warn", "亮度不可计算（缺经纬度），本次跳过", st.verbose);
            return;
        }
    };

    let decision: Decision = st.scheduler.on_sample(snap.luminance, now * 1000);
    if let Some(theme) = decision.switch_to {
        apply_theme_safe(&st.config, theme, st.verbose);
        apply_wallpaper(&st.config, theme, st.verbose);
        update_tooltip(st.hwnd as HWND, theme);
        drop(st);
        crate::dock::set_theme(theme);
    }
}

/// 热键：手动翻转一次主题并落地。
fn on_hotkey() {
    let Some(mut st) = state_lock() else { return };
    let now_ms = clock::now_unix() * 1000;
    let theme = st.scheduler.toggle_manual(now_ms);
    apply_theme_safe(&st.config, theme, st.verbose);
    apply_wallpaper(&st.config, theme, st.verbose);
    update_tooltip(st.hwnd as HWND, theme);
    log("info", &format!("热键切换到 {theme}"), st.verbose);
    drop(st);
    crate::dock::set_theme(theme);
}

/// 菜单：钉死 / 解除手动覆盖。
fn set_manual(theme: Option<Theme>) {
    let Some(mut st) = state_lock() else { return };
    st.scheduler.set_manual(theme);
    match theme {
        Some(target) => {
            apply_theme_safe(&st.config, target, st.verbose);
            apply_wallpaper(&st.config, target, st.verbose);
            update_tooltip(st.hwnd as HWND, target);
            drop(st);
            crate::dock::set_theme(target);
        }
        None => {
            // 回到跟随日程：立即补一次采样，避免等到下一个 tick。
            drop(st);
            on_tick();
        }
    }
}

/// 菜单：暂停 / 恢复自动调度。
fn toggle_pause() {
    let Some(mut st) = state_lock() else { return };
    let next = !st.scheduler.paused();
    st.scheduler.set_paused(next);
    log(
        "info",
        &format!("调度{}", if next { "已暂停" } else { "已恢复" }),
        st.verbose,
    );
}

/// 应用主题（失败只写日志）。
fn apply_theme_safe(cfg: &Config, theme: Theme, verbose: bool) {
    if let Err(e) = registry::apply_theme(theme, cfg.theme.apply_system) {
        log("warn", &format!("应用主题 {theme} 失败：{e}"), verbose);
    }
}

/// 按主题切壁纸（未启用 / 路径为空则跳过；失败只写日志）。
fn apply_wallpaper(cfg: &Config, theme: Theme, verbose: bool) {
    if !cfg.wallpaper.enabled {
        return;
    }
    let raw = match theme {
        Theme::Light => &cfg.wallpaper.light_path,
        Theme::Dark => &cfg.wallpaper.dark_path,
    };
    if raw.trim().is_empty() {
        return;
    }
    if let Err(e) = wallpaper::set_wallpaper(Path::new(raw)) {
        log("warn", &format!("设置壁纸失败：{e}"), verbose);
    }
}

/// 注册全局热键：主题切换 + Dock 显示/隐藏（解析失败 / 被占用都只写日志）。
fn register_hotkeys(hwnd: HWND, cfg: &Config) {
    let verbose = state_lock().map(|st| st.verbose).unwrap_or(false);

    match HotkeySpec::parse(&cfg.hotkeys.toggle_appearance) {
        Ok(spec) => match hotkey::register(hwnd as isize, HOTKEY_ID, &spec) {
            Ok(()) => {
                if let Some(mut st) = state_lock() {
                    st.hotkey_registered = true;
                }
            }
            Err(e) => log(
                "warn",
                &format!("热键 {spec} 注册失败（被占用）：{e}"),
                verbose,
            ),
        },
        Err(e) => log("warn", &format!("热键解析失败：{e}"), verbose),
    }

    if cfg.dock.enabled {
        match HotkeySpec::parse(&cfg.dock.toggle_hotkey) {
            Ok(spec) => match hotkey::register(hwnd as isize, HOTKEY_DOCK_ID, &spec) {
                Ok(()) => {
                    if let Some(mut st) = state_lock() {
                        st.dock_hotkey_registered = true;
                    }
                }
                Err(e) => log(
                    "warn",
                    &format!("Dock 热键 {spec} 注册失败（被占用）：{e}"),
                    verbose,
                ),
            },
            Err(e) => log("warn", &format!("Dock 热键解析失败：{e}"), verbose),
        }
    }
}

/// 注销两条全局热键。
fn unregister_hotkeys(st: &mut KernelState) {
    if st.hotkey_registered {
        hotkey::unregister(st.hwnd, HOTKEY_ID);
        st.hotkey_registered = false;
    }
    if st.dock_hotkey_registered {
        hotkey::unregister(st.hwnd, HOTKEY_DOCK_ID);
        st.dock_hotkey_registered = false;
    }
}

/// 按配置同步开机自启。
fn sync_autostart(cfg: &Config, verbose: bool) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            log("warn", &format!("获取当前 exe 路径失败：{e}"), verbose);
            return;
        }
    };
    if let Err(e) = autostart::set_enabled(cfg.advanced.autostart, &exe) {
        log("warn", &format!("自启设置失败：{e}"), verbose);
    }
}

/// 重载配置：重读 → 刷新阈值 / 去抖 / 暂停 → 重注册热键 → 同步自启 → 补一次采样。
fn on_reload(hwnd: HWND) {
    let config_path = match state_lock() {
        Some(st) => st.config_path.clone(),
        None => return,
    };
    let loaded = isle_core::config::load(&config_path);
    report_config(&loaded, true);

    {
        let Some(mut st) = state_lock() else { return };
        st.config = loaded.config.clone();
        st.scheduler.set_threshold(loaded.config.schedule.threshold);
        st.scheduler
            .set_debounce_ms(loaded.config.schedule.debounce_ms);
        st.scheduler.set_paused(loaded.config.schedule.paused);
        unregister_hotkeys(&mut st);
        let theme = st.scheduler.applied();
        drop(st);
        crate::dock::apply(&loaded.config, theme);
    }

    register_hotkeys(hwnd, &loaded.config);
    sync_autostart(&loaded.config, true);
    on_tick();
    log("info", "配置已重新加载", true);
}

/// 打开配置文件（默认编辑器；失败只写日志）。
fn open_config() {
    let path = match state_lock() {
        Some(st) => st.config_path.clone(),
        None => return,
    };
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // HINSTANCE 转整数；<= 32 视为失败。
    if result as isize <= 32 {
        log("warn", &format!("打开配置失败：{}", path.display()), true);
    }
}

// ---------------------------------------------------------------------------
// 自检探针
// ---------------------------------------------------------------------------

/// 独立试跑一遍"建类 → 建窗 → NIM_ADD → NIM_DELETE → 销毁窗口"，全程不 panic。
pub fn tray_probe() -> isle_selftest::Check {
    let class_w: Vec<u16> = instance::WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };

    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(probe_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };

    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        return isle_selftest::Check::fail(
            "托盘窗口可创建",
            format!("RegisterClassW 失败（Win32 错误 {}）", last_error()),
        );
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            class_w.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            0,
            32,
            32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        let _ = unsafe { UnregisterClassW(class_w.as_ptr(), hinstance) };
        return isle_selftest::Check::fail(
            "托盘窗口可创建",
            format!("CreateWindowExW 失败（Win32 错误 {}）", last_error()),
        );
    }

    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    data.uFlags = NIF_ICON | NIF_MESSAGE;
    data.uCallbackMessage = WM_ISLEDESK_TRAY;
    data.hIcon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };

    let add = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    if add == 0 {
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = unsafe { UnregisterClassW(class_w.as_ptr(), hinstance) };
        return isle_selftest::Check::fail(
            "托盘窗口可创建",
            format!(
                "Shell_NotifyIconW(NIM_ADD) 返回 FALSE（Win32 错误 {}）",
                last_error()
            ),
        );
    }

    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    let _ = unsafe { DestroyWindow(hwnd) };
    let _ = unsafe { UnregisterClassW(class_w.as_ptr(), hinstance) };

    isle_selftest::Check::pass(
        "托盘窗口可创建",
        "建类 → 建窗 → NIM_ADD → NIM_DELETE → 销毁 全部成功",
    )
}

/// 探针用的窗口过程：直接转发默认过程。
unsafe extern "system" fn probe_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 取最近一次 Win32 错误码（拿不到时为 0）。
fn last_error() -> u32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(0)
        .unsigned_abs()
}

/// 把 UTF-8 字符串拷进定长 UTF-16 缓冲（末尾补 0）。
fn copy_wide(src: &str, dst: &mut [u16]) {
    for slot in dst.iter_mut() {
        *slot = 0;
    }
    let chars = src.encode_utf16();
    for (i, ch) in chars.take(dst.len().saturating_sub(1)).enumerate() {
        dst[i] = ch;
    }
}
