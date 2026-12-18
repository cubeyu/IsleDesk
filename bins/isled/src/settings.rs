//! 原生 Win32 设置台（`CreateWindowExW` + 标准控件 `BUTTON` / `COMBOBOX` / `STATIC`）。
//!
//! **禁止 WebView / 禁止任何 web 技术**：本模块不链接浏览器内核、不加载 HTML/JS。
//! 只改五项：材质、图标大小、自动隐藏、贴边方向、开机自启；「保存并应用」落盘
//! 并通知 Dock 重载，「恢复默认」一键还原内置默认并立即生效。

use isle_core::config::{Config, IconSizeTier};
use isle_core::dock::{DockEdge, DockMaterial};
use isle_win32::autostart;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, GetClassNameW, GetDlgItem,
    GetWindowLongPtrW, LoadIconW, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, BM_GETCHECK, BM_SETCHECK, BS_CHECKBOX, BS_PUSHBUTTON,
    CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CW_USEDEFAULT,
    IDI_APPLICATION, SW_RESTORE, SW_SHOW, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VSCROLL,
};

use crate::tray::notify_reload;

/// 窗口类名（本模块独占，不与 Dock / 内核窗口冲突）。
const SETTINGS_CLASS: &str = "IsleDesk.Settings.Window";

const IDC_MATERIAL: i32 = 3001;
const IDC_SIZE: i32 = 3002;
const IDC_AUTOHIDE: i32 = 3003;
const IDC_EDGE: i32 = 3004;
const IDC_AUTOSTART: i32 = 3005;
const IDC_SAVE: i32 = 3006;
const IDC_RESET: i32 = 3007;

const BST_CHECKED: isize = 1;
const BST_UNCHECKED: isize = 0;
const GWLP_USERDATA: i32 = -21;

// ---------------------------------------------------------------------------
// 选项表（纯函数，可单测）
// ---------------------------------------------------------------------------

const MATERIALS: [DockMaterial; 4] = [
    DockMaterial::Acrylic,
    DockMaterial::LiquidGlass,
    DockMaterial::Neumorph,
    DockMaterial::Pixel,
];
const MATERIAL_LABELS: [&str; 4] = ["亚克力", "液态玻璃", "轻拟物", "像素方块"];

const TIERS: [IconSizeTier; 3] = [
    IconSizeTier::Small,
    IconSizeTier::Medium,
    IconSizeTier::Large,
];

const EDGES: [DockEdge; 4] = [
    DockEdge::Top,
    DockEdge::Bottom,
    DockEdge::Left,
    DockEdge::Right,
];
const EDGE_LABELS: [&str; 4] = ["上", "下", "左", "右"];

fn material_index(m: DockMaterial) -> usize {
    MATERIALS.iter().position(|&x| x == m).unwrap_or(1)
}
fn tier_index(t: IconSizeTier) -> usize {
    TIERS.iter().position(|&x| x == t).unwrap_or(1)
}
fn edge_index(e: DockEdge) -> usize {
    EDGES.iter().position(|&x| x == e).unwrap_or(1)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 打开设置台。已打开时前置到前台，不重复建窗。
pub fn open_settings(parent: HWND) {
    if let Some(existing) = find_settings_window() {
        let _ = unsafe { ShowWindow(existing, SW_RESTORE) };
        let _ = unsafe { SetForegroundWindow(existing) };
        return;
    }

    register_class();
    let class = wide(SETTINGS_CLASS);
    let title = wide("IsleDesk 设置");
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_TABSTOP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            380,
            300,
            parent,
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null_mut()),
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        crate::app::log_event("error", "创建设置台窗口失败");
        return;
    }
    let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
}

fn register_class() {
    let class = wide(SETTINGS_CLASS);
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(settings_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) },
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    let _ = unsafe { RegisterClassW(&wc) };
}

// ---------------------------------------------------------------------------
// 窗口过程
// ---------------------------------------------------------------------------

unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cfg = isle_core::config::load(&isle_core::paths::config_path()).config;
            let boxed = Box::into_raw(Box::new(cfg));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, boxed as isize);
            build_controls(hwnd);
            populate(hwnd);
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if code == CBN_SELCHANGE {
                return 0;
            }
            match id {
                IDC_SAVE => on_save(hwnd),
                IDC_RESET => on_reset(hwnd),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Config;
            if !ptr.is_null() {
                let _ = Box::from_raw(ptr);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn build_controls(hwnd: HWND) {
    let host = Host::new(hwnd);

    make_label(host, Place::new(20, 24, 90, 24), "材质：");
    make_combo(host, Place::combo(120, 20, 220), IDC_MATERIAL);

    make_label(host, Place::new(20, 60, 90, 24), "图标大小：");
    make_combo(host, Place::combo(120, 56, 220), IDC_SIZE);

    make_checkbox(host, Place::new(120, 96, 220, 24), IDC_AUTOHIDE, "自动隐藏");

    make_label(host, Place::new(20, 120, 90, 24), "贴边方向：");
    make_combo(host, Place::combo(120, 116, 220), IDC_EDGE);

    make_checkbox(
        host,
        Place::new(120, 152, 220, 24),
        IDC_AUTOSTART,
        "开机自启",
    );

    make_button(host, Place::new(120, 210, 110, 28), IDC_SAVE, "保存并应用");
    make_button(host, Place::new(240, 210, 110, 28), IDC_RESET, "恢复默认");
}

fn populate(hwnd: HWND) {
    let cfg = current_cfg(hwnd);

    for (i, label) in MATERIAL_LABELS.iter().enumerate() {
        unsafe {
            SendMessageW(
                dlg(hwnd, IDC_MATERIAL),
                CB_ADDSTRING,
                i as WPARAM,
                wide(label).as_ptr() as LPARAM,
            );
        }
    }
    combo_set_sel(
        dlg(hwnd, IDC_MATERIAL),
        material_index(cfg.dock.material) as i32,
    );

    for tier in TIERS {
        unsafe {
            SendMessageW(
                dlg(hwnd, IDC_SIZE),
                CB_ADDSTRING,
                0,
                wide(tier.label()).as_ptr() as LPARAM,
            );
        }
    }
    combo_set_sel(
        dlg(hwnd, IDC_SIZE),
        tier_index(cfg.dock.icon_size_tier()) as i32,
    );

    for label in EDGE_LABELS {
        unsafe {
            SendMessageW(
                dlg(hwnd, IDC_EDGE),
                CB_ADDSTRING,
                0,
                wide(label).as_ptr() as LPARAM,
            );
        }
    }
    combo_set_sel(dlg(hwnd, IDC_EDGE), edge_index(cfg.dock.position) as i32);

    set_check(hwnd, IDC_AUTOHIDE, cfg.dock.auto_hide);
    set_check(hwnd, IDC_AUTOSTART, cfg.advanced.autostart);
}

// ---------------------------------------------------------------------------
// 保存 / 恢复默认
// ---------------------------------------------------------------------------

fn on_save(hwnd: HWND) {
    let mut cfg = current_cfg(hwnd);

    let mat_sel = combo_sel(dlg(hwnd, IDC_MATERIAL));
    if mat_sel >= 0 {
        cfg.dock.material = MATERIALS[mat_sel as usize];
    }
    let size_sel = combo_sel(dlg(hwnd, IDC_SIZE));
    if size_sel >= 0 {
        cfg.dock.icon_size_dip = TIERS[size_sel as usize].dip();
    }
    let edge_sel = combo_sel(dlg(hwnd, IDC_EDGE));
    if edge_sel >= 0 {
        cfg.dock.position = EDGES[edge_sel as usize];
    }
    cfg.dock.auto_hide = is_checked(hwnd, IDC_AUTOHIDE);
    cfg.advanced.autostart = is_checked(hwnd, IDC_AUTOSTART);

    commit(&cfg);
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn on_reset(hwnd: HWND) {
    commit(&Config::default());
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// 落盘 → 同步自启 → 同进程 Dock 立即重绘 → 通知 Dock 重载。
fn commit(cfg: &Config) {
    if let Err(e) = persist(cfg) {
        crate::app::log_event("warn", &format!("设置台写配置失败：{e}"));
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            crate::app::log_event("warn", &format!("获取当前 exe 路径失败：{e}"));
            return;
        }
    };
    if let Err(e) = autostart::set_enabled(cfg.advanced.autostart, &exe) {
        crate::app::log_event("warn", &format!("自启设置失败：{e}"));
    }
    crate::dock::apply(cfg, crate::app::current_theme());
    notify_reload();
}

fn persist(cfg: &Config) -> Result<(), String> {
    let path = isle_core::paths::config_path();
    let text = cfg.to_toml().map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        let _ = isle_core::paths::ensure_dir(parent);
    }
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// 控件工具
// ---------------------------------------------------------------------------

/// EnumWindows 按类名找已打开的设置台窗口（本机 `FindWindowW` 对自建类返 0）。
fn find_settings_window() -> Option<HWND> {
    let mut found: HWND = std::ptr::null_mut();
    let _ = unsafe { EnumWindows(Some(enum_settings_proc), &mut found as *mut HWND as LPARAM) };
    if found.is_null() {
        None
    } else {
        Some(found)
    }
}

unsafe extern "system" fn enum_settings_proc(
    hwnd: HWND,
    lparam: LPARAM,
) -> windows_sys::core::BOOL {
    let mut buf = [0u16; 256];
    let len = GetClassNameW(hwnd, buf.as_mut_ptr(), 256);
    if len <= 0 {
        return 1;
    }
    let name = String::from_utf16_lossy(&buf[..len as usize]);
    if name == SETTINGS_CLASS {
        let found = &mut *(lparam as *mut HWND);
        *found = hwnd;
        return 0;
    }
    1
}

fn current_cfg(hwnd: HWND) -> Config {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Config;
    if ptr.is_null() {
        Config::default()
    } else {
        unsafe { &*ptr }.clone()
    }
}

/// 取子控件句柄（封装 unsafe 边界）。
fn dlg(parent: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(parent, id) }
}

fn combo_sel(h: HWND) -> i32 {
    unsafe { SendMessageW(h, CB_GETCURSEL, 0, 0) as i32 }
}

fn combo_set_sel(h: HWND, idx: i32) {
    let _ = unsafe { SendMessageW(h, CB_SETCURSEL, idx as WPARAM, 0) };
}

fn set_check(parent: HWND, id: i32, checked: bool) {
    let h = dlg(parent, id);
    let flag = if checked { BST_CHECKED } else { BST_UNCHECKED };
    let _ = unsafe { SendMessageW(h, BM_SETCHECK, flag as WPARAM, 0) };
}

fn is_checked(parent: HWND, id: i32) -> bool {
    let h = dlg(parent, id);
    unsafe { SendMessageW(h, BM_GETCHECK, 0, 0) as isize == BST_CHECKED }
}

fn apply_font(hwnd: HWND, font: isize) {
    let _ = unsafe { SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1) };
}

/// 一次控件创建的公共部分：宿主窗口 / 模块句柄 / 默认 GUI 字体。
///
/// 这三样每个控件都一样，而 `CreateWindowExW` 本身要 11 个位置参数 —— 打包之后
/// 每个 `make_*` 只剩「这个控件自己的差异」（类名 / 风格 / 文本 / id / 高度）。
#[derive(Clone, Copy)]
struct Host {
    parent: HWND,
    hinst: isize,
    font: isize,
}

impl Host {
    /// 宿主 + 模块句柄 + 默认 GUI 字体（`build_controls` 只在这里取一次）。
    fn new(parent: HWND) -> Self {
        let font = unsafe { GetStockObject(DEFAULT_GUI_FONT) } as isize;
        let hinst = unsafe { GetModuleHandleW(std::ptr::null_mut()) } as isize;
        Self {
            parent,
            hinst,
            font,
        }
    }
}

/// 下拉框的固定高度：`CBS_DROPDOWNLIST` 的窗口高度就是下拉列表撑开的高度，
/// 与「行高」无关，所以不跟调用方给的值（由 [`Place::combo`] 定死）。
const COMBO_H: i32 = 240;

/// 控件落点与尺寸（客户区像素）。
#[derive(Clone, Copy)]
struct Place {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Place {
    const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// 下拉框的落点：高度固定 [`COMBO_H`]（调用方只管 x / y / 宽度）。
    const fn combo(x: i32, y: i32, w: i32) -> Self {
        Self {
            x,
            y,
            w,
            h: COMBO_H,
        }
    }
}

fn make_label(host: Host, place: Place, text: &str) {
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            STATIC.as_ptr(),
            wide(text).as_ptr(),
            WS_TABSTOP,
            place.x,
            place.y,
            place.w,
            place.h,
            host.parent,
            std::ptr::null_mut(),
            host.hinst as *mut core::ffi::c_void,
            std::ptr::null(),
        )
    };
    apply_font(hwnd, host.font);
}

fn make_combo(host: Host, place: Place, id: i32) {
    let style: WINDOW_STYLE = CBS_DROPDOWNLIST as u32 | WS_TABSTOP | WS_VSCROLL;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            COMBOBOX.as_ptr(),
            std::ptr::null(),
            style,
            place.x,
            place.y,
            place.w,
            place.h,
            host.parent,
            id as isize as *mut core::ffi::c_void,
            host.hinst as *mut core::ffi::c_void,
            std::ptr::null(),
        )
    };
    apply_font(hwnd, host.font);
}

fn make_checkbox(host: Host, place: Place, id: i32, text: &str) {
    let style: WINDOW_STYLE = BS_CHECKBOX as u32 | WS_TABSTOP;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            BUTTON.as_ptr(),
            wide(text).as_ptr(),
            style,
            place.x,
            place.y,
            place.w,
            place.h,
            host.parent,
            id as isize as *mut core::ffi::c_void,
            host.hinst as *mut core::ffi::c_void,
            std::ptr::null(),
        )
    };
    apply_font(hwnd, host.font);
}

fn make_button(host: Host, place: Place, id: i32, text: &str) {
    let style: WINDOW_STYLE = BS_PUSHBUTTON as u32 | WS_TABSTOP;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            BUTTON.as_ptr(),
            wide(text).as_ptr(),
            style,
            place.x,
            place.y,
            place.w,
            place.h,
            host.parent,
            id as isize as *mut core::ffi::c_void,
            host.hinst as *mut core::ffi::c_void,
            std::ptr::null(),
        )
    };
    apply_font(hwnd, host.font);
}

/// 标准控件类名（UTF-16 静态串，末尾补 0）。
const STATIC: &[u16] = &[0x53, 0x74, 0x61, 0x74, 0x69, 0x63, 0x00]; // "Static"
const BUTTON: &[u16] = &[0x42, 0x75, 0x74, 0x74, 0x6F, 0x6E, 0x00]; // "Button"
const COMBOBOX: &[u16] = &[0x43, 0x6F, 0x6D, 0x62, 0x6F, 0x42, 0x6F, 0x78, 0x00];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_index_roundtrip() {
        for m in MATERIALS {
            assert_eq!(MATERIALS[material_index(m)], m);
        }
    }

    #[test]
    fn tier_and_edge_index_roundtrip() {
        for t in TIERS {
            assert_eq!(TIERS[tier_index(t)], t);
        }
        for e in EDGES {
            assert_eq!(EDGES[edge_index(e)], e);
        }
    }

    #[test]
    fn tiers_map_to_token_dips() {
        for t in TIERS {
            assert!(t.dip() >= 36 && t.dip() <= 96);
        }
    }

    #[test]
    fn 下拉框落点的高度由控件类定死() {
        // CBS_DROPDOWNLIST 的窗口高度就是下拉列表撑开的高度；调用方只给 x / y / 宽。
        let p = Place::combo(120, 20, 220);
        assert_eq!((p.x, p.y, p.w, p.h), (120, 20, 220, COMBO_H));
        assert_eq!(p.h, 240, "换掉这个数会让三个下拉列表的下拉区域变高或变矮");
    }

    #[test]
    fn 普通控件的落点照调用方给() {
        let p = Place::new(120, 96, 220, 24);
        assert_eq!((p.x, p.y, p.w, p.h), (120, 96, 220, 24));
        assert_ne!(p.h, COMBO_H, "普通控件不许被下拉框的固定高度污染");
    }
}
