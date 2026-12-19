//! 服务端会话：把「一坨字节」推成「该处理哪些请求 / 该不该断开」的判定。
//!
//! 取数层与传输层（`isle-win32` 的命名管道）只负责搬字节和认时钟；**协议决策全在这里**，
//! 所以「第 201 条要断连」「坏帧只丢这一条」「客户端乱发 Response 要断」这些事
//! 全部能在 Linux 上单测，不用等 Windows 真机。
//!
//! 判定顺序（每帧一致，写死在这里，免得客户端和服务端各有一套）：
//!
//! 1. 拆帧（[`Decoder`](crate::envelope::Decoder)）：头部非法 → 连作废；CRC 错 → 丢这条、继续。
//! 2. 限流（§5.6.6）：超 200 条/秒 → 断连，理由 [`CloseReason::RateLimited`]。
//! 3. 方向（§5.6.3）：服务端只收 `Request`；收到 `Response` / `Event` 说明对端把
//!    两端角色搞反了，断连，理由 [`CloseReason::UnexpectedKind`]。
//!
//! 限流放在方向检查**之前**：反着来就等于让一条乱发的 Response 免费绕过限流计数。

use crate::envelope::{Decoder, Envelope, Fatal, FrameError, Kind};
use crate::rate::{RateLimiter, MESSAGES_PER_SECOND};

/// 断连发生在哪一端。日志里要能一眼分清是内核踢了设置台，还是设置台发现对端不对。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// 内核侧（[`ServerSession`]）
    Kernel,
    /// 设置台侧（[`ClientSession`](crate::client::ClientSession)）
    Settings,
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Kernel => write!(f, "内核"),
            Self::Settings => write!(f, "设置台"),
        }
    }
}

/// 断连理由：写日志时用它的 `Display`，别自己拼字符串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// 超过 §5.6.6 的每秒额度（`ipc_rate_limited`）
    RateLimited { budget_per_second: u32 },
    /// 定帧不可信（magic / 版本 / type / len）
    Protocol(Fatal),
    /// 收到了本端不该收的类别（对端角色搞反 / 版本对不上）
    UnexpectedKind { kind: Kind, seq: u32, role: Role },
}

impl std::fmt::Display for CloseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited { budget_per_second } => {
                write!(f, "ipc_rate_limited：超过 {budget_per_second} 条/秒")
            }
            Self::Protocol(e) => write!(f, "{e}"),
            Self::UnexpectedKind { kind, seq, role } => {
                write!(f, "方向不对：{role}收到 {} #{seq}", kind.name())
            }
        }
    }
}

/// 一次 `feed` 的产出。
#[derive(Debug, Default)]
pub struct Outcome {
    /// 可以交给业务层的请求，按到达顺序
    pub frames: Vec<Envelope>,
    /// 本次因 CRC 错丢掉的帧数
    pub dropped: usize,
    /// 本次触发的断连（`None` 表示连接还能用）
    pub close: Option<CloseReason>,
}

/// 一条连接的服务端状态机。
///
/// **不读时钟**：`now_ms` 由调用方给（管道读循环里就是 `GetTickCount64`），
/// 所以限流的边界在单测里是确定的。
#[derive(Debug)]
pub struct ServerSession {
    dec: Decoder,
    limiter: RateLimiter,
    close: Option<CloseReason>,
    dropped_total: usize,
    accepted: u64,
}

impl ServerSession {
    /// 新连接：满桶、空缓冲。
    pub fn new() -> Self {
        Self::with_budget(MESSAGES_PER_SECOND)
    }

    /// 指定每秒额度（只在测试里用得上；产品口径见 §5.6.6）。
    pub fn with_budget(per_second: u32) -> Self {
        Self {
            dec: Decoder::new(),
            limiter: RateLimiter::new(per_second),
            close: None,
            dropped_total: 0,
            accepted: 0,
        }
    }

    /// 已判定断连的理由（有值之后再 `feed` 都不会产出，连接应尽快关掉）。
    pub fn close_reason(&self) -> Option<&CloseReason> {
        self.close.as_ref()
    }

    /// 累计因 CRC 丢掉的帧数（不是本次）。
    pub fn dropped_total(&self) -> usize {
        self.dropped_total
    }

    /// 累计交出多少条请求。
    pub fn accepted(&self) -> u64 {
        self.accepted
    }

    /// 喂一段管道读到的字节，返回这一批该处理什么。
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) -> Outcome {
        let mut out = Outcome::default();
        if self.close.is_some() {
            // 已断：剩下的字节直接扔，不解析、不计数
            return out;
        }
        self.dec.push(bytes);
        loop {
            match self.dec.next_frame() {
                Ok(None) => break,
                Ok(Some(env)) => {
                    if !self.limiter.allow(now_ms) {
                        out.close = Some(self.shut(CloseReason::RateLimited {
                            budget_per_second: self.budget(),
                        }));
                        break;
                    }
                    match env.kind {
                        Kind::Request => {
                            self.accepted += 1;
                            out.frames.push(env);
                        }
                        kind => {
                            out.close = Some(self.shut(CloseReason::UnexpectedKind {
                                kind,
                                seq: env.seq,
                                role: Role::Kernel,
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

    fn budget(&self) -> u32 {
        self.limiter.per_second()
    }

    fn shut(&mut self, reason: CloseReason) -> CloseReason {
        self.close = Some(reason.clone());
        self.dec = Decoder::new();
        reason
    }
}

impl Default for ServerSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(seq: u32) -> Vec<u8> {
        Envelope::request(seq, b"get_seats".to_vec()).encode()
    }

    #[test]
    fn 一条请求原样交出() {
        let mut s = ServerSession::new();
        let out = s.feed(&req(1), 0);
        assert_eq!(out.frames.len(), 1);
        assert_eq!(out.frames[0].seq, 1);
        assert!(out.close.is_none());
        assert_eq!(s.accepted(), 1);
    }

    #[test]
    fn 半帧跨两次_feed_才出请求() {
        let mut s = ServerSession::new();
        let bytes = req(7);
        let (head, tail) = bytes.split_at(10);
        assert!(s.feed(head, 0).frames.is_empty());
        let out = s.feed(tail, 0);
        assert_eq!(out.frames.len(), 1);
    }

    #[test]
    fn 一次喂三条按序交出() {
        let mut s = ServerSession::new();
        let mut stream = Vec::new();
        for seq in 1..=3u32 {
            stream.extend_from_slice(&req(seq));
        }
        let out = s.feed(&stream, 0);
        assert_eq!(
            out.frames.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn 超额度断连_理由写清额度() {
        let mut s = ServerSession::with_budget(3);
        let mut stream = Vec::new();
        for seq in 0..4u32 {
            stream.extend_from_slice(&req(seq));
        }
        let out = s.feed(&stream, 0);
        assert_eq!(out.frames.len(), 3, "前三条应交出");
        assert_eq!(
            out.close,
            Some(CloseReason::RateLimited {
                budget_per_second: 3
            })
        );
        assert!(s.close_reason().is_some());
    }

    #[test]
    fn 额度随时间恢复() {
        let mut s = ServerSession::with_budget(1);
        assert_eq!(s.feed(&req(1), 0).frames.len(), 1);
        // 同一毫秒第二条：断
        let mut s2 = ServerSession::with_budget(1);
        let mut stream = req(1);
        stream.extend_from_slice(&req(2));
        assert!(s2.feed(&stream, 0).close.is_some());
        // 隔 1000 ms 再来：1 条/秒 ⇒ 攒回一条
        assert_eq!(s.feed(&req(3), 1_000).frames.len(), 1);
    }

    #[test]
    fn 坏帧只丢一条_后面的请求照收() {
        let mut s = ServerSession::new();
        let mut bad = req(2);
        let mid = crate::envelope::HEADER_LEN;
        bad[mid] ^= 0xFF;
        let mut stream = req(1);
        stream.extend_from_slice(&bad);
        stream.extend_from_slice(&req(3));
        let out = s.feed(&stream, 0);
        assert_eq!(
            out.frames.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 3]
        );
        assert_eq!(out.dropped, 1);
        assert_eq!(s.dropped_total(), 1);
        assert!(out.close.is_none());
    }

    #[test]
    fn 头部非法整条连接作废() {
        let mut s = ServerSession::new();
        let mut bytes = req(1);
        bytes[0] ^= 0xFF;
        let out = s.feed(&bytes, 0);
        assert!(out.frames.is_empty());
        assert!(matches!(
            out.close,
            Some(CloseReason::Protocol(Fatal::BadMagic { .. }))
        ));
        // 作废之后喂好帧也不再有产出
        let after = s.feed(&req(9), 0);
        assert!(after.frames.is_empty());
        assert!(after.close.is_none(), "理由只报一次");
    }

    #[test]
    fn 客户端发响应_方向反了要断() {
        let mut s = ServerSession::new();
        let out = s.feed(&Envelope::response(42, b"{}".to_vec()).encode(), 0);
        assert_eq!(
            out.close,
            Some(CloseReason::UnexpectedKind {
                kind: Kind::Response,
                seq: 42,
                role: Role::Kernel,
            })
        );
    }

    #[test]
    fn 客户端发事件_也要断() {
        let mut s = ServerSession::new();
        let out = s.feed(&Envelope::event(1, Vec::new()).encode(), 0);
        assert!(matches!(
            out.close,
            Some(CloseReason::UnexpectedKind {
                kind: Kind::Event,
                ..
            })
        ));
    }

    #[test]
    fn 限流先于方向检查() {
        // 额度 1：先来一条正常请求用掉，再来一条 Response —— 报的必须是限流，不是方向
        let mut s = ServerSession::with_budget(1);
        let mut stream = req(1);
        stream.extend_from_slice(&Envelope::response(2, Vec::new()).encode());
        let out = s.feed(&stream, 0);
        assert!(matches!(out.close, Some(CloseReason::RateLimited { .. })));
    }

    #[test]
    fn 断连理由是给人看的() {
        let r = CloseReason::RateLimited {
            budget_per_second: MESSAGES_PER_SECOND,
        };
        assert!(r.to_string().contains("ipc_rate_limited"));
        assert!(CloseReason::Protocol(Fatal::BadMagic { got: 1 })
            .to_string()
            .contains("magic"));
    }
}
