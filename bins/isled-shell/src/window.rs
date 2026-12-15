//! 实时窗口模式：一张全屏分层窗口，把与离屏出图完全相同的画面贴上去。
//!
//! 离屏 PNG 走 `main::render_frame`；这里只是把同一张 BGRA 位图通过
//! `isle_win32::surface::Dib` + `UpdateLayeredWindow` 提交到分层窗口。
//! 不依赖 DComp 背景刷（上一轮 spike 已证实它在 GDI 截图里会全黑）。

#[cfg(windows)]
use isle_win32::apps;
#[cfg(windows)]
use isle_win32::surface::{present, Dib};

#[cfg(windows)]
use crate::pose::Pose;
#[cfg(windows)]
use crate::scene::{Scene, PHYS_H, PHYS_W};
#[cfg(windows)]
use crate::text::Sink;
#[cfg(windows)]
use crate::wallpaper;

#[cfg(windows)]
const CLASS: &str = "IsleShellBWindow";

#[cfg(windows)]
fn class_wide() -> Vec<u16> {
    CLASS.encode_utf16().chain([0u16]).collect()
}

#[cfg(windows)]
unsafe extern "system" fn wnd_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, PostQuitMessage, WM_DESTROY};
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 启动实时窗口（默认姿态 `desktop`）。返回进程退出码。
#[cfg(windows)]
pub fn run(pose: Pose) -> i32 {
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, MSG, RegisterClassW, TranslateMessage,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP, WS_VISIBLE,
    };

    apps::enable_dpi_awareness();

    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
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

    let title = class_wide();
    let hwnd: HWND = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            PHYS_W,
            PHYS_H,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        eprintln!("isled-shell: 创建分层窗口失败");
        return 4;
    }

    // 首帧：与离屏出图同一条绘制链路。
    let (wall, blur) = wallpaper::build(PHYS_W as usize, PHYS_H as usize);
    let mut frame = vec![0u32; (PHYS_W * PHYS_H) as usize];
    {
        let mut sink = Sink::default();
        let mut scene = Scene::new(&mut frame, &wall, &blur, pose);
        scene.render(&mut sink);
    }

    let Some(mut dib) = Dib::new(PHYS_W, PHYS_H) else {
        eprintln!("isled-shell: 创建 DIB 失败");
        return 4;
    };
    let pixels = dib.pixels();
    pixels.copy_from_slice(&frame);
    if present(hwnd as isize, &dib, 0, 0).is_err() {
        eprintln!("isled-shell: UpdateLayeredWindow 失败");
    }

    // 消息循环；`--quit` 或 WM_DESTROY 退出。
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let ok = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ok <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    0
}

/// 通知正在运行的实例退出（`--quit`）。
#[cfg(windows)]
pub fn quit() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    let class = class_wide();
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_CLOSE, 0, 0isize);
        }
    }
}

// 非 Windows 编译时的桩。
#[cfg(not(windows))]
pub fn run(_pose: crate::pose::Pose) -> i32 {
    eprintln!("isled-shell 只支持 Windows。");
    4
}

#[cfg(not(windows))]
pub fn quit() {}
