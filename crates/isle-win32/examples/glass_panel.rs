//! 最小用例：起一个 743×233 的窗口，挂上 DComp 玻璃，看它是否跟着底下的真实内容走。
//!
//! 跑法（Windows，gnu 工具链）：
//! `cargo run -p isle-win32 --example glass_panel`
//! 参数：`-- 秒数` 自动退出（缺省一直开着，用 `WM_ISLEDESK_QUIT`(0x8001) 或 ESC 关）。
//!
//! 关掉 QaBar 那类遮挡后，把一个白色窗口拖到它后面，玻璃区域应当立刻变白；
//! 玻璃变黑说明 DWM 的 host backdrop 没生效（节能模式 / opt-in 顺序错）。

use std::ffi::c_void;

use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
    PostQuitMessage, RegisterClassW, SetTimer, ShowWindow, TranslateMessage, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOWNOACTIVATE, WM_DESTROY, WM_KEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const PANEL_W: i32 = 743;
const PANEL_H: i32 = 233;
const RADIUS_PX: u32 = 24;
/// 与 `isle_win32::instance` 里同一个退出消息。
const WM_ISLEDESK_QUIT: u32 = 0x8001;
const TIMER_QUIT: usize = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_TIMER if w == TIMER_QUIT => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_ISLEDESK_QUIT | WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_KEYDOWN if unsafe { GetKeyState(VK_ESCAPE as i32) } < 0 => {
            unsafe { PostQuitMessage(0) };
            0
        }
        // 关键：WM_PAINT 等一切不认识的都交回 DefWindowProcW。
        // 自己接 WM_PAINT 会让窗口进入每秒数千次的 WM_PAINT 风暴，CPU 打满且关不掉。
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

fn main() {
    let seconds: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let class = wide("IsleDesk.GlassPanel");
        let title = wide("IsleDesk glass panel");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: std::ptr::null_mut(),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            (sw - PANEL_W) / 2,
            sh - PANEL_H - 60,
            PANEL_W,
            PANEL_H,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            eprintln!(
                "CreateWindowExW failed: {}",
                std::io::Error::last_os_error()
            );
            std::process::exit(2);
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        // ---- 这就是接玻璃的全部：一行 attach ----
        // 返回 None 说明本机挂不上（DWM opt-in / 合成目标失败），调用方应回退 ULW。
        let glass = isle_win32::glass::attach(hwnd, RADIUS_PX);
        match glass.as_ref() {
            Some(_) if isle_win32::glass::enabled() => {
                println!(
                    "glass: dcomp attached hwnd=0x{:08X} {PANEL_W}x{PANEL_H} radius={RADIUS_PX}",
                    hwnd as usize
                );
            }
            _ => println!("glass: dcomp unavailable — 回退 ULW 路径"),
        }
        // -----------------------------------------

        if seconds > 0 {
            SetTimer(hwnd, TIMER_QUIT, seconds * 1000, None);
        }

        let mut msg = MSG {
            hwnd: std::ptr::null_mut(),
            message: 0,
            wParam: 0,
            lParam: 0,
            time: 0,
            pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
        };
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(glass);
    }
}
