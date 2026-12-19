//! **只取证，不判定。** 这里一个 `Verdict` 都不下 —— 结论全部回 `judge` 的纯函数去算，
//! 这样判定逻辑才能在 Linux 上单测。
//!
//! 四个已知坑（写在这里，免得下次重踩）：
//! 1. `FindWindowW` 对本进程自建窗口类**恒返 0**（类名在进程自己注册的表里，不是全局哈希），
//!    所以找 `IsleDesk*Surface` 一律走 `EnumWindows` + `GetClassNameW`。
//! 2. `SetProcessDPIAware()` 必须在**建任何窗口 / 拿任何 DC 之前**调，否则抓回来的帧是
//!    96 dpi 缩放过的，像素差全错。
//! 3. `SetCursorPos` 到**同一坐标**不产生 `WM_MOUSEMOVE`（系统认定位置没变），要造悬停只能用
//!    `SendMessageW(WM_MOUSEMOVE)` 直投；它进不了 `WM_MOUSELEAVE` 那条路（那是系统按真实
//!    光标位置合成的），所以「移出 → 收回」这一段本 rig 产不出证据，只能判未核实。
//! 4. `PrintWindow` 在 windows-sys 0.101 里被挂在 `Win32::Storage::Xps` feature 下（为了抓帧
//!    去开整个 Xps 模块不合理），这里**手写一条 `user32.dll` 声明**，与第十九批手写 dxva2 同一处理。

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    SendMessageW, SetProcessDPIAware, WM_MOUSEMOVE,
};

// windows-sys 0.101 把 PrintWindow 放在 Storage::Xps 下，这里自己声明（见模块文档第 4 条）。
// 返回值是 BOOL：非 0 表示这一次抓帧被目标窗口接受了（不代表帧内容非空）。
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> i32;
}

/// 一帧 BGRA（自上而下，每像素 4 字节）。
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

/// 进程快照里所有 `exe` 名字匹配的 PID（大小写不敏感）。
pub fn pids_named(exe: &str) -> Vec<u32> {
    let mut out = Vec::new();
    unsafe {
        let snap: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let len = entry
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe) {
                out.push(entry.th32ProcessID);
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    out.sort_unstable();
    out.dedup();
    out
}

struct EnumCtx {
    class: String,
    only_visible: bool,
    out: Vec<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
    let ctx = &mut *(lparam as *mut EnumCtx);
    if ctx.only_visible && IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut buf = [0u16; 256];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 {
        let name = String::from_utf16_lossy(&buf[..n as usize]);
        if name == ctx.class {
            ctx.out.push(hwnd);
        }
    }
    1
}

/// 按窗口类名找窗口（`IsleDeskBarSurface` 之类）。走 `EnumWindows`，理由见模块文档第 1 条。
pub fn windows_of_class(class: &str) -> Vec<HWND> {
    let mut ctx = EnumCtx {
        class: class.to_string(),
        only_visible: true,
        out: Vec::new(),
    };
    unsafe {
        EnumWindows(Some(enum_cb), &mut ctx as *mut EnumCtx as LPARAM);
    }
    ctx.out
}

/// 窗口所属进程 PID。
///
/// # Safety
/// `hwnd` 必须是本桌面上的活窗口（跨进程也可）；调用方负责它在调用期间不被销毁。
pub unsafe fn window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

/// 窗口矩形的宽（像素）。拿不到返回 `None`。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn window_width(hwnd: HWND) -> Option<i32> {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetWindowRect(hwnd, &mut rc) };
    if ok == 0 {
        return None;
    }
    Some(rc.right - rc.left)
}

/// 往窗口投一个 `WM_MOUSEMOVE`（窗口坐标系里的 `x` / `y`）。用来造悬停，理由见模块文档第 3 条。
///
/// # Safety
/// 同 [`window_pid`]。这条会真的往目标窗口的窗口过程里塞消息，只在批准的隔离桌面用。
pub unsafe fn mouse_move(hwnd: HWND, x: i32, y: i32) {
    let lparam = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
    unsafe {
        SendMessageW(hwnd, WM_MOUSEMOVE, 0, lparam as isize);
    }
}

/// 抓一帧：`PrintWindow(hwnd, hdc, 2)`（`PW_RENDERFULLCONTENT`）。
///
/// 返回 `None` 的三种情形都真的见过：窗口还没画过（刚 Show 完）、被 DWM 判为不可见、
/// `GetDIBits` 回来 0 行。**所以调用方要用 [`capture_stable`]**。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn capture(hwnd: HWND) -> Option<Frame> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return None;
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen: HDC = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mem: HDC = CreateCompatibleDC(screen);
        let bmp: HBITMAP = CreateCompatibleBitmap(screen, w, h);
        let old: HGDIOBJ = SelectObject(mem, bmp as HGDIOBJ);
        let painted = PrintWindow(hwnd, mem, 2);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // 负高度 = 自上而下，省一次翻转
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = 0; // BI_RGB
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = if painted != 0 {
            GetDIBits(
                mem,
                bmp,
                0,
                h as u32,
                buf.as_mut_ptr() as *mut c_void,
                &mut bi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        if lines <= 0 {
            return None;
        }
        Some(Frame {
            width: w,
            height: h,
            bgra: buf,
        })
    }
}

/// 抓一帧，最多试 `tries` 次，每次间隔 120 ms。返回 `(帧, 实际用了几次)`。
///
/// 空白帧 / 0 行是第一次真跑最可能挂的地方：窗口刚起来还没进第一次 `WM_PAINT`，
/// `PrintWindow` 会「成功」但内容全 0，`GetDIBits` 也可能回 0。重试次数要如实报出去，
/// 不许把「试了 5 次才拿到」写成「一次拿到」。
///
/// # Safety
/// 同 [`window_pid`]。
pub unsafe fn capture_stable(hwnd: HWND, tries: u32) -> (Option<Frame>, u32) {
    let mut attempt = 0;
    while attempt < tries {
        attempt += 1;
        if let Some(f) = unsafe { capture(hwnd) } {
            return (Some(f), attempt);
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
    (None, attempt)
}

/// 按 `interval_ms` 一拍采窗口宽，采 `samples` 次（给时序判定用）。
///
/// # Safety
/// 同 [`window_pid`]。采集中窗口被销毁时 `GetWindowRect` 会失败，这里直接断流返回已采到的部分。
pub unsafe fn sample_widths(hwnd: HWND, samples: u32, interval_ms: u64) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(samples as usize);
    let start = std::time::Instant::now();
    for _ in 0..samples {
        let ms = start.elapsed().as_millis() as u32;
        match unsafe { window_width(hwnd) } {
            Some(w) if w > 0 => out.push((ms, w as u32)),
            _ => break,
        }
        std::thread::sleep(std::time::Duration::from_millis(interval_ms));
    }
    out
}

/// 等某个窗口类出现，最多 `timeout_ms` 毫秒。
///
/// 第一次真跑最可能坏在这：`isled` 建窗口是异步的，rig 一起手就 `EnumWindows` 必然扑空。
pub fn wait_for_window(class: &str, timeout_ms: u64) -> Option<HWND> {
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < timeout_ms as u128 {
        if let Some(hwnd) = windows_of_class(class).into_iter().next() {
            return Some(hwnd);
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    None
}

/// 在建窗口 / 拿 DC 之前调一次（模块文档第 2 条）。
pub fn dpi_aware() {
    unsafe {
        SetProcessDPIAware();
    }
}
