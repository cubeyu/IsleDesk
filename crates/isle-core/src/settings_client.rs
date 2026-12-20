//! 设置台这一侧：把 [`ClientSession`] 接到一根真管道上（第五十六批）。
//!
//! `isle-ipc` 的 `ClientSession` 是一台纯状态机：给 `now_ms`、给字节，它告诉你
//! 哪条回复撮合上了、哪条到点超时。它自己不写、不读、不等。`respond_live` 把内核侧
//! 的应答层接上了真管道，可**设置台侧的驱动循环一行都没有** —— 于是「2 s 超时后重发
//! 一次」这条 §7.5.1 的规矩，落到代码里没人执行。
//!
//! 这一层的职责就三件：
//!
//! 1. **把一帧写出去**，写不动就报 `Io`，不自己重连（重连是上层的事）。
//! 2. **读到回复为止，但每轮先查超时**：先 `expire` 再读，读到的字节喂回状态机；
//!    到点时 `pending` 已经空了，回给用户的是 `Timeout` 而不是「再等等」。
//! 3. **超时重发一次**：`RETRY_ONCE`。重发**换新 seq**（`ClientSession::request` 自己
//!    分配），不是把旧帧再写一遍——旧 seq 的解封套在对面已经作废，重写只会让对面
//!    把同一条请求办两遍。
//!
//! 这里没有 `unsafe`，因为根本不需要碰句柄：`Link` 由 `isle-win32` 侧实现
//! （`CreateFileW` + 覆盖读），本层只认「写进去 / 读到几个字节 / 现在几点 / 睡一下」。

use isle_ipc::payload::Response;
use isle_ipc::{ClientSession, Envelope};

use crate::api::{self, ApiError, Health, Seats};

/// 一次读的结局。
///
/// 三态而不是 `io::Result<usize>`：`0` 字节在管道上表示对端关掉了，和「这会儿没数据」
/// 完全是两件事，混成一个数就得靠猜 `WouldBlock` 的 errno。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incoming {
    /// 读到了 `n` 个字节（`n >= 1`）
    Bytes(usize),
    /// 等到 `wait_ms` 还没有数据，连接仍然好用
    Empty,
    /// 对端关了（`Ok(0)` / `BrokenPipe` / `ConnectionReset`）
    Closed,
}

/// 设置台侧的管道。实现在 `isle-win32`，测试里有内存替身。
///
/// 三条契约，违反任何一条都会让上层行为变样：
/// - `read` 最多阻塞 `wait_ms`，没数据回 [`Incoming::Empty`]，**不许无限等**；
///   上层靠这个节奏回来看一眼超时。
/// - `write_all` 要么全写进去，要么报错；短写不许当成功截断。
/// - `now_ms` 单调（`GetTickCount64` 口径），只用来算超时。
pub trait Link {
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), i32>;
    fn read(&mut self, buf: &mut [u8], wait_ms: u32) -> Result<Incoming, i32>;
    fn now_ms(&self) -> u64;
    fn sleep(&mut self, ms: u32);
}

/// 单次读的最长等待，毫秒。
///
/// 比 `REQUEST_TIMEOUT_MS`（2000）小一个量级：取值太大时，「内核在 1.9 s 才回」和
/// 「内核已经死了但读还在等」在上层看来一样，超时判定会被拖成 2 s + 一片。
pub const READ_SLICE_MS: u32 = 200;

/// 读缓冲。与 `pipe_io::READ_BUF` 同口径（8 KiB），不另立新数。
pub const READ_BUF: usize = 8 * 1024;

/// 超时后允许重发几次。
///
/// 1 = 总共发两遍（首发 + 一次重发）。这条来自 §7.5.1「可重试一次」；设成可配置的
/// 参数只会让调用方各自拍脑袋，不如定死。
pub const RETRY_ONCE: u32 = 1;

/// 一次请求的失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// 发了 `attempts` 遍都没等到回复
    Timeout { attempts: u32 },
    /// 管道断了（对端关掉、或帧层面判了断连）
    Closed,
    /// 读写系统调用报错，原样带出错误码
    Io(i32),
    /// 回复到了，但内容读不懂（布局版本 / 长度 / 错误码）
    Api(ApiError),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout { attempts } => {
                write!(f, "内核 {attempts} 次都没有回复（单次上限 2000 ms）")
            }
            Self::Closed => write!(f, "管道已断开"),
            Self::Io(code) => write!(f, "管道读写失败（错误码 {code}）"),
            Self::Api(e) => write!(f, "内核的回复读不懂：{e}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<ApiError> for ClientError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

/// 设置台侧的会话驱动。
#[derive(Debug)]
pub struct SettingsClient<L: Link> {
    link: L,
    session: ClientSession,
    buf: Vec<u8>,
    writes: u64,
    reads: u64,
    retries: u64,
}

impl<L: Link> SettingsClient<L> {
    pub fn new(link: L) -> Self {
        Self {
            link,
            session: ClientSession::new(),
            buf: vec![0u8; READ_BUF],
            writes: 0,
            reads: 0,
            retries: 0,
        }
    }

    /// 已经写进管道的帧数（含重发）。
    pub fn writes(&self) -> u64 {
        self.writes
    }

    /// 已经发起的读次数（含空读）。
    pub fn reads(&self) -> u64 {
        self.reads
    }

    /// 重发过几次。
    pub fn retries(&self) -> u64 {
        self.retries
    }

    /// 连接是否已经判定作废（CRC/方向/限流任一触发）。
    pub fn closed(&self) -> bool {
        self.session.close_reason().is_some()
    }

    pub fn link(&self) -> &L {
        &self.link
    }

    /// 发一条请求，等到它的回复。
    ///
    /// `payload` 会被克隆一份用于重发；两次发送各用各的 `seq`。
    pub fn call(&mut self, payload: Vec<u8>) -> Result<Response, ClientError> {
        let mut attempts = 0;
        loop {
            attempts += 1;
            let now = self.link.now_ms();
            let env: Envelope = match self.session.request(payload.clone(), now) {
                Some(env) => env,
                None => return Err(ClientError::Closed),
            };
            let frame = env.encode();
            if let Err(code) = self.link.write_all(&frame) {
                return Err(ClientError::Io(code));
            }
            self.writes += 1;

            match self.wait_reply()? {
                Some(reply) => return Ok(reply),
                None => {
                    // 到点没等到。重发之前先看一眼是不是连接已经判死——判死的连接
                    // 上重发是白费，`request` 会直接回 `None`，但那样报的是 `Closed`
                    // 而不是 `Timeout`，会盖掉真正的原因。
                    if self.closed() {
                        return Err(ClientError::Closed);
                    }
                    if attempts > RETRY_ONCE {
                        return Err(ClientError::Timeout { attempts });
                    }
                    self.retries += 1;
                }
            }
        }
    }

    /// 读到本条请求的回复为止；`None` 表示到点超时。
    ///
    /// 每轮**先查超时再读**：这一轮读来的字节如果属于一条已经超时的请求，状态机会
    /// 按迟到计（不撮合），我们不会把它当成这次请求的答案。
    fn wait_reply(&mut self) -> Result<Option<Response>, ClientError> {
        loop {
            let now = self.link.now_ms();
            if !self.session.expire(now).is_empty() {
                return Ok(None);
            }
            self.reads += 1;
            let n = match self.link.read(&mut self.buf, READ_SLICE_MS) {
                Ok(Incoming::Bytes(n)) => n,
                Ok(Incoming::Empty) => continue,
                Ok(Incoming::Closed) => return Err(ClientError::Closed),
                Err(code) => return Err(ClientError::Io(code)),
            };
            let now = self.link.now_ms();
            let out = self.session.feed(&self.buf[..n], now);
            if out.close.is_some() {
                return Err(ClientError::Closed);
            }
            // 一批里可能同时有回复与事件：事件留给上层订阅，这里只认回复。
            if let Some(env) = out.replies.into_iter().next() {
                // 帧层面只保证「这是一条回给我们的 Response」；payload 能不能读是
                // `api` 的事，所以这里只解封套，解不开当坏帧报出去，不吞。
                let reply = Response::decode(&env.payload)
                    .map_err(|_| ClientError::Api(ApiError::Malformed("回复 payload 解不开")))?;
                return Ok(Some(reply));
            }
        }
    }

    /// 读一批事件（供设置台订阅用）；没有事件时返回空。
    ///
    /// 只做一次非阻塞读：`wait_ms = 0`。订阅方自己定轮询节奏。
    pub fn poll_events(&mut self) -> Result<Vec<Envelope>, ClientError> {
        self.reads += 1;
        let n = match self.link.read(&mut self.buf, 0) {
            Ok(Incoming::Bytes(n)) => n,
            Ok(Incoming::Empty) => return Ok(Vec::new()),
            Ok(Incoming::Closed) => return Err(ClientError::Closed),
            Err(code) => return Err(ClientError::Io(code)),
        };
        let now = self.link.now_ms();
        let out = self.session.feed(&self.buf[..n], now);
        if out.close.is_some() {
            return Err(ClientError::Closed);
        }
        Ok(out.events)
    }

    /// 睡一下（退避由调用方算），只为了让 `Link` 的实现方不必自己引 `std::thread`。
    pub fn sleep(&mut self, ms: u32) {
        self.link.sleep(ms);
    }

    // -- 按 `api` 封好的五个动作 -------------------------------------------

    pub fn seats(&mut self) -> Result<Seats, ClientError> {
        let reply = self.call(api::ask_seats())?;
        Ok(api::seats(&reply)?)
    }

    pub fn health(&mut self) -> Result<Health, ClientError> {
        let reply = self.call(api::ask_health())?;
        Ok(api::health(&reply)?)
    }

    pub fn set_config(&mut self, toml: &str) -> Result<(), ClientError> {
        let reply = self.call(api::apply_config(toml))?;
        Ok(api::ack(&reply)?)
    }

    pub fn claim_keybind(&mut self, action: &str, chord: &str) -> Result<(), ClientError> {
        let reply = self.call(api::claim_keybind(action, chord))?;
        Ok(api::ack(&reply)?)
    }

    pub fn release_keybind(&mut self, action: &str) -> Result<(), ClientError> {
        let reply = self.call(api::release_keybind(action))?;
        Ok(api::ack(&reply)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::Components;
    use crate::respond::KernelResponder;
    use isle_ipc::Kind;

    /// 内存里的「管道」：出站帧按应答机的答复立刻入 `inbound`，可切分投递。
    ///
    /// 这里不打自造字节：答复真的走 `KernelResponder::reply_to`，与第五十五批
    /// `api` 的单测同一个对手方。
    struct MemLink {
        responder: KernelResponder,
        inbound: Vec<u8>,
        outbound: Vec<Vec<u8>>,
        now: u64,
        step: usize,
        closed: bool,
    }

    impl MemLink {
        fn new() -> Self {
            Self {
                responder: KernelResponder::with_components(Components::all_enabled()),
                inbound: Vec::new(),
                outbound: Vec::new(),
                now: 0,
                step: 0,
                closed: false,
            }
        }
    }

    impl Link for MemLink {
        fn write_all(&mut self, bytes: &[u8]) -> Result<(), i32> {
            self.outbound.push(bytes.to_vec());
            if self.closed {
                // 对端已经走了：帧写进空气里（真管道上会拿 109），不再有回复
                return Ok(());
            }
            // 把请求交给真应答机，答复当作「内核的字节」堆进入站。
            let mut dec = isle_ipc::Decoder::new();
            dec.push(bytes);
            let mut host = crate::ipc_host::Host::new();
            host.on_created();
            host.on_connect(535);
            while let Ok(Some(env)) = dec.next_frame() {
                assert_eq!(env.kind, Kind::Request);
                let reply = self.responder.reply_to(&env, &host);
                self.inbound
                    .extend_from_slice(&Envelope::response(env.seq, reply.encode()).encode());
            }
            Ok(())
        }

        fn read(&mut self, buf: &mut [u8], wait_ms: u32) -> Result<Incoming, i32> {
            if self.inbound.is_empty() {
                if self.closed {
                    return Ok(Incoming::Closed);
                }
                self.now += u64::from(wait_ms);
                return Ok(Incoming::Empty);
            }
            let n = self.step.clamp(1, self.inbound.len()).min(buf.len());
            buf[..n].copy_from_slice(&self.inbound[..n]);
            self.inbound.drain(..n);
            Ok(Incoming::Bytes(n))
        }

        fn now_ms(&self) -> u64 {
            self.now
        }

        fn sleep(&mut self, ms: u32) {
            self.now += u64::from(ms);
        }
    }

    #[test]
    fn 席位一问一答能读回内核五块() {
        let mut c = SettingsClient::new(MemLink::new());
        let seats = c.seats().expect("席位应当回得来");
        assert_eq!(seats.seats.len(), 5);
        assert_eq!(c.writes(), 1);
        assert_eq!(c.retries(), 0);
    }

    #[test]
    fn 健康一问一答能读回八个数() {
        let mut c = SettingsClient::new(MemLink::new());
        let h = c.health().expect("健康应当回得来");
        // 应答机看到的那台 Host 上有一条已连的连接，所以 sessions = 1
        assert_eq!(h.sessions, 1);
        assert_eq!(h.dropped, 0);
    }

    #[test]
    fn 逐字节投递也能撮合上() {
        let mut link = MemLink::new();
        link.step = 1;
        let mut c = SettingsClient::new(link);
        let seats = c.seats().expect("一个字一个字到也得撮合上");
        assert_eq!(seats.seats.len(), 5);
        assert!(c.reads() >= 5);
    }

    #[test]
    fn 配置被拒时错误码原样透出() {
        let mut c = SettingsClient::new(MemLink::new());
        let err = c.set_config("这不是 toml").unwrap_err();
        match err {
            ClientError::Api(ApiError::Refused(info)) => {
                assert_eq!(info.code, crate::respond::ERR_BAD_CONFIG);
            }
            other => panic!("应当是被拒，实得 {other:?}"),
        }
    }

    #[test]
    fn 保留键被拒返回码一() {
        let mut c = SettingsClient::new(MemLink::new());
        let err = c.claim_keybind("dock.toggle", "win+space").unwrap_err();
        match err {
            ClientError::Api(ApiError::Refused(info)) => {
                assert_eq!(info.code, crate::respond::ERR_BAD_CHORD);
                assert!(!info.message.is_empty());
            }
            other => panic!("应当是坏键位，实得 {other:?}"),
        }
    }

    #[test]
    fn 对端关掉读时报断开() {
        let mut link = MemLink::new();
        link.closed = true;
        let mut c = SettingsClient::new(link);
        assert_eq!(c.seats(), Err(ClientError::Closed));
    }

    #[test]
    fn 写失败带出系统错误码() {
        struct Dead;
        impl Link for Dead {
            fn write_all(&mut self, _: &[u8]) -> Result<(), i32> {
                Err(109)
            }
            fn read(&mut self, _: &mut [u8], _: u32) -> Result<Incoming, i32> {
                Ok(Incoming::Empty)
            }
            fn now_ms(&self) -> u64 {
                0
            }
            fn sleep(&mut self, _: u32) {}
        }
        let mut c = SettingsClient::new(Dead);
        assert_eq!(c.health(), Err(ClientError::Io(109)));
        assert_eq!(c.writes(), 0);
    }

    #[test]
    fn 到点没回复先重发一次再报超时() {
        // 只写不出：入站永远空，时间每次读都往前走 200 ms。
        struct Mute {
            now: u64,
            writes: u32,
        }
        impl Link for Mute {
            fn write_all(&mut self, _: &[u8]) -> Result<(), i32> {
                self.writes += 1;
                Ok(())
            }
            fn read(&mut self, _: &mut [u8], wait_ms: u32) -> Result<Incoming, i32> {
                self.now += u64::from(wait_ms);
                Ok(Incoming::Empty)
            }
            fn now_ms(&self) -> u64 {
                self.now
            }
            fn sleep(&mut self, ms: u32) {
                self.now += u64::from(ms);
            }
        }
        let mut c = SettingsClient::new(Mute { now: 0, writes: 0 });
        assert_eq!(c.health(), Err(ClientError::Timeout { attempts: 2 }));
        assert_eq!(c.writes(), 2, "首发 + 一次重发");
        assert_eq!(c.retries(), 1);
    }

    #[test]
    fn 事件不进回复路径() {
        // 先塞一条事件再塞回复：`call` 只认回复，事件不给上层之外的人看。
        struct WithEvent {
            responder: KernelResponder,
            inbound: Vec<u8>,
            phase: u8,
            now: u64,
        }
        impl Link for WithEvent {
            fn write_all(&mut self, bytes: &[u8]) -> Result<(), i32> {
                let mut dec = isle_ipc::Decoder::new();
                dec.push(bytes);
                let mut host = crate::ipc_host::Host::new();
                host.on_created();
                host.on_connect(535);
                while let Ok(Some(env)) = dec.next_frame() {
                    // 一条事件先到（seq 是 0 也不会撮合）
                    let evt = Envelope::event(
                        0,
                        isle_ipc::payload::Event::Health(vec![1, 2, 3]).encode(),
                    );
                    self.inbound.extend_from_slice(&evt.encode());
                    let reply = self.responder.reply_to(&env, &host);
                    self.inbound
                        .extend_from_slice(&Envelope::response(env.seq, reply.encode()).encode());
                }
                self.phase = 1;
                Ok(())
            }
            fn read(&mut self, buf: &mut [u8], wait_ms: u32) -> Result<Incoming, i32> {
                if self.inbound.is_empty() {
                    if self.phase == 1 {
                        return Ok(Incoming::Closed);
                    }
                    self.now += u64::from(wait_ms);
                    return Ok(Incoming::Empty);
                }
                let n = self.inbound.len().min(buf.len());
                buf[..n].copy_from_slice(&self.inbound[..n]);
                self.inbound.drain(..n);
                Ok(Incoming::Bytes(n))
            }
            fn now_ms(&self) -> u64 {
                self.now
            }
            fn sleep(&mut self, ms: u32) {
                self.now += u64::from(ms);
            }
        }
        let mut c = SettingsClient::new(WithEvent {
            responder: KernelResponder::with_components(Components::all_enabled()),
            inbound: Vec::new(),
            phase: 0,
            now: 0,
        });
        let h = c.health().expect("事件夹在前面也要读回回复");
        assert_eq!(h.keybinds, 0);
    }
}
