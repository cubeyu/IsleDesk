//! 管道服务端的**会话宿主**：一条连接怎么来、谁来解它的字节、往它回什么、断了怎么收尾。
//!
//! 这一层是调用方（内核的 IPC 线程）唯一需要照着写循环的东西：它把 [`AcceptGate`]（等连接
//! 怎么被打断）、[`ReadGate`]（读怎么被打断）、[`WriteGate`]（写怎么被打断）、
//! [`ServeLoop`]（失败退避策略）和 [`Outbox`]（出站字节怎么记账）合成一串**单步动作**。
//!
//! 本模块**不碰句柄、不睡觉、不读时钟**：`next_action()` 只回答「下一步干什么」，真正调
//! `CreateNamedPipeW` / `ConnectNamedPipe` / `ReadFile` / `WriteFile` /
//! `WaitForMultipleObjects` / `thread::sleep` 的是调用方。所以整个决策在 Linux CI 上可以
//! 逐动作单测，不必等真机。
//!
//! ## 四条定死的规矩
//!
//! 1. **一条连接一个 `ServerSession`，连接结束即丢**。解帧缓冲是连接级状态：上一个
//!    客户端发到一半的帧如果留到下一条连接，下一个客户端的字节就会被当成那半帧的续尾
//!    去解——轻则坏魔数让这条本来干净的连接整条作废（把好客户端踢掉），重则在字节恰好
//!    对齐时拼出一条没头没尾的「请求」。**不跨连接，是唯一不会误判的写法**。
//! 2. **出站队列也是连接级的**。应答里带 `seq`，那是上一条连接的序号；断开后把剩下的字节
//!    喂给下一个客户端，等于凭空发一条它没问过的应答。所以断开时队列清零并记进
//!    `discarded`（[`Host::discarded`]），不是悄悄留着。
//! 3. **先 `Disconnect` 再 `Connect`**。一个管道实例只有一个名额，不断开就接不上下一个；
//!    顺序反了在真机上表现为 `ConnectNamedPipe` 立刻报错。
//! 4. **停止是终态**。所有停机路径都收敛到「把手上的 IO 收干净 → `Disconnect` → `Halt`」：
//!    不再发读、不再发写、不再接新连接、不再建管道。
//!
//! ## 调用方要写的样子
//!
//! ```text
//! let mut host = Host::new();
//! loop {
//!     match host.next_action() {
//!         Create          => match pipe_create() { Ok(p) => { pipe = p; host.on_created() }
//!                                                 Err(code) => host.on_create_failed(code) },
//!         Connect         => host.on_connect(connect_named_pipe(&pipe)),
//!         WaitAccept(ms)  => host.on_wait(wait_accept_or_stop(&accept_event, &stop, ms)),
//!         CompleteAccept  => host.on_accept_complete(get_overlapped_result(&pipe, &accept_ov)),
//!         CancelAccept    => cancel_io_ex(&pipe, &accept_ov),
//!         Reclaim         => disconnect_named_pipe(&pipe),
//!         IssueRead       => host.on_read_issued(read_file(&pipe, read_op.buf(), &read_ov)),
//!         CompleteRead    => { let (code, n) = read_result(&pipe, &read_ov);
//!                              let out = host.on_read_complete(code, read_op.filled(n), now_ms());
//!                              dispatch(out.frames) }
//!         CancelRead      => cancel_io_ex(&pipe, &read_ov),
//!         IssueWrite      => { write_op.fill(host.next_chunk());
//!                              host.on_write_issued(write_file(&pipe, &write_op)) }
//!         CompleteWrite   => { let (code, n) = write_result(&pipe, &write_ov);
//!                              host.on_write_complete(code, n as usize) }
//!         CancelWrite     => cancel_io_ex(&pipe, &write_ov),
//!         Disconnect      => disconnect_named_pipe(&pipe),
//!         Wait(ms)        => { sleep_interruptibly(ms); host.on_waited() }
//!         Stop(reason)    => { report(reason); break }
//!         Halt            => break,
//!     }
//! }
//! ```
//!
//! 三处容易写错的地方写在这里，不等真机上踩：
//!
//! - **`CancelAccept` / `CancelRead` / `CancelWrite` / `Reclaim` / `Disconnect` 没有可用的
//!   返回值**（`CancelIoEx` 对手上没东西的句柄返回 995 是常态；`DisconnectNamedPipe` 失败
//!   也不改决策），这五个动作给完就自动往前走一步，调用方执行完直接问下一次。
//! - **其余动作都必须回来报结果**，尤其 `CompleteAccept` / `CompleteRead` /
//!   `CompleteWrite`：字节数与错误码只从 `GetOverlappedResult` 来，跳过去就等于让内核
//!   继续往缓冲区里写。
//! - **两组等待不是一回事**：`WaitAccept` 等的是 `[停止, accept 完成]`（两个句柄），
//!   `WaitIo` 等的是 `[停止, 读完成, 写完成]`（三个句柄）。下标顺序是这一层与调用方的
//!   契约，见 [`ready_from_wait`]；把两组弄混，读的完成事件会被当成写的来结账。
//! - **请求只从 `on_read_complete` 的返回值出来**。它不是可以丢掉的回调结果：里面是这个
//!   循环收到的东西，丢一次就是一条没人应答的请求。空 `Outcome`（这一次没解出帧、或者
//!   正处在收尾）是常态，不是异常。
//!
//! `Wait(ms)` 睡的是调用方；睡完调 `on_waited()`。这样停止请求在退避期间也能立刻生效。

use std::io;

use crate::pipe_io::{
    io_kind, AcceptGate, GateStep, IoStep, ReadGate, ServeLoop, SessionEnd, Step, StopReason, Wake,
    WriteGate, WriteStep, READ_BUF, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT, WRITE_BUF,
};
use isle_ipc::{Outbox, Outcome, QueueError, ServerSession};

/// `WaitForMultipleObjects` 一次最多等多久再回来问一句（毫秒）。
///
/// 不是性能参数：停止事件本身就在等待句柄数组里，理论上可以 `INFINITE`。留一个上限是
/// 防「停止请求不是通过事件送进来的」这种用法——真要这么用，最多晚这么久也会被看见。
pub const DEFAULT_WAIT_MS: u32 = 500;

/// 一次「三句柄等待」里谁先亮。
///
/// 下标顺序与 [`Host::next_action`] 的 `WaitIo` 一一对应：
/// `[停止 = 0, 读完成 = 1, 写完成 = 2]`。`WaitForMultipleObjects` 返回的是
/// `WAIT_OBJECT_0 + 下标`，所以这个映射是**位置契约**，不是猜测。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    /// 停止事件。
    Stop,
    /// 读的完成事件。
    Read,
    /// 写的完成事件。
    Write,
    /// 这一轮谁也没好。
    Timeout,
    /// `WaitForMultipleObjects` 自己失败（句柄无效之类）。带的是 `GetLastError`。
    Invalid(u32),
}

/// 把 `WaitForMultipleObjects` 的原始返回码翻成 [`Ready`]。
///
/// `WAIT_FAILED` 的**错误码不在返回码里**（返回码只是一个 `0xFFFF_FFFF` 的哨兵），调用方
/// 要另外取 `GetLastError()` 再自己包成 [`Ready::Invalid`]。
pub fn ready_from_wait(code: u32) -> Ready {
    match code {
        WAIT_OBJECT_0 => Ready::Stop,
        c if c == WAIT_OBJECT_0 + 1 => Ready::Read,
        c if c == WAIT_OBJECT_0 + 2 => Ready::Write,
        WAIT_TIMEOUT => Ready::Timeout,
        c if c == WAIT_FAILED => Ready::Invalid(WAIT_FAILED),
        c => Ready::Invalid(c),
    }
}

/// 宿主要调用方做的下一件事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `CreateNamedPipeW` 建管道（必须带 `FILE_FLAG_OVERLAPPED`）。
    Create,
    /// `ConnectNamedPipe`，同步返回 0 / `ERROR_PIPE_CONNECTED` / `ERROR_IO_PENDING`。
    Connect,
    /// `WaitForMultipleObjects([停止事件, accept 完成事件], ms)`，结果交给 [`Host::on_wait`]。
    WaitAccept(u32),
    /// `GetOverlappedResult`（accept 那个覆盖结构），结果交给 [`Host::on_accept_complete`]。
    CompleteAccept,
    /// `CancelIoEx(handle, &accept_ov)`。
    CancelAccept,
    /// 连接其实已经建好、但停止也到了：`DisconnectNamedPipe` 撤回来，别留假会话。
    Reclaim,
    /// `ReadFile(handle, buf, NULL, NULL, &read_ov)`。
    IssueRead,
    /// `GetOverlappedResult`（read 那个覆盖结构），结果交给 [`Host::on_read_complete`]。
    CompleteRead,
    /// `CancelIoEx(handle, &read_ov)`。
    CancelRead,
    /// `WriteFile(handle, buf, NULL, NULL, &write_ov)`。要写的字节用 [`Host::next_chunk`] 取。
    IssueWrite,
    /// `GetOverlappedResult`（write 那个覆盖结构），结果交给 [`Host::on_write_complete`]。
    CompleteWrite,
    /// `CancelIoEx(handle, &write_ov)`。
    CancelWrite,
    /// `WaitForMultipleObjects([停止事件, 读完成事件, 写完成事件], ms)`，结果交给
    /// [`Host::on_wait_io`]。
    WaitIo(u32),
    /// `DisconnectNamedPipe`。断开之后宿主自己决定重挂还是收工。
    Disconnect,
    /// 睡这么多毫秒（退避），醒来调 [`Host::on_waited`]。
    Wait(u32),
    /// 别再转了，把这个理由报上去。
    Stop(StopReason),
    /// 收到停止请求（或已经无事可做）：调用方应退出线程。
    Halt,
}

/// 宿主当前停在哪一步。
///
/// 连接在的时候（`Serving` / `Teardown`）读与写的进度不在这里，而各由 `r` / `w`
/// 两个 [`Io`] 记——一个 `Stage` 装不下两个同时在途的 IO。
///
/// `Backoff` 用 `resume` 记住睡完干什么；`Disconnect` 用 `retry` 记住断开之后干什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    Connect,
    AcceptWait,
    AcceptDone,
    AcceptCancel,
    AcceptDrain,
    Reclaim,
    /// 有一条活连接：读、写各自按 `r` / `w` 走。
    Serving,
    /// 会话已经丢了，正在把手上的 IO 收干净；收干净就 `Disconnect`。
    Teardown,
    Disconnect,
    Backoff,
    Stop,
    Halt,
}

/// 一侧（读或写）走到哪了。与门的状态不重复记账：门的 `IoState` / `WriteState` 说"门自己
/// 在哪"，这里只说"下一步要调哪个动作"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Io {
    /// 这一侧没有在途 IO。
    Idle,
    /// 该发（`IssueRead` / `IssueWrite`）。
    Issue,
    /// 已经交给内核，去等。
    Wait,
    /// 等回来了，该取 `GetOverlappedResult`。
    Done,
    /// 停止已到，该取消。
    Cancel,
    /// 取消发出了，该取那次收尾的结果。
    Drain,
}

/// 管道服务端的会话宿主。
#[derive(Debug)]
pub struct Host {
    policy: ServeLoop,
    /// 当前连接的解帧状态机；没连接时为 `None`（见模块文档第 1 条）。
    session: Option<ServerSession>,
    /// 等连接那一步的决策核心。
    accept: AcceptGate,
    /// 读这一步的决策核心。
    read: ReadGate,
    /// 写这一步的决策核心。
    write: WriteGate,
    /// 出站字节（应答 / 事件）。断开即清零，见模块文档第 2 条。
    out: Outbox,
    stage: Stage,
    r: Io,
    w: Io,
    /// `Backoff` 睡完回哪一步。
    resume: Stage,
    /// `Backoff` 睡多久。
    backoff_ms: u32,
    /// `Disconnect` 之后干什么：`None` 就是收工；`Some((哪一步, 睡多久))`。
    retry: Option<(Stage, u32)>,
    wait_ms: u32,
    halting: bool,
    stopped: Option<StopReason>,
    sessions: u64,
    frames: u64,
    dropped: u64,
    bytes: u64,
    written: u64,
    discarded: u64,
}

impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}

impl Host {
    /// 默认策略（`ServeLoop::new()`：50 ms 起翻倍到 2 s，连续 30 次算一直不行）。
    pub fn new() -> Self {
        Self::with_policy(ServeLoop::new())
    }

    /// 指定续挂策略。起始状态：还没有管道，第一步就是建。
    pub fn with_policy(policy: ServeLoop) -> Self {
        Self {
            policy,
            session: None,
            accept: AcceptGate::new(),
            read: ReadGate::new(READ_BUF),
            write: WriteGate::new(),
            out: Outbox::new(),
            stage: Stage::Create,
            r: Io::Idle,
            w: Io::Idle,
            resume: Stage::Create,
            backoff_ms: 0,
            retry: None,
            wait_ms: DEFAULT_WAIT_MS,
            halting: false,
            stopped: None,
            sessions: 0,
            frames: 0,
            dropped: 0,
            bytes: 0,
            written: 0,
            discarded: 0,
        }
    }

    /// 改一次最多等多久（默认 [`DEFAULT_WAIT_MS`]）。
    pub fn with_wait_ms(mut self, ms: u32) -> Self {
        assert!(ms > 0, "等待上限不能是 0：那会变成忙轮询");
        self.wait_ms = ms;
        self
    }

    /// 请求停止。终态：之后所有路径收敛到「收干净 → `Disconnect` → `Halt`」。
    ///
    /// 在途的 accept / read / write 不会被丢下：三道门各自回答「现在怎么停」，取消与收尾
    /// 照常发出来（这是三道门存在的全部理由）。
    pub fn request_stop(&mut self) {
        if self.halting {
            return;
        }
        self.halting = true;
        match self.stage {
            // 手里没有在途 IO：直接收工。
            Stage::Create | Stage::Backoff | Stage::Halt => self.stage = Stage::Halt,
            // 已经停了（有理由要报）：保持，别把理由吞掉。
            Stage::Stop => {}
            // 已经断开中：`after_disconnect()` 看见 `halting` 会回 `Halt`。
            Stage::Disconnect | Stage::Reclaim => {}
            // 接那一侧在途：让门去取消。
            Stage::Connect
            | Stage::AcceptWait
            | Stage::AcceptDone
            | Stage::AcceptCancel
            | Stage::AcceptDrain => {
                let step = self.accept.stop_requested();
                self.apply_accept(step);
            }
            // 连接在：会话立刻丢（不再往解码器里塞字节），两侧在途的 IO 收干净再断开。
            Stage::Serving => {
                self.session = None;
                self.retry = None;
                self.stage = Stage::Teardown;
                self.stop_read();
                self.stop_write();
            }
            // 正在收尾：两侧都已经在取消流程里了。
            Stage::Teardown => {}
        }
    }

    /// 下一步。
    ///
    /// 走到 `Halt` 之后恒回 `Halt`；没停却无事可做同样回 `Halt`（不会带着半状态转圈）。
    pub fn next_action(&mut self) -> Action {
        match self.stage {
            Stage::Create => Action::Create,
            Stage::Connect => Action::Connect,
            Stage::AcceptWait => Action::WaitAccept(self.wait_ms),
            Stage::AcceptDone | Stage::AcceptDrain => Action::CompleteAccept,
            // 一次性动作：没有可用返回值，给完就往前走。
            Stage::AcceptCancel => {
                self.stage = Stage::AcceptDrain;
                Action::CancelAccept
            }
            Stage::Reclaim => {
                self.stage = Stage::Halt;
                Action::Reclaim
            }
            Stage::Serving | Stage::Teardown => self.io_action(),
            Stage::Disconnect => {
                self.stage = self.after_disconnect();
                Action::Disconnect
            }
            // 不退台阶：睡完由 `on_waited` 推进，重复问只是再问一次睡多久。
            Stage::Backoff => Action::Wait(self.backoff_ms),
            Stage::Stop => Action::Stop(
                self.stopped
                    .expect("Stage::Stop 一定有理由：只有 apply_step / close_session 会进这里"),
            ),
            Stage::Halt => Action::Halt,
        }
    }

    /// 管道建好了：去接客户端（门的 `arm`）。
    pub fn on_created(&mut self) {
        self.expect(Stage::Create);
        self.arm_accept();
    }

    /// `CreateNamedPipeW` 失败（`code` 是 `GetLastError`）。
    pub fn on_create_failed(&mut self, code: u32) {
        self.expect(Stage::Create);
        let step = self.policy.after_create_error(code);
        self.apply_step(step, Stage::Create);
    }

    /// `ConnectNamedPipe` 同步返回（`code` 是 `GetLastError`：0 / 535 / 997 / …）。
    pub fn on_connect(&mut self, code: u32) {
        self.expect(Stage::Connect);
        let step = self.accept.on_connect(code);
        self.apply_accept(step);
    }

    /// 两个句柄（`[停止, accept 完成]`）的等待回来了：谁先亮的。
    ///
    /// 若停止请求已经先走 [`Host::request_stop`] 把门挪进取消流程，而这次等待又刚好报
    /// `Wake::Stop`，这里静默忽略——同一件事报两遍不该炸。别的时候位次对不上就当场炸。
    pub fn on_wait(&mut self, wake: Wake) {
        match self.stage {
            Stage::AcceptWait => {
                let step = self.accept.on_wake(wake);
                self.apply_accept(step);
            }
            other if self.halting => {
                let _ = other;
            }
            other => panic!("on_wait 只能在等 accept 时调，当前是 {other:?}"),
        }
    }

    /// 三个句柄（`[停止, 读完成, 写完成]`）的等待回来了：谁先亮的。
    ///
    /// 读与写可以同时在途——这正是这一层要把等待句柄表从两个扩到三个的理由。
    pub fn on_wait_io(&mut self, ready: Ready) {
        match ready {
            Ready::Read => {
                if self.r == Io::Wait {
                    let step = self.read.on_wake(Wake::Pipe);
                    self.apply_read(step);
                } else if !self.halting {
                    panic!("读的完成事件亮了，但读那一侧不在等（{:?}）", self.r);
                }
            }
            Ready::Write => {
                if self.w == Io::Wait {
                    let step = self.write.on_wake(Wake::Pipe);
                    self.apply_write(step);
                } else if !self.halting {
                    panic!("写的完成事件亮了，但写那一侧不在等（{:?}）", self.w);
                }
            }
            // 超时：两侧都还在等，什么都不用做。
            Ready::Timeout => {}
            // 停止事件亮了却没走过 `request_stop`（调用方直接把外部事件塞进了数组）：
            // 当成停止请求收下，别把这一轮吞掉转成忙轮询。
            Ready::Stop => {
                if !self.halting {
                    self.request_stop();
                }
            }
            Ready::Invalid(code) => {
                if self.r == Io::Wait {
                    let step = self.read.on_wake(Wake::Invalid(code));
                    self.apply_read(step);
                }
                if self.w == Io::Wait {
                    let step = self.write.on_wake(Wake::Invalid(code));
                    self.apply_write(step);
                }
            }
        }
    }

    /// accept 那个覆盖结构的结果（`code` 是 `GetOverlappedResult` 的 `GetLastError`）。
    pub fn on_accept_complete(&mut self, code: u32) {
        match self.stage {
            Stage::AcceptDone | Stage::AcceptDrain => {
                let step = self.accept.on_complete(code);
                self.apply_accept(step)
            }
            other => {
                panic!("on_accept_complete 只能在 AcceptDone / AcceptDrain 调，当前是 {other:?}")
            }
        }
    }

    /// `ReadFile` 返回了（`code` 是 `GetLastError`：0 / 997 / …）。
    pub fn on_read_issued(&mut self, code: u32) {
        assert_eq!(self.r, Io::Issue, "不在发读的位次上报了读的结果");
        let step = self.read.on_issue(code);
        self.apply_read(step);
    }

    /// read 那个覆盖结构的结果。`bytes` 必须是**这次实际收到的那一段**（`&buf[..n]`）。
    ///
    /// 这是唯一会把字节交给解码器的地方：叫停之后到的字节（`Draining` 收尾）在这里被丢
    /// 掉，不会漏进会话，也不记字节数。
    ///
    /// **解出来的帧从返回值交出去**——这是调用方拿到请求的唯一入口。以前这里把
    /// [`Outcome`] 就地丢掉，只留下 `frames()` 一个总数：宿主自己知道「收到过 3 条请求」，
    /// 却没法告诉任何人那 3 条是什么，总装线接上去也只能是一条只读不应的管道。
    ///
    /// 一次读可能解出零条、一条或多条（对端连着发、或上一次的半帧这次补齐）。收尾阶段
    /// （叫停后取那次取消的结果）一律回空，`dropped` 也恒 0：那段字节根本没进会话。
    pub fn on_read_complete(&mut self, code: u32, bytes: &[u8], now_ms: u64) -> Outcome {
        assert!(
            matches!(self.r, Io::Done | Io::Drain),
            "不在取读结果的位次上报了读的完成（{:?}）",
            self.r
        );
        let step = self.read.on_complete(code, bytes.len());
        match step {
            IoStep::Deliver(n) => {
                assert_eq!(
                    n,
                    bytes.len(),
                    "门报的字节数必须等于调用方给的那一段：多给少给都是接线写错"
                );
                let out = self.feed(bytes, now_ms);
                self.r = Io::Idle;
                self.arm_read();
                out
            }
            other => {
                self.apply_read(other);
                Outcome::default()
            }
        }
    }

    /// `WriteFile` 返回了（`code` 是 `GetLastError`：0 / 997 / …）。
    pub fn on_write_issued(&mut self, code: u32) {
        assert_eq!(self.w, Io::Issue, "不在发写的位次上报了写的结果");
        let step = self.write.on_issue(code);
        self.apply_write(step);
    }

    /// write 那个覆盖结构的结果。`written` 是它报的字节数。
    ///
    /// 这里是**唯一给写出去的字记账**的地方：`Written` / `StopNow` / `Failed` 三条路都
    /// 要按 `written` 从队列里扣，少扣一次就是线上的重复帧。
    pub fn on_write_complete(&mut self, code: u32, written: usize) {
        assert!(
            matches!(self.w, Io::Done | Io::Drain),
            "不在取写结果的位次上报了写的完成（{:?}）",
            self.w
        );
        let step = self.write.on_complete(code, written);
        self.apply_write(step);
    }

    /// 退避睡完了：接着做原来那一步。
    ///
    /// 睡觉期间被叫停的话，这里已经没活可干，静默收下即可（否则「叫停」会变成一个必须
    /// 记住的时序陷阱）。
    pub fn on_waited(&mut self) {
        if self.stage == Stage::Backoff {
            let next = self.resume;
            self.go(next, 0);
        } else {
            assert!(self.halting, "on_waited 只在退避时调（叫停打断退避除外）");
        }
    }

    // ---- 出站 ----

    /// 排一帧应答/事件进去，连接上就发。
    ///
    /// 没有连接时也可以排（字节先压着，接上就发）；队列满了是背压，由调用方决定丢掉还是
    /// 断开——这一层不替它决定（与 [`Outbox`] 的规矩一致）。
    pub fn queue_frame(&mut self, frame: &[u8]) -> Result<(), QueueError> {
        self.out.queue(frame)?;
        self.pump_write();
        Ok(())
    }

    /// 下一次 `WriteFile` 该写哪一段（最多 [`WRITE_BUF`] 字节）。
    ///
    /// 借出的是队列队头那一段，**不记账**；写完把 `GetOverlappedResult` 报的字节数交给
    /// [`Host::on_write_complete`]，扣账在那里发生。
    ///
    /// 长度还得受**写门已经 arm 的那一段**约束，不能只看队列现在有多长：`arm` 之后
    /// `queue_frame` 还会往队尾追加，`pending` 于是变大，按它取会把后面刚排进来的帧也
    /// 一并发出去。功能上不算错（那些字节迟早要发），但写门按「一笔写 ≤ arm 的长度」
    /// 记账，多报会让 `written <= len` 那条断言当场响——**第五十一批接上执行层时就是这么
    /// 被逮住的**：两条应答一次排队，队头借出 38 字节，而门只 arm 了 19。
    pub fn next_chunk(&self) -> &[u8] {
        let n = self.out.pending().min(self.write.chunk()).min(WRITE_BUF);
        &self.out.peek()[..n]
    }

    /// 队里还压着多少字节没发出去。
    pub fn pending_out(&self) -> usize {
        self.out.pending()
    }

    /// 累计真写出去的字节数。
    pub fn written(&self) -> u64 {
        self.written
    }

    /// 累计因为连接断开而丢掉的字节数（队列清零时记的账）。
    pub fn discarded(&self) -> u64 {
        self.discarded
    }

    // ---- 解帧与统计 ----

    /// 喂一段管道读到的字节，解出的帧原样返回。
    ///
    /// 正常路径由 [`Host::on_read_complete`] 内部调用；单独开着是给「没有连接」这种收尾
    /// 缝隙用的（读循环结束与会话结束之间可能差一拍），真走了也不崩。
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) -> Outcome {
        self.bytes += bytes.len() as u64;
        let Some(session) = self.session.as_mut() else {
            return Outcome::default();
        };
        let out = session.feed(bytes, now_ms);
        self.frames += out.frames.len() as u64;
        self.dropped += out.dropped as u64;
        out
    }

    /// 已接上的连接数（含已经结束的）。
    pub fn sessions(&self) -> u64 {
        self.sessions
    }

    /// 累计交出的请求帧数。
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 累计因 CRC 丢掉的帧数。
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// 累计从管道读到的字节数（只算真交给会话的那些）。
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 当前是否持有一条活连接。
    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// 连续失败次数（续挂策略的账）。
    pub fn failures(&self) -> u32 {
        self.policy.failures()
    }

    /// 已停机的话，停的理由。
    pub fn stop_reason(&self) -> Option<StopReason> {
        self.stopped
    }

    /// 一次最多等多久。
    pub fn wait_ms(&self) -> u32 {
        self.wait_ms
    }

    // ---- 内部：把门的回答翻成下一步 ----

    fn expect(&self, want: Stage) {
        assert_eq!(
            self.stage, want,
            "调用方报的事件与当前在做的动作对不上：期望 {want:?}，实际 {:?}",
            self.stage
        );
    }

    /// 连接在的时候（`Serving` / `Teardown`）：读、写两侧各问一句，拼出下一个动作。
    ///
    /// 顺序是定死的：**先把该发的发出去，再去等**。反过来的话等的是一个还没发出去的
    /// IO 的事件，真机上就是永远超时、连接假活。
    fn io_action(&mut self) -> Action {
        if self.r == Io::Issue {
            return Action::IssueRead;
        }
        if self.w == Io::Issue {
            return Action::IssueWrite;
        }
        // 两个取消先都发出去，再去取结果：`CancelIoEx` 是按 `OVERLAPPED` 取消的，读与写
        // 各取消各的；先取一侧的结果没有坏处，但把两次取消挤在一次收尾里可以让「停止」
        // 尽早生效——取消越晚发，漏出去的字节越多。
        if self.r == Io::Cancel {
            self.r = Io::Drain;
            return Action::CancelRead;
        }
        if self.w == Io::Cancel {
            self.w = Io::Drain;
            return Action::CancelWrite;
        }
        if matches!(self.r, Io::Done | Io::Drain) {
            return Action::CompleteRead;
        }
        if matches!(self.w, Io::Done | Io::Drain) {
            return Action::CompleteWrite;
        }
        if self.r == Io::Wait || self.w == Io::Wait {
            return Action::WaitIo(self.wait_ms);
        }
        // 两侧都空了：收尾态就进断开；会话还在就是接线错（读总该挂着）。
        match self.stage {
            Stage::Teardown => {
                self.stage = Stage::Disconnect;
                // 断开这个动作本身还没发出去：进 Disconnect 分支再问一次（只递归一层）。
                // 直接在这里返回 `Action::Disconnect` 会让断开做两遍——那次
                // `DisconnectNamedPipe` 落在已经断开的句柄上，真机上就是一条莫名其妙的错。
                self.next_action()
            }
            _ => Action::Halt,
        }
    }

    /// accept 门的回答 → 下一步。
    fn apply_accept(&mut self, step: GateStep) {
        match step {
            GateStep::Connect => self.stage = Stage::Connect,
            GateStep::Wait => self.stage = Stage::AcceptWait,
            GateStep::Complete => self.stage = Stage::AcceptDone,
            GateStep::Cancel => self.stage = Stage::AcceptCancel,
            GateStep::Reclaim => self.stage = Stage::Reclaim,
            GateStep::Serve => self.begin_session(),
            // 门说收工：句柄上可能还有一个实例，先断开再退。
            GateStep::StopNow => {
                self.retry = None;
                self.stage = Stage::Disconnect;
            }
            GateStep::Failed(code) => {
                let step = self.policy.after_accept_error(code);
                self.apply_step(step, Stage::Connect);
            }
        }
    }

    /// 读门的回答 → 读这一侧的位次。
    fn apply_read(&mut self, step: IoStep) {
        match step {
            IoStep::Issue => self.r = Io::Issue,
            IoStep::Wait => self.r = Io::Wait,
            IoStep::Complete => self.r = Io::Done,
            IoStep::Cancel => self.r = Io::Cancel,
            IoStep::Eof => {
                self.r = Io::Idle;
                self.close_session(SessionEnd::CleanEof);
            }
            IoStep::Failed(code) => {
                self.r = Io::Idle;
                self.close_session(SessionEnd::Broken(io_kind(code)));
            }
            // 只有叫停之后才会走到这里：在途读已经收干净。
            IoStep::StopNow => {
                self.r = Io::Idle;
                if self.stage == Stage::Serving {
                    self.session = None;
                    self.retry = None;
                    self.stage = Stage::Teardown;
                }
            }
            IoStep::Deliver(_) => {
                panic!("Deliver 只能从 on_read_complete 里处理：别的入口手上没有那段字节")
            }
        }
    }

    /// 写门的回答 → 写这一侧的位次（并且在这里记账）。
    fn apply_write(&mut self, step: WriteStep) {
        match step {
            WriteStep::Issue => self.w = Io::Issue,
            WriteStep::Wait => self.w = Io::Wait,
            WriteStep::Complete => self.w = Io::Done,
            WriteStep::Cancel => self.w = Io::Cancel,
            WriteStep::Written(n) => {
                self.credit(n);
                self.w = Io::Idle;
                self.pump_write();
            }
            // 0 字节写成功：管道不会有这种结果，按连接可疑处理（断开重挂）。
            WriteStep::Stalled => {
                self.w = Io::Idle;
                self.close_session(SessionEnd::Broken(io::ErrorKind::WriteZero));
            }
            WriteStep::Failed { code, written } => {
                self.credit(written);
                self.w = Io::Idle;
                self.close_session(SessionEnd::Broken(io_kind(code)));
            }
            // 收工：取消期间真上线的那几个字节照样扣账，剩下的留在队里等断开时清点。
            WriteStep::StopNow { written } => {
                self.credit(written);
                self.w = Io::Idle;
            }
        }
    }

    /// 续挂策略的回答 → 下一步（`retry` 是「直接重来 / 睡完重来」时该回的那一步）。
    fn apply_step(&mut self, step: Step, retry: Stage) {
        match step {
            Step::Reaccept => self.go(retry, 0),
            Step::Wait(ms) => self.go(retry, ms),
            Step::Stop(reason) => {
                self.stopped = Some(reason);
                self.stage = Stage::Stop;
            }
        }
    }

    /// 走到 `next`；`ms > 0` 就先退避 `ms`。
    ///
    /// 走回 `Connect` 的每一条路都必须经过这里，因为门的 `on_connect` 只接受 `Armed`：
    /// 上一次失败已经让门进了 `Done`，不重新 `arm` 就再发连接，门会当场炸（这条踩过）。
    fn go(&mut self, next: Stage, ms: u32) {
        if ms > 0 {
            self.resume = next;
            self.backoff_ms = ms;
            self.stage = Stage::Backoff;
            return;
        }
        if next == Stage::Connect {
            self.arm_accept();
        } else {
            self.stage = next;
        }
    }

    /// 挂上连接那一步：门的 `reset` + `arm`。
    fn arm_accept(&mut self) {
        self.accept.reset();
        let step = self.accept.arm();
        self.apply_accept(step);
    }

    /// 接上了一个客户端：清账、新建一条连接的解帧状态机、发第一次读、有存稿就发写。
    fn begin_session(&mut self) {
        self.policy.on_accepted();
        self.session = Some(ServerSession::new());
        self.sessions += 1;
        self.r = Io::Idle;
        self.w = Io::Idle;
        self.stage = Stage::Serving;
        self.arm_read();
        self.pump_write();
    }

    /// 发一次读：门的 `reset` + `arm`。
    fn arm_read(&mut self) {
        self.read.reset();
        let step = self.read.arm();
        self.apply_read(step);
    }

    /// 队里有货、手上没在途写：arm 下一段。
    fn pump_write(&mut self) {
        if self.stage != Stage::Serving || self.w != Io::Idle {
            return;
        }
        let pending = self.out.pending();
        if pending == 0 {
            return;
        }
        let n = pending.min(WRITE_BUF);
        self.write.reset();
        let step = self.write.arm(n);
        self.apply_write(step);
    }

    /// 记账：真写出去 `n` 字节，从队列里扣掉。
    fn credit(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        self.out.advance(n);
        self.written += n as u64;
    }

    /// 叫停读那一侧（还没在途就什么都不做）。
    fn stop_read(&mut self) {
        if self.r == Io::Idle {
            return;
        }
        let step = self.read.stop_requested();
        match step {
            IoStep::Cancel => self.r = Io::Cancel,
            IoStep::StopNow => self.r = Io::Idle,
            other => panic!("叫停时读门给了 {other:?}"),
        }
    }

    /// 叫停写那一侧（还没在途就什么都不做）。
    fn stop_write(&mut self) {
        if self.w == Io::Idle {
            return;
        }
        let step = self.write.stop_requested();
        self.apply_write(step);
    }

    /// 一段连接结束了：丢会话，按策略决定断开之后重挂还是收工，并把另一侧的在途 IO 收干净。
    ///
    /// 队列**不在这里清**：写可能在途，它的字节还要靠 `credit` 记账；清队放到
    /// `after_disconnect`（那时两侧都已收干净）。
    fn close_session(&mut self, end: SessionEnd) {
        self.session = None;
        let step = self.policy.after_session(end);
        self.retry = match step {
            Step::Reaccept => Some((Stage::Connect, 0)),
            Step::Wait(ms) => Some((Stage::Connect, ms)),
            Step::Stop(reason) => {
                self.stopped = Some(reason);
                None
            }
        };
        self.stage = Stage::Teardown;
        if matches!(self.r, Io::Issue | Io::Wait) {
            self.stop_read();
        }
        if matches!(self.w, Io::Issue | Io::Wait) {
            self.stop_write();
        }
    }

    /// `Disconnect` 之后回哪一步。
    fn after_disconnect(&mut self) -> Stage {
        // 队列里剩下的货对新连接没有意义（`seq` 是连接级的），记账后丢掉。
        let lost = self.out.pending();
        if lost > 0 {
            self.discarded += lost as u64;
            self.out = Outbox::with_limit(self.out.limit());
        }
        if self.halting || self.stopped.is_some() {
            return Stage::Halt;
        }
        match self.retry.take() {
            None => Stage::Halt,
            Some((next, ms)) => {
                self.go(next, ms);
                self.stage
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe_io::ERROR_IO_PENDING;
    use crate::pipe_io::{ERROR_NO_DATA, ERROR_OPERATION_ABORTED};
    use isle_ipc::{Envelope, HEADER_LEN};

    /// `ERROR_ACCESS_DENIED`。`pipe_io` 只按 `ErrorKind` 分类，没有单列这个码。
    const ERROR_ACCESS_DENIED: u32 = 5;

    /// 走到「已接上、第一次读还没发」：`Create` → `Connect` → 同步连上。
    fn connect(host: &mut Host) {
        assert_eq!(host.next_action(), Action::Create);
        host.on_created();
        assert_eq!(host.next_action(), Action::Connect);
        host.on_connect(0);
        assert_eq!(host.next_action(), Action::IssueRead);
    }

    /// 连上并把读挂起（读永远挂着，写才有自己的位置可测）。
    fn connect_reading(host: &mut Host) {
        connect(host);
        host.on_read_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
    }

    /// 一条完整请求帧（payload 一字节，够解出一条）。
    fn req(seq: u32) -> Vec<u8> {
        Envelope::request(seq, vec![0x05]).encode()
    }

    /// 走一次「同步完成」的整段写：发 → 同步返回 → 取结果。返回这一段多少字节。
    fn write_sync(host: &mut Host) -> usize {
        assert_eq!(host.next_action(), Action::IssueWrite);
        let n = host.next_chunk().len();
        host.on_write_issued(0);
        assert_eq!(
            host.next_action(),
            Action::CompleteWrite,
            "同步返回只说明「发出去了」，字节数还得从覆盖结构取"
        );
        host.on_write_complete(0, n);
        n
    }

    // ---- 正常主线 ----

    #[test]
    fn 第一步是建管道() {
        let mut host = Host::new();
        assert_eq!(host.next_action(), Action::Create);
    }

    #[test]
    fn 建好之后去接客户端() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Connect);
    }

    #[test]
    fn 同步连上就直接发读() {
        let mut host = Host::new();
        connect(&mut host);
        assert_eq!(host.sessions(), 1);
        assert!(
            host.has_session(),
            "连接一到就要有会话，第一次读之前就得能收字节"
        );
    }

    #[test]
    fn 挂起的连接要等句柄再取结果() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Connect);
        host.on_connect(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitAccept(DEFAULT_WAIT_MS));
        host.on_wait(Wake::Pipe);
        assert_eq!(host.next_action(), Action::CompleteAccept);
        host.on_accept_complete(0);
        assert_eq!(host.next_action(), Action::IssueRead);
        assert!(host.has_session());
    }

    #[test]
    fn 等超时不算错接着等() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        let _ = host.next_action();
        host.on_connect(ERROR_IO_PENDING);
        for _ in 0..3 {
            host.on_wait(Wake::Timeout);
            assert_eq!(host.next_action(), Action::WaitAccept(DEFAULT_WAIT_MS));
        }
        host.on_wait(Wake::Pipe);
        assert_eq!(host.next_action(), Action::CompleteAccept);
    }

    #[test]
    fn 读同步完成也要取结果再交字节() {
        let mut host = Host::new();
        connect(&mut host);
        let frame = req(1);
        host.on_read_issued(0);
        assert_eq!(
            host.next_action(),
            Action::CompleteRead,
            "同步返回只说明「好了」，字节数还得从覆盖结构取"
        );
        host.on_read_complete(0, &frame, 0);
        assert_eq!(host.frames(), 1);
        assert_eq!(host.next_action(), Action::IssueRead, "交完接着读");
    }

    #[test]
    fn 挂起的读走等与取结果() {
        let mut host = Host::new();
        connect(&mut host);
        let frame = req(7);
        host.on_read_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
        host.on_wait_io(Ready::Read);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(0, &frame, 1_000);
        assert_eq!(host.frames(), 1);
        assert_eq!(host.next_action(), Action::IssueRead);
    }

    #[test]
    fn 读到零字节是收尾不是没数据() {
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Read);
        host.on_read_complete(0, &[], 0);
        assert!(!host.has_session());
        assert_eq!(host.next_action(), Action::Disconnect, "先断开才能接下一个");
        assert_eq!(host.next_action(), Action::Connect, "断开只做一次");
    }

    #[test]
    fn 读出错按连接坏了收尾再重挂() {
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Read);
        host.on_read_complete(87, &[], 0); // ERROR_INVALID_PARAMETER
        assert!(!host.has_session());
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Connect);
        assert_eq!(host.stop_reason(), None, "一段连接坏不代表服务端要停");
    }

    // ---- 写：出站队列与三次报账 ----

    #[test]
    fn 没有货就不发写() {
        let mut host = Host::new();
        connect_reading(&mut host);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
        assert_eq!(host.pending_out(), 0);
        assert!(host.next_chunk().is_empty());
    }

    #[test]
    fn 排一帧就连着发出去() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite, "有货就先发");
        assert_eq!(host.next_chunk(), &[1, 2, 3]);
        assert_eq!(write_sync(&mut host), 3);
        assert_eq!(host.pending_out(), 0, "整段写完就空了");
        assert_eq!(host.written(), 3);
        assert_eq!(
            host.next_action(),
            Action::WaitIo(DEFAULT_WAIT_MS),
            "发完回去等读"
        );
    }

    #[test]
    fn 短写剩下的接着发() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
        host.on_wait_io(Ready::Write);
        assert_eq!(host.next_action(), Action::CompleteWrite);
        host.on_write_complete(0, 2); // 只写出去 2 字节
        assert_eq!(host.pending_out(), 4, "写出去多少扣多少");
        assert_eq!(host.written(), 2);
        assert_eq!(host.next_action(), Action::IssueWrite, "剩下的接着发");
        assert_eq!(host.next_chunk(), &[3, 4, 5, 6]);
        assert_eq!(write_sync(&mut host), 4);
        assert_eq!(host.pending_out(), 0);
        assert_eq!(host.written(), 6);
    }

    #[test]
    fn 一次最多交八_kib() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&vec![7u8; 20 * 1024]).unwrap();
        assert_eq!(host.pending_out(), 20 * 1024);
        assert_eq!(
            host.next_chunk().len(),
            WRITE_BUF,
            "一次交更多只会短写，8 KiB 也是在途内存的上界"
        );
        assert_eq!(write_sync(&mut host), WRITE_BUF);
        assert_eq!(host.pending_out(), 20 * 1024 - WRITE_BUF);
        write_sync(&mut host);
        write_sync(&mut host);
        assert_eq!(host.pending_out(), 0);
        assert_eq!(host.written(), 20 * 1024);
    }

    #[test]
    fn 零字节写成功按连接可疑断开() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Write);
        assert_eq!(host.next_action(), Action::CompleteWrite);
        host.on_write_complete(0, 0); // 0 字节「成功」
        assert!(!host.has_session(), "管道不会有 0 字节写，这条连接不可信");
        assert_eq!(host.written(), 0, "没写出去就不许记");
        // 读还挂着：先取消收干净，再断开
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(ERROR_OPERATION_ABORTED, &[], 0);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Connect, "重挂，不是停机");
        assert_eq!(host.stop_reason(), None);
        assert_eq!(
            host.discarded(),
            3,
            "没发出去的货记进丢弃账，不许留给下一个客户端"
        );
    }

    #[test]
    fn 写出错也把已经写出去的字节扣掉() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3, 4]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Write);
        // 出错，但覆盖结构报出已经写出去 3 字节
        host.on_write_complete(ERROR_NO_DATA, 3);
        assert_eq!(host.written(), 3, "出错之前真上线的字节不许丢账");
        assert!(!host.has_session());
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(ERROR_OPERATION_ABORTED, &[], 0);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Connect);
        assert_eq!(host.discarded(), 1, "剩的 1 字节没发出去");
    }

    #[test]
    fn 队列满了就是背压不改队列() {
        let mut host = Host::new();
        connect_reading(&mut host);
        // 单帧上限是 MAX_FRAME_LEN（约 1 MiB），所以用四帧把 4 MiB 的队列占满
        let frame = vec![0u8; 1024 * 1024];
        for _ in 0..4 {
            assert!(host.queue_frame(&frame).is_ok());
        }
        assert_eq!(host.pending_out(), 4 * 1024 * 1024);
        let err = host.queue_frame(&[1]).unwrap_err();
        assert!(matches!(err, QueueError::Backpressure { .. }));
        assert_eq!(
            host.pending_out(),
            4 * 1024 * 1024,
            "被拒时队列一个字节都不许动"
        );
    }

    #[test]
    fn 没有连接时也能压住货连上就发() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.queue_frame(&[9, 9]).unwrap();
        assert_eq!(host.next_action(), Action::Create, "还没管道，谈不上发");
        host.on_created();
        host.on_connect(0);
        assert_eq!(host.next_action(), Action::IssueRead, "先发读再发写");
        // `next_action` 只是问一句，不问完不报结果它不会自己往前走
        host.on_read_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::IssueWrite);
        assert_eq!(host.next_chunk(), &[9, 9]);
    }

    #[test]
    fn 断开时把没发完的货记进丢弃账() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3, 4]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));

        // 写还在途，客户端先走了：先报读那一路
        host.on_wait_io(Ready::Read);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(0, &[], 5);
        assert!(!host.has_session());
        // 写还在途，必须先取消收干净再断开：内核还在从那张缓冲里往外读
        assert_eq!(host.next_action(), Action::CancelWrite);
        assert_eq!(host.next_action(), Action::CompleteWrite);
        host.on_write_complete(0, 1); // 取消晚了一步，1 字节真上线了
        assert_eq!(host.written(), 1);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.discarded(), 3);
        assert_eq!(host.next_action(), Action::Connect);
    }

    // ---- 读写同时在途 ----

    #[test]
    fn 读写可以同时在途各报各的() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));

        // 写先好
        host.on_wait_io(Ready::Write);
        assert_eq!(host.next_action(), Action::CompleteWrite);
        host.on_write_complete(0, 2);
        assert_eq!(host.written(), 2);
        // 读还挂着，不能因为写完了就当成读也回来了
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
        let frame = req(3);
        host.on_wait_io(Ready::Read);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(0, &frame, 0);
        assert_eq!(host.frames(), 1);
        assert_eq!(host.next_action(), Action::IssueRead);
    }

    #[test]
    fn 等待超时什么都不做() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.on_wait_io(Ready::Timeout);
        assert_eq!(
            host.next_action(),
            Action::WaitIo(DEFAULT_WAIT_MS),
            "接着等"
        );
        assert!(host.has_session());
    }

    #[test]
    fn 等待码翻译成谁先亮() {
        assert_eq!(ready_from_wait(0), Ready::Stop);
        assert_eq!(ready_from_wait(1), Ready::Read);
        assert_eq!(ready_from_wait(2), Ready::Write);
        assert_eq!(ready_from_wait(WAIT_TIMEOUT), Ready::Timeout);
        assert!(matches!(ready_from_wait(WAIT_FAILED), Ready::Invalid(_)));
        assert!(matches!(ready_from_wait(3), Ready::Invalid(3)));
    }

    // ---- 停止：写那一侧 ----

    #[test]
    fn 停止时两侧都在途先都取消再都收尾() {
        let mut host = Host::new();
        connect_reading(&mut host);
        host.queue_frame(&[1, 2, 3]).unwrap();
        assert_eq!(host.next_action(), Action::IssueWrite);
        host.on_write_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));

        host.request_stop();
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CancelWrite);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(ERROR_OPERATION_ABORTED, &[], 0);
        assert_eq!(host.next_action(), Action::CompleteWrite);
        // 取消晚了一步：整段其实写出去了
        host.on_write_complete(ERROR_OPERATION_ABORTED, 3);
        assert_eq!(host.written(), 3, "取消之后那次收尾也得报账");
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
        assert!(!host.has_session());
    }

    #[test]
    fn 停止时写还没在途就不发也不丢账() {
        let mut host = Host::new();
        connect(&mut host);
        host.request_stop();
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
        assert_eq!(host.written(), 0);
    }

    #[test]
    fn 叫停之后绝不再发写() {
        // 硬不变量：五个停点，之后无论喂什么结果都不许再 IssueWrite。
        for stop_at in 0..5 {
            let mut host = Host::new();
            let _ = host.next_action();
            host.on_created();
            match stop_at {
                0 => host.request_stop(),
                1 => {
                    host.on_connect(ERROR_IO_PENDING);
                    host.request_stop();
                }
                2 => {
                    host.on_connect(0);
                    host.request_stop();
                }
                3 => {
                    host.on_connect(0);
                    host.on_read_issued(ERROR_IO_PENDING);
                    host.queue_frame(&[1]).unwrap();
                    host.on_write_issued(ERROR_IO_PENDING);
                    host.request_stop();
                }
                _ => {
                    host.on_connect(0);
                    host.queue_frame(&[1]).unwrap();
                    host.request_stop();
                }
            }
            for step in 0..10 {
                match host.next_action() {
                    Action::IssueWrite => panic!("停点 {stop_at} 第 {step} 步：叫停之后还在发写"),
                    Action::IssueRead => panic!("停点 {stop_at} 第 {step} 步：叫停之后还在发读"),
                    Action::Halt => break,
                    Action::CompleteAccept => host.on_accept_complete(ERROR_OPERATION_ABORTED),
                    Action::CompleteRead => assert!(
                        host.on_read_complete(0, &[], 0).frames.is_empty(),
                        "停点 {stop_at} 第 {step} 步：叫停之后还在往外交请求帧"
                    ),
                    Action::CompleteWrite => host.on_write_complete(0, 0),
                    Action::CancelAccept | Action::CancelRead | Action::CancelWrite => {}
                    Action::Disconnect | Action::Reclaim => {}
                    other => panic!("停点 {stop_at} 第 {step} 步：停机路径上出现了 {other:?}"),
                }
            }
        }
    }

    // ---- 半帧不跨连接 ----

    #[test]
    fn 半帧不跨连接() {
        let mut host = Host::new();
        connect(&mut host);
        let frame = req(1);
        let (head, _tail) = frame.split_at(frame.len() / 2);
        host.on_read_issued(0);
        host.on_read_complete(0, head, 0);
        assert_eq!(host.frames(), 0, "半帧不该解出东西");

        // 客户端在半帧处走了
        host.on_read_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Read);
        host.on_read_complete(0, &[], 1);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Connect);

        // 下一个客户端连上，第一条完整帧必须照常解出：新会话不背上一连接的缓冲
        host.on_connect(0);
        assert_eq!(host.next_action(), Action::IssueRead);
        let ok = req(2);
        host.on_read_issued(0);
        host.on_read_complete(0, &ok, 2_000);
        assert_eq!(host.frames(), 1);
        assert_eq!(host.dropped(), 0);
    }

    #[test]
    fn 没有连接时喂字也不崩() {
        let mut host = Host::new();
        let out = host.feed(&Envelope::request(1, Vec::new()).encode(), 0);
        assert!(out.frames.is_empty());
        assert_eq!(host.bytes(), (HEADER_LEN + 4) as u64);
        assert_eq!(host.frames(), 0);
    }

    // ---- 解出来的帧交出去 ----

    #[test]
    fn 请求帧从读完成的返回值交出来() {
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(0);
        let out = host.on_read_complete(0, &req(7), 0);
        assert_eq!(out.frames.len(), 1, "这一段里正好一条请求");
        assert_eq!(out.frames[0].seq, 7, "交出去的必须是对端发的那条");
        assert_eq!(out.frames[0].kind, isle_ipc::Kind::Request);
        assert_eq!(out.dropped, 0);
        assert!(out.close.is_none());
        assert_eq!(host.frames(), 1, "计数器与交出去的对得上");
        assert!(host.has_session());
    }

    #[test]
    fn 一次读解出两条就交两条() {
        // 对端连着发：两帧粘在同一段读里，顺序不能变（应答按 seq 对号，乱序就是答错人）
        let mut both = req(1);
        both.extend(req(2));
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(0);
        let out = host.on_read_complete(0, &both, 0);
        assert_eq!(out.frames.len(), 2);
        assert_eq!(out.frames[0].seq, 1);
        assert_eq!(out.frames[1].seq, 2);
    }

    #[test]
    fn 收尾阶段到的字节不交帧() {
        // 叫停之后那次取消的结果：字节其实已经到手，但会话已丢，交出去就是给一条
        // 已经不存在的连接出应答
        let mut host = Host::new();
        connect_reading(&mut host);
        host.request_stop();
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        let out = host.on_read_complete(ERROR_OPERATION_ABORTED, &req(9), 0);
        assert!(out.frames.is_empty());
        assert_eq!(out.dropped, 0, "没进会话的字节连丢帧都算不上");
        assert_eq!(host.frames(), 0);
        assert_eq!(host.bytes(), 0);
        assert!(!host.has_session());
        assert_eq!(host.next_action(), Action::Disconnect);
    }

    #[test]
    fn 坏校验和的帧不交出来但记在返回值里() {
        let mut frame = req(5);
        let last = frame.len() - 1;
        frame[last] ^= 0xFF;
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(0);
        let out = host.on_read_complete(0, &frame, 0);
        assert!(out.frames.is_empty(), "坏帧不许当请求交上去");
        assert_eq!(out.dropped, 1);
        assert!(host.has_session(), "坏一帧只丢一帧，不踢连接");
        assert_eq!(host.next_action(), Action::IssueRead);
    }

    #[test]
    fn 计数按连接累计() {
        let mut host = Host::new();
        connect(&mut host);
        let a = req(1);
        host.on_read_issued(0);
        host.on_read_complete(0, &a, 0);
        let b = req(2);
        host.on_read_issued(0);
        host.on_read_complete(0, &b, 10);
        assert_eq!(host.frames(), 2);
        assert_eq!(host.sessions(), 1);

        host.on_read_issued(ERROR_IO_PENDING);
        host.on_wait_io(Ready::Read);
        host.on_read_complete(0, &[], 20);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Connect);
        host.on_connect(0);
        assert_eq!(host.sessions(), 2, "重挂算新的一条连接");
        assert_eq!(host.frames(), 2, "换连接不清账");
    }

    // ---- 停止：接那一侧 ----

    #[test]
    fn 停止在等连接时取消并收尾() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Connect);
        host.on_connect(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitAccept(DEFAULT_WAIT_MS));

        host.request_stop();
        assert_eq!(
            host.next_action(),
            Action::CancelAccept,
            "只取消 accept 那一个"
        );
        assert_eq!(
            host.next_action(),
            Action::CompleteAccept,
            "取消之后必须取一次结果才算收干净"
        );
        host.on_accept_complete(ERROR_OPERATION_ABORTED);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
        assert_eq!(host.next_action(), Action::Halt, "停是终态");
        assert!(!host.has_session());
    }

    #[test]
    fn 停止时连接其实已经建好要撤回不能留假会话() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        let _ = host.next_action();
        host.on_connect(ERROR_IO_PENDING);
        host.request_stop();
        assert_eq!(host.next_action(), Action::CancelAccept);
        assert_eq!(host.next_action(), Action::CompleteAccept);
        // 取消晚了一步：结果报 0，连接真的建好了
        host.on_accept_complete(0);
        assert_eq!(host.next_action(), Action::Reclaim, "必须撤回来");
        assert_eq!(host.next_action(), Action::Halt);
        assert_eq!(host.sessions(), 0, "谁也没连进来的假会话不许记账");
        assert!(!host.has_session());
    }

    #[test]
    fn 停止在还没发连接时直接收工() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        host.request_stop();
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 停止在等建管道时立刻收工() {
        let mut host = Host::new();
        assert_eq!(host.next_action(), Action::Create);
        host.request_stop();
        assert_eq!(host.next_action(), Action::Halt);
    }

    // ---- 停止：读那一侧 ----

    #[test]
    fn 停止在读中取消并收尾再断开() {
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));

        host.request_stop();
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(0, &[], 0);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
        assert!(!host.has_session());
    }

    #[test]
    fn 叫停之后到的字节一律丢掉() {
        let mut host = Host::new();
        connect(&mut host);
        let frame = req(9);
        host.on_read_issued(ERROR_IO_PENDING);
        host.request_stop();
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        // 取消晚了一步，一整帧已经到了
        host.on_read_complete(0, &frame, 0);
        assert_eq!(host.frames(), 0, "这条连接正在关，半截字节不进解码器");
        assert_eq!(host.bytes(), 0, "连字节数也不记：它没有交给会话");
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 停止先到而等待又报停不算错() {
        // request_stop 已经把门挪进取消流程，那次 WaitForMultipleObjects 随后报 Stop：
        // 同一件事报两遍，静默收下。
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        let _ = host.next_action();
        host.on_connect(ERROR_IO_PENDING);
        host.request_stop();
        host.on_wait(Wake::Stop);
        assert_eq!(host.next_action(), Action::CancelAccept);
        assert_eq!(host.next_action(), Action::CompleteAccept);
        host.on_accept_complete(ERROR_OPERATION_ABORTED);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 连接中停止事件自己亮了也算停止请求() {
        let mut host = Host::new();
        connect(&mut host);
        host.on_read_issued(ERROR_IO_PENDING);
        assert_eq!(host.next_action(), Action::WaitIo(DEFAULT_WAIT_MS));
        // 没走 request_stop，外部直接把停止事件塞进了数组
        host.on_wait_io(Ready::Stop);
        assert_eq!(host.next_action(), Action::CancelRead);
        assert_eq!(host.next_action(), Action::CompleteRead);
        host.on_read_complete(ERROR_OPERATION_ABORTED, &[], 0);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Halt);
    }

    // ---- 失败与退避 ----

    #[test]
    fn 客户端来了又走的前八次直接重挂() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        for _ in 0..8 {
            assert_eq!(host.next_action(), Action::Connect);
            host.on_connect(ERROR_NO_DATA);
        }
        assert_eq!(host.failures(), 8);
        assert_eq!(host.next_action(), Action::Connect, "第 8 次仍该直接重挂");
    }

    #[test]
    fn 第九次抖动开始退避() {
        let mut host = Host::with_policy(ServeLoop::with_policy(50, 2_000, 30));
        let _ = host.next_action();
        host.on_created();
        for _ in 0..9 {
            assert_eq!(host.next_action(), Action::Connect);
            host.on_connect(ERROR_NO_DATA);
        }
        assert_eq!(host.next_action(), Action::Wait(50));
        host.on_waited();
        assert_eq!(host.next_action(), Action::Connect, "睡完还要接着接");
    }

    #[test]
    fn accept_被拒立刻停机() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Connect);
        host.on_connect(ERROR_ACCESS_DENIED);
        let reason = StopReason::Permission;
        assert_eq!(host.next_action(), Action::Stop(reason));
        assert_eq!(host.next_action(), Action::Stop(reason), "停是终态");
    }

    #[test]
    fn 停止请求打断退避() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        for _ in 0..9 {
            let _ = host.next_action();
            host.on_connect(ERROR_NO_DATA);
        }
        assert_eq!(host.next_action(), Action::Wait(50));
        host.request_stop();
        assert_eq!(
            host.next_action(),
            Action::Halt,
            "退避期间收到停止也要立刻收工"
        );
        // 调用方那段睡眠结束时照常报一句，不许炸
        host.on_waited();
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 管道名被占要重试到上限再停() {
        let mut host = Host::with_policy(ServeLoop::with_policy(10, 100, 3));
        assert_eq!(host.next_action(), Action::Create);
        for n in 1..=3u32 {
            host.on_create_failed(ERROR_ACCESS_DENIED);
            assert_eq!(
                host.next_action(),
                Action::Wait((10u32 << (n - 1)).min(100))
            );
            host.on_waited();
            assert_eq!(host.next_action(), Action::Create);
        }
        // 第 4 次超过上限 3
        host.on_create_failed(ERROR_ACCESS_DENIED);
        assert_eq!(
            host.next_action(),
            Action::Stop(StopReason::NameTaken { attempts: 4 })
        );
    }

    #[test]
    fn 建管道别的错立刻停() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_create_failed(87);
        assert_eq!(
            host.next_action(),
            Action::Stop(StopReason::CreateFailed { code: 87 })
        );
        assert_eq!(
            host.stop_reason(),
            Some(StopReason::CreateFailed { code: 87 })
        );
    }

    #[test]
    #[should_panic(expected = "对不上")]
    fn 事件报错位就炸() {
        let mut host = Host::new();
        // 还没建管道就报「连上了」
        host.on_connect(0);
    }
}
