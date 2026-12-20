//! [`isle_core::ipc_driver::Transport`] 在真命名管道上的实现：动作表最后那一层壳。
//!
//! [`isle_core::ipc_driver::serve`] 会按 `Host` 的动作表一格一格往下转，转到这里就问
//! 「你真去建管道 / 真去发读」；本模块只做系统调用，不判任何码——`0` / `997` / `232`
//! 分别算什么，全在 [`isle_core::pipe_io`] 的判定表里。
//!
//! ## 为什么停止标志必须是手动复位事件
//!
//! 停止请求可能在任何一次等待里到达：等连接、等读、等写、退避睡眠。自动复位事件被
//! `WaitForMultipleObjects` 吃到信号就清零，而 [`Transport::sleep`] 的返回值是 `()`
//! ——它没法把「我刚才是被叫停的」告诉宿主。信号一旦在退避里被吃掉，宿主再等下一次
//! 就是干等：退出请求丢了，线程从此退不出来。所以这里的停止事件用
//! [`Event::manual`]，亮着不放，直到进程结束。
//!
//! ## 为什么 `create` 先把旧句柄扔掉
//!
//! 管道带 `FILE_FLAG_FIRST_PIPE_INSTANCE`：上一个实例的句柄还开着时再建同名管道，
//! 内核直接给 `ERROR_ACCESS_DENIED`（5）。建失败会退避重试，要是重试前不释放旧句柄，
//! 从第二次起每次都失败——看起来像「名字被别的进程占了」，其实是自己占着。
//!
//! ## 这里没有的东西
//!
//! - **SID / 完整性级别校验**：与 [`crate::pipe`] / [`crate::pipe_async`] 同一条
//!   `TODO(待验证)`，没做。
//! - **多实例**：一个管道一个实例（`create_server_named` 里写死 1），第二个客户端要
//!   等前一个断开——`Host` 的 `Reclaim` → 重挂就是干这个的。
//! - **设置台那一侧**：反射端（`ClientSession` 接真句柄）还没写。

use std::ptr;

use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetEvent, WaitForSingleObject};

use isle_core::ipc_driver::Transport;
use isle_core::ipc_host::Ready;
use isle_core::pipe_io::{self, Wake};

use crate::error::WinError;
use crate::pipe::server_path;
use crate::pipe_async::{wait_io_rw, Event, Op, PipeAsync, ReadOp, WriteOp};

/// 真句柄上的 [`Transport`]：一条管道实例 + 三个覆盖操作 + 一个停止事件。
///
/// 三个覆盖操作**不能混用**：同一个 `OVERLAPPED` 上有两次在途操作时，`CancelIoEx`
/// 取消哪一次是没定义的。accept 与读写在协议上本来也不会同时在途，但类型上分开写死
/// 比靠约定可靠。
pub struct PipeTransport {
    /// 管道名（不含 `\\.\pipe\` 前缀）。`create` 才真建，构造时只记名字。
    name: String,
    pipe: Option<PipeAsync>,
    accept: Op,
    read: ReadOp,
    write: WriteOp,
    /// 停止事件，手动复位。见模块文档。
    stop: Event,
    /// 上一次 `read_result` 报的字节数——`filled` 只认它，不自己猜。
    read_n: u32,
}

impl PipeTransport {
    /// 产品口径的管道名（`IsleDesk.Kernel.Ipc`）。
    pub fn new(cap: usize) -> Result<Self, WinError> {
        Self::with_name(cap, server_path()?)
    }

    /// 指定管道名。测试与将来的多实例各自用一个名字，避免撞上真跑着的内核。
    pub fn with_name(cap: usize, name: impl Into<String>) -> Result<Self, WinError> {
        Ok(Self {
            name: name.into(),
            pipe: None,
            accept: Op::new()?,
            read: ReadOp::new(cap)?,
            write: WriteOp::new(pipe_io::WRITE_BUF)?,
            stop: Event::manual()?,
            read_n: 0,
        })
    }

    /// 句柄副本，给另一根线程（退出请求）用。
    ///
    /// 副本与原事件指向同一个内核对象：`raise` 之后本对象这边的等待立刻返回
    /// [`Wake::Stop`] / [`Ready::Stop`]。句柄要复制而不是共享一个 `HANDLE` 值，是因为
    /// 所有权在 `Event` 的 `Drop` 里——两边各持一份，谁先退都不会把别人的句柄关掉。
    pub fn stop_flag(&self) -> Result<StopFlag, WinError> {
        let mut target: HANDLE = ptr::null_mut();
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.stop.handle(),
                GetCurrentProcess(),
                &mut target,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(WinError::last("DuplicateHandle"));
        }
        Ok(StopFlag { handle: target })
    }

    /// 管道是不是已经建起来了（日志与自检用）。
    pub fn has_pipe(&self) -> bool {
        self.pipe.is_some()
    }
}

/// 跨线程的停止标志：一根线程持有 `PipeTransport`，另一根（UI / 退出请求）拿它置位。
pub struct StopFlag {
    handle: HANDLE,
}

// `HANDLE` 在 `windows-sys` 里是裸指针，编译器据此按「指针不许跨线程」处理；可它只是
// 一个不透明令牌——管道 / 事件对象本来就归整个进程共享，`SetEvent` 在哪根线程调都合法，
// 我们也不去解引用它。跨线程置位停止是这一层的存在理由（UI 线程叫停、IPC 线程退），
// 所以这两个 impl 是功能本身，不是给编译器让路。
unsafe impl Send for StopFlag {}
unsafe impl Sync for StopFlag {}

// 同理：`PipeTransport` 里全是句柄与缓冲，没有一个字段绑线程。安全的真正依据是
// 「同一时刻只有一根线程能拿到 `&mut`」——`serve` 整段独占它，等到它被搬进
// `std::thread::spawn` 的闭包（下一批接 accept 线程）时，前一根线程已经不再持有。
unsafe impl Send for PipeTransport {}

impl StopFlag {
    /// 置位。重复调用无副作用（手动复位事件，亮着就是亮着）。
    pub fn raise(&self) {
        unsafe {
            SetEvent(self.handle);
        }
    }
}

impl Drop for StopFlag {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

impl Transport for PipeTransport {
    fn now_ms(&self) -> u64 {
        unsafe { GetTickCount64() }
    }

    fn create(&mut self) -> Result<(), u32> {
        // 先释放旧实例：带 FIRST_PIPE_INSTANCE 的管道在旧句柄还开着时再建，内核给 5。
        self.pipe = None;
        match PipeAsync::create_server_named(&self.name) {
            Ok(pipe) => {
                self.pipe = Some(pipe);
                Ok(())
            }
            Err(e) => Err(e.code),
        }
    }

    fn connect(&mut self) -> u32 {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 Create 先于 Connect：没有管道句柄");
        pipe.issue_connect(&mut self.accept)
    }

    fn wait_accept(&mut self, ms: u32) -> Wake {
        self.accept.wait(&self.stop, ms)
    }

    fn accept_result(&mut self) -> u32 {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CompleteAccept 前有 Create");
        self.accept.result(pipe).0
    }

    fn cancel_accept(&mut self) {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CancelAccept 前有 Create");
        // 返回值只是日志素材：手上一件在途操作都没有时它给 995，不代表决策错了。
        let _ = self.accept.cancel(pipe);
    }

    fn disconnect(&mut self) {
        // 没有管道就没什么可断的（第一次 Create 之前被叫停会走到这里）。
        if let Some(pipe) = self.pipe.as_ref() {
            pipe.disconnect();
        }
    }

    fn issue_read(&mut self) -> u32 {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 IssueRead 前有 Create");
        pipe.issue_read(&mut self.read)
    }

    fn read_result(&mut self) -> (u32, usize) {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CompleteRead 前有 Create");
        let (code, n) = self.read.result(pipe);
        // `filled` 只认这个数：多报会读到上次的旧字节，少报会把帧尾留在缓冲里。
        self.read_n = n;
        (code, n as usize)
    }

    fn filled(&self) -> &[u8] {
        self.read.filled(self.read_n)
    }

    fn cancel_read(&mut self) {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CancelRead 前有 Create");
        let _ = self.read.cancel(pipe);
    }

    fn fill_write(&mut self, bytes: &[u8]) {
        self.write.fill(bytes);
    }

    fn issue_write(&mut self) -> u32 {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 IssueWrite 前有 Create");
        pipe.issue_write(&mut self.write)
    }

    fn write_result(&mut self) -> (u32, usize) {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CompleteWrite 前有 Create");
        let (code, n) = self.write.result(pipe);
        (code, n as usize)
    }

    fn cancel_write(&mut self) {
        let pipe = self
            .pipe
            .as_ref()
            .expect("动作表保证 CancelWrite 前有 Create");
        let _ = self.write.cancel(pipe);
    }

    fn wait_io(&mut self, ms: u32) -> Ready {
        wait_io_rw(self.read.event(), self.write.event(), &self.stop, ms)
    }

    /// 退避睡眠。等的是停止事件：叫停了就立刻回，没叫停就睡满 `ms`。
    ///
    /// 不在这里读返回码——宿主靠下一次等待拿到 `Stop`；停止事件是手动复位的，
    /// 所以这一次吃掉与不吃掉都不影响它再亮。
    fn sleep(&mut self, ms: u32) {
        unsafe {
            WaitForSingleObject(self.stop.handle(), ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use isle_core::ipc_driver::serve;
    use isle_core::ipc_host::Host;
    use isle_ipc::payload::{Request, Response};
    use isle_ipc::{ClientSession, Envelope};

    /// 等管道被建起来再连：服务端 `create` 与客户端 `open` 谁先跑没保证。
    fn open_with_retry(path: &str) -> std::fs::File {
        let t0 = Instant::now();
        loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
            {
                Ok(f) => return f,
                Err(e) => {
                    if t0.elapsed() > Duration::from_secs(3) {
                        panic!("连不上管道 {path}：{e}");
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    #[test]
    fn 真管道上一条健康请求能一路回到客户端() {
        let name = format!("IsleDesk.Selftest.{}.health", std::process::id());
        let path = pipe_io::pipe_path(&name).expect("管道路径合法");
        let mut transport = PipeTransport::with_name(pipe_io::READ_BUF, &name).expect("建传输层");
        let flag = transport.stop_flag().expect("取停止句柄");
        let mut host = Host::new();

        let done = Arc::new(AtomicBool::new(false));
        let client_done = Arc::clone(&done);
        let client = std::thread::spawn(move || {
            let mut pipe = open_with_retry(&path);
            let mut sess = ClientSession::new();
            let env = sess
                .request(Request::Health.encode(), 0)
                .expect("刚连上不是断的");
            let seq = env.seq;
            pipe.write_all(&env.encode()).expect("写请求");

            // 一次读不一定读满一帧（管道是字节流），读到撮合上为止，最多八轮。
            let mut buf = [0u8; 256];
            let mut replies = Vec::new();
            for _ in 0..8 {
                let n = pipe.read(&mut buf).expect("读应答");
                assert!(n > 0, "服务端在回应答之前就把管道关了");
                let out = sess.feed(&buf[..n], 0);
                replies.extend(out.replies);
                if !replies.is_empty() {
                    break;
                }
            }
            client_done.store(true, Ordering::SeqCst);
            (seq, replies)
        });

        // 看门狗：客户端收完工就置停止；最多 6 s 兜底，保证 serve 一定会退。
        let wd_flag = flag;
        let wd_done = Arc::clone(&done);
        let watchdog = std::thread::spawn(move || {
            let t0 = Instant::now();
            while !wd_done.load(Ordering::SeqCst) && t0.elapsed() < Duration::from_secs(6) {
                std::thread::sleep(Duration::from_millis(20));
            }
            wd_flag.raise();
        });

        let mut answered = 0usize;
        let mut responder = |req: &Envelope, host: &mut Host| {
            answered += 1;
            let reply = Envelope::response(req.seq, Response::Ok(b"alive".to_vec()).encode());
            host.queue_frame(&reply.encode()).expect("队列没满");
        };
        let reason = serve(&mut host, &mut transport, &mut responder);

        watchdog.join().expect("看门狗线程不 panic");
        let (seq, replies) = client.join().expect("客户端线程不 panic");

        assert_eq!(answered, 1, "宿主该解出且只解出一条请求");
        assert_eq!(replies.len(), 1, "客户端该撮合上一条应答");
        assert_eq!(replies[0].seq, seq, "应答要回带请求的 seq");
        assert_eq!(
            Response::decode(&replies[0].payload).expect("应答负载能被解出来"),
            Response::Ok(b"alive".to_vec())
        );
        assert!(reason.is_none(), "停止请求走的是 Halt 那条路，不是自决停机");
        assert_eq!(host.sessions(), 1, "一进一退，只该有一次会话");
        assert_eq!(host.written(), replies[0].clone().encode().len() as u64);
        assert_eq!(host.discarded(), 0, "应答写完了就不该有丢弃");
    }

    #[test]
    fn 停止标志从另一根线程置位能把等待打断() {
        let name = format!("IsleDesk.Selftest.{}.stop", std::process::id());
        let mut transport = PipeTransport::with_name(pipe_io::READ_BUF, &name).expect("建传输层");
        let flag = transport.stop_flag().expect("取停止句柄");
        let mut host = Host::new();

        let raiser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            flag.raise();
        });

        let t0 = Instant::now();
        let mut responder = |_: &Envelope, _: &mut Host| {};
        let reason = serve(&mut host, &mut transport, &mut responder);
        let spent = t0.elapsed();
        raiser.join().expect("置位线程不 panic");

        assert!(reason.is_none(), "停止请求走的是 Halt 那条路");
        assert!(
            spent < Duration::from_secs(5),
            "停止请求发出后 {spent:?} 才退：说明有一次等待没被打断（宿主会挂在等连接上）"
        );
        assert_eq!(host.sessions(), 0, "没客户端连上来，不该记账一次会话");
    }
}
