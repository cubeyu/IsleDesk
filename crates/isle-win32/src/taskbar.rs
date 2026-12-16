//! 原生任务栏（`Shell_TrayWnd`）探测 / 捕获 / 移位 / 还原。
//!
//! ## 硬禁止（ADR-012 D2，已否决路径，不许回潮）
//!
//! - **不写注册表**：不改 `HideIcons` 或任何 explorer 状态位。`MyDockFinder` 的公开事故
//!   就是 explorer 冷启动强制写 `HideIcons=1`，导致桌面图标消失且无法恢复；这类残留状态
//!   活过我们的进程，是最坏的一种 bug。
//! - **不注入 explorer**（含 Windhawk 一类外部注入）。
//! - **不改用户"任务栏自动隐藏"设置**：用户在系统设置里开了自动隐藏，我们只做移位，不碰那项配置。
//! - 不抢占除 `WM_ISLEDESK_QUIT` 之外的系统消息号；`TaskbarCreated` 走 `RegisterWindowMessageW` 动态 id。
//!
//! 允许的处置：先尝试 `SetWindowPos` 把任务栏整体移到可视区外；实测部分 Win11 版本
//! explorer 会立刻把 `Shell_TrayWnd` 吸回原位（SetWindowPos 返回 TRUE 但矩形不变），
//! 此时回退到 `SW_HIDE` 隐藏窗口——同样不写注册表、不注入、不改自动隐藏设置。
//! 恢复时严格按账本还原：先 `SW_SHOW` 再复位矩形与 z 序。

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, IsWindowVisible,
    RegisterWindowMessageW, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GW_HWNDPREV,
    HWND_TOP, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
};

use crate::registry::wide;
use crate::RawHandle;

/// 原生任务栏窗口类名。
pub const TASKBAR_CLASS: &str = "Shell_TrayWnd";

/// 捕获到的任务栏原始状态（与 `isle_core::takeover::Ledger` 字段一一对应）。
///
/// `RECT` 在 windows-sys 里没有实现 `Debug` / `PartialEq`，所以这里只 derive `Clone, Copy`，
/// `Debug` 手写。
#[derive(Clone, Copy)]
pub struct TaskbarSnapshot {
    /// 任务栏句柄（0 = 未捕获到有效窗口）。
    pub hwnd: isize,
    /// 原始矩形。
    pub rect: RECT,
    /// 原始扩展样式（`GWL_EXSTYLE`）。
    pub ex_style: u32,
    /// 原始 z 序参照（`GW_HWNDPREV`；0 = 无参照）。
    pub z_above: isize,
}

impl TaskbarSnapshot {
    /// 构造一份快照（字段由 Win32 读取结果填入）。
    pub fn new(hwnd: isize, rect: RECT, ex_style: u32, z_above: isize) -> Self {
        Self {
            hwnd,
            rect,
            ex_style,
            z_above,
        }
    }
}

impl std::fmt::Debug for TaskbarSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskbarSnapshot")
            .field("hwnd", &self.hwnd)
            .field(
                "rect",
                &format!(
                    "({}, {})-({}, {})",
                    self.rect.left, self.rect.top, self.rect.right, self.rect.bottom
                ),
            )
            .field("ex_style", &format_args!("{:#010x}", self.ex_style))
            .field("z_above", &self.z_above)
            .finish()
    }
}

/// 查找 `Shell_TrayWnd`；找不到返回 `None`（无 shell 的精简环境 / explorer 未起来），不 panic。
pub fn find() -> Option<RawHandle> {
    let cls = wide(TASKBAR_CLASS);
    let hwnd = unsafe { FindWindowW(cls.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as RawHandle)
    }
}

/// 捕获任务栏当前状态：矩形 + 原始扩展样式 + z 序参照。读不到任一项返回 `None`。
pub fn capture(hwnd: RawHandle) -> Option<TaskbarSnapshot> {
    let h = hwnd as HWND;
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(h, &mut rect) } == 0 {
        return None;
    }
    let ex_style = unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) };
    let prev = unsafe { GetWindow(h, GW_HWNDPREV) };
    Some(TaskbarSnapshot {
        hwnd,
        rect,
        ex_style: ex_style as u32,
        z_above: prev as isize,
    })
}

/// 把任务栏整体移到可视区外（`x = -(w + 64)`），保留原有 z 序与样式，`SWP_NOACTIVATE`。
///
/// 不移除样式、不改变尺寸；z 序用 `SWP_NOZORDER` 钉住，避免移位时把层叠关系打乱。
/// 注意：部分 Win11 版本 explorer 会立刻把窗口吸回原位，返回值 TRUE 不代表移位站住了，
/// 上层要用 [`probe_visible_on_screen`] 复核。
pub fn shift_offscreen(hwnd: RawHandle, snap: &TaskbarSnapshot) -> bool {
    let h = hwnd as HWND;
    let w = snap.rect.right - snap.rect.left;
    let offscreen_x = -(w + 64);
    let ok = unsafe {
        SetWindowPos(
            h,
            HWND_TOP, // 配合 SWP_NOZORDER：不改变 z 序，占位参数被忽略
            offscreen_x,
            snap.rect.top,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
    };
    ok != 0
}

/// 隐藏任务栏窗口（`SW_HIDE`）。**仅作为屏外移位被 explorer 吸回后的最后兜底**：
/// 前置条件见上层接管序列（AppBar 注册成功 + Dock 首帧像素自检 + 稳定观察结束 + 账本已落盘）。
pub fn hide(hwnd: RawHandle) -> bool {
    unsafe { ShowWindow(hwnd as HWND, SW_HIDE) != 0 }
}

/// 重新显示任务栏（`SW_SHOWNOACTIVATE`，不抢焦点）。
pub fn show(hwnd: RawHandle) -> bool {
    unsafe { ShowWindow(hwnd as HWND, SW_SHOWNOACTIVATE) != 0 }
}

/// 窗口当前是否可见（`IsWindowVisible`；不判矩形是否在屏内，供 diagnose / 还原复核用）。
pub fn is_window_visible(hwnd: RawHandle) -> bool {
    unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}

/// 步骤 1 + 2：先屏外移位，再复核是否被 explorer 吸回。
///
/// 返回 `true` = 仍留在屏上（被吸回，**上层才允许考虑** `SW_HIDE`）；
/// 返回 `false` = 移位站住了，上层**不要** hide（少一次隐藏少一分风险）。
///
/// 之所以把"移位 + 复核"和"hide"拆成两步：hide 之前账本必须先落盘
/// （`hidden: true` + 隐藏前矩形），顺序钉死在上层接管序列里，这里不替它决定。
pub fn shift_and_verify(hwnd: RawHandle, snap: &TaskbarSnapshot) -> bool {
    shift_offscreen(hwnd, snap);
    probe_visible_on_screen(hwnd)
}

/// 任务栏当前矩形（还原 / 账本 `pre_hide_rect` 取证用）；读不到返回 `None`。
pub fn current_rect(hwnd: RawHandle) -> Option<RECT> {
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd as HWND, &mut rect) } == 0 {
        None
    } else {
        Some(rect)
    }
}

/// 按账本快照严格还原任务栏：先还原扩展样式，再按原矩形 + 原 z 序参照复位。
///
/// 账本缺失（`snap = None`）时回落到"贴屏幕底边的默认位置"：整宽、40 px 高、虚拟屏幕底边。
pub fn restore(hwnd: RawHandle, snap: Option<&TaskbarSnapshot>) -> bool {
    let h = hwnd as HWND;
    let (x, y, w, hgt, insert_after, ex_style) = match snap {
        Some(snap) => {
            let w = snap.rect.right - snap.rect.left;
            let hgt = snap.rect.bottom - snap.rect.top;
            let insert_after = if snap.z_above != 0 {
                snap.z_above as HWND
            } else {
                HWND_TOP
            };
            (
                snap.rect.left,
                snap.rect.top,
                w,
                hgt,
                insert_after,
                Some(snap.ex_style),
            )
        }
        None => {
            // 兜底默认位：贴虚拟屏幕底边，整宽 40 px。
            let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            let bar_h = 40;
            (vx, vy + vh - bar_h, vw, bar_h, HWND_TOP, None)
        }
    };

    if let Some(style) = ex_style {
        unsafe {
            SetWindowLongPtrW(h, GWL_EXSTYLE, style as isize);
        }
    }

    // 先恢复可见（接管时可能走了 SW_HIDE 回退），再复位矩形与 z 序。
    unsafe {
        ShowWindow(h, SW_SHOW);
    }

    // 还原 z 序：不传 SWP_NOZORDER，按 `insert_after` 重新层叠。
    let ok = unsafe { SetWindowPos(h, insert_after, x, y, w, hgt, SWP_NOACTIVATE | SWP_NOSIZE) };
    ok != 0
}

/// 探针：任务栏当前是否在屏上可见（窗口可见 且 矩形与虚拟屏幕相交非空）。
///
/// 不可见 → 判定"被我们藏起来 / 移到屏外了"；可见 → 任务栏回到了可视区。
pub fn probe_visible_on_screen(hwnd: RawHandle) -> bool {
    let h = hwnd as HWND;
    if unsafe { IsWindowVisible(h) } == 0 {
        return false;
    }
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(h, &mut rect) } == 0 {
        return false;
    }
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let vright = vx + vw;
    let vbottom = vy + vh;

    let ix = rect.right.min(vright) - rect.left.max(vx);
    let iy = rect.bottom.min(vbottom) - rect.top.max(vy);
    ix > 0 && iy > 0
}

/// 注册 `TaskbarCreated` 广播消息号（explorer 重启重建任务栏时广播，D4 据此重接管，不轮询猜）。
pub fn taskbar_created_message() -> u32 {
    let name = wide("TaskbarCreated");
    unsafe { RegisterWindowMessageW(name.as_ptr()) }
}
