//! QA 注入通道：命名管道服务端（契约 `docs/qa/inject-protocol-v1.md`）。
//!
//! 分层约定：协议编解码 / 错误码在 [`isle_core::qa`]；本模块只做 Win32 侧薄封装：
//! - 环境变量闸门 `ISLEDESK_QA=1` 才起服务；
//! - 后台线程在 `\\.\pipe\isledesk.qa` 上做同步阻塞 accept 循环，逐行读、逐行回；
//! - `pointer.*` 用 `PostMessageW` 投递（不碰 `SetCursorPos`、不抢焦点、不改 Z 序）；
//! - `window.rect` 回传 `GetWindowRect` / `GetClientRect` / 工作区 / DPI；
//! - `surface.dump` 调宿主传入的导出闭包。
//!
//! 只在本机：命名管道命名空间 `\\.\pipe\` 不跨机器；这里不接受任何其它管道名。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use isle_core::qa::{make_lparam, Button, ErrorCode, RectGeo, Request, Response, PROTO_VERSION};

use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT, WPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, IsWindow, PostMessageW, SystemParametersInfoW, SPI_GETWORKAREA,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::RawHandle;

/// 管道端名（契约 §2）。
const PIPE_NAME: &str = "\\\\.\\pipe\\isledesk.qa";
/// 最大并发实例数（契约要求至少 4）。
const MAX_INSTANCES: u32 = 4;
/// 进出缓冲区：8 KiB（契约 §2）。
const BUFFER_BYTES: u32 = 8192;
/// `WM_LBUTTONDOWN` 的 `wParam`：左键按住。
const MK_LBUTTON: WPARAM = 0x0001;
/// `WM_RBUTTONDOWN` 的 `wParam`：右键按住。
const MK_RBUTTON: WPARAM = 0x0002;
/// `ERROR_PIPE_CONNECTED`：客户端在 `ConnectNamedPipe` 之前已连上。
const ERROR_PIPE_CONNECTED: i32 = 235;

/// 表面导出闭包：入参为请求路径（省略时为空串，由宿主取默认路径），回写盘字节数。
pub type DumpFn = Box<dyn Fn(&str) -> Result<u64, String> + Send + Sync>;

/// 管道服务句柄：析构时置停标志、唤醒阻塞的 accept 线程并 join，不泄漏线程。
pub struct QaServer {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

/// 闸门：仅当环境变量 `ISLEDESK_QA == "1"` 时启用（契约 §1）。
/// 不设 / 设成其它值都不创建管道，零攻击面。
pub fn enabled() -> bool {
    std::env::var("ISLEDESK_QA")
        .map(|v| v == "1")
        .unwrap_or(false)
}

/// 启动后台管道线程。窗口句柄失效 / 管道创建失败时返回 `None`，不 panic。
///
/// 宿主在窗口建好后显式调用；库不自启。返回的 [`QaServer`] 保持存活期间管道在线，
/// 丢弃即停服。
pub fn start(hwnd: RawHandle, dump: DumpFn) -> Option<QaServer> {
    let pipe = create_pipe()?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let pipe_raw = pipe as isize;
    let handle = thread::spawn(move || accept_loop(pipe_raw, hwnd, thread_stop, dump));
    Some(QaServer {
        stop,
        handle: Some(handle),
    })
}

fn create_pipe() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            MAX_INSTANCES,
            BUFFER_BYTES,
            BUFFER_BYTES,
            0,
            std::ptr::null(),
        )
    };
    if pipe.is_null() || pipe == INVALID_HANDLE_VALUE {
        None
    } else {
        Some(pipe)
    }
}

fn accept_loop(pipe: isize, hwnd: RawHandle, stop: Arc<AtomicBool>, dump: DumpFn) {
    let pipe = pipe as windows_sys::Win32::Foundation::HANDLE;
    while !stop.load(Ordering::Relaxed) {
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if connected == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED) {
                // 其它错误：稍候重连，避免忙循环打满 CPU。
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        }
        serve_connection(pipe, hwnd, &dump, &stop);
        unsafe {
            DisconnectNamedPipe(pipe);
        }
    }
    unsafe {
        CloseHandle(pipe);
    }
}

fn serve_connection(
    pipe: windows_sys::Win32::Foundation::HANDLE,
    hwnd: RawHandle,
    dump: &DumpFn,
    stop: &Arc<AtomicBool>,
) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; BUFFER_BYTES as usize];
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut read: u32 = 0;
        let ok = unsafe {
            ReadFile(
                pipe,
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            // 读失败 / 对端关闭：断连。
            return;
        }
        if read == 0 {
            continue;
        }
        buf.extend_from_slice(&chunk[..read as usize]);

        while let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = buf.drain(..=nl).collect();
            line.pop(); // '\n'
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line).into_owned();
            let (resp, disconnect) = handle_line(hwnd, dump, &text);
            if write_line(pipe, serialize_line(&resp)).is_err() {
                return;
            }
            if disconnect {
                return;
            }
        }

        if buf.len() > isle_core::qa::MAX_LINE_BYTES {
            // 超长行：回 bad_json 后断连（契约 §2）。
            let resp = Response::Error {
                cmd: String::new(),
                code: ErrorCode::BadJson,
                msg: "单行超过 8 KiB".to_string(),
            };
            let _ = write_line(pipe, serialize_line(&resp));
            return;
        }
    }
}

fn serialize_line(resp: &Response) -> String {
    isle_core::qa::serialize(resp)
}

/// 解析一行并分派。返回 `(响应, 是否断连)`：仅 `bad_json` 断连，其余错误逐条响应。
fn handle_line(hwnd: RawHandle, dump: &DumpFn, text: &str) -> (Response, bool) {
    match isle_core::qa::parse_line(text) {
        Ok(req) => (dispatch(hwnd, dump, req), false),
        Err(e) => {
            let cmd = extract_cmd(text);
            let resp = Response::Error {
                cmd,
                code: e.code,
                msg: e.msg,
            };
            (resp, e.code == ErrorCode::BadJson)
        }
    }
}

/// 从原始行里尽量取回 `cmd` 字段用于错误响应回显；取不到给空串。
fn extract_cmd(text: &str) -> String {
    isle_core::qa::parse_json(text)
        .ok()
        .and_then(|j| j.get("cmd").cloned())
        .and_then(|v| match v {
            isle_core::qa::Json::Str(s) => Some(s),
            _ => None,
        })
        .unwrap_or_default()
}

fn dispatch(hwnd: RawHandle, dump: &DumpFn, req: Request) -> Response {
    match req {
        Request::Ping => Response::Ping {
            proto: PROTO_VERSION,
            pid: unsafe { GetCurrentProcessId() },
        },
        Request::PointerMove { x, y } => post_move(hwnd, x, y),
        Request::PointerLeave => post_leave(hwnd),
        Request::PointerClick { x, y, button } => post_click(hwnd, x, y, button),
        Request::WindowRect => window_rect(hwnd),
        Request::SurfaceDump { path } => dump_surface(dump, path),
    }
}

fn no_hwnd(cmd: &str) -> Response {
    Response::Error {
        cmd: cmd.to_string(),
        code: ErrorCode::NoHwnd,
        msg: "IsWindow(hwnd)==false".to_string(),
    }
}

fn post_failed(cmd: &str) -> Response {
    Response::Error {
        cmd: cmd.to_string(),
        code: ErrorCode::PostFailed,
        msg: "PostMessageW 返回 0".to_string(),
    }
}

fn hwnd_num(hwnd: RawHandle) -> u32 {
    hwnd as u32
}

fn post_move(hwnd: RawHandle, x: i32, y: i32) -> Response {
    let hwnd = hwnd as HWND;
    if unsafe { IsWindow(hwnd) } == 0 {
        return no_hwnd("pointer.move");
    }
    let lparam = make_lparam(x, y);
    let ok = unsafe { PostMessageW(hwnd, WM_MOUSEMOVE, 0, lparam as LPARAM) };
    if ok == 0 {
        return post_failed("pointer.move");
    }
    Response::PointerMove {
        hwnd: hwnd_num(hwnd as RawHandle),
        msg: "WM_MOUSEMOVE",
        lparam,
        x,
        y,
    }
}

fn post_leave(hwnd: RawHandle) -> Response {
    let hwnd = hwnd as HWND;
    if unsafe { IsWindow(hwnd) } == 0 {
        return no_hwnd("pointer.leave");
    }
    let ok = unsafe { PostMessageW(hwnd, WM_MOUSELEAVE, 0, 0) };
    if ok == 0 {
        return post_failed("pointer.leave");
    }
    Response::PointerLeave {
        hwnd: hwnd_num(hwnd as RawHandle),
        msg: "WM_MOUSELEAVE",
    }
}

fn post_click(hwnd: RawHandle, x: i32, y: i32, button: Button) -> Response {
    let hwnd = hwnd as HWND;
    if unsafe { IsWindow(hwnd) } == 0 {
        return no_hwnd("pointer.click");
    }
    let lparam = make_lparam(x, y);
    let (down, up, down_wparam, msg_down, msg_up) = match button {
        Button::Left => (
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
            MK_LBUTTON,
            "WM_LBUTTONDOWN",
            "WM_LBUTTONUP",
        ),
        Button::Right => (
            WM_RBUTTONDOWN,
            WM_RBUTTONUP,
            MK_RBUTTON,
            "WM_RBUTTONDOWN",
            "WM_RBUTTONUP",
        ),
    };
    let ok1 = unsafe { PostMessageW(hwnd, down, down_wparam, lparam as LPARAM) };
    let ok2 = unsafe { PostMessageW(hwnd, up, 0, lparam as LPARAM) };
    if ok1 == 0 || ok2 == 0 {
        return post_failed("pointer.click");
    }
    Response::PointerClick {
        button: button.as_str(),
        hwnd: hwnd_num(hwnd as RawHandle),
        msgs: [msg_down, msg_up],
        lparam,
        x,
        y,
    }
}

fn window_rect(hwnd: RawHandle) -> Response {
    let hwnd = hwnd as HWND;
    let mut wr: RECT = unsafe { std::mem::zeroed() };
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    let mut wa: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut wr) } == 0 {
        return io_error("window.rect", "GetWindowRect 失败");
    }
    if unsafe { GetClientRect(hwnd, &mut cr) } == 0 {
        return io_error("window.rect", "GetClientRect 失败");
    }
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut RECT as *mut c_void, 0) }
        == 0
    {
        return io_error("window.rect", "SystemParametersInfoW(SPI_GETWORKAREA) 失败");
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi };
    Response::WindowRect {
        hwnd: hwnd_num(hwnd as RawHandle),
        rect: RectGeo::new(wr.left, wr.top, wr.right - wr.left, wr.bottom - wr.top),
        client: RectGeo::new(cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top),
        work_area: RectGeo::new(wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top),
        dpi,
    }
}

fn io_error(cmd: &str, msg: &str) -> Response {
    Response::Error {
        cmd: cmd.to_string(),
        code: ErrorCode::IoError,
        msg: msg.to_string(),
    }
}

fn dump_surface(dump: &DumpFn, path: Option<String>) -> Response {
    let requested = path.unwrap_or_default();
    match dump(&requested) {
        Ok(bytes) => Response::Dump {
            path: requested,
            bytes,
        },
        Err(e) => Response::Error {
            cmd: "surface.dump".to_string(),
            code: ErrorCode::DumpFailed,
            msg: e,
        },
    }
}

fn write_line(pipe: windows_sys::Win32::Foundation::HANDLE, line: String) -> Result<(), ()> {
    let bytes = line.as_bytes();
    let mut offset: usize = 0;
    while offset < bytes.len() {
        let mut written: u32 = 0;
        let ok = unsafe {
            WriteFile(
                pipe,
                bytes[offset..].as_ptr(),
                (bytes.len() - offset) as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || written == 0 {
            return Err(());
        }
        offset += written as usize;
    }
    let nl = b'\n';
    let mut written: u32 = 0;
    let ok = unsafe { WriteFile(pipe, &nl, 1, &mut written, std::ptr::null_mut()) };
    if ok == 0 || written == 0 {
        Err(())
    } else {
        Ok(())
    }
}

impl Drop for QaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // 自连一下，唤醒可能阻塞在 `ConnectNamedPipe` 上的 accept 线程。
        wake_pipe();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 打开本机管道一次以唤醒阻塞的 accept 线程；失败静默（线程会在下一次 I/O 返回后退出）。
fn wake_pipe() {
    let name: Vec<u16> = PIPE_NAME.encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if !h.is_null() && h != INVALID_HANDLE_VALUE {
        unsafe {
            CloseHandle(h);
        }
    }
}
