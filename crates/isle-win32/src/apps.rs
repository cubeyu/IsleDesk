//! 桌面集成薄封装：图标提取、Shell 启动、工作区与指针位置、窗口 DPI。
//!
//! 句柄统一以 `isize` 暴露，上层不需要 import `windows-sys`。

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplaySettingsW,
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, DEVMODEW, DIB_RGB_COLORS, ENUM_CURRENT_SETTINGS, LOGPIXELSX, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, PrivateExtractIconsW, SystemParametersInfoW,
    GWL_STYLE, HICON, SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SW_SHOWNORMAL, WS_MAXIMIZE,
};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

/// 图标提取的首选边长（先拿 256px 再缩放，避免放大糊）。
const ICON_SOURCE_PX: i32 = 256;

/// `extract_icon_at` 请求的边长下限。
const ICON_MIN_PX: i32 = 16;
/// `extract_icon_at` 请求的边长上限（超出按 256 取）。
const ICON_MAX_PX: i32 = 256;

/// 声明进程按 Per-Monitor V2 感知 DPI。
///
/// 不声明的话，在 125% / 150% 缩放下系统会把整张分层窗口位图拉伸，
/// Dock 的图标和描边都会发虚；声明后我们按真实 DPI 自己画。
/// 必须在创建任何窗口之前调用（失败只影响清晰度，不影响功能）。
pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// 抓一块屏幕区域（物理像素），返回预乘 BGRA 像素。
///
/// 用途：Dock 的"真玻璃"。`UpdateLayeredWindow` 提交的位图与 DWM 的 blur 是两套东西，
/// 分层窗口拿不到系统亚克力，所以只能自己把**身后那块桌面**采下来、自己模糊，
/// 再叠一层半透明渐变（ADR-009 §6.8.7 的思路，用 GDI 实现，不引入 WinRT）。
///
/// 调用时机很关键：必须在 Dock 窗口不可见时抓，否则抓到的是 Dock 自己。
pub fn capture_screen(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u32>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        if mem.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen);
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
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
        let bmp = CreateDIBSection(
            mem,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if bmp.is_null() || bits.is_null() {
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            return None;
        }
        let old = SelectObject(mem, bmp);
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
        SelectObject(mem, old);

        let mut out = None;
        if ok != 0 {
            let src = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
            // GDI 写出来的 alpha 是垃圾值，这里统一置为不透明（我们只取颜色）
            let px: Vec<u32> = src
                .iter()
                .map(|p| (p & 0x00FF_FFFF) | 0xFF00_0000)
                .collect();
            out = Some(px);
        }
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        out
    }
}

/// 从可执行文件 / DLL 提取图标；失败返回 `None`。
///
/// 旧入口：固定取 256px，缩放交给上层。别的调用点还在用，保留不删。
pub fn extract_icon(path: &str) -> Option<RawHandle> {
    let w = wide(path);
    let mut icon: HICON = std::ptr::null_mut();
    let count = unsafe {
        PrivateExtractIconsW(
            w.as_ptr(),
            0,
            ICON_SOURCE_PX,
            ICON_SOURCE_PX,
            &mut icon,
            std::ptr::null_mut(),
            1,
            0,
        )
    };
    if count > 0 && !icon.is_null() {
        return Some(icon as isize);
    }
    extract_fallback(&w)
}

/// 按目标边长提取图标（供图标缓存流水线按目标像素取图）。
///
/// 请求尺寸先夹到 16..=256；`PrivateExtractIconsW` 失败时依次回退
/// `ExtractIconExW` / `SHGetFileInfoW`。返回的句柄由调用方负责 [`destroy_icon`]。
pub fn extract_icon_at(path: &str, px: i32) -> Option<RawHandle> {
    let px = px.clamp(ICON_MIN_PX, ICON_MAX_PX);
    let w = wide(path);
    let mut icon: HICON = std::ptr::null_mut();
    let count = unsafe {
        PrivateExtractIconsW(w.as_ptr(), 0, px, px, &mut icon, std::ptr::null_mut(), 1, 0)
    };
    if count > 0 && !icon.is_null() {
        return Some(icon as isize);
    }
    extract_fallback(&w)
}

/// `PrivateExtractIconsW` 失败后的两条回退路径（常规大图标 / Shell 类型图标）。
fn extract_fallback(w: &[u16]) -> Option<RawHandle> {
    // 回退 1：常规大图标
    let mut large: HICON = std::ptr::null_mut();
    let count = unsafe { ExtractIconExW(w.as_ptr(), 0, &mut large, std::ptr::null_mut(), 1) };
    if count > 0 && !large.is_null() {
        return Some(large as isize);
    }

    // 回退 2：让 shell 按文件类型给图标
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SHGetFileInfoW(
            w.as_ptr(),
            0,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if ok != 0 && !info.hIcon.is_null() {
        return Some(info.hIcon as isize);
    }
    None
}

/// 销毁本进程创建的图标。
pub fn destroy_icon(icon: RawHandle) {
    if icon != 0 {
        unsafe {
            let _ = DestroyIcon(icon as HICON);
        }
    }
}

/// 用 Shell 打开目标（可执行文件路径、文档或 `ms-settings:` 这类 URI）。
pub fn shell_open(target: &str) -> Result<(), WinError> {
    let op = wide("open");
    let file = wide(target);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值 <= 32 表示失败
    if result as isize <= 32 {
        Err(WinError::last("ShellExecuteW"))
    } else {
        Ok(())
    }
}

/// 主屏工作区（扣除任务栏）：`(x, y, 宽, 高)`。
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut RECT as *mut c_void, 0)
    };
    if ok == 0 {
        return None;
    }
    Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
}

/// 系统是否允许动画（`SPI_GETCLIENTAREAANIMATION`）。关闭时表面应直落目标，不做过渡。
pub fn animations_enabled() -> bool {
    let mut on: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut on as *mut i32 as *mut c_void,
            0,
        )
    };
    ok != 0 && on != 0
}

/// 当前显示模式（调用线程所在主屏）的刷新率，单位 Hz；取不到或返回 0/1 时按 60。
///
/// 帧驱动用它算每帧该有多长（开发文档 §10：帧节拍跟所在屏走，不写死 16 ms）。
pub fn refresh_hz() -> u32 {
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    if ok == 0 {
        return 60;
    }
    match dm.dmDisplayFrequency {
        // 1 = 硬件默认（"default"），并不代表 1 Hz
        0 | 1 => 60,
        hz => hz,
    }
}

/// 当前指针位置（屏幕坐标）。
pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt: POINT = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok == 0 {
        None
    } else {
        Some((pt.x, pt.y))
    }
}

/// 窗口所在显示器的 DPI；取不到时按 96。
pub fn window_dpi(hwnd: RawHandle) -> u32 {
    // 没有窗口时（`--diagnose` 在 Dock 建窗之前就要报几何）退回系统 DPI。
    // 传 0 给 GetDpiForWindow 会得到 96，正是"诊断说 96、实际是 144"的假数据来源。
    if hwnd == 0 {
        // windows-sys 0.101 没有导出 GetDpiForSystem，改用屏幕 DC 的 LOGPIXELSX
        // （进程已是 per-monitor v2，单屏机器上这就是该屏 DPI）。
        let sys = unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                0
            } else {
                let v = GetDeviceCaps(dc, LOGPIXELSX as i32);
                ReleaseDC(std::ptr::null_mut(), dc);
                v
            }
        };
        return if sys <= 0 { 96 } else { sys as u32 };
    }
    let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
    if dpi == 0 {
        96
    } else {
        dpi
    }
}

/// 一块屏的几何信息（全部为物理像素，调用方已声明 per-monitor v2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenInfo {
    /// 显示器矩形 `(x, y, w, h)`
    pub monitor: (i32, i32, i32, i32),
    /// 工作区矩形（系统扣掉任务栏后给应用用的区域）
    pub work: (i32, i32, i32, i32),
    /// 任务栏矩形（找得到时）。自动隐藏的任务栏也会返回它"藏起来"的位置。
    pub taskbar: Option<(i32, i32, i32, i32)>,
    /// 该屏 DPI（96 = 100%）
    pub dpi: u32,
}

/// 任务栏预留高度（DIP）：任务栏自动隐藏时工作区＝整个屏幕，Dock 若贴底就会
/// 正好压在被唤出的任务栏上（用户看到的就是"任务栏挡住 Dock"）。
pub const TASKBAR_RESERVE_DIP: f64 = 48.0;

impl ScreenInfo {
    /// 给 Dock 用的可用底边：自动隐藏的任务栏也要给它留位置。
    ///
    /// 规则：`工作区底边` 与 `显示器底边 - 任务栏预留` 取更靠上的那个。
    /// - 任务栏常显：工作区底边本来就是任务栏顶边 → 取它；
    /// - 任务栏自动隐藏：工作区＝整屏，但任务栏一唤出就会盖住底部 → 预留 48 DIP。
    pub fn bottom_limit(&self) -> i32 {
        let mon_bottom = self.monitor.1 + self.monitor.3;
        let reserve = if self.taskbar.is_some() {
            crate::apps::px_dip(TASKBAR_RESERVE_DIP, self.dpi)
        } else {
            0
        };
        let work_bottom = self.work.1 + self.work.3;
        work_bottom.min(mon_bottom - reserve)
    }
}

/// DIP → 物理像素（四舍五入），给上层算预留高度用。
pub fn px_dip(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

/// 取窗口所在屏的 monitor / work / taskbar / dpi。
pub fn screen_info(hwnd: RawHandle) -> ScreenInfo {
    let h = hwnd as HWND;
    unsafe {
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (mon, work) = if !monitor.is_null() && GetMonitorInfoW(monitor, &mut mi) != 0 {
            (
                (
                    mi.rcMonitor.left,
                    mi.rcMonitor.top,
                    mi.rcMonitor.right - mi.rcMonitor.left,
                    mi.rcMonitor.bottom - mi.rcMonitor.top,
                ),
                (
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right - mi.rcWork.left,
                    mi.rcWork.bottom - mi.rcWork.top,
                ),
            )
        } else {
            ((0, 0, 0, 0), (0, 0, 0, 0))
        };
        ScreenInfo {
            monitor: mon,
            work,
            taskbar: taskbar_rect(),
            dpi: window_dpi(hwnd).max(96),
        }
    }
}

/// 主任务栏矩形（`Shell_TrayWnd`）；找不到返回 `None`（无 shell 的精简环境）。
pub fn taskbar_rect() -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let cls = wide("Shell_TrayWnd");
        let hwnd = FindWindowW(cls.as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return None;
        }
        Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
    }
}

/// 前台窗口是否全屏（覆盖所在显示器 ≥ 98%），用于 Dock 避让。
///
/// 只做几何判断，不碰 `SHQueryUserNotificationState`：那套状态还包含"演示模式""忙"
/// 等语义，会把不该隐藏的场景也算进来。跳过本进程自己的窗口（否则托盘弹窗会把自己藏了），
/// 最小化的窗口按"不是全屏"处理。
pub fn foreground_is_fullscreen(self_pid: u32) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == self_pid {
            return false;
        }
        if IsIconic(fg) != 0 {
            return false;
        }
        // **最大化的普通窗口不算全屏**：任务栏自动隐藏时工作区＝整屏，
        // 一个最大化窗口也能覆盖 98%+ 面积——不排掉它，Dock 会被一直藏起来，
        // 表现就是"刚才还在、切个窗口就没了"。全屏应用通常没有 WS_MAXIMIZE。
        if (GetWindowLongW(fg, GWL_STYLE) as u32 & WS_MAXIMIZE) != 0 {
            return false;
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut wr) == 0 {
            return false;
        }
        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        let (mw, mh) = ((m.right - m.left) as f64, (m.bottom - m.top) as f64);
        if mw <= 0.0 || mh <= 0.0 {
            return false;
        }
        let ix = (wr.right.min(m.right) - wr.left.max(m.left)).max(0) as f64;
        let iy = (wr.bottom.min(m.bottom) - wr.top.max(m.top)).max(0) as f64;
        if (ix * iy) / (mw * mh) < 0.98 {
            return false;
        }
        // 桌面本身、任务栏、开始菜单也会"占满整屏"——它们不是要避让的全屏应用。
        // 不加这条过滤，在精简 shell / 远程会话里会把 Dock 一直藏起来，
        // 表现正是"IsWindowVisible 还是 TRUE（历史上曾误判），屏幕上却什么都没有"。
        !is_shell_window(fg)
    }
}

/// 是否是 shell 自己的窗口（桌面 / 任务栏 / 开始菜单），这些不触发全屏避让。
fn is_shell_window(hwnd: HWND) -> bool {
    unsafe {
        let desktop = FindWindowW(wide("Progman").as_ptr(), std::ptr::null());
        if !desktop.is_null() && desktop == hwnd {
            return true;
        }
        let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if !tray.is_null() && tray == hwnd {
            return true;
        }
        let secondary = FindWindowW(wide("Shell_SecondaryTrayWnd").as_ptr(), std::ptr::null());
        if !secondary.is_null() && secondary == hwnd {
            return true;
        }
        // 开始菜单 / 搜索 / 通知中心都挂在 explorer 的 UI 宿主下，
        // 用类名兜住最常见的几个。
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&buf[..n as usize]);
        matches!(
            cls.as_str(),
            "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
                | "Shell_TrayWnd"
                | "Progman"
                | "WorkerW"
                | "MultitaskingViewFrame"
        )
    }
}
