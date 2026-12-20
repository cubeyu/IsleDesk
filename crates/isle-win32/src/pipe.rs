//! 命名管道：设置台 ↔ 内核的唯一数据通路。
//!
//! 分工：帧边界、限流、方向、超时全在 `isle-ipc`（可跨平台单测）；这里只管句柄生命周期
//! 与阻塞读写，并把 Win32 错误码按 `isle_core::pipe_io` 的表翻成 `io::ErrorKind` ——
//! 让 `Inbox` 那条「对端走了算 EOF、不算错」的规则真的会被触发。
//!
//! 为什么不做覆盖 IO（`FILE_FLAG_OVERLAPPED`）：当前形态是「一个设置台连一个内核」，
//! 内核侧开一条专用线程阻塞读，读到 EOF 就 `DisconnectNamedPipe` 再挂回去等下一个，
//! UI 线程一次 `ReadFile` 都不用发。覆盖 IO 的代价是在途读必须指向一块活到完成时刻的
//! 缓冲（调用方的 `&[u8]` 不能在"待完成"期间失效），单连接场景是白付的复杂度。
//! 真要做多路广播时再换，换的时候 `Inbox` / `Outbox` 一行都不用改。
//!
//! 安全边界（`docs/进度.md` §5.6.5）：只建一个实例、`PIPE_REJECT_REMOTE_CLIENTS` 挡住
//! 远程客户端、`FILE_FLAG_FIRST_PIPE_INSTANCE` 让「别人先占住这个名字再冒充内核」当场
//! 失败而不是被我们连上去。**同机不同用户的 SID / 完整性级别校验仍未做**（需要
//! `GetNamedPipeClientProcessId` + 进程令牌，标 `TODO(待验证)`），当前依赖默认 DACL。

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_PIPE_BUSY, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use isle_core::pipe_io::{self, ConnectStep, SessionEnd, KERNEL_PIPE};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

/// 单侧缓冲。与 `isle_ipc::DEFAULT_READ_BUF`（8 KiB）对齐：一帧读满不再跨两次系统调用。
pub const PIPE_BUFFER: u32 = 8 * 1024;

/// 读到"没数据"最多容忍多少轮（每轮之间睡 1 ms）。阻塞句柄上应是 0 次。
pub const MAX_IDLE_ROUNDS: u32 = 2_000;

/// 一条连接读完之后的账：交出去多少字节、读了几轮、怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Served {
    pub bytes: usize,
    pub rounds: u32,
    pub end: SessionEnd,
}

/// 一个已打开的管道句柄。既是服务端（`create_server` + `accept`）也是客户端（`connect_client`）。
pub struct Pipe {
    handle: HANDLE,
}

impl Pipe {
    /// 内核侧：建管道并挂上（此时还没有客户端连）。
    ///
    /// 只建一个实例：内核只服务一个设置台，客户端断开后同一个句柄 `disconnect` 再 `accept`
    /// 复用，不需要第二份。`CreateNamedPipeW` 失败时 `INVALID_HANDLE_VALUE` 不等于空指针，
    /// 所以不能用 `is_null` 判。
    pub fn create_server() -> Result<Self, WinError> {
        let path = wide(&server_path()?);
        let handle = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER,
                PIPE_BUFFER,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(WinError::last("CreateNamedPipeW"));
        }
        Ok(Self { handle })
    }

    /// 指定短名建一个实例（测试用；产品路径走 [`Pipe::create_server`]）。
    ///
    /// 名字的校验与拼前缀都走 `isle_core::pipe_io::pipe_path`，和产品那条同一个规则——
    /// 测试里的名字能建、产品建不出，这种差异只会在真机上暴露。
    pub fn create_server_named(name: &str) -> Result<Self, WinError> {
        let path = pipe_io::pipe_path(name).map_err(|_| WinError::unsupported("管道名解不出来"))?;
        let path = wide(&path);
        let handle = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER,
                PIPE_BUFFER,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(WinError::last("CreateNamedPipeW"));
        }
        Ok(Self { handle })
    }

    /// 服务端：阻塞等一个客户端。默认阻塞模式（`PIPE_WAIT`），所以这里会停到有人连上为止
    /// —— 调用方必须自带线程，不许在 UI 线程上直接调。
    pub fn accept(&self) -> Result<(), WinError> {
        let ok = unsafe { ConnectNamedPipe(self.handle, std::ptr::null_mut()) };
        if ok != 0 {
            return Ok(());
        }
        let code = unsafe { GetLastError() };
        match pipe_io::connect_step(code) {
            // 客户端在我们调用 ConnectNamedPipe 之前就连上了：这就是成功，不是错误。
            ConnectStep::Connected => Ok(()),
            // 客户端来了又走：报给上层，由上层决定"重新挂上去"还是"这轮算了"。
            ConnectStep::ClientFled => Err(WinError::new("ConnectNamedPipe", code)),
            _ => Err(WinError::new("ConnectNamedPipe", code)),
        }
    }

    /// 服务端：断开当前客户端，句柄可以接着 `accept` 下一个。
    ///
    /// 客户端已经自己走了时 `DisconnectNamedPipe` 会失败（`ERROR_PIPE_NOT_CONNECTED`），
    /// 这不是问题——句柄状态已经是"断开"，所以这里吞掉错误，只报真正的意外
    /// （句柄无效之类由下一次 `accept` 暴露）。
    pub fn disconnect(&self) {
        unsafe {
            DisconnectNamedPipe(self.handle);
        }
    }

    /// 设置台侧：连内核。管道忙（内核正在服务别的设置台）时按 `timeout_ms` 等。
    ///
    /// 注意 `CreateFileW` 对管道名失败时给 `INVALID_HANDLE_VALUE`，错误码在
    /// `GetLastError`；`ERROR_PIPE_BUSY` 是"等得到"，其它码立刻失败。
    pub fn connect_client(timeout_ms: u32) -> Result<Self, WinError> {
        let path = wide(&server_path()?);
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        loop {
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                return Ok(Self { handle });
            }
            let code = unsafe { GetLastError() };
            let left = deadline.saturating_duration_since(Instant::now());
            if code != ERROR_PIPE_BUSY || left.is_zero() {
                return Err(WinError::new("CreateFileW", code));
            }
            // `WaitNamedPipeW` 自己超时返回 0 不算错：下一轮循环用 deadline 判。
            let wait = u32::try_from(left.as_millis()).unwrap_or(u32::MAX);
            unsafe {
                WaitNamedPipeW(path.as_ptr(), wait);
            }
        }
    }

    /// 原始句柄（`isize`）。给 `GetNamedPipeClientProcessId` 之类的后续校验留的口子。
    pub fn raw_handle(&self) -> RawHandle {
        self.handle as RawHandle
    }

    /// 服务端：把**当前这条连接**读到结束，每读到一段字节就交给 `on_bytes`。
    ///
    /// 只负责"读"，不负责"解"：拆帧、限流、方向在 `isle_ipc`，这里把字节原样递出去。
    /// 收工条件只有一个——`pipe_io::pump` 报出 `SessionEnd`；**别拿"这轮没读到数据"
    /// 当收工**（那是 `Idle`，阻塞句柄上几乎不出现，出现一次就睡 1 ms 再读）。
    ///
    /// 返回即代表这条连接没了（正常关闭 / 协议作废 / 读坏），续挂由调用方按
    /// `pipe_io::ServeLoop` 的决定做：`disconnect()` 之后重新 `accept()`。
    pub fn serve_connection<F>(&self, mut on_bytes: F) -> Served
    where
        F: FnMut(&[u8]),
    {
        let mut buf = [0u8; pipe_io::READ_BUF];
        let mut total = 0usize;
        let mut rounds = 0u32;
        let mut idle_rounds = 0u32;
        let mut reader = self;
        loop {
            rounds += 1;
            let out = pipe_io::pump(&mut reader, &mut buf, &mut on_bytes);
            total += out.bytes;
            if let Some(end) = out.end {
                return Served {
                    bytes: total,
                    rounds,
                    end,
                };
            }
            // 阻塞句柄（PIPE_WAIT）上读到 Idle 说明句柄被改成了非阻塞、或有别的线程
            // 在抢读。睡 1 ms 再试，但不会无限睡：连续空转够多就按读超时结束这条连接，
            // 免得把专用线程永久钉在一个已经没人管的句柄上。
            idle_rounds += 1;
            if idle_rounds > MAX_IDLE_ROUNDS {
                return Served {
                    bytes: total,
                    rounds,
                    end: SessionEnd::Broken(io::ErrorKind::TimedOut),
                };
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// 阻塞读：字节模式下一次 `ReadFile` 返回"此刻有多少给多少"，不会等凑满 buf。
///
/// 对端关闭时返回 FALSE + `ERROR_BROKEN_PIPE`，经判定表变成 `ErrorKind::BrokenPipe`，
/// `Inbox` 据此置 EOF —— 这是本模块唯一必须正确的一件事。
impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        read_handle(self.handle, buf)
    }
}

/// 实际发 `ReadFile` 的那一处（`Pipe` 与 `&Pipe` 共用）。
fn read_handle(handle: HANDLE, buf: &mut [u8]) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let mut read: u32 = 0;
    let ok = unsafe {
        ReadFile(
            handle,
            buf.as_mut_ptr(),
            len,
            &mut read,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io_error("ReadFile"));
    }
    Ok(read as usize)
}

/// 借用句柄也能读：`serve_connection` 要在读的同时把同一个句柄交给回调去写，
/// 又不能同时持有 `&mut`。`HANDLE` 是 `Copy`，句柄本身不随 `Pipe` 的借用变化。
///
/// 两条读路径都必须走 `read_handle`：为了复用而临时构造一个 `Pipe` 再读，
/// 会在临时值析构时 `CloseHandle` 掉真句柄——这行代码写错过一次，所以留着这句话。
impl Read for &Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        read_handle(self.handle, buf)
    }
}

/// 阻塞写。`Outbox::flush` 自己处理"这次只写进去一部分"（游标推进），这里不重试。
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let mut written: u32 = 0;
        let ok = unsafe {
            WriteFile(
                self.handle,
                buf.as_ptr(),
                len,
                &mut written,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io_error("WriteFile"));
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        // 管道不缓存用户态数据，`WriteFile` 返回即进内核缓冲；不额外 `FlushFileBuffers`
        // （那个会等到对端读走，等于把阻塞写变成同步等待，设置台卡死时内核跟着卡）。
        Ok(())
    }
}

/// 完整路径 `\\.\pipe\IsleDesk.Kernel.Ipc`。名字是常量，校验失败只可能是代码写错。
///
/// `pub(crate)`：覆盖模式那套后端（`pipe_async`）用的是同一个名字，两处必须同一个真源。
pub(crate) fn server_path() -> Result<String, WinError> {
    pipe_io::pipe_path(KERNEL_PIPE).map_err(|_| WinError::unsupported("管道名"))
}

/// 把"最近一次系统调用失败"按判定表翻成 `io::Error`（错误码一并带进消息与 source）。
fn io_error(op: &'static str) -> io::Error {
    let e = WinError::last(op);
    io::Error::new(pipe_io::io_kind(e.code), e)
}
