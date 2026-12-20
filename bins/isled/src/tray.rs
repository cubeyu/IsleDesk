//! 托盘图标 + 托盘菜单（从 `app.rs` 迁出，功能不退化）。
//!
//! 菜单分组：材质 / 大小 / 自动隐藏 / 位置 / 开机自启（单选或勾选，状态由当前
//! `config.toml` 推导），外加「设置… / 打开配置目录 / 退出」动作项。
//!
//! 重载协议（与 `settings.rs` 共用）：改完配置落盘后 [`notify_reload`] 向 Dock 窗口
//! 投递 [`WM_APP_CONFIG_RELOAD`]；Dock 侧重读配置并重绘由 dock 模块接线，本模块只
//! 负责写文件 + 发消息，找不到 Dock 窗口时静默返回。

use std::path::Path;

use isle_appearance::Theme;
use isle_core::config::{Config, IconSizeTier};
use isle_core::dock::{DockEdge, DockMaterial};
use isle_win32::autostart;
use isle_win32::instance;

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
    DestroyMenu, DestroyWindow, EnumWindows, GetClassNameW, GetCursorPos, LoadIconW, PostMessageW,
    RegisterClassW, SetForegroundWindow, TrackPopupMenu, UnregisterClassW, CW_USEDEFAULT, HICON,
    HMENU, ICONINFO, IDI_APPLICATION, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_NULL, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

use crate::app::KernelState;

// ---------------------------------------------------------------------------
// 重载协议（settings.rs 共用）
// ---------------------------------------------------------------------------

/// 自定义消息：Dock 收到后重读 `config.toml` 并重绘。
///
/// 号段取 `WM_APP + 0x41`（dock.rs 直连入口）；`WM_APP + 1` 已被 `WM_ISLEDESK_QUIT` 占用，
/// 不得复用。
pub const WM_APP_CONFIG_RELOAD: u32 = WM_APP + 0x41;

/// Dock 窗口类名（与 `dock.rs` 中的 `DOCK_CLASS` 保持一致，不从这里新造）。
const DOCK_CLASS: &str = "IsleDesk.Dock.Window";

/// 通知 Dock 重载配置：
/// 1. EnumWindows 按类名找到 Dock 窗口后投递直连消息（`WM_APP_CONFIG_RELOAD`）；
/// 2. 复用现成内核重载协议（`WM_ISLEDESK_RELOAD` → `on_reload` → `dock::apply`）。
///
/// 找不到 Dock 窗口（Dock 没起来）时静默返回，不报错。
pub fn notify_reload() {
    if let Some(hwnd) = find_dock_window() {
        let _ = unsafe { PostMessageW(hwnd, WM_APP_CONFIG_RELOAD, 0, 0) };
    }
    let _ = instance::request_reload();
}

/// EnumWindows 枚举顶层窗口，按类名比对找 Dock 窗口。
///
/// 本机 `FindWindowW` 对进程自建窗口类返回 0（仅 `Shell_TrayWnd` 可查），所以这里
/// 必须走 `EnumWindows` + `GetClassNameW`。
fn find_dock_window() -> Option<HWND> {
    let mut found: HWND = std::ptr::null_mut();
    let _ = unsafe { EnumWindows(Some(enum_dock_proc), &mut found as *mut HWND as LPARAM) };
    if found.is_null() {
        None
    } else {
        Some(found)
    }
}

unsafe extern "system" fn enum_dock_proc(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
    let mut buf = [0u16; 256];
    let len = GetClassNameW(hwnd, buf.as_mut_ptr(), 256);
    if len <= 0 {
        return 1;
    }
    let name = String::from_utf16_lossy(&buf[..len as usize]);
    if name == DOCK_CLASS {
        let found = &mut *(lparam as *mut HWND);
        *found = hwnd;
        return 0; // 命中即停止枚举
    }
    1
}

// ---------------------------------------------------------------------------
// 菜单命令 ID
// ---------------------------------------------------------------------------

const MENU_MATERIAL_ACRYLIC: usize = 2001;
const MENU_MATERIAL_LIQUID: usize = 2002;
const MENU_MATERIAL_NEUMORPH: usize = 2003;
const MENU_MATERIAL_PIXEL: usize = 2004;

const MENU_SIZE_SMALL: usize = 2011;
const MENU_SIZE_MEDIUM: usize = 2012;
const MENU_SIZE_LARGE: usize = 2013;

const MENU_EDGE_TOP: usize = 2021;
const MENU_EDGE_BOTTOM: usize = 2022;
const MENU_EDGE_LEFT: usize = 2023;
const MENU_EDGE_RIGHT: usize = 2024;

const MENU_AUTO_HIDE: usize = 2031;
const MENU_AUTOSTART: usize = 2032;

const MENU_OPEN_SETTINGS: usize = 2041;
const MENU_OPEN_CONFIG: usize = 2042;
const MENU_QUIT: usize = 2043;
const MENU_ISLAND_TOGGLE: usize = 2051;

/// 托盘回调消息（避开 `WM_APP+1/2` 的退出 / 重载内核信号）。
pub const WM_ISLEDESK_TRAY: u32 = WM_APP + 3;
/// 打开设置台（托盘菜单「设置…」与程序化入口共用）。
pub const WM_ISLEDESK_OPEN_SETTINGS: u32 = WM_APP + 4;

const TRAY_ID: u32 = 1;

// ---------------------------------------------------------------------------
// 纯函数：config → 勾选模型（可单测）
// ---------------------------------------------------------------------------

/// 托盘菜单勾选模型：由当前配置推导，不触碰 Win32。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuModel {
    pub material: DockMaterial,
    pub size_tier: IconSizeTier,
    pub auto_hide: bool,
    pub position: DockEdge,
    pub autostart: bool,
}

impl TrayMenuModel {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            material: cfg.dock.material,
            size_tier: cfg.dock.icon_size_tier(),
            auto_hide: cfg.dock.auto_hide,
            position: cfg.dock.position,
            autostart: cfg.advanced.autostart,
        }
    }

    pub fn material_checked(&self, m: DockMaterial) -> bool {
        self.material == m
    }

    pub fn size_checked(&self, t: IconSizeTier) -> bool {
        self.size_tier == t
    }

    pub fn edge_checked(&self, e: DockEdge) -> bool {
        self.position == e
    }
}

// ---------------------------------------------------------------------------
// 托盘生命周期
// ---------------------------------------------------------------------------

/// 创建托盘图标并 `NIM_ADD`。
///
/// 成功返回 `(图标句柄, 是否本进程创建)`；失败返回错误描述（调用方只写日志，继续跑）。
pub fn setup(hwnd: HWND) -> Result<(isize, bool), String> {
    // 保留对 Dock 可见性探针的引用（托盘状态 / 后续菜单复用），避免死代码告警。
    let _ = crate::dock::is_visible();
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
    Ok((hicon as isize, owned))
}

/// 退出清理：删托盘图标；销毁自绘图标（系统共享图标不能销毁）。
pub fn teardown(hwnd: HWND, active: bool, hicon: isize, icon_owned: bool) {
    if !active {
        return;
    }
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
    if icon_owned && hicon != 0 {
        let _ = unsafe { DestroyIcon(hicon as HICON) };
    }
}

/// 刷新托盘 tooltip（随当前调度主题）。
pub fn update_tooltip(hwnd: HWND, theme: Theme) {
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

// ---------------------------------------------------------------------------
// 菜单
// ---------------------------------------------------------------------------

/// 弹出右键菜单，按当前配置打勾，`TPM_RETURNCMD` 拿回选中项并派发。
pub fn show_menu(hwnd: HWND) {
    let Some(mut st) = crate::app::state_lock() else {
        return;
    };
    let model = TrayMenuModel::from_config(&st.config);

    let menu: HMENU = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    // 材质子菜单
    let material_menu: HMENU = unsafe { CreatePopupMenu() };
    append_material(material_menu, model);
    append_submenu(menu, material_menu, "材质");

    // 大小子菜单
    let size_menu: HMENU = unsafe { CreatePopupMenu() };
    append_size(size_menu, model);
    append_submenu(menu, size_menu, "大小");

    // 自动隐藏（勾选）
    append_check(menu, model.auto_hide, MENU_AUTO_HIDE, "自动隐藏");

    // 位置子菜单
    let edge_menu: HMENU = unsafe { CreatePopupMenu() };
    append_edge(edge_menu, model);
    append_submenu(menu, edge_menu, "位置");

    // 灵动岛显示/隐藏（勾选 = 当前可见）
    append_check(
        menu,
        crate::island::is_visible(),
        MENU_ISLAND_TOGGLE,
        "灵动岛",
    );

    // 开机自启（勾选）
    append_check(menu, model.autostart, MENU_AUTOSTART, "开机自启");

    append_separator(menu);
    append_item(menu, MF_STRING, MENU_OPEN_SETTINGS, "设置…");
    append_item(menu, MF_STRING, MENU_OPEN_CONFIG, "打开配置目录");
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

    dispatch_command(hwnd, cmd, &mut st);
}

fn append_material(menu: HMENU, model: TrayMenuModel) {
    let items = [
        (DockMaterial::Acrylic, MENU_MATERIAL_ACRYLIC, "亚克力"),
        (DockMaterial::LiquidGlass, MENU_MATERIAL_LIQUID, "液态玻璃"),
        (DockMaterial::Neumorph, MENU_MATERIAL_NEUMORPH, "轻拟物"),
        (DockMaterial::Pixel, MENU_MATERIAL_PIXEL, "像素方块"),
    ];
    for (m, id, label) in items {
        let flags = if model.material_checked(m) {
            MF_CHECKED
        } else {
            MF_STRING
        };
        append_item(menu, flags, id, label);
    }
}

fn append_size(menu: HMENU, model: TrayMenuModel) {
    for tier in IconSizeTier::ALL {
        let flags = if model.size_checked(tier) {
            MF_CHECKED
        } else {
            MF_STRING
        };
        let id = match tier {
            IconSizeTier::Small => MENU_SIZE_SMALL,
            IconSizeTier::Medium => MENU_SIZE_MEDIUM,
            IconSizeTier::Large => MENU_SIZE_LARGE,
        };
        append_item(menu, flags, id, tier.label());
    }
}

fn append_edge(menu: HMENU, model: TrayMenuModel) {
    let items = [
        (DockEdge::Top, MENU_EDGE_TOP, "上"),
        (DockEdge::Bottom, MENU_EDGE_BOTTOM, "下"),
        (DockEdge::Left, MENU_EDGE_LEFT, "左"),
        (DockEdge::Right, MENU_EDGE_RIGHT, "右"),
    ];
    for (edge, id, label) in items {
        let flags = if model.edge_checked(edge) {
            MF_CHECKED
        } else {
            MF_STRING
        };
        append_item(menu, flags, id, label);
    }
}

fn append_submenu(menu: HMENU, sub: HMENU, label: &str) {
    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let _ = unsafe { AppendMenuW(menu, MF_POPUP, sub as usize, wide.as_ptr()) };
}

fn append_check(menu: HMENU, checked: bool, id: usize, label: &str) {
    let flags = if checked { MF_CHECKED } else { MF_STRING };
    append_item(menu, flags, id, label);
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
// 命令派发
// ---------------------------------------------------------------------------

fn dispatch_command(hwnd: HWND, cmd: usize, st: &mut KernelState) {
    match cmd {
        MENU_MATERIAL_ACRYLIC => set_material(st, DockMaterial::Acrylic),
        MENU_MATERIAL_LIQUID => set_material(st, DockMaterial::LiquidGlass),
        MENU_MATERIAL_NEUMORPH => set_material(st, DockMaterial::Neumorph),
        MENU_MATERIAL_PIXEL => set_material(st, DockMaterial::Pixel),

        MENU_SIZE_SMALL => set_size(st, IconSizeTier::Small),
        MENU_SIZE_MEDIUM => set_size(st, IconSizeTier::Medium),
        MENU_SIZE_LARGE => set_size(st, IconSizeTier::Large),

        MENU_ISLAND_TOGGLE => crate::island::toggle(),

        MENU_EDGE_TOP => set_edge(st, DockEdge::Top),
        MENU_EDGE_BOTTOM => set_edge(st, DockEdge::Bottom),
        MENU_EDGE_LEFT => set_edge(st, DockEdge::Left),
        MENU_EDGE_RIGHT => set_edge(st, DockEdge::Right),

        MENU_AUTO_HIDE => {
            st.config.dock.auto_hide = !st.config.dock.auto_hide;
            persist_and_notify(st);
        }
        MENU_AUTOSTART => {
            st.config.advanced.autostart = !st.config.advanced.autostart;
            sync_autostart(st);
            persist_and_notify(st);
        }

        MENU_OPEN_SETTINGS => {
            crate::settings::open_settings(hwnd);
        }
        MENU_OPEN_CONFIG => open_config(&st.config_path),
        MENU_QUIT => {
            let _ = unsafe { PostMessageW(hwnd, instance::WM_ISLEDESK_QUIT, 0, 0) };
        }
        _ => {}
    }
}

fn set_material(st: &mut KernelState, m: DockMaterial) {
    st.config.dock.material = m;
    persist_and_notify(st);
}

fn set_size(st: &mut KernelState, tier: IconSizeTier) {
    st.config.dock.icon_size_dip = tier.dip();
    persist_and_notify(st);
}

fn set_edge(st: &mut KernelState, edge: DockEdge) {
    st.config.dock.position = edge;
    persist_and_notify(st);
}

/// 落盘当前配置 → 同步开机自启 → 通知 Dock 重载。任一步失败只写日志，不 panic。
fn persist_and_notify(st: &mut KernelState) {
    if let Err(e) = persist(st) {
        crate::app::log_event("warn", &format!("托盘写配置失败：{e}"));
        return;
    }
    sync_autostart(st);
    // 同进程内立即让现有 Dock 表面按新配置重绘；重载消息再通知 Dock 自身的重载路径。
    crate::dock::apply(&st.config, st.scheduler.applied());
    notify_reload();
}

/// 把 `st.config` 写到 `config_path`。
///
/// 走 `config::store`，不再直接 `fs::write` 覆盖：托盘每改一次设置就覆盖一次，
/// 而这个进程自己正用 `ReadDirectoryChangesW` 守着同一个目录 —— 直接覆盖既可能
/// 留下半截文件（下次启动整份配置回默认值），又会无谓地把四个表面重画一遍。
fn persist(st: &mut KernelState) -> Result<(), String> {
    isle_core::config::store(&st.config_path, &st.config)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 按当前配置同步开机自启注册表（路径含空格时由 `autostart::command_line` 加引号）。
fn sync_autostart(st: &mut KernelState) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            crate::app::log_event("warn", &format!("获取当前 exe 路径失败：{e}"));
            return;
        }
    };
    if let Err(e) = autostart::set_enabled(st.config.advanced.autostart, &exe) {
        crate::app::log_event("warn", &format!("自启设置失败：{e}"));
    }
}

/// 打开配置文件（默认编辑器；失败只写日志）。
pub fn open_config(config_path: &Path) {
    let wide: Vec<u16> = config_path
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
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    // HINSTANCE 转整数；<= 32 视为失败。
    if result as isize <= 32 {
        crate::app::log_event("warn", &format!("打开配置失败：{}", config_path.display()));
    }
}

// ---------------------------------------------------------------------------
// 自检探针
// ---------------------------------------------------------------------------

/// 独立试跑一遍"建类 → 建窗 → NIM_ADD → NIM_DELETE → 销毁窗口"，全程不 panic。
pub fn tray_probe() -> isle_selftest::Check {
    use isle_win32::instance;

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

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::config::Config;

    fn cfg_with(mut apply: impl FnMut(&mut Config)) -> Config {
        let mut cfg = Config::default();
        apply(&mut cfg);
        cfg
    }

    #[test]
    fn model_reflects_material_choice() {
        let cfg = cfg_with(|c| c.dock.material = DockMaterial::Pixel);
        let model = TrayMenuModel::from_config(&cfg);
        assert!(model.material_checked(DockMaterial::Pixel));
        assert!(!model.material_checked(DockMaterial::Acrylic));
        assert!(!model.material_checked(DockMaterial::LiquidGlass));
    }

    #[test]
    fn model_reflects_size_tier() {
        let cfg = cfg_with(|c| c.dock.icon_size_dip = IconSizeTier::Large.dip());
        let model = TrayMenuModel::from_config(&cfg);
        assert!(model.size_checked(IconSizeTier::Large));
        assert!(!model.size_checked(IconSizeTier::Small));
    }

    #[test]
    fn model_reflects_auto_hide_flag() {
        let off = TrayMenuModel::from_config(&Config::default());
        assert!(!off.auto_hide);
        let cfg = cfg_with(|c| c.dock.auto_hide = true);
        let on = TrayMenuModel::from_config(&cfg);
        assert!(on.auto_hide);
    }

    #[test]
    fn model_reflects_position_edge() {
        let cfg = cfg_with(|c| c.dock.position = DockEdge::Left);
        let model = TrayMenuModel::from_config(&cfg);
        assert!(model.edge_checked(DockEdge::Left));
        assert!(!model.edge_checked(DockEdge::Bottom));
    }

    #[test]
    fn model_reflects_autostart_flag() {
        let cfg = cfg_with(|c| c.advanced.autostart = false);
        let model = TrayMenuModel::from_config(&cfg);
        assert!(!model.autostart);
        let on = TrayMenuModel::from_config(&Config::default());
        assert!(on.autostart);
    }

    #[test]
    fn autostart_command_line_quotes_spaces() {
        // 纯拼接：路径含空格必须整体加引号（与 isle-win32::autostart 共用规则）。
        let exe = std::path::Path::new(r"C:\Program Files\IsleDesk\isled.exe");
        let cmd = autostart::command_line(exe);
        assert_eq!(cmd, "\"C:\\Program Files\\IsleDesk\\isled.exe\"");
        assert!(cmd.starts_with('"') && cmd.ends_with('"'));

        let plain = autostart::command_line(std::path::Path::new(r"C:\isled.exe"));
        assert_eq!(plain, "\"C:\\isled.exe\"");
    }
}
