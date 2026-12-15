//! 桌面集成薄封装：图标提取、Shell 启动、工作区与指针位置、窗口 DPI。
//!
//! 句柄统一以 `isize` 暴露，上层不需要 import `windows-sys`。

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetCursorPos, PrivateExtractIconsW, SystemParametersInfoW, HICON,
    SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SW_SHOWNORMAL,
};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

/// 图标提取的首选边长（先拿 256px 再缩放，避免放大糊）。
const ICON_SOURCE_PX: i32 = 256;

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

/// 从可执行文件 / DLL 提取图标；失败返回 `None`。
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
    let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
    if dpi == 0 {
        96
    } else {
        dpi
    }
}
