//! 产品运行态：把外壳画面贴到一张全屏分层窗口上，**不自己跑消息泵**。
//!
//! 为什么不自己泵：`bins/isled` 已经有一个内核消息泵（托盘 / 热键 / 调度定时器
//! 都挂在它上面）。同进程再开一个 `GetMessageW` 循环会把内核的消息吃掉。所以
//! 这里只创建窗口并把绘制挂在自己的 `WM_TIMER` 上，消息由 `isled` 的泵统一分发。
//!
//! 属性：`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
//! WS_EX_TRANSPARENT` —— 不抢焦点、不进 Alt-Tab、鼠标点击穿透到桌面。

#![cfg(windows)]

use core::ffi::c_void;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GetWindowLongPtrW,
    RegisterClassW, SetTimer, SetWindowLongPtrW, ShowWindow, GWLP_USERDATA, SW_HIDE, SW_SHOWNA,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE, WM_DESTROY, WM_TIMER,
};

use crate::pose::Pose;
use crate::scene::{PHYS_H, PHYS_W};

const CLASS: &str = "IsleDeskShellOverlay";
const TIMER_ID: usize = 0x5EED;
/// 岛在收起 / 展开之间轮转的周期（毫秒）。MVP 用它证明状态机在跑。
const POSE_PERIOD_MS: u32 = 7000;

struct OverlayState {
    pose: Pose,
    dib: isle_win32::surface::Dib,
}

fn class_wide() -> Vec<u16> {
    CLASS.encode_utf16().chain([0u16]).collect()
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayState;
    match msg {
        WM_TIMER if wparam == TIMER_ID => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                st.pose = match st.pose {
                    Pose::IslandOpen => Pose::Desktop,
                    _ => Pose::IslandOpen,
                };
                paint(hwnd, st);
            }
            0
        }
        WM_DESTROY => {
            if !state_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state_ptr));
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 把当前姿态渲染进 state 的 DIB 并提交给分层窗口。
fn paint(hwnd: HWND, st: &mut OverlayState) {
    let frame = crate::render_frame(st.pose);
    let px = st.dib.pixels();
    if px.len() == frame.len() {
        px.copy_from_slice(&frame);
        let _ = isle_win32::surface::present(hwnd as isize, &st.dib, 0, 0);
    }
}

/// 已创建的叠层窗口句柄（0 = 没起）。
static mut OVERLAY: isize = 0;

/// 创建全屏叠层并画出首帧。`owner` 是内核窗口，只用于归属关系。
pub fn start(owner: isize) -> Result<isize, String> {
    if unsafe { OVERLAY } != 0 {
        return Ok(unsafe { OVERLAY });
    }

    let Some(dib) = isle_win32::surface::Dib::new(PHYS_W, PHYS_H) else {
        return Err("创建 DIB 失败".into());
    };

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    let class = class_wide();
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let hwnd: HWND = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            PHYS_W,
            PHYS_H,
            owner as HWND,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null::<c_void>(),
        )
    };
    if hwnd.is_null() {
        return Err("创建叠层窗口失败".into());
    }

    let st = Box::new(OverlayState {
        pose: Pose::Desktop,
        dib,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        OVERLAY = hwnd as isize;
    }

    // 首帧 + 定时切姿态（收起 ↔ 展开），证明岛的状态机真的在跑。
    unsafe {
        let st = &mut *((GetWindowLongPtrW(hwnd, GWLP_USERDATA)) as *mut OverlayState);
        paint(hwnd, st);
        SetTimer(hwnd, TIMER_ID, POSE_PERIOD_MS, None);
        ShowWindow(hwnd, SW_SHOWNA);
    }
    Ok(hwnd as isize)
}

/// 立即按指定姿态重画一次（外部想强制某个姿态时用）。
pub fn set_pose(pose: Pose) {
    let hwnd = unsafe { OVERLAY } as HWND;
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let st = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayState;
        if !st.is_null() {
            (*st).pose = pose;
            paint(hwnd, &mut *st);
        }
    }
}

/// 销毁叠层（退出 / 恢复任务栏时调用）。
pub fn stop() {
    let hwnd = unsafe { OVERLAY } as HWND;
    if hwnd.is_null() {
        return;
    }
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        DestroyWindow(hwnd);
        OVERLAY = 0;
    }
}

/// 叠层是否在跑。
pub fn is_running() -> bool {
    unsafe { OVERLAY != 0 }
}

/// 让别的进程通知叠层退出（`isled --quit` 的另一条路，按类名找窗口）。
pub fn find() -> isize {
    let class = class_wide();
    unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) as isize }
}