//! 设置台侧的真 `Link`：`CreateFileW` 打开内核那根管道，覆盖读写（第五十七批）。
//!
//! `isle_core::settings_client` 那边只有决策（先查超时再读、超时换 seq 重发），
//! 这里补它底下三个系统调用：**打开、读、写**。两边的分工是硬的——这一层不判
//! 「这条回复对不对」，只报「读到了几个字节 / 现在没数据 / 对端关了 / 错误码」。
//!
//! ## 三条定死的规矩
//!
//! 1. **句柄必须带 `FILE_FLAG_OVERLAPPED`**。不带的话 `ReadFile` 就阻塞在调用里，
//!    `wait_ms` 一点用没有，设置台会在「内核不回」时整窗卡死——这正是这一层存在的
//!    理由（阻塞版 [`crate::pipe`] 是服务端用的，客户端不能照抄）。
//! 2. **取消之后必须取结果**。`CancelIoEx` 只表示「请求取消」，那次操作仍会完成一次；
//!    不 `result()` 就复用同一个 `OVERLAPPED`，等于让内核往已经换用途的内存里写。
//! 3. **一次读的字节不许丢**。`ReadOp` 自己的缓冲固定 8 KiB，而调用方给的 `buf`
//!    可能更小；装不下的尾巴先进 `spare`，下一次读先发它。丢尾巴的表现是「回复永远
//!    解不开」，查起来像协议错，其实在拷贝这一步。
//!
//! ## 没验到
//!
//! 这里只过了 msvc `check` / `clippy --all-targets`（类型与借用对得上）。真管道上
//! 一次往返要 Windows 才能跑；文末那条 `#[ignore]` 之外的测试同样只在 Windows 上编，
//! **从未在真机上执行过**。

use std::ptr;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY,
    GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use isle_core::pipe_io::{self, Wake};
use isle_core::settings_client::{Incoming, Link};

use crate::error::WinError;
use crate::pipe_async::{Event, PipeAsync, ReadOp, WriteOp};
use crate::registry::wide;

/// 读缓冲。与 `isle_core::settings_client::READ_BUF` 同口径（8 KiB）。
pub const CLIENT_BUF: usize = 8 * 1024;

/// 一次写的等待上限，毫秒。管道缓冲 8 KiB、一帧不超过 1 MiB，写不进 2 s 就是对面不读了。
pub const WRITE_WAIT_MS: u32 = 2_000;

/// `CreateFileW` 拿 `ERROR_FILE_NOT_FOUND`（内核还没起）时的重试间隔。
pub const CONNECT_SLEEP_MS: u64 = 20;

/// 这个错码是不是「对端没了」。
///
/// 真机上对端走掉时给的码不止 109：`DisconnectNamedPipe` 之后客户端那次 `ReadFile`
/// 拿到的是 **233**（`ERROR_PIPE_NOT_CONNECTED`），不再有 0 字节那条路。只看 109 的话，
/// 同一件事在这里报成「真错」，`settings_client` 就会把它记成 `Io(233)` 而不是
/// `Closed` —— 状态机看着还在连着，下一次写才炸。判定不另写一套，直接用
/// [`pipe_io::io_kind`] 那张表：那边已经把 109 / 232 / 233 定成了 `BrokenPipe`。
fn gone(code: u32) -> bool {
    pipe_io::io_kind(code) == std::io::ErrorKind::BrokenPipe
}

/// 写侧遇到「对端没了」的码，归成 109 报出去。
///
/// 写失败本来就是要报错的，这里不改成别的语义，只是把同一个事实的几个码收成一个，
/// 否则上层要按 109 / 232 / 233 各写一遍分支。
fn write_err(code: u32) -> i32 {
    if gone(code) {
        pipe_io::ERROR_BROKEN_PIPE as i32
    } else {
        code as i32
    }
}

/// 读侧遇到「对端没了」的码，直接报 `Closed`。
///
/// `Incoming` 里本来就有「对端关了」这一档，同一个事实不该在 0 字节时走 `Closed`、
/// 在 233 时走错误码 —— 两条路的区别只是内核当时肯不肯给 0。
fn read_err(code: u32) -> Result<Incoming, i32> {
    if gone(code) {
        Ok(Incoming::Closed)
    } else {
        Err(code as i32)
    }
}

/// 把读到的一段搬进调用方的 `buf`，装不下的尾巴追加进 `spare`。
///
/// 做成自由函数而不是 `&mut self` 的方法：读缓冲在 `self.read` 里，`filled(n)` 借的是
/// 不可变引用，方法签名会跟 `&mut self.spare` 撞在同一处借用上（`to_vec` 就是在绕这个，
/// 白拷一份）。
fn take(spare: &mut Vec<u8>, bytes: &[u8], buf: &mut [u8]) -> Incoming {
    if buf.len() >= bytes.len() {
        buf[..bytes.len()].copy_from_slice(bytes);
        return Incoming::Bytes(bytes.len());
    }
    let n = buf.len();
    buf.copy_from_slice(&bytes[..n]);
    spare.extend_from_slice(&bytes[n..]);
    Incoming::Bytes(n)
}

/// 有 `ERROR_IO_PENDING` 时等完成事件，结果取决于先亮谁。
enum Pending {
    Done,
    TimedOut,
}

/// 设置台侧的客户端链接。
pub struct PipeLink {
    pipe: PipeAsync,
    read: ReadOp,
    write: WriteOp,
    /// 永不置位的手动事件：`Op::wait` 要一对句柄，客户端没有停止标志，
    /// 给它一个永远不亮的就行（不传 `null`，`WaitForMultipleObjects` 不认空槽）。
    never: Event,
    /// 上一次读多出来、调用方 `buf` 装不下的尾巴。
    spare: Vec<u8>,
}

impl PipeLink {
    /// 按短名连内核那根管道，最多等 `timeout_ms`。
    ///
    /// `ERROR_PIPE_BUSY` 说明实例被别人占着，用 `WaitNamedPipeW` 等它空出来；
    /// `ERROR_FILE_NOT_FOUND` 说明内核还没建，睡 20 ms 再来。两个都是正常路径——
    /// 设置台可能比内核先起来。
    pub fn connect(name: &str, timeout_ms: u32) -> Result<Self, WinError> {
        let path = pipe_io::pipe_path(name).map_err(|_| WinError::unsupported("管道名解不出来"))?;
        let wide_path = wide(&path);
        let start = unsafe { GetTickCount64() };
        let deadline = start.saturating_add(u64::from(timeout_ms));
        loop {
            let handle = unsafe {
                CreateFileW(
                    wide_path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
                return Self::from_handle(handle);
            }
            let code = unsafe { GetLastError() };
            let now = unsafe { GetTickCount64() };
            if now >= deadline {
                return Err(WinError::new("CreateFileW", code));
            }
            match code {
                ERROR_PIPE_BUSY => {
                    let left = (deadline - now).min(u64::from(u32::MAX)) as u32;
                    unsafe {
                        WaitNamedPipeW(wide_path.as_ptr(), left);
                    }
                }
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {
                    std::thread::sleep(std::time::Duration::from_millis(CONNECT_SLEEP_MS));
                }
                _ => return Err(WinError::new("CreateFileW", code)),
            }
        }
    }

    /// 接管一个已经打开的句柄（测试里由客户端线程自己 `CreateFileW`）。
    pub fn from_handle(handle: HANDLE) -> Result<Self, WinError> {
        Ok(Self {
            pipe: PipeAsync::from_handle(handle),
            read: ReadOp::new(CLIENT_BUF)?,
            write: WriteOp::new(CLIENT_BUF)?,
            never: Event::manual()?,
            spare: Vec::new(),
        })
    }

    /// 等一个在途操作。（`Wake::Stop` 在这里不会出现：`never` 永不置位。）
    fn settle(&self, wake: Wake) -> Result<Pending, i32> {
        match wake {
            Wake::Pipe => Ok(Pending::Done),
            Wake::Timeout => Ok(Pending::TimedOut),
            Wake::Invalid(code) => Err(code as i32),
            Wake::Stop => Ok(Pending::Done),
        }
    }
}

impl Link for PipeLink {
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), i32> {
        let mut off = 0;
        while off < bytes.len() {
            let take = (bytes.len() - off).min(self.write.cap());
            self.write.fill(&bytes[off..off + take]);
            let code = self.pipe.issue_write(&mut self.write);
            let n = if code == 0 {
                // 同步写完也要取结果：字节数只在 GetOverlappedResult 里
                let (code, n) = self.write.result(&self.pipe);
                if code != 0 {
                    return Err(write_err(code));
                }
                n
            } else if code == pipe_io::ERROR_IO_PENDING {
                match self.settle(self.write.wait(&self.never, WRITE_WAIT_MS))? {
                    Pending::Done => {
                        let (code, n) = self.write.result(&self.pipe);
                        if code != 0 {
                            return Err(write_err(code));
                        }
                        n
                    }
                    Pending::TimedOut => {
                        // 对面不读了。取消之后照样取结果，否则 OVERLAPPED 还在飞
                        self.write.cancel(&self.pipe);
                        let _ = self.write.result(&self.pipe);
                        return Err(pipe_io::ERROR_SEM_TIMEOUT as i32);
                    }
                }
            } else {
                return Err(write_err(code));
            };
            if n == 0 {
                // 0 字节写成功 = 对面关了但不肯报错，按「管道没了」处理
                return Err(ERROR_NO_DATA as i32);
            }
            off += n as usize;
        }
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], wait_ms: u32) -> Result<Incoming, i32> {
        if buf.is_empty() {
            return Err(ERROR_NO_DATA as i32);
        }
        // 上次读多出来的先发货，不再碰管道；`take` 会把装不下的接着留在 spare 里
        if !self.spare.is_empty() {
            let bytes = std::mem::take(&mut self.spare);
            return Ok(take(&mut self.spare, &bytes, buf));
        }

        let code = self.pipe.issue_read(&mut self.read);
        let n = if code == 0 {
            let (code, n) = self.read.result(&self.pipe);
            if code != 0 {
                return read_err(code);
            }
            n
        } else if code == pipe_io::ERROR_IO_PENDING {
            match self.settle(self.read.wait(&self.never, wait_ms))? {
                Pending::Done => {
                    let (code, n) = self.read.result(&self.pipe);
                    if code != 0 {
                        return read_err(code);
                    }
                    n
                }
                Pending::TimedOut => {
                    self.read.cancel(&self.pipe);
                    let (_code, n) = self.read.result(&self.pipe);
                    // 取消与到达撞车时内核可能已经搬了字节：那批数据是真的，别丢
                    if n > 0 {
                        return Ok(take(&mut self.spare, self.read.filled(n), buf));
                    }
                    // 取消成功（995）与「本来就没数据」在这个上下文里同义：对端还活着，
                    // 只是这段时间没说话。这一层不判码，`Empty` 交给上层去查超时。
                    return Ok(Incoming::Empty);
                }
            }
        } else {
            return read_err(code);
        };

        if n == 0 {
            // 覆盖读给出 0 字节 = 对端关了管道，不是「暂时没数据」
            return Ok(Incoming::Closed);
        }
        Ok(take(&mut self.spare, self.read.filled(n), buf))
    }

    fn now_ms(&self) -> u64 {
        unsafe { GetTickCount64() }
    }

    fn sleep(&mut self, ms: u32) {
        std::thread::sleep(std::time::Duration::from_millis(u64::from(ms)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// 起一根真管道（服务端在后台线程里），返回短名。
    ///
    /// `Pipe` 里的 `HANDLE` 不是 `Send`，所以句柄不跨线程传：名字进线程、由那个线程
    /// 自己建。主线程靠 `PipeLink::connect` 自带的 20 ms 重试等它就位。
    fn spawn_server(tag: &str) -> (String, std::thread::JoinHandle<()>) {
        let name = format!("IsleDesk.Test.{tag}.{}", std::process::id());
        let owned = name.clone();
        let t = std::thread::spawn(move || {
            let mut server = match crate::pipe::Pipe::create_server_named(&owned) {
                Ok(p) => p,
                Err(_) => return,
            };
            if server.accept().is_err() {
                return;
            }
            let mut got = [0u8; 4];
            if server.read_exact(&mut got).is_err() {
                return;
            }
            let _ = server.write_all(b"pong");
            let _ = server.write_all(b"0123456789");
            std::thread::sleep(std::time::Duration::from_millis(300));
        });
        (name, t)
    }

    /// 真管道上一条往返。**只在 Windows 编译，从未在真机上执行过**。
    #[test]
    fn 真管道上一句往返() {
        let (name, t) = spawn_server("Link");
        let mut link = PipeLink::connect(&name, 3_000).expect("连上");
        link.write_all(b"ping").expect("写 ping");
        let mut buf = [0u8; 4];
        let mut got = Vec::new();
        for _ in 0..8 {
            match link.read(&mut buf, 500).expect("读") {
                Incoming::Bytes(n) => {
                    got.extend_from_slice(&buf[..n]);
                    if got.len() >= 4 {
                        break;
                    }
                }
                Incoming::Empty => continue,
                Incoming::Closed => break,
            }
        }
        assert_eq!(&got[..], b"pong");
        let _ = t.join();
    }

    /// 小 `buf` 不丢字节：尾巴留在 `spare`，下一轮先发。
    #[test]
    fn 小缓冲不丢尾巴() {
        let (name, t) = spawn_server("Spare");
        let mut link = PipeLink::connect(&name, 3_000).expect("连上");
        link.write_all(b"ping").expect("写 ping");
        let mut one = [0u8; 1];
        let mut all = Vec::new();
        for _ in 0..80 {
            match link.read(&mut one, 200).expect("读") {
                Incoming::Bytes(1) => {
                    all.extend_from_slice(&one[..1]);
                    if all.len() == 14 {
                        break;
                    }
                }
                Incoming::Bytes(_) | Incoming::Empty => continue,
                Incoming::Closed => break,
            }
        }
        assert_eq!(&all[..], b"pong0123456789");
        let _ = t.join();
    }

    /// 名字不存在时按 `timeout_ms` 收手，不会永远转。
    #[test]
    fn 名字不存在时到点就报错() {
        let name = format!("IsleDesk.Test.Nobody.{}", std::process::id());
        match PipeLink::connect(&name, 200) {
            Ok(_) => panic!("没有这根管道，不该连上"),
            Err(e) => {
                assert_eq!(e.op, "CreateFileW");
                assert_eq!(e.code, ERROR_FILE_NOT_FOUND);
            }
        }
    }

    /// 断连码归口：109 / 232 / 233 是同一件事，别的码不是。
    ///
    /// 真机上「对端关掉读侧」给的是 233，不是 109 —— 这条测试把那张表钉住，不再靠
    /// 「Windows 大概给 109」这种印象写分支。
    #[test]
    fn 断连码归口() {
        for code in [pipe_io::ERROR_BROKEN_PIPE, ERROR_NO_DATA, 233] {
            assert!(gone(code), "{code} 该算对端没了");
            assert_eq!(write_err(code), pipe_io::ERROR_BROKEN_PIPE as i32);
            assert!(matches!(read_err(code), Ok(Incoming::Closed)));
        }
        for code in [
            0,
            pipe_io::ERROR_OPERATION_ABORTED,
            pipe_io::ERROR_SEM_TIMEOUT,
        ] {
            assert!(!gone(code), "{code} 不是对端没了");
            assert_eq!(write_err(code), code as i32);
            assert_eq!(read_err(code).unwrap_err(), code as i32);
        }
    }

    /// 对端关掉之后读侧报 `Closed`，不是空转。
    #[test]
    fn 对端关掉读侧报断开() {
        let name = format!("IsleDesk.Test.Bye.{}", std::process::id());
        let owned = name.clone();
        let t = std::thread::spawn(move || {
            if let Ok(server) = crate::pipe::Pipe::create_server_named(&owned) {
                if server.accept().is_ok() {
                    server.disconnect();
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        });
        let mut link = PipeLink::connect(&name, 3_000).expect("连上");
        let mut buf = [0u8; 8];
        let mut closed = false;
        for _ in 0..20 {
            match link.read(&mut buf, 200).expect("读") {
                Incoming::Closed => {
                    closed = true;
                    break;
                }
                Incoming::Empty | Incoming::Bytes(_) => continue,
            }
        }
        assert!(closed, "对端断开后应报 Closed");
        let _ = t.join();
    }
}
