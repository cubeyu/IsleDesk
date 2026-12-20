//! 管道宿主的**执行侧**：把 [`Host`] 那十六个动作真的做出来。
//!
//! 到这里为止，总装线一直是「决策齐了、没人开动」：[`AcceptGate`](crate::pipe_io::AcceptGate)
//! 说连接怎么被打断、[`ReadGate`](crate::pipe_io::ReadGate) 说读怎么被打断、
//! [`WriteGate`](crate::pipe_io::WriteGate) 说写怎么被打断、[`Host`] 把三者合成单步动作，
//! 但**没有任何一处代码真的在按这张表转**。六批测试全是「喂动作、看回答」，没有一次是
//! 「照表跑，看字节真的过去没有」。
//!
//! 这一层补的就是那一环：一个 [`Transport`]（真正碰句柄的那一侧）加一个
//! [`serve`]（照表转的循环）。循环里没有任何判断——判断全在 [`Host`] 里，这里只负责
//! 「问下一步 → 做 → 报结果」。这是刻意的：两处都长脑子，就会出现两份真源（第四十六批
//! 就是这么踩过来的）。
//!
//! ## 为什么值得单独一层
//!
//! 1. **Linux 上能跑完整条回路**。`Transport` 是纯接口，假实现可以是几段内存；把
//!    `isle-ipc` 的 `ClientSession` 接在同一段内存的另一头，就能在 CI 上走完「客户端发
//!    请求 → 宿主解出 → 应答入队 → 写回客户端」——这条链此前一条字节都没跑通过。
//! 2. **`isled` 的线程只剩薄适配**。它实现一个 `Transport`（内部就是 `PipeAsync` 那套
//!    覆盖 IO），然后调 [`serve`]；不再自己写一遍循环，也就不会写出「第二个循环」。
//! 3. **动作表的空转会被当场看见**。假件没有别的事可做时会自己叫停，`serve` 必须能在
//!    有限步内走到 `Halt`；转不出去就是表里有环。
//!
//! ## 这一层没验到的东西（写明，别当成绿的）
//!
//! - 真命名管道上的完成顺序、`CancelIoEx` 的延迟、`WAIT_TIMEOUT` 的真实节奏，全没跑过。
//!   假 `Transport` 一律同步完成，读「挂起」也只是返回 `ERROR_IO_PENDING` 就地记一笔。
//! - `isled` 里那个真 `Transport` 还没写（`bins/isled` 目前没有 IPC 线程）。
//! - 假件不模拟多实例管道、后到的客户端、SID / 完整性级别校验。

use isle_ipc::Envelope;

use crate::ipc_host::{Action, Host, Ready};
use crate::pipe_io::{StopReason, Wake};

/// 真正碰句柄的那一侧。
///
/// 方法与 [`Action`] 一一对应，**没有组合动作**：`serve` 遇到 `Action` 就调同名方法，
/// 调完把结果回给 `Host`。任何「顺便把下一步也做了」的优化都会让两边各记一份进度。
///
/// 三条约定，写实现时必须遵守：
///
/// - `read_result` 报的字节数必须等于 [`Transport::filled`] 的长度。宿主按那一段解帧，
///   多报会读到上一次的旧字节，少报会把帧尾留在缓冲里。
/// - 「挂起」用返回码表达（`ERROR_IO_PENDING`），不用 `Result`：`ReadFile` / `WriteFile`
///   本来就是这个形状，包一层反而要在适配器里翻译两遍。
/// - 取消类方法（`cancel_*` / `disconnect`）**没有返回值**。`CancelIoEx` 对手上没东西的
///   句柄返回 995 是常态，`DisconnectNamedPipe` 失败也不改决策——宿主给完这几个动作就
///   自己往前走，调用方不用汇报。
pub trait Transport {
    /// 单调毫秒（真机上是 `GetTickCount64`）。限流按这个走，所以必须单调。
    fn now_ms(&self) -> u64;

    /// `CreateNamedPipeW`。`Err` 带 `GetLastError()`。
    fn create(&mut self) -> Result<(), u32>;

    /// `ConnectNamedPipe`：0 / 232 / 233 / 997 …
    fn connect(&mut self) -> u32;

    /// `WaitForMultipleObjects([停止, accept 完成], ms)`。
    fn wait_accept(&mut self, ms: u32) -> Wake;

    /// accept 那个覆盖结构的 `GetOverlappedResult` 错误码。
    fn accept_result(&mut self) -> u32;

    /// `CancelIoEx(handle, &accept_ov)`。
    fn cancel_accept(&mut self);

    /// `DisconnectNamedPipe`。`Reclaim` 与 `Disconnect` 两个动作都走这里：都是「把这个
    /// 实例撤回来」，差别只在宿主的记账，不在系统调用。
    fn disconnect(&mut self);

    /// `ReadFile(handle, buf, NULL, NULL, &read_ov)`，返回 `GetLastError()`。
    fn issue_read(&mut self) -> u32;

    /// 读那个覆盖结构的结果：`(错误码, 字节数)`。
    fn read_result(&mut self) -> (u32, usize);

    /// 上一次读真正填进来的那一段。长度必须与 [`Transport::read_result`] 报的一致。
    fn filled(&self) -> &[u8];

    /// `CancelIoEx(handle, &read_ov)`。
    fn cancel_read(&mut self);

    /// 把要写的一段拷进写缓冲（`WriteOp::fill`）。借出的是队头，**不记账**。
    fn fill_write(&mut self, bytes: &[u8]);

    /// `WriteFile(handle, buf, len, NULL, &write_ov)`，返回 `GetLastError()`。
    fn issue_write(&mut self) -> u32;

    /// 写那个覆盖结构的结果：`(错误码, 字节数)`。
    fn write_result(&mut self) -> (u32, usize);

    /// `CancelIoEx(handle, &write_ov)`。
    fn cancel_write(&mut self);

    /// `WaitForMultipleObjects([停止, 读完成, 写完成], ms)`。
    fn wait_io(&mut self, ms: u32) -> Ready;

    /// 退避时睡这么多毫秒（要能被停止事件打断，这一点由实现保证）。
    fn sleep(&mut self, ms: u32);
}

/// 解出来的请求交给谁。
///
/// 给 `&mut Host` 是为了让应答就地入队（[`Host::queue_frame`]）：要是改成「返回若干帧、
/// 由循环代拍」，调用方想顺手推一条事件就得再走一遍队列，还容易把 `seq` 弄错。
pub trait Responder {
    /// 一条请求。要不要回、回几条、回什么，全在这里决定。
    fn respond(&mut self, req: &Envelope, host: &mut Host);
}

impl<F> Responder for F
where
    F: FnMut(&Envelope, &mut Host),
{
    fn respond(&mut self, req: &Envelope, host: &mut Host) {
        self(req, host);
    }
}

/// 照 [`Host`] 的动作表把一条管道服务到底。
///
/// 返回 `Some(reason)` 表示宿主自己决定停机并给了理由（管道名被占、连接被拒、
/// 退避超限……）；返回 `None` 表示走到 `Halt`（收到停止请求，或已经没有活可干）。
/// 两种情况都意味着**这个线程该退了**，区别只在要不要往日志里写一句。
///
/// 循环里不判任何条件，所以「跑不停」只可能是动作表本身有环——这是有意留的暴露面：
/// 假 `Transport` 用有限脚本驱动，测试就能断言它走得到 `Halt`。
pub fn serve<T, R>(host: &mut Host, transport: &mut T, responder: &mut R) -> Option<StopReason>
where
    T: Transport + ?Sized,
    R: Responder + ?Sized,
{
    loop {
        match host.next_action() {
            Action::Create => match transport.create() {
                Ok(()) => host.on_created(),
                Err(code) => host.on_create_failed(code),
            },
            Action::Connect => {
                let code = transport.connect();
                host.on_connect(code);
            }
            Action::WaitAccept(ms) => {
                let wake = transport.wait_accept(ms);
                host.on_wait(wake);
            }
            Action::CompleteAccept => {
                let code = transport.accept_result();
                host.on_accept_complete(code);
            }
            Action::CancelAccept => transport.cancel_accept(),
            // `Reclaim` 与 `Disconnect` 落在同一个系统调用上，见 trait 上的说明。
            Action::Reclaim | Action::Disconnect => transport.disconnect(),
            Action::IssueRead => {
                let code = transport.issue_read();
                host.on_read_issued(code);
            }
            Action::CompleteRead => {
                let now = transport.now_ms();
                let (code, n) = transport.read_result();
                let filled = transport.filled();
                assert_eq!(
                    n,
                    filled.len(),
                    "读结果报的字节数与缓冲区里的不一致：适配器要么多报（会读到上次的旧字节），\
                     要么少报（帧尾留在缓冲里），两种都会让解码器把好帧当坏帧"
                );
                let out = host.on_read_complete(code, filled, now);
                for frame in &out.frames {
                    responder.respond(frame, host);
                }
            }
            Action::CancelRead => transport.cancel_read(),
            Action::IssueWrite => {
                transport.fill_write(host.next_chunk());
                let code = transport.issue_write();
                host.on_write_issued(code);
            }
            Action::CompleteWrite => {
                let (code, n) = transport.write_result();
                host.on_write_complete(code, n);
            }
            Action::CancelWrite => transport.cancel_write(),
            Action::WaitIo(ms) => {
                let ready = transport.wait_io(ms);
                host.on_wait_io(ready);
            }
            Action::Wait(ms) => {
                transport.sleep(ms);
                host.on_waited();
            }
            Action::Stop(reason) => return Some(reason),
            Action::Halt => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc_host::DEFAULT_WAIT_MS;
    use crate::pipe_io::{ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, READ_BUF};
    use isle_ipc::{payload, ClientSession, Envelope};

    /// 客户端还会送来的东西，按到达顺序。
    enum Seg {
        Bytes(Vec<u8>),
        /// 客户端把管道关了（下一次读拿到 0 字节）。
        Close,
        /// 外部叫停（真机上就是停止事件亮了）。
        Stop,
    }

    /// 假管道：两段内存、一个客户端、没有内核。
    ///
    /// 只模拟四件事：读在没数据时「挂起」、写同步完成、客户端可以走掉、外部可以叫停。
    /// **不模拟**真 overlapped 的完成顺序、取消的延迟、超时、多实例。所以这里全绿只说明
    /// 决策与接线自洽，不说明真句柄上对。
    struct MemPipe {
        script: std::collections::VecDeque<Seg>,
        /// 头一个客户端走掉之后还会接上来的客户端（每个一份脚本）。
        next_client: std::collections::VecDeque<Vec<Seg>>,
        inbox: Vec<u8>,
        out: Vec<u8>,
        buf: Vec<u8>,
        read_code: u32,
        read_n: usize,
        write: Vec<u8>,
        write_code: u32,
        stop: bool,
        closed: bool,
        clock: u64,
        create_err: Option<u32>,
        /// 故意把字节数报多一（验证 `serve` 那道断言真的会响）。
        lie_read: bool,
        creates: u32,
        connects: u32,
        disconnects: u32,
        cancel_reads: u32,
        cancel_writes: u32,
        cancel_accepts: u32,
        sleeps: u32,
    }

    impl MemPipe {
        /// 一个连着客户端的假管道，客户端会送 `script` 里的东西。
        fn new(script: Vec<Seg>) -> Self {
            Self {
                script: script.into(),
                next_client: std::collections::VecDeque::new(),
                inbox: Vec::new(),
                out: Vec::new(),
                buf: vec![0; READ_BUF],
                read_code: 0,
                read_n: 0,
                write: Vec::new(),
                write_code: 0,
                stop: false,
                closed: false,
                clock: 0,
                create_err: None,
                lie_read: false,
                creates: 0,
                connects: 0,
                disconnects: 0,
                cancel_reads: 0,
                cancel_writes: 0,
                cancel_accepts: 0,
                sleeps: 0,
            }
        }

        /// 客户端这一侧收到的东西（服务端写出去的字节）。
        fn received(&self) -> &[u8] {
            &self.out
        }

        /// 排一个客户端：头一个走掉之后，重挂上来的就是它。
        fn queue_client(&mut self, script: Vec<Seg>) {
            self.next_client.push_back(script);
        }
    }

    impl Transport for MemPipe {
        fn now_ms(&self) -> u64 {
            self.clock
        }

        fn create(&mut self) -> Result<(), u32> {
            self.creates += 1;
            match self.create_err {
                Some(code) => Err(code),
                None => Ok(()),
            }
        }

        fn connect(&mut self) -> u32 {
            self.connects += 1;
            if self.closed {
                // 客户端走了：实例还挂着，等下一个（真机上就是覆盖 accept 挂起）。
                ERROR_IO_PENDING
            } else {
                0
            }
        }

        fn wait_accept(&mut self, _ms: u32) -> Wake {
            if self.stop {
                return Wake::Stop;
            }
            match self.next_client.pop_front() {
                Some(script) => {
                    self.script = script.into();
                    self.inbox.clear();
                    self.closed = false;
                    self.read_n = 0;
                    Wake::Pipe
                }
                // 没有下一个客户端了：这个假件没有别的事可做，按叫停收工。
                None => {
                    self.stop = true;
                    Wake::Stop
                }
            }
        }

        fn accept_result(&mut self) -> u32 {
            0
        }

        fn cancel_accept(&mut self) {
            self.cancel_accepts += 1;
        }

        fn disconnect(&mut self) {
            self.disconnects += 1;
            self.inbox.clear();
            self.read_n = 0;
        }

        fn issue_read(&mut self) -> u32 {
            self.read_n = 0;
            if self.stop {
                self.read_code = ERROR_OPERATION_ABORTED;
                return ERROR_OPERATION_ABORTED;
            }
            // 桌上没货就向脚本要一段（一次一段，这样「半帧分两次到」才是真的两次）。
            // `Stop` 不从这儿取：叫停是「等的时候才发生」的事，留给 `wait_io`。
            if self.inbox.is_empty() {
                match self.script.front() {
                    Some(Seg::Bytes(_)) => {
                        if let Some(Seg::Bytes(b)) = self.script.pop_front() {
                            self.inbox.extend_from_slice(&b);
                        }
                    }
                    Some(Seg::Close) => {
                        self.script.pop_front();
                        self.closed = true;
                    }
                    Some(Seg::Stop) | None => {}
                }
            }
            if self.inbox.is_empty() {
                // 没数据、客户端还在：挂起。客户端走了：0 字节就是收尾。
                self.read_code = if self.closed { 0 } else { ERROR_IO_PENDING };
                return if self.closed { 0 } else { ERROR_IO_PENDING };
            }
            let n = self.inbox.len().min(READ_BUF);
            self.buf[..n].copy_from_slice(&self.inbox[..n]);
            self.inbox.drain(..n);
            self.read_n = n;
            self.read_code = 0;
            0
        }

        fn read_result(&mut self) -> (u32, usize) {
            let n = if self.lie_read {
                self.read_n + 1
            } else {
                self.read_n
            };
            (self.read_code, n)
        }

        fn filled(&self) -> &[u8] {
            &self.buf[..self.read_n]
        }

        fn cancel_read(&mut self) {
            self.cancel_reads += 1;
            // 取消之后的收尾结果：真机上是 `ERROR_OPERATION_ABORTED` 或干脆 0 字节。
            self.read_code = ERROR_OPERATION_ABORTED;
            self.read_n = 0;
        }

        fn fill_write(&mut self, bytes: &[u8]) {
            self.write.clear();
            self.write.extend_from_slice(bytes);
        }

        fn issue_write(&mut self) -> u32 {
            self.write_code = if self.stop {
                ERROR_OPERATION_ABORTED
            } else {
                0
            };
            self.write_code
        }

        fn write_result(&mut self) -> (u32, usize) {
            if self.write_code != 0 {
                return (self.write_code, 0);
            }
            let n = self.write.len();
            self.out.extend_from_slice(&self.write);
            (0, n)
        }

        fn cancel_write(&mut self) {
            self.cancel_writes += 1;
            self.write_code = ERROR_OPERATION_ABORTED;
        }

        fn wait_io(&mut self, _ms: u32) -> Ready {
            if self.stop {
                return Ready::Stop;
            }
            // 读挂着：等脚本给下一段。
            if self.read_code == ERROR_IO_PENDING {
                match self.script.pop_front() {
                    Some(Seg::Bytes(b)) => {
                        let n = b.len().min(READ_BUF);
                        self.buf[..n].copy_from_slice(&b[..n]);
                        self.inbox.extend_from_slice(&b[n..]);
                        self.read_n = n;
                        self.read_code = 0;
                        return Ready::Read;
                    }
                    Some(Seg::Close) => {
                        self.closed = true;
                        self.read_n = 0;
                        self.read_code = 0;
                        return Ready::Read;
                    }
                    Some(Seg::Stop) | None => {
                        // 脚本走完（或明确叫停）：这个假件没有别的事可做了，按叫停收工，
                        // 否则 `serve` 会在「等一个永远不会来的字节」上空转。
                        self.stop = true;
                        return Ready::Stop;
                    }
                }
            }
            if self.write_code == 0 && !self.write.is_empty() {
                return Ready::Write;
            }
            Ready::Timeout
        }

        fn sleep(&mut self, ms: u32) {
            self.sleeps += 1;
            self.clock += ms as u64;
        }
    }

    /// 客户端发一条请求，取回它的 `seq` 与字节。
    fn client_req(client: &mut ClientSession, now: u64) -> (u32, Vec<u8>) {
        let env = client
            .request(vec![payload::REQ_HEALTH], now)
            .expect("连接还在");
        (env.seq, env.encode())
    }

    /// 收到请求就回 `RES_OK`，回带同一个 `seq`。
    fn ok_responder(req: &Envelope, host: &mut Host) {
        assert_eq!(req.kind, isle_ipc::Kind::Request, "响应的入参应当只有请求");
        let frame = Envelope::response(req.seq, vec![payload::RES_OK]).encode();
        host.queue_frame(&frame).expect("队列放得下一条响应");
    }

    #[test]
    fn 客户端发一条请求宿主应答回去() {
        let mut client = ClientSession::new();
        let (seq, bytes) = client_req(&mut client, 0);
        let req_len = bytes.len();
        let mut pipe = MemPipe::new(vec![Seg::Bytes(bytes)]);

        let mut host = Host::new();
        let mut responder = ok_responder;
        let stop = serve(&mut host, &mut pipe, &mut responder);

        assert_eq!(stop, None, "脚本走完是按叫停收工，不是带理由停机");
        assert_eq!(host.sessions(), 1, "只接过一个客户端");
        assert_eq!(host.frames(), 1, "宿主该真解出那一条请求");
        assert_eq!(host.bytes(), req_len as u64);

        // 客户端这一侧：字节真的过去了，`seq` 也对得上。
        let out = client.feed(pipe.received(), 1);
        assert_eq!(out.replies.len(), 1, "客户端该收到一条应答");
        assert_eq!(out.replies[0].seq, seq);
        assert_eq!(out.replies[0].payload, vec![payload::RES_OK]);
        assert!(out.close.is_none());
        assert_eq!(client.reply_total(), 1);

        // 断了，但没有在途中丢字节的账。
        let resp_len = Envelope::response(seq, vec![payload::RES_OK])
            .encode()
            .len();
        assert_eq!(pipe.disconnects, 1, "停机路径上要断开一次");
        assert_eq!(host.discarded(), 0, "应答都发出去了，不该有丢弃");
        assert_eq!(
            host.written(),
            resp_len as u64,
            "记账的字节数必须等于那条应答的帧长"
        );
        assert_eq!(
            pipe.received().len(),
            resp_len,
            "真到客户端手上的也是这么多"
        );
    }

    #[test]
    fn 一次读解出两条就按序回两条() {
        let mut client = ClientSession::new();
        let (_, a) = client_req(&mut client, 0);
        let (_, b) = client_req(&mut client, 0);
        let mut whole = a;
        whole.extend_from_slice(&b);
        let mut pipe = MemPipe::new(vec![Seg::Bytes(whole)]);

        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);

        assert_eq!(host.frames(), 2);
        let out = client.feed(pipe.received(), 1);
        assert_eq!(out.replies.len(), 2);
        assert_eq!(out.replies[0].seq, 1);
        assert_eq!(out.replies[1].seq, 2, "应答要按请求到达的顺序撮合");
    }

    #[test]
    fn 半帧分两次到齐也能回() {
        let mut client = ClientSession::new();
        let (seq, bytes) = client_req(&mut client, 0);
        let cut = bytes.len() / 2;
        let mut pipe = MemPipe::new(vec![
            Seg::Bytes(bytes[..cut].to_vec()),
            Seg::Bytes(bytes[cut..].to_vec()),
        ]);

        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);

        assert_eq!(host.sessions(), 1, "半帧不许触发断连");
        assert_eq!(host.dropped(), 0, "半帧不是坏帧");
        assert_eq!(host.frames(), 1, "补齐之后才交出去");
        let out = client.feed(pipe.received(), 1);
        assert_eq!(out.replies.len(), 1);
        assert_eq!(out.replies[0].seq, seq);
    }

    #[test]
    fn 头一个客户端走掉之后重挂并接上第二个() {
        let mut client = ClientSession::new();
        let (seq1, first) = client_req(&mut client, 0);
        let mut pipe = MemPipe::new(vec![Seg::Bytes(first), Seg::Close]);

        // 第二个客户端排在后面：第一次连接收尾后用同一次 `serve` 接上它。
        let mut client2 = ClientSession::new();
        let (seq2, second) = client_req(&mut client2, 0);
        pipe.queue_client(vec![Seg::Bytes(second)]);

        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);

        assert_eq!(host.sessions(), 2, "第二段连接要独立建会话");
        assert_eq!(host.frames(), 2, "两条请求各解出一次");
        assert_eq!(host.failures(), 0, "正常收尾不该记抖动");
        // 两次断开：一次是第一条连接收尾，一次是收工前把实例撤回来。
        assert_eq!(pipe.disconnects, 2);

        // 两条连接各自从 1 开始分配 seq，所以 `seq1 == seq2 == 1`；两个客户端各拿各的
        // 应答、各撮合各的，这正说明会话与出站队列都是连接级的。
        let resp_len = Envelope::response(seq1, vec![payload::RES_OK])
            .encode()
            .len();
        let all = pipe.received();
        assert_eq!(all.len(), 2 * resp_len, "两条应答各发一次，不多不少");
        let out1 = client.feed(&all[..resp_len], 1);
        assert_eq!(out1.replies.len(), 1);
        assert_eq!(out1.replies[0].seq, seq1);
        let out2 = client2.feed(&all[resp_len..], 1);
        assert_eq!(out2.replies.len(), 1);
        assert_eq!(out2.replies[0].seq, seq2);
    }

    #[test]
    fn 叫停会让循环把手上的读写收干净再退出() {
        let mut client = ClientSession::new();
        let (_, bytes) = client_req(&mut client, 0);
        // 一条请求、然后叫停：应答要发出去，读要取消，最后断开。
        let mut pipe = MemPipe::new(vec![Seg::Bytes(bytes), Seg::Stop]);

        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);

        assert_eq!(host.sessions(), 1);
        assert!(
            pipe.cancel_reads >= 1,
            "挂着的读要取消，不许丢下一句在途 IO"
        );
        assert_eq!(host.discarded(), 0, "叫停前那条应答已经写出去了");
        assert_eq!(pipe.disconnects, 1);
        // 叫停之后不许再发读写：`MemPipe` 自己会在停机后把 issue 报成 ABORTED，
        // 这里靠「应答还在、没有被新连接重发」间接兜住。
        let out = client.feed(pipe.received(), 1);
        assert_eq!(out.replies.len(), 1);
        assert_eq!(host.stop_reason(), None, "叫停不是带理由停机");
    }

    #[test]
    fn 建管道失败把理由原样报出来() {
        let mut pipe = MemPipe::new(vec![]);
        pipe.create_err = Some(ERROR_ACCESS_DENIED_CODE);
        let mut host = Host::with_policy(crate::pipe_io::ServeLoop::with_policy(1, 1, 1));
        let mut responder = ok_responder;
        let stop = serve(&mut host, &mut pipe, &mut responder);
        assert_eq!(stop, Some(StopReason::NameTaken { attempts: 2 }));
        assert_eq!(
            host.stop_reason(),
            Some(StopReason::NameTaken { attempts: 2 })
        );
        assert_eq!(pipe.sleeps, 1, "两次建之间要退避一次");
    }

    #[test]
    fn 写不出去的账不会被重复记() {
        // 客户端一条请求、宿主回一条，然后客户端走掉：队列里没有剩货，
        // `discarded` 必须是 0；如果断开时清队的账算错了，这里会多出来。
        let mut client = ClientSession::new();
        let (_, bytes) = client_req(&mut client, 0);
        let mut pipe = MemPipe::new(vec![Seg::Bytes(bytes), Seg::Close]);
        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);
        assert_eq!(host.discarded(), 0);
        let sent = host.written() as usize;
        assert_eq!(
            sent,
            pipe.received().len(),
            "记在 `written` 的必须等于真发出去的"
        );
    }

    const ERROR_ACCESS_DENIED_CODE: u32 = 5;

    // ---- `serve` 自己的错接线 ----

    #[test]
    #[should_panic(expected = "字节数与缓冲区里的不一致")]
    fn 读结果字节数与缓冲区不符就炸() {
        let mut client = ClientSession::new();
        let (_, bytes) = client_req(&mut client, 0);
        let mut pipe = MemPipe::new(vec![Seg::Bytes(bytes)]);
        pipe.lie_read = true;
        let mut host = Host::new();
        let mut responder = ok_responder;
        let _ = serve(&mut host, &mut pipe, &mut responder);
    }

    #[test]
    fn 动作表跑得到底() {
        // 表里若出现环（某个动作给完又回到同一个动作），这个假件会一直转下去而不是退出。
        // 用 `DEFAULT_WAIT_MS` 那档真实参数跑一遍，确认它不是靠零等待收工的。
        let mut pipe = MemPipe::new(vec![Seg::Stop]);
        let mut host = Host::new().with_wait_ms(DEFAULT_WAIT_MS);
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);
        assert_eq!(pipe.disconnects, 1, "没连接的停机也要把实例撤回来");
        assert_eq!(host.bytes(), 0);
    }

    #[test]
    fn 客户端一上来就断了也只是断开重挂() {
        let mut pipe = MemPipe::new(vec![Seg::Close]);
        let mut host = Host::new();
        let mut responder = ok_responder;
        assert_eq!(serve(&mut host, &mut pipe, &mut responder), None);
        assert_eq!(host.sessions(), 1, "连上过就算一次会话");
        assert_eq!(host.frames(), 0);
        // 一次是这条空连接收尾，一次是收工前撤实例。
        assert_eq!(pipe.disconnects, 2);
        // 0 字节是「客户端走了」，不是「一直连不上」——抖动计数必须还是 0。
        assert_eq!(host.failures(), 0);
        assert_eq!(host.bytes(), 0);
    }
}
