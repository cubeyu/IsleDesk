//! 客户端会话（设置台侧）：发请求、撮合回复、算超时。
//!
//! [`ServerSession`](crate::session::ServerSession) 管内核那一端，这里管另一端。两侧共用
//! 同一套拆帧、限流与断连理由（[`CloseReason`]），差别只有方向：
//!
//! - 设置台**只发** `Request`，**只收** `Response` / `Event`。
//! - `Response` 按 `seq` 回落到某个待答请求上，对不上号（超时后迟到、或对端凭空多回一条）
//!   只记 [`late_total`](ClientSession::late_total)，不断连 —— 一条迟到回复不该把整个
//!   设置台踢下线。
//! - 收到 `Request` 说明对端角色搞反了（或版本对不上），断连。
//!
//! ## 规格没写死、本文实现决定的两件事
//!
//! 1. **单条请求等待上限 2 s**（[`REQUEST_TIMEOUT_MS`]）。§5.6 只写了「每请求对应一响应」，
//!    没写等不到怎么办；不留上限，设置台在管道半死时会一直挂着一条永远不回来的请求。
//!    2 s 是本文定值：内部查询都在毫秒级，够宽；真机上若有慢请求先按日志说话再谈放宽。
//! 2. **超时只由调用方推进的 `now_ms` 判定，本模块不读时钟、不起线程**。`feed` 每次入口
//!    先跑一遍超时（`now_ms` 已在手），空闲时调用方也可单独调 [`expire`](ClientSession::expire)。
//!    这样超时边界在 Linux 上逐毫秒可测，与限流同一套做法。
//!
//! ## v1 收窄
//!
//! §5.6.3 的「请求-响应」方向写的是「设置台 → 内核；内核 → 设置台」，即两个方向都允许
//! 发请求。v1 **只实现设置台发起**：内核主动说的事一律走 `Event`。所以本模块把入站
//! `Request` 判为方向错误。要开内核发请求，得先给两侧各加一个「应答方」状态机，
//! 不是改一行判断就够的事 —— 记在这里，免得以后看代码以为漏了。

use crate::envelope::{Decoder, Envelope, FrameError, Kind};
use crate::rate::{RateLimiter, MESSAGES_PER_SECOND};
use crate::session::{CloseReason, Role};

/// 单条请求等待上限，毫秒。§5.6 未规定，本文定值。
pub const REQUEST_TIMEOUT_MS: u64 = 2_000;

/// 一条还没等到回复的请求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    /// 这条请求的 `seq`（回复必须回带同一个值）
    pub seq: u32,
    /// 发出去的时刻，用来算超时
    pub sent_ms: u64,
}

/// 一次 `feed` 的产出。
#[derive(Debug, Default)]
pub struct ClientOutcome {
    /// 撮合上待答请求的回复，按到达顺序
    pub replies: Vec<Envelope>,
    /// 内核主动推的事件，按到达顺序
    pub events: Vec<Envelope>,
    /// 本次到点超时的请求 `seq`（调用方据此告诉界面「这条没回来」）
    pub timed_out: Vec<u32>,
    /// 本次因 CRC 错丢掉的帧数
    pub dropped: usize,
    /// 本次触发的断连（`None` 表示连接还能用）
    pub close: Option<CloseReason>,
}

/// 一条连接在设置台侧的状态机。
///
/// **不读时钟**：`now_ms` 由调用方给（管道读循环里就是 `GetTickCount64`）。
#[derive(Debug)]
pub struct ClientSession {
    dec: Decoder,
    limiter: RateLimiter,
    next_seq: u32,
    pending: Vec<Pending>,
    close: Option<CloseReason>,
    dropped_total: usize,
    late_total: usize,
    timed_out_total: usize,
    reply_total: u64,
    event_total: u64,
    timeout_ms: u64,
}

impl ClientSession {
    /// 新连接：额度与超时都取产品口径。
    pub fn new() -> Self {
        Self::with_options(MESSAGES_PER_SECOND, REQUEST_TIMEOUT_MS)
    }

    /// 指定每秒额度与请求超时（测试用；产品口径见 §5.6.6 与 [`REQUEST_TIMEOUT_MS`]）。
    pub fn with_options(per_second: u32, timeout_ms: u64) -> Self {
        Self {
            dec: Decoder::new(),
            limiter: RateLimiter::new(per_second),
            next_seq: 1,
            pending: Vec::new(),
            close: None,
            dropped_total: 0,
            late_total: 0,
            timed_out_total: 0,
            reply_total: 0,
            event_total: 0,
            timeout_ms,
        }
    }

    /// 发一条请求：分配 `seq`、登记待答、返回待写入管道的帧。
    ///
    /// 连接已断时返回 `None`（不分配 `seq`，免得 `pending` 里堆无人认领的条目）。
    pub fn request(&mut self, payload: impl Into<Vec<u8>>, now_ms: u64) -> Option<Envelope> {
        if self.close.is_some() {
            return None;
        }
        let seq = self.next_seq;
        // seq 从 1 起单调递增，`u32::MAX` 之后回 1；0 永不用，留给「没带 seq」这种错值。
        self.next_seq = if seq == u32::MAX { 1 } else { seq + 1 };
        self.pending.push(Pending {
            seq,
            sent_ms: now_ms,
        });
        Some(Envelope::request(seq, payload))
    }

    /// 已判定断连的理由（有值之后 `feed` 不再产出，`request` 返回 `None`）。
    pub fn close_reason(&self) -> Option<&CloseReason> {
        self.close.as_ref()
    }

    /// 请求超时上限（毫秒）。
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// 还在等回复的请求数。
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// 下一个会被分配的 `seq`。
    pub fn next_seq(&self) -> u32 {
        self.next_seq
    }

    /// 累计因 CRC 丢掉的帧数。
    pub fn dropped_total(&self) -> usize {
        self.dropped_total
    }

    /// 累计对不上号的回复数（超时迟到 / 对端多回）。
    pub fn late_total(&self) -> usize {
        self.late_total
    }

    /// 累计超时的请求数。
    pub fn timed_out_total(&self) -> usize {
        self.timed_out_total
    }

    /// 累计撮合成功的回复数。
    pub fn reply_total(&self) -> u64 {
        self.reply_total
    }

    /// 累计收到的事件数。
    pub fn event_total(&self) -> u64 {
        self.event_total
    }

    /// 把到点的待答请求踢出去，返回它们的 `seq`。
    pub fn expire(&mut self, now_ms: u64) -> Vec<u32> {
        let timeout = self.timeout_ms;
        let mut timed_out = Vec::new();
        self.pending.retain(|p| {
            // 时钟回拨时 `now < sent`，`saturating_sub` 给 0：不超时，不误报
            if now_ms.saturating_sub(p.sent_ms) >= timeout {
                timed_out.push(p.seq);
                false
            } else {
                true
            }
        });
        self.timed_out_total += timed_out.len();
        timed_out
    }

    /// 喂一段管道读到的字节，返回这一批该处理什么。
    ///
    /// 入口先跑超时：所以「2 s 到点之后才到的回复」按迟到计，而不是被撮合上。
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) -> ClientOutcome {
        let mut out = ClientOutcome::default();
        if self.close.is_some() {
            // 已断：剩下的字节直接扔，不解析、不计数
            return out;
        }
        out.timed_out = self.expire(now_ms);
        self.dec.push(bytes);
        loop {
            match self.dec.next_frame() {
                Ok(None) => break,
                Ok(Some(env)) => {
                    if !self.limiter.allow(now_ms) {
                        out.close = Some(self.shut(CloseReason::RateLimited {
                            budget_per_second: self.limiter.per_second(),
                        }));
                        break;
                    }
                    match env.kind {
                        Kind::Response => {
                            match self.pending.iter().position(|p| p.seq == env.seq) {
                                Some(i) => {
                                    self.pending.remove(i);
                                    self.reply_total += 1;
                                    out.replies.push(env);
                                }
                                None => self.late_total += 1,
                            }
                        }
                        Kind::Event => {
                            self.event_total += 1;
                            out.events.push(env);
                        }
                        Kind::Request => {
                            out.close = Some(self.shut(CloseReason::UnexpectedKind {
                                kind: Kind::Request,
                                seq: env.seq,
                                role: Role::Settings,
                            }));
                            break;
                        }
                    }
                }
                Err(FrameError::Checksum { .. }) => {
                    self.dropped_total += 1;
                    out.dropped += 1;
                }
                Err(FrameError::Fatal(fatal)) => {
                    out.close = Some(self.shut(CloseReason::Protocol(fatal)));
                    break;
                }
            }
        }
        out
    }

    fn shut(&mut self, reason: CloseReason) -> CloseReason {
        self.close = Some(reason.clone());
        self.dec = Decoder::new();
        // 断连后这些请求永远不会有回复：清空，别让调用方以为还在等
        self.pending.clear();
        reason
    }
}

impl Default for ClientSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(seq: u32) -> Vec<u8> {
        Envelope::response(seq, b"{\"seats\":[]}".to_vec()).encode()
    }

    #[test]
    fn 第一条请求_seq_是一() {
        let mut c = ClientSession::new();
        let env = c.request(b"get_seats".to_vec(), 0).expect("未断连");
        assert_eq!(env.seq, 1);
        assert_eq!(c.pending_len(), 1);
        assert_eq!(c.next_seq(), 2);
    }

    #[test]
    fn seq_单调不重复() {
        let mut c = ClientSession::new();
        let a = c.request(Vec::new(), 0).unwrap().seq;
        let b = c.request(Vec::new(), 0).unwrap().seq;
        let d = c.request(Vec::new(), 0).unwrap().seq;
        assert_eq!((a, b, d), (1, 2, 3));
    }

    #[test]
    fn seq_到顶回绕_绝不发零() {
        let mut c = ClientSession::new();
        c.next_seq = u32::MAX - 1;
        assert_eq!(c.request(Vec::new(), 0).unwrap().seq, u32::MAX - 1);
        assert_eq!(c.request(Vec::new(), 0).unwrap().seq, u32::MAX);
        assert_eq!(c.request(Vec::new(), 0).unwrap().seq, 1, "回绕到 1，不是 0");
        assert_eq!(c.next_seq(), 2);
    }

    #[test]
    fn 回复按_seq_撮合且移出待答() {
        let mut c = ClientSession::new();
        c.request(b"a".to_vec(), 0).unwrap();
        let out = c.feed(&resp(1), 10);
        assert_eq!(out.replies.len(), 1);
        assert_eq!(out.replies[0].seq, 1);
        assert_eq!(c.pending_len(), 0);
        assert_eq!(c.reply_total(), 1);
    }

    #[test]
    fn 回复乱序到达各对各的() {
        let mut c = ClientSession::new();
        c.request(b"a".to_vec(), 0).unwrap();
        c.request(b"b".to_vec(), 0).unwrap();
        let mut stream = resp(2);
        stream.extend_from_slice(&resp(1));
        let out = c.feed(&stream, 5);
        assert_eq!(
            out.replies.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(c.pending_len(), 0);
        assert_eq!(c.late_total(), 0);
    }

    #[test]
    fn 没请求过的回复算迟到_不断连() {
        let mut c = ClientSession::new();
        let out = c.feed(&resp(99), 0);
        assert!(out.replies.is_empty());
        assert!(out.close.is_none());
        assert_eq!(c.late_total(), 1);
    }

    #[test]
    fn 事件进事件桶_不消耗待答() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        let out = c.feed(&Envelope::event(1, b"{}".to_vec()).encode(), 10);
        assert_eq!(out.events.len(), 1);
        assert_eq!(c.event_total(), 1);
        assert_eq!(c.pending_len(), 1, "事件不是回复，那条请求还在等");
    }

    #[test]
    fn 两秒到点报超时_待答清掉() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 1_000).unwrap();
        assert!(c.feed(&[], 2_999).timed_out.is_empty(), "还差 1 ms");
        let out = c.feed(&[], 3_000);
        assert_eq!(out.timed_out, vec![1]);
        assert_eq!(c.pending_len(), 0);
        assert_eq!(c.timed_out_total(), 1);
    }

    #[test]
    fn 超时之后迟到的回复只记迟到() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        c.feed(&[], 2_000); // 到点，请求已被踢出
        let out = c.feed(&resp(1), 2_500);
        assert!(out.replies.is_empty());
        assert_eq!(c.late_total(), 1);
        assert!(out.close.is_none(), "迟到不该断连");
    }

    #[test]
    fn 同一次_feed_里超时先于撮合() {
        // 回复和超时同批到：超时在入口先跑，这条回复按迟到算
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        let out = c.feed(&resp(1), 2_000);
        assert_eq!(out.timed_out, vec![1]);
        assert!(out.replies.is_empty());
        assert_eq!(c.late_total(), 1);
    }

    #[test]
    fn 半帧跨两次_feed_才出回复() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        let bytes = resp(1);
        let (head, tail) = bytes.split_at(10);
        assert!(c.feed(head, 10).replies.is_empty());
        assert_eq!(c.feed(tail, 20).replies.len(), 1);
    }

    #[test]
    fn 客户端收到请求_方向反了要断() {
        let mut c = ClientSession::new();
        let out = c.feed(&Envelope::request(7, Vec::new()).encode(), 0);
        assert_eq!(
            out.close,
            Some(CloseReason::UnexpectedKind {
                kind: Kind::Request,
                seq: 7,
                role: Role::Settings,
            })
        );
        assert!(c.close_reason().is_some());
    }

    #[test]
    fn 断连后发文返回_none_且不再产出() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        c.feed(&Envelope::request(1, Vec::new()).encode(), 0);
        assert!(c.request(Vec::new(), 0).is_none());
        let after = c.feed(&resp(1), 10);
        assert!(after.replies.is_empty());
        assert!(after.close.is_none(), "理由只报一次");
        assert_eq!(c.pending_len(), 0, "断连时待答一并清空");
    }

    #[test]
    fn 坏帧只丢一条_后面的回复照收() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 0).unwrap();
        let mut bad = resp(2);
        bad[crate::envelope::HEADER_LEN] ^= 0xFF;
        let mut stream = bad;
        stream.extend_from_slice(&resp(1));
        let out = c.feed(&stream, 10);
        assert_eq!(out.replies.len(), 1);
        assert_eq!(out.replies[0].seq, 1);
        assert_eq!(out.dropped, 1);
        assert!(out.close.is_none());
    }

    #[test]
    fn 入站超额_断连理由写额度() {
        let mut c = ClientSession::with_options(2, REQUEST_TIMEOUT_MS);
        let mut stream = Envelope::event(1, Vec::new()).encode();
        stream.extend_from_slice(&Envelope::event(2, Vec::new()).encode());
        stream.extend_from_slice(&Envelope::event(3, Vec::new()).encode());
        let out = c.feed(&stream, 0);
        assert_eq!(out.events.len(), 2, "前两条照收");
        assert_eq!(
            out.close,
            Some(CloseReason::RateLimited {
                budget_per_second: 2
            })
        );
    }

    #[test]
    fn 时钟回拨不误报超时() {
        let mut c = ClientSession::new();
        c.request(Vec::new(), 10_000).unwrap();
        assert!(c.expire(3_000).is_empty());
        assert_eq!(c.pending_len(), 1);
    }
}
