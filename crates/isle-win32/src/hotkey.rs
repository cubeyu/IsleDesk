//! 全局热键注册（`RegisterHotKey`）。

use isle_core::HotkeySpec;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};

use crate::error::WinError;
use crate::RawHandle;

/// 注册热键。`hwnd` 为接收 `WM_HOTKEY` 的窗口句柄（以 isize 传递）。
pub fn register(hwnd: RawHandle, id: i32, spec: &HotkeySpec) -> Result<(), WinError> {
    let ok = unsafe { RegisterHotKey(hwnd as HWND, id, spec.modifiers(), spec.vk()) };
    if ok == 0 {
        Err(WinError::last("RegisterHotKey"))
    } else {
        Ok(())
    }
}

/// 注销热键（失败不报错：进程退出时系统会回收）。
pub fn unregister(hwnd: RawHandle, id: i32) {
    unsafe {
        UnregisterHotKey(hwnd as HWND, id);
    }
}
