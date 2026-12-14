//! 壁纸切换。
//!
//! MVP 走 `SystemParametersInfoW(SPI_SETDESKWALLPAPER)`：兼容性最好、无 COM 依赖。
//! `IDesktopWallpaper` 的多屏逐显示器设置留到后续里程碑（见 RUNBOOK 已知限制）。

use std::path::Path;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER,
};

use crate::error::WinError;
use crate::registry::wide;

/// 设置桌面壁纸。文件不存在时直接返回错误，不去调系统接口。
pub fn set_wallpaper(path: &Path) -> Result<(), WinError> {
    if !path.is_file() {
        return Err(WinError::unsupported("壁纸文件不存在"));
    }
    let mut buf = wide(&path.to_string_lossy());
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok == 0 {
        Err(WinError::last(
            "SystemParametersInfoW(SPI_SETDESKWALLPAPER)",
        ))
    } else {
        Ok(())
    }
}
