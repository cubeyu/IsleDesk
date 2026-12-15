//! 全屏分层窗口宿主：把 `scene::render` 的帧经 `UpdateLayeredWindow` 提交。
//!
//! 离屏出图与窗口显示共用同一份绘制代码；这里只负责窗口注册、消息循环与提交。

#[cfg(windows)]
use isle_win32::surface;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, ShowWindow, TranslateMessage, UnregisterClassW,
    WNDCLASSW, MSG, WM_CLOSE, WM_DESTROY, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, SW_SHOW,
};

#[cfg(windows)]
const CLASS_NAME: &str = "IsleDeskShell";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 窗口消息过程：`WM_CLOSE` / `WM_DESTROY` 退出消息循环。
#[cfg(windows)]
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 启动窗口模式，渲染指定姿态并常驻，直到收到退出消息。返回退出码。
#[cfg(windows)]
pub fn run(pose: crate::scene::Pose) -> i32 {
    use crate::scene;
    isle_win32::apps::enable_dpi_awareness();

    let class = wide(CLASS_NAME);
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    if hinstance.is_null() {
        eprintln!("GetModuleHandleW 返回空");
        return 4;
    }

    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class.as_ptr(),
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        eprintln!("RegisterClassW 失败");
        return 4;
    }

    let title = wide("IsleDesk Shell");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            crate::layout::W,
            crate::layout::H,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        let _ = unsafe { UnregisterClassW(class.as_ptr(), hinstance) };
        eprintln!("CreateWindowExW 失败");
        return 4;
    }

    // 与离屏出图同一份绘制代码。
    let frame = scene::render(pose);
    let Some(mut dib) = surface::Dib::new(crate::layout::W, crate::layout::H) else {
        eprintln!("DIB 创建失败");
        return 4;
    };
    dib.pixels().copy_from_slice(&frame.px);
    if surface::present(hwnd as isize, &dib, 0, 0).is_err() {
        eprintln!("UpdateLayeredWindow 提交失败");
    }
    unsafe { ShowWindow(hwnd, SW_SHOW) };

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let _ = unsafe { UnregisterClassW(class.as_ptr(), hinstance) };
    msg.wParam as i32
}

/// 让正在运行的窗口实例退出（`--quit` 入口）。
#[cfg(windows)]
pub fn request_quit() {
    let class = wide(CLASS_NAME);
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null_mut());
        if !hwnd.is_null() {
            let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

#[cfg(not(windows))]
pub fn request_quit() {}
