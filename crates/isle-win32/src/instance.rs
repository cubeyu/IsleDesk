//! 单实例互斥 + 进程间"退出"信号。
//!
//! 互斥体名 `Local\IsleDesk.Kernel`（`Local\` = 当前会话，不跨用户）。
//! `--quit` 通过 `FindWindowW` 找到内核窗口，投递 `WM_ISLEDESK_QUIT`。

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, WPARAM,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_APP};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

pub const MUTEX_NAME: &str = "Local\\IsleDesk.Kernel";
pub const WINDOW_CLASS: &str = "IsleDesk.Kernel.Window";
pub const WINDOW_TITLE: &str = "IsleDesk";
/// 请求内核退出（托盘菜单「退出」与 `--quit` 共用）。
pub const WM_ISLEDESK_QUIT: u32 = WM_APP + 1;
/// 请求重新加载配置。
pub const WM_ISLEDESK_RELOAD: u32 = WM_APP + 2;

/// 持有期间保证单实例；`Drop` 时释放。
pub struct InstanceGuard {
    handle: isize,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                CloseHandle(self.handle as *mut core::ffi::c_void);
            }
        }
    }
}

/// 已有实例在跑。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyRunning;

/// 尝试获取单实例锁。
pub fn acquire() -> Result<InstanceGuard, AlreadyRunning> {
    let name = wide(MUTEX_NAME);
    // 必须先清零 last error：`CreateMutexW` 只在"已存在"时写 183，成功新建时不写，
    // 于是同一个线程里更早的某个 API 留下的 183 会被这里读到，误判成"已有实例在跑"
    // ——实测表现是：前一个实例刚退、下一个实例自己退出，Dock 根本没起来。
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // 拿不到互斥体不是"已有实例"，按失败处理但让调用方继续（宁可多开也不崩）
        return Ok(InstanceGuard { handle: 0 });
    }
    let last = unsafe { GetLastError() };
    if last == ERROR_ALREADY_EXISTS {
        unsafe {
            CloseHandle(handle);
        }
        Err(AlreadyRunning)
    } else {
        Ok(InstanceGuard {
            handle: handle as isize,
        })
    }
}

/// 找到正在运行的内核窗口。
pub fn find_window() -> Option<RawHandle> {
    let class = wide(WINDOW_CLASS);
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as RawHandle)
    }
}

/// 是否已有实例在跑。
pub fn running() -> bool {
    find_window().is_some()
}

/// `isled.exe --quit` 的入口：向正在运行的内核窗口投 `WM_ISLEDESK_QUIT`。
///
/// 与表面「退出」共用同一个消息，但不自己投自己 —— 本函数就是从命令行发起的整机退出。
pub fn request_quit_running() -> Result<(), WinError> {
    let hwnd = find_window().ok_or_else(|| WinError::unsupported("未找到运行中的 IsleDesk"))?;
    let ok = unsafe { PostMessageW(hwnd as HWND, WM_ISLEDESK_QUIT, 0 as WPARAM, 0 as LPARAM) };
    if ok == 0 {
        Err(WinError::last("PostMessageW(WM_ISLEDESK_QUIT)"))
    } else {
        Ok(())
    }
}

/// 请求重新加载配置。
pub fn request_reload() -> Result<(), WinError> {
    let hwnd = find_window().ok_or_else(|| WinError::unsupported("未找到运行中的 IsleDesk"))?;
    let ok = unsafe { PostMessageW(hwnd as HWND, WM_ISLEDESK_RELOAD, 0 as WPARAM, 0 as LPARAM) };
    if ok == 0 {
        Err(WinError::last("PostMessageW(WM_ISLEDESK_RELOAD)"))
    } else {
        Ok(())
    }
}

/// 内核控制窗类名（message-only，只收退出信号）。
///
/// 放在 `isle-win32` 是为了让各个**表面**能在不依赖 `isle-kernel` 的前提下请求整机退出
/// —— 表面上点「退出」如果只投给自己，内核模式下另外三个表面会留在屏幕上。
pub const KERNEL_CONTROL_CLASS: &str = "IsleDeskKernelControl";

/// `--quit` 与四个表面「退出」共用的内核侧入口。
///
/// 找不到控制窗（单表面 exe 模式）时返回 `false`，调用方只走自己那一枪。
pub fn request_kernel_quit() -> bool {
    let class = wide(KERNEL_CONTROL_CLASS);
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        return false;
    }
    unsafe { PostMessageW(hwnd as HWND, WM_ISLEDESK_QUIT, 0 as WPARAM, 0 as LPARAM) != 0 }
}

/// 表面「退出」的唯一入口：先投自己、再向内核控制窗补一枪。
///
/// 返回 `(自己投递成功, 找到并通知了内核)`。
///
/// 语义统一成「整机退出」的理由：内核模式下四个表面是**同一进程的四个窗口**，只投自己
/// 会留下另外三个（历史 bug：舞台右键「退出」只销毁舞台，内核与顶栏/Dock/岛还在）。
/// 单表面 exe 模式下 `request_kernel_quit()` 找不到控制窗返回 `false`，
/// 于是行为退化成「只退自己」，正是调试入口需要的样子。
pub fn request_quit(hwnd_self: RawHandle) -> (bool, bool) {
    let own = unsafe {
        PostMessageW(
            hwnd_self as HWND,
            WM_ISLEDESK_QUIT,
            0 as WPARAM,
            0 as LPARAM,
        ) != 0
    };
    (own, request_kernel_quit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_in_same_process_is_already_running() {
        let first = acquire();
        let first = match first {
            Ok(g) => g,
            // `AlreadyRunning` 是 `InstanceError` 的唯一变体，所以这里已经穷尽：
            // 开发机上真有 isled.exe 在跑（用户桌面上的常驻实例）时这条没法测——
            // 锁被别的进程占着。此时明确跳过并说明原因，不伪装成通过、也不误报失败。
            Err(AlreadyRunning) => {
                eprintln!("跳过：已有真实实例持有单实例锁");
                return;
            }
        };
        assert!(
            matches!(acquire(), Err(AlreadyRunning)),
            "同进程第二次应当报告已有实例在跑"
        );
        drop(first);
    }
}
