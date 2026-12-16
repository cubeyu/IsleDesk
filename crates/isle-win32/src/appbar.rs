//! AppBar 边缘身份注册（ADR-012 D1）。
//!
//! 流程：`ABM_NEW` 注册身份 → `ABM_QUERYPOS` 拿系统许可的位置 → `ABM_SETPOS` 落定。
//! 一次只注册一个身份（Dock 与顶栏共用）。**任一环节失败都返回明确错误，绝不硬顶半条边**：
//! 调用方据此判定"接管失败 → 完整回退"，把原生任务栏还原、降级为旧形态叠在任务栏之上。
//!
//! 退出 / Drop 时兜底 `ABM_REMOVE`，避免身份残留在 shell 的记账里。

use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Shell::{
    SHAppBarMessage, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SystemParametersInfoW, SPI_GETWORKAREA,
};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

/// 进程内是否已持有 AppBar 身份：一次只允许一个（Dock / 顶栏共用同一条边缘消费身份）。
static REGISTERED: AtomicBool = AtomicBool::new(false);

/// AppBar 注册 / 让位失败原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppBarError {
    /// 本进程已有一个 AppBar 身份在跑（重复注册）。
    Busy,
    /// Shell（explorer）未就绪：找不到 `Shell_TrayWnd`，AppBar 消息无人记账。
    ShellNotReady,
    /// 系统拒绝让位（`ABM_NEW` / `ABM_QUERYPOS` / `ABM_SETPOS` 返回 FALSE）。
    Rejected(WinError),
}

impl std::fmt::Display for AppBarError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => write!(f, "已有 AppBar 身份在跑（一次只注册一个）"),
            Self::ShellNotReady => write!(f, "Shell 未就绪（找不到 Shell_TrayWnd）"),
            Self::Rejected(e) => write!(f, "系统拒绝 AppBar 让位：{e}"),
        }
    }
}

impl std::error::Error for AppBarError {}

/// 已注册的 AppBar 身份；Drop 时兜底 `ABM_REMOVE`。
pub struct AppBar {
    hwnd: HWND,
    edge: u32,
    rect: RECT,
    registered: bool,
}

impl AppBar {
    /// 注册一条边缘身份并落定位置。
    ///
    /// - `hwnd`：接收 AppBar 回调的顶层窗口（本进程所有）。
    /// - `edge`：`ABE_LEFT/TOP/RIGHT/BOTTOM` 之一。
    /// - `desired`：期望矩形；`ABM_QUERYPOS` 会按工作区调整后写回。
    pub fn register(hwnd: RawHandle, edge: u32, desired: RECT) -> Result<Self, AppBarError> {
        // 先确认 shell 活着：explorer 没起来时 SHAppBarMessage 不会有任何记账，
        // 硬注册只会留下半条没人认的边。
        let cls = wide("Shell_TrayWnd");
        let shell = unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) };
        if shell.is_null() {
            return Err(AppBarError::ShellNotReady);
        }

        if REGISTERED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppBarError::Busy);
        }

        let result = Self::register_inner(hwnd as HWND, edge, desired);
        if result.is_err() {
            REGISTERED.store(false, Ordering::SeqCst);
        }
        result
    }

    fn register_inner(hwnd: HWND, edge: u32, desired: RECT) -> Result<Self, AppBarError> {
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: 0,
            uEdge: edge,
            rc: desired,
            lParam: 0,
        };

        // 1. ABM_NEW：向 shell 登记身份。
        let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut data) };
        if ok == 0 {
            return Err(AppBarError::Rejected(WinError::last(
                "SHAppBarMessage(ABM_NEW)",
            )));
        }

        // 2. ABM_QUERYPOS：让系统按工作区调整矩形（最大化窗口据此避让）。
        let ok = unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) };
        if ok == 0 {
            Self::remove_raw(hwnd);
            return Err(AppBarError::Rejected(WinError::last(
                "SHAppBarMessage(ABM_QUERYPOS)",
            )));
        }

        // 3. ABM_SETPOS：落定边缘，工作区随之收缩。
        let ok = unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
        if ok == 0 {
            Self::remove_raw(hwnd);
            return Err(AppBarError::Rejected(WinError::last(
                "SHAppBarMessage(ABM_SETPOS)",
            )));
        }

        Ok(Self {
            hwnd,
            edge,
            rect: data.rc,
            registered: true,
        })
    }

    /// 重新落定矩形（位置 / 尺寸变化时调用）。
    pub fn setpos(&mut self, rect: RECT) -> Result<(), AppBarError> {
        if !self.registered {
            return Err(AppBarError::Busy);
        }
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: 0,
            uEdge: self.edge,
            rc: rect,
            lParam: 0,
        };
        let ok = unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
        if ok == 0 {
            return Err(AppBarError::Rejected(WinError::last(
                "SHAppBarMessage(ABM_SETPOS)",
            )));
        }
        self.rect = data.rc;
        Ok(())
    }

    /// 当前落定的矩形（`ABM_QUERYPOS/SETPOS` 写回值）。
    pub fn rect(&self) -> RECT {
        self.rect
    }

    /// 注销身份（幂等）。
    pub fn remove(&mut self) {
        if self.registered {
            Self::remove_raw(self.hwnd);
            self.registered = false;
            REGISTERED.store(false, Ordering::SeqCst);
        }
    }

    /// 按句柄注销身份（兜底用；与 `Drop` 同路径）。
    pub fn remove_by_handle(hwnd: RawHandle) {
        Self::remove_raw(hwnd as HWND);
        REGISTERED.store(false, Ordering::SeqCst);
    }

    fn remove_raw(hwnd: HWND) {
        let mut data = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: 0,
            uEdge: 0,
            rc: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            lParam: 0,
        };
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut data);
        }
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        self.remove();
    }
}

/// 桌面工作区矩形（扣除已有 AppBar / 任务栏后的可用区域）。
///
/// 供 §D7 第 1 条自证：`ABM_QUERYPOS` 写回的矩形应与这里读到的工作区一致。
pub fn query_workarea_rect() -> Option<RECT> {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut rc as *mut RECT as *mut core::ffi::c_void,
            0,
        )
    };
    if ok == 0 {
        None
    } else {
        Some(rc)
    }
}
