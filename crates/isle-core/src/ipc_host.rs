//! 管道服务端的**会话宿主**：一条连接怎么来、谁来解它的字节、断了之后按什么顺序收尾。
//!
//! 已有的两层各自只干一半：`pipe_io::ServeLoop` 只会「按失败次数给个决定」，
//! `isle-win32::pipe::Pipe` 只会「建 / 接 / 读一条」。中间缺一层：谁持有当前连接的
//! 解帧状态机、断开与重挂谁先谁后、停止时凭什么不再建管道。这一层就是本模块。
//!
//! 本模块**不碰句柄、不睡觉、不读时钟**：`next_action()` 只回答「下一步干什么」，真正调
//! `CreateNamedPipeW` / `ConnectNamedPipe` / `thread::sleep` 的是调用方（内核的 IPC
//! 线程）。所以整个决策在 Linux CI 上可以逐动作单测，不必等真机。
//!
//! ## 三条定死的规矩
//!
//! 1. **一条连接一个 `ServerSession`，连接结束即丢**。解帧缓冲是连接级状态：上一个
//!    客户端发到一半的帧如果留到下一条连接，下一个客户端的字节就会被当成那半帧的续尾
//!    去解——轻则坏魔数让这条本来干净的连接整条作废（把好客户端踢掉），重则在字节恰好
//!    对齐时拼出一条没头没尾的「请求」。**不跨连接，是唯一不会误判的写法**。
//! 2. **先 `Disconnect` 再 `Accept`**。一个管道实例只有一个名额，不断开就接不上下一个；
//!    顺序反了在真机上表现为 `ConnectNamedPipe` 立刻报错。
//! 3. **停止是终态**。`request_stop()` 之后 `next_action()` 只回 `Halt`：不再建管道（名字还占着
//!    会让下一个实例建不出来）、不再 accept（会永久卡住调用线程）。
//!
//! ## 调用方要写的样子
//!
//! ```text
//! let mut host = Host::new();
//! loop {
//!     match host.next_action() {
//!         Create      => match Pipe::create_server() { Ok(p) => { pipe = Some(p); host.on_created() }
//!                                                      Err(e) => host.on_create_failed(e.code()) },
//!         Accept      => match pipe.accept() { Ok(()) => host.on_accepted(),
//!                                              Err(e) => host.on_accept_failed(e.code()) },
//!         Serve       => { let s = pipe.serve_connection(|b| host.feed(b, now_ms())); host.on_session_end(s.end) }
//!         Disconnect  => pipe.disconnect(),
//!         Wait(ms)    => sleep_interruptibly(ms),   // 停止请求要在这一段里也生效
//!         Stop(reason)=> break,                     // 报上去，不再重试
//!         Halt        => break,
//!     }
//! }
//! ```
//!
//! `Wait` 只负责「睡多久」，睡完调用方再问 `next_action()` —— 它已经把「睡完接着干什么」
//! 排在队列里了（`Accept` 或 `Create`）。这样停止请求在退避期间也能立刻生效：不需要
//! 把宿主做成可中断的 `sleep`，只要调用方分段睡、每段之间问一句。

use std::collections::VecDeque;

use crate::pipe_io::{ServeLoop, SessionEnd, Step, StopReason};
use isle_ipc::{Outcome, ServerSession};

/// 宿主要调用方做的下一件事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `CreateNamedPipeW` 建管道。
    Create,
    /// `ConnectNamedPipe` 等一个客户端（阻塞，必须自带线程）。
    Accept,
    /// 把当前连接读到结束，每段字节交给 [`Host::feed`]。
    Serve,
    /// `DisconnectNamedPipe`。只能出现在 `Serve` 收工之后、下一次 `Accept` 之前。
    Disconnect,
    /// 睡这么多毫秒。睡的是调用方；宿主只是把重试动作排在后面。
    Wait(u32),
    /// 别再转了，把这个理由报上去。
    Stop(StopReason),
    /// 收到停止请求（或已经无事可做）：调用方应退出线程。
    Halt,
}

/// 管道服务端的会话宿主。
#[derive(Debug)]
pub struct Host {
    policy: ServeLoop,
    /// 当前连接的解帧状态机；没连接时为 `None`（见模块文档第 1 条）。
    session: Option<ServerSession>,
    /// 待办动作队列。`next_action()` 从这里取，取空就说明无事可做。
    plan: VecDeque<Action>,
    halt: bool,
    stopped: Option<StopReason>,
    sessions: u64,
    frames: u64,
    dropped: u64,
    bytes: u64,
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
            plan: VecDeque::from([Action::Create]),
            halt: false,
            stopped: None,
            sessions: 0,
            frames: 0,
            dropped: 0,
            bytes: 0,
        }
    }

    /// 请求停止。终态：之后只回 `Halt`，已排的动作全部作废。
    pub fn request_stop(&mut self) {
        self.halt = true;
        self.plan.clear();
        self.session = None;
    }

    /// 下一步。没事可做时回 `Halt`（正常情况下只有停止请求会走到这里）。
    pub fn next_action(&mut self) -> Action {
        if self.halt {
            return Action::Halt;
        }
        if let Some(reason) = self.stopped {
            return Action::Stop(reason);
        }
        match self.plan.pop_front() {
            Some(action) => action,
            // 队列空了却走到这里 = 调用方漏报了一个事件（比如接上之后没调 on_accepted）。
            // 不 panic：宿主在 UI 线程外侧，宁可停下来让上层看见，也不要带着半状态继续转。
            None => Action::Halt,
        }
    }

    /// 管道建好了：下一步去接客户端。
    pub fn on_created(&mut self) {
        self.plan.push_back(Action::Accept);
    }

    /// `CreateNamedPipeW` 失败（`code` 是 `GetLastError`）。
    pub fn on_create_failed(&mut self, code: u32) {
        let step = self.policy.after_create_error(code);
        self.schedule(step, Action::Create);
    }

    /// 客户端接上了：清账、**新建**一条连接的解帧状态机、进入 `Serve`。
    pub fn on_accepted(&mut self) {
        self.policy.on_accepted();
        self.session = Some(ServerSession::new());
        self.sessions += 1;
        self.plan.push_back(Action::Serve);
    }

    /// `ConnectNamedPipe` 失败（`code` 是 `GetLastError`）。
    pub fn on_accept_failed(&mut self, code: u32) {
        let step = self.policy.after_accept_error(code);
        self.schedule(step, Action::Accept);
    }

    /// 这条连接读完了（或断了）：丢掉会话，断开，再按策略重挂。
    pub fn on_session_end(&mut self, end: SessionEnd) {
        self.session = None;
        let step = self.policy.after_session(end);
        // 无论连接怎么结束，句柄都要先断开才能接下一个（模块文档第 2 条）。
        self.plan.push_back(Action::Disconnect);
        self.schedule(step, Action::Accept);
    }

    /// 喂一段管道读到的字节。没有连接时返回空产出并照常计字节数（调用方不该走到这里，
    /// 但真走了也不能崩：读循环收尾和 `on_session_end` 之间可能差一拍）。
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

    /// 累计从管道读到的字节数。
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

    /// 把 `Step` 翻成动作。`retry` 是「睡完 / 直接重来」时该干的事（`Accept` 或 `Create`）。
    fn schedule(&mut self, step: Step, retry: Action) {
        match step {
            Step::Reaccept => self.plan.push_back(retry),
            Step::Wait(ms) => {
                self.plan.push_back(Action::Wait(ms));
                self.plan.push_back(retry);
            }
            Step::Stop(reason) => {
                self.stopped = Some(reason);
                self.plan.push_back(Action::Stop(reason));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipe_io::ERROR_NO_DATA;
    use isle_ipc::Envelope;
    use std::io;

    /// `ERROR_ACCESS_DENIED`。`pipe_io` 只按 `ErrorKind` 分类，没有单列这个码。
    const ERROR_ACCESS_DENIED: u32 = 5;

    fn drain(host: &mut Host) -> Vec<Action> {
        let mut out = Vec::new();
        loop {
            match host.next_action() {
                Action::Halt => break,
                action => out.push(action),
            }
        }
        out
    }

    fn connect(host: &mut Host) {
        assert_eq!(host.next_action(), Action::Create);
        host.on_created();
        assert_eq!(host.next_action(), Action::Accept);
        host.on_accepted();
    }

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
        assert_eq!(host.next_action(), Action::Accept);
    }

    #[test]
    fn 接上之后进服务且是全新会话() {
        let mut host = Host::new();
        connect(&mut host);
        assert_eq!(host.next_action(), Action::Serve);
        assert_eq!(host.sessions(), 1);
        assert!(host.has_session());
    }

    #[test]
    fn 连接结束先断开再重接() {
        let mut host = Host::new();
        connect(&mut host);
        let _ = host.next_action(); // Serve
        host.on_session_end(SessionEnd::CleanEof);
        assert!(!host.has_session());
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Accept);
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 半帧不跨连接() {
        let mut host = Host::new();
        connect(&mut host);
        let _ = host.next_action(); // Serve

        let frame = Envelope::request(1, vec![0x05]).encode();
        let (head, _tail) = frame.split_at(frame.len() / 2);
        let first = host.feed(head, 0);
        assert!(first.frames.is_empty(), "半帧不该解出东西");

        // 客户端在半帧处走了
        host.on_session_end(SessionEnd::Broken(io::ErrorKind::ConnectionReset));
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Accept);

        // 下一个客户端连上，第一条完整帧必须照常解出：新会话不背上一连接的缓冲
        host.on_accepted();
        assert_eq!(host.next_action(), Action::Serve);
        let ok = host.feed(&Envelope::request(2, vec![0x05]).encode(), 1_000);
        assert_eq!(ok.frames.len(), 1);
        assert_eq!(ok.frames[0].seq, 2);
        assert_eq!(host.frames(), 1);
        assert_eq!(host.dropped(), 0);
    }

    #[test]
    fn 残留半帧会静默吞掉新连接的字节再判作废() {
        // 记录跨连接复用的真实代价：尾巴进缓冲后不立刻报错（头还没凑满 14 字节），
        // 于是下一个客户端的开头发字节被吃成「续尾」，凑齐之后头不对 → 整条连接判掉，
        // 那条本来合法的请求也一起丢了。所以会话必须按连接新建。
        let mut host = Host::new();
        connect(&mut host);
        let _ = host.next_action(); // Serve

        let frame = Envelope::request(1, vec![0x05]).encode();
        let (_head, tail) = frame.split_at(frame.len() / 2);
        host.on_session_end(SessionEnd::CleanEof);
        let _ = host.next_action(); // Disconnect
        let _ = host.next_action(); // Accept
        host.on_accepted();
        let _ = host.next_action(); // Serve

        let buffered = host.feed(tail, 1_000);
        assert!(buffered.frames.is_empty());
        assert!(
            buffered.close.is_none(),
            "尾巴凑不满头，此刻不会报错——正是它危险的地方"
        );

        let poisoned = host.feed(&Envelope::request(3, Vec::new()).encode(), 1_010);
        assert!(poisoned.frames.is_empty(), "绝不能解出一条假请求");
        assert!(poisoned.close.is_some(), "凑齐之后头不对，连接作废");
        assert_eq!(host.frames(), 0);
    }

    #[test]
    fn 客户端来了又走的前八次直接重挂() {
        let mut host = Host::new();
        let _ = host.next_action(); // Create
        host.on_created();
        for _ in 0..8 {
            assert_eq!(host.next_action(), Action::Accept);
            host.on_accept_failed(ERROR_NO_DATA);
        }
        assert_eq!(host.failures(), 8);
        assert_eq!(host.next_action(), Action::Accept, "第 8 次仍该直接重挂");
    }

    #[test]
    fn 第九次抖动开始退避() {
        let mut host = Host::with_policy(ServeLoop::with_policy(50, 2_000, 30));
        let _ = host.next_action();
        host.on_created();
        for _ in 0..9 {
            assert_eq!(host.next_action(), Action::Accept);
            host.on_accept_failed(ERROR_NO_DATA);
        }
        // CHURN_TOLERANCE = 8，第 9 次算出 delay_ms(1) = 50
        assert_eq!(host.next_action(), Action::Wait(50));
        assert_eq!(host.next_action(), Action::Accept, "睡完还要接着接");
    }

    #[test]
    fn accept_被拒立刻停机() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Accept);
        host.on_accept_failed(ERROR_ACCESS_DENIED);
        assert_eq!(
            host.next_action(),
            Action::Stop(StopReason::Permission),
            "DACL 配错重试无用，必须停下来报上去"
        );
        assert_eq!(
            host.next_action(),
            Action::Stop(StopReason::Permission),
            "停是终态"
        );
        assert_eq!(host.next_action(), Action::Stop(StopReason::Permission));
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
    fn 停止请求立即生效且不作废已排的重试() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        assert_eq!(host.next_action(), Action::Accept);
        host.request_stop();
        assert_eq!(host.next_action(), Action::Halt);
        assert_eq!(host.next_action(), Action::Halt);
    }

    #[test]
    fn 停止请求打断退避() {
        let mut host = Host::new();
        let _ = host.next_action();
        host.on_created();
        for _ in 0..9 {
            let _ = host.next_action();
            host.on_accept_failed(ERROR_NO_DATA);
        }
        assert_eq!(host.next_action(), Action::Wait(50));
        host.request_stop();
        assert_eq!(
            host.next_action(),
            Action::Halt,
            "退避期间收到停止也要立刻收工"
        );
    }

    #[test]
    fn 没有连接时喂字也不崩() {
        let mut host = Host::new();
        let out = host.feed(&Envelope::request(1, Vec::new()).encode(), 0);
        assert!(out.frames.is_empty());
        assert_eq!(host.bytes(), isle_ipc::HEADER_LEN as u64 + 4);
        assert_eq!(host.frames(), 0);
    }

    #[test]
    fn 计数按连接累计() {
        let mut host = Host::new();
        connect(&mut host);
        let _ = host.next_action(); // Serve
        host.feed(&Envelope::request(1, vec![0x05]).encode(), 0);
        host.feed(&Envelope::request(2, vec![0x05]).encode(), 10);
        assert_eq!(host.frames(), 2);
        assert_eq!(host.sessions(), 1);

        host.on_session_end(SessionEnd::CleanEof);
        let _ = drain(&mut host); // Disconnect + Accept → Halt
        host.on_accepted();
        assert_eq!(host.sessions(), 2, "重挂算新的一条连接");
        assert_eq!(host.frames(), 2, "换连接不清账");
    }

    #[test]
    fn 协议作废的连接也照样重挂() {
        let mut host = Host::new();
        connect(&mut host);
        let _ = host.next_action();
        // 坏魔数：整条连接作废
        host.feed(b"XXXX\x01\x00\x00\x00\x00\x00\x00\x00\x00", 0);
        host.on_session_end(SessionEnd::Fatal);
        assert_eq!(host.next_action(), Action::Disconnect);
        assert_eq!(host.next_action(), Action::Accept);
        assert_eq!(host.stop_reason(), None, "对端的错不该让服务端停机");
    }
}
