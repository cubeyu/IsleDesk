//! 覆盖 IO 的管道后端：`Host` 那张动作表在真句柄上的那半边。
//!
//! [`crate::pipe`] 走的是阻塞句柄（`accept` 停在 `ConnectNamedPipe` 里、`read` 停在
//! `ReadFile` 里），停止请求打断不了它——只能等对端来字节。这一层改成
//! `FILE_FLAG_OVERLAPPED`：每个在途操作各带一个完成事件，`WaitForMultipleObjects`
//! 同时等「停止事件」和「IO 完成事件」，先亮谁就做什么。决策不在这里：
//! 等到了交给 [`isle_core::pipe_io::AcceptGate`] / [`ReadGate`]，接不接、读不读由
//! [`isle_core::ipc_host::Host`] 定。**这个文件只做系统调用**。
//!
//! ## 与 `Host::Action` 的对应
//!
//! ```text
//! Create         -> PipeAsync::create_server()
//! Connect        -> pipe.issue_connect(&mut accept_op)        -> Host::on_connect(code)
//! WaitAccept(ms) -> wait_io(op.event(), &stop, ms)             -> Host::on_wait(wake)
//! CompleteAccept -> accept_op.result(&pipe)                   -> Host::on_accept_complete(code)
//! CancelAccept   -> accept_op.cancel(&pipe)
//! Reclaim        -> pipe.disconnect()
//! IssueRead      -> pipe.issue_read(&mut read_op)             -> Host::on_read_issued(code)
//! CompleteRead   -> read_op.result(&pipe) + read_op.filled(n) -> Host::on_read_complete(..)
//! CancelRead     -> read_op.cancel(&pipe)
//! IssueWrite     -> write_op.fill(host.next_chunk()) + issue_write -> Host::on_write_issued(code)
//! CompleteWrite  -> write_op.result(&pipe)                    -> Host::on_write_complete(code, n)
//! CancelWrite    -> write_op.cancel(&pipe)
//! WaitIo(ms)     -> wait_io_rw(read, write, &stop, ms)         -> Host::on_wait_io(ready)
//! Disconnect     -> pipe.disconnect()
//! ```
//!
//! ## 三条定死的规矩
//!
//! 1. **缓冲区在途期间不许碰**。`ReadFile` 返回 `ERROR_IO_PENDING` 只代表「内核受理了」，
//!    它随后往你那张缓冲里写。所以读缓冲由 [`ReadOp`] 自己持有，借用接口只给
//!    `filled(n)`（完成之后才调）——调用方拿不到 `&mut`，这条规矩就踩不到。
//! 2. **取消之后必须取结果**。`CancelIoEx` 只是「请求取消」，那次操作仍会完成一次
//!    （取消成功或刚好完成）。不 `result()` 就复用 `OVERLAPPED` / 缓冲，等于让内核往
//!    已经还给别处的内存里写。`Host` 的 `Draining` 阶段就是干这个的，这里保证
//!    `result()` 在取消之后仍然可调、且给的是真实错误码。
//! 3. **句柄数组的顺序是契约**。`[停止, IO 完成]`：下标 0 亮 = 停机。顺序反了会把
//!    「读完了」当成「叫停了」，停机与丢帧都不报错，只是从此一条连接也读不到。
//!
//! ## 这里没有的东西（别以为能用）
//!
//! - **写路径只到编译级**：句柄那一半（[`WriteOp`] / [`PipeAsync::issue_write`]）与决策
//!   那一半（`isle_core::ipc_host` 的 `IssueWrite` / `CompleteWrite` / `WaitIo`）都齐了，
//!   但 `WriteFile` 一次真句柄都没跑过。
//! - **线程接线**：`bins/isled` 里那个 IPC 线程还没起，本模块目前只被 msvc 编译检查。
//! - **SID / 完整性级别校验**：仍是 `crate::pipe` 里那条 `TODO(待验证)`，两套后端都没做。

use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED,
};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForMultipleObjects};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use isle_core::ipc_host::{ready_from_wait, Ready};
use isle_core::pipe_io::{self, Wake};

use crate::error::WinError;
use crate::pipe::{server_path, PIPE_BUFFER};
use crate::registry::wide;
use crate::RawHandle;

/// 一个自动复位的完成事件。
///
/// 必须自动复位：`WaitForMultipleObjects` 等到即把信号吃掉，下一次 `ReadFile` 挂着时
/// 不会因为上一次的残留信号「立刻完成」。
pub struct Event {
    handle: HANDLE,
}

impl Event {
    pub fn new() -> Result<Self, WinError> {
        let handle = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if handle.is_null() {
            return Err(WinError::last("CreateEventW"));
        }
        Ok(Self { handle })
    }

    /// 手动复位事件：置位之后一直亮，直到显式 `ResetEvent`。
    ///
    /// 停止标志必须用它。自动复位的停止事件在第一次等待里就被吃掉，而
    /// `Transport::sleep` 的返回值是 `()`——它没法把「刚才被叫停」告诉宿主，
    /// 于是退避睡眠里收到的那次退出请求就丢了，线程从此退不出来。
    pub fn manual() -> Result<Self, WinError> {
        let handle = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if handle.is_null() {
            return Err(WinError::last("CreateEventW"));
        }
        Ok(Self { handle })
    }

    pub fn handle(&self) -> HANDLE {
        self.handle
    }

    fn clear(&self) {
        unsafe {
            ResetEvent(self.handle);
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// `WaitForMultipleObjects([停止, IO 完成], ms)`，结果直接喂给 `Host::on_wait`。
///
/// 顺序写死在这里，不让调用方自己拼数组：这条顺序反了不报错，只会让「读完了」被判成
/// 「叫停了」。
pub fn wait_io(io: &Event, stop: &Event, ms: u32) -> Wake {
    let handles = [stop.handle(), io.handle()];
    let code = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
    if code == WAIT_FAILED {
        // `WaitForMultipleObjects` 自己失败（句柄无效之类）与「等到超时」不是一回事，
        // 带上错误码让上层能在日志里分清。
        return Wake::Invalid(unsafe { GetLastError() });
    }
    pipe_io::wake_from_wait(code)
}

/// `WaitForMultipleObjects([停止, 读完成, 写完成], ms)`，结果喂给 `Host::on_wait_io`。
///
/// 读与写可以同时在途（`Host` 把等待句柄表从两个扩到三个就是为了这个），所以这里一次
/// 等三个。下标顺序与 `ipc_host::Ready` 一一对应，写死在这里的理由和 `wait_io` 一样：
/// 顺序反了不报错，只会让「读完了」被判成「写完了」，然后两个缓冲区互相串账。
pub fn wait_io_rw(read: &Event, write: &Event, stop: &Event, ms: u32) -> Ready {
    let handles = [stop.handle(), read.handle(), write.handle()];
    let code = unsafe { WaitForMultipleObjects(3, handles.as_ptr(), 0, ms) };
    if code == WAIT_FAILED {
        // 返回码只是个哨兵，真正的错码得另外取（见 `ready_from_wait` 的说明）。
        return Ready::Invalid(unsafe { GetLastError() });
    }
    ready_from_wait(code)
}

/// 一个覆盖操作：`OVERLAPPED` 壳体 + 它的完成事件。accept 与读各持一个，不可混用
/// ——同一个 `OVERLAPPED` 上有两次在途操作时，`CancelIoEx` 取消哪一次是没定义的。
pub struct Op {
    ov: Box<OVERLAPPED>,
    done: Event,
}

impl Op {
    pub fn new() -> Result<Self, WinError> {
        let done = Event::new()?;
        let mut ov: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
        ov.hEvent = done.handle();
        Ok(Self { ov, done })
    }

    /// 发下一次之前清干净：`Internal` / `InternalHigh` 里还留着上一次的状态与字节数，
    /// 不清会被内核当成本次结果。事件也顺手复位，免得上一轮的残留信号让等待立刻返回。
    fn prepare(&mut self) {
        unsafe {
            *self.ov = std::mem::zeroed();
        }
        self.ov.hEvent = self.done.handle();
        self.done.clear();
    }

    /// 等待那次操作完成（或超时）。`stop` 先亮就返回 [`Wake::Stop`]。
    pub fn wait(&self, stop: &Event, ms: u32) -> Wake {
        wait_io(&self.done, stop, ms)
    }

    /// `GetOverlappedResult(…, bWait = 0)`：**不许等**。调用方已经等过了，这里再等一次
    /// 就把「取消后收尾」变成「取消后卡住」。
    ///
    /// 返回 `(错误码, 字节数)`；成功时错误码为 0。取消成功时是
    /// `ERROR_OPERATION_ABORTED`（995），那是正常路径，不是 bug。
    pub fn result(&self, pipe: &PipeAsync) -> (u32, u32) {
        let mut n: u32 = 0;
        let ok = unsafe { GetOverlappedResult(pipe.handle, self.ov.as_ref(), &mut n, 0) };
        let got = if ok != 0 {
            (0, n)
        } else {
            (unsafe { GetLastError() }, n)
        };
        // 同步完成时，内核在 `WriteFile` / `ReadFile` 返回之前就把完成事件点亮了，而这条路
        // 上没有人等过它：信号一直留着，下一次三句柄等待会把它读成「这一侧完成了」，宿主
        // 在那一侧还是 `Idle` 时就炸（第六十六批合进 main 后第一次在真 Windows 上跑，
        // `pipe_driver` 那条健康请求测试就是这么挂的）。`prepare` 只清「发之前」的残留，
        // 清不到「同步完成留下的」，收结果这一处是所有路径都必经的位置，就在这里收掉。
        self.done.clear();
        got
    }

    /// 完成事件本身。三句柄等待（`wait_io_rw`）要它，别处不用。
    pub fn event(&self) -> &Event {
        &self.done
    }

    /// `CancelIoEx`。返回值只是给日志用：手上没有在途操作时它给 995（
    /// `ERROR_NOT_FOUND`），那不代表决策错了，所以**调用方不该据此改道**。
    pub fn cancel(&self, pipe: &PipeAsync) -> u32 {
        let ok = unsafe { CancelIoEx(pipe.handle, self.ov.as_ref()) };
        if ok != 0 {
            0
        } else {
            unsafe { GetLastError() }
        }
    }
}

/// 在途读：**缓冲归自己所有**，所以调用方在 `ERROR_IO_PENDING` 期间拿不到 `&mut`，
/// 「在途复用缓冲区」这种事故在这一层就不成立。
pub struct ReadOp {
    op: Op,
    buf: Box<[u8]>,
}

impl ReadOp {
    /// `cap == 0` 直接 panic：0 字节读在覆盖句柄上永远立刻完成，接上去就是空转。
    pub fn new(cap: usize) -> Result<Self, WinError> {
        assert!(cap > 0, "读缓冲不能是 0 字节");
        Ok(Self {
            op: Op::new()?,
            buf: vec![0u8; cap].into_boxed_slice(),
        })
    }

    pub fn cap(&self) -> usize {
        self.buf.len()
    }

    /// 完成之后取那一段有效字节。`n` 只能来自同一个 `result()`。
    pub fn filled(&self, n: u32) -> &[u8] {
        let n = n as usize;
        assert!(
            n <= self.buf.len(),
            "内核报的字节数 {} 超过缓冲 {}",
            n,
            self.buf.len()
        );
        &self.buf[..n]
    }

    pub fn wait(&self, stop: &Event, ms: u32) -> Wake {
        self.op.wait(stop, ms)
    }

    /// 读完成事件（读写同时在途时 `wait_io_rw` 一起等三个）。
    pub fn event(&self) -> &Event {
        self.op.event()
    }

    pub fn result(&self, pipe: &PipeAsync) -> (u32, u32) {
        self.op.result(pipe)
    }

    pub fn cancel(&self, pipe: &PipeAsync) -> u32 {
        self.op.cancel(pipe)
    }
}

/// 在途写：**缓冲归自己所有，且只在没有在途写时才能换一段**。
///
/// 读那边的事故是「内核往你交出去的缓冲里写」；写这边是反的——内核在途期间一直从这张
/// 缓冲里往外读，你这时候把它改掉，对端收到的就是拼起来的两段字节。所以 [`WriteOp::fill`]
/// 带在途断言，`issue_write` 置位、`result` 清位，谁忘了取结果，下一次 `fill` 当场炸。
pub struct WriteOp {
    op: Op,
    buf: Box<[u8]>,
    len: usize,
    in_flight: bool,
}

impl WriteOp {
    /// `cap` 是一段最多写多少字节（一般给 `isle_core::pipe_io::WRITE_BUF`）。
    pub fn new(cap: usize) -> Result<Self, WinError> {
        assert!(cap > 0, "写缓冲不能是 0 字节");
        Ok(Self {
            op: Op::new()?,
            buf: vec![0u8; cap].into_boxed_slice(),
            len: 0,
            in_flight: false,
        })
    }

    pub fn cap(&self) -> usize {
        self.buf.len()
    }

    /// 这一段准备写多少字节（`fill` 之后、取结果之前有效）。
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 换一段要写的字节（**拷贝进来**：队列那边写出去多少扣多少，缓冲不能借给它）。
    pub fn fill(&mut self, bytes: &[u8]) {
        assert!(
            !self.in_flight,
            "上一次写还没取结果：内核正在从这张缓冲里往外读"
        );
        assert!(!bytes.is_empty(), "0 字节写没有意义，接上去就是空转");
        assert!(
            bytes.len() <= self.buf.len(),
            "要写的 {} 字节超过缓冲 {}",
            bytes.len(),
            self.buf.len()
        );
        self.buf[..bytes.len()].copy_from_slice(bytes);
        self.len = bytes.len();
    }

    pub fn wait(&self, stop: &Event, ms: u32) -> Wake {
        self.op.wait(stop, ms)
    }

    /// 写完成事件（读写同时在途时 `wait_io_rw` 一起等三个）。
    pub fn event(&self) -> &Event {
        self.op.event()
    }

    /// 取结果并解除在途。**取消之后也必须调**（那份完成结果不收走，缓冲就不算还回来）。
    pub fn result(&mut self, pipe: &PipeAsync) -> (u32, u32) {
        let got = self.op.result(pipe);
        self.in_flight = false;
        got
    }

    pub fn cancel(&self, pipe: &PipeAsync) -> u32 {
        self.op.cancel(pipe)
    }
}

/// 内核侧的服务端句柄，覆盖模式。
pub struct PipeAsync {
    handle: HANDLE,
}

impl PipeAsync {
    /// 建管道并挂上（此时还没有客户端连）。与 [`crate::pipe::Pipe::create_server`] 只差
    /// `FILE_FLAG_OVERLAPPED` 一个标志，其余（单实例、字节模式、拒绝远程）一字不改。
    pub fn create_server() -> Result<Self, WinError> {
        let path = wide(&server_path()?);
        Self::create_at(&path)
    }

    /// 指定管道名建一个实例（测试用；产品路径走 [`PipeAsync::create_server`]）。
    ///
    /// 名字只允许是短名，前缀（`\\.\pipe\`）由 [`isle_core::pipe_io::pipe_path`] 补，
    /// 校验也走它——测试里的名字和产品名字必须同一条规则，否则「测试好用、产品建不出」
    /// 这种差异要到真机上才发现。
    pub fn create_server_named(name: &str) -> Result<Self, WinError> {
        let path =
            isle_core::pipe_io::pipe_path(name).map_err(|_| WinError::unsupported("管道名"))?;
        let path = wide(&path);
        Self::create_at(&path)
    }

    /// 建管道的唯一实现：名字差异只在上面的两层。
    fn create_at(path: &[u16]) -> Result<Self, WinError> {
        let handle = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER,
                PIPE_BUFFER,
                0,
                ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(WinError::last("CreateNamedPipeW"));
        }
        Ok(Self { handle })
    }

    /// 接管一个已有句柄（设置台侧 `CreateFileW` 打开的那根）。
    ///
    /// 所有权跟着进来：`Drop` 里会 `CloseHandle`，调用方交出来之后不许再关。
    /// 句柄必须是 `FILE_FLAG_OVERLAPPED` 打开的，否则 `ReadFile` 的完成事件永远
    /// 不会亮，`wait` 会一直等到超时。
    pub fn from_handle(handle: HANDLE) -> Self {
        Self { handle }
    }

    pub fn raw_handle(&self) -> RawHandle {
        self.handle as RawHandle
    }

    /// 断开当前客户端。失败（客户端已走）不改决策，与阻塞版同一口径。
    pub fn disconnect(&self) {
        unsafe {
            DisconnectNamedPipe(self.handle);
        }
    }

    /// 发一次 `ConnectNamedPipe`（覆盖）。
    ///
    /// 返回原始 Win32 码，**不做判定**：`0` = 同步连上、`997` = 挂起、
    /// `535`（`ERROR_PIPE_CONNECTED`）= 客户端先到、本次不产生完成包。三种都合法，
    /// 交给 `Host::on_connect` 分派。
    pub fn issue_connect(&self, op: &mut Op) -> u32 {
        op.prepare();
        let ok = unsafe { ConnectNamedPipe(self.handle, op.ov.as_mut()) };
        if ok != 0 {
            0
        } else {
            unsafe { GetLastError() }
        }
    }

    /// 发一次 `ReadFile`（覆盖）。`lpNumberOfBytesRead` 必须给空指针——覆盖模式下
    /// 字节数只在 `GetOverlappedResult` 里。
    pub fn issue_read(&self, op: &mut ReadOp) -> u32 {
        let ReadOp { op, buf } = op;
        op.prepare();
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                len,
                ptr::null_mut(),
                op.ov.as_mut(),
            )
        };
        if ok != 0 {
            0
        } else {
            unsafe { GetLastError() }
        }
    }

    /// 发一次 `WriteFile`（覆盖）。`lpNumberOfBytesWritten` 同样给空指针——字节数只在
    /// `GetOverlappedResult` 里。
    ///
    /// 返回原始 Win32 码：`0` = 同步写完（仍要去 `result` 取字节数）、`997` = 挂起、
    /// 其余按错处理。判定留给 `isle_core::pipe_io::WriteGate`。
    pub fn issue_write(&self, op: &mut WriteOp) -> u32 {
        assert!(!op.in_flight, "上一次写还没取结果");
        assert!(op.len > 0, "没 fill 就发写：会立刻以 0 字节完成");
        let len = u32::try_from(op.len).unwrap_or(u32::MAX);
        op.op.prepare();
        op.in_flight = true;
        let ok = unsafe {
            WriteFile(
                self.handle,
                op.buf.as_ptr(),
                len,
                ptr::null_mut(),
                op.op.ov.as_mut(),
            )
        };
        if ok != 0 {
            0
        } else {
            unsafe { GetLastError() }
        }
    }
}

impl Drop for PipeAsync {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}
