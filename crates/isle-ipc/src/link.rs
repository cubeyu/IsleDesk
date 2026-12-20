//! 出站队列：把「一帧编码成 `Vec<u8>`」与「真的写进管道」之间那条缝补上。
//!
//! 前面几层都只产/只吃**完整帧**：[`Envelope::encode`] 给一个 `Vec<u8>`，
//! [`crate::Decoder`] 吃任意长度的字节。中间这一段是真管道干的事，也是本模块唯一的职责：
//! 一次 `write` **可以只写进去一半**。Windows 命名管道在缓冲区满时就是短写，
//! `Write::write_all` 在阻塞句柄上会卡住整个内核对设置台的应答 —— 两种都不行。
//!
//! 所以队列的规则只有三条：
//!
//! 1. **写进去多少就扣多少**。`flush` 边写边推进游标，写到一半出错/写不动时，
//!    已写出去的字节不会在下一轮重发（重发就是线上的重复帧）。
//! 2. **写不动不是错误**。`Ok(0)` 与 `ErrorKind::WouldBlock` 都表示「对端此刻收不下」，
//!    本轮停下、字节留在队列里，下一轮接着从断点写。
//! 3. **队列有上限**（[`DEFAULT_MAX_QUEUED`]）。对端长期不收，队列不能跟着无限涨；
//!    满了就是背压，由调用方决定是断开还是丢弃 —— 本层不替它决定。
//!
//! 本模块不碰 `windows-sys`、不读时钟、不开线程，所以能在 Linux CI 上用假 sink 逐字节验。

use std::fmt;
use std::io::{self, ErrorKind, Write};

use crate::envelope::{Envelope, HEADER_LEN, MAX_PAYLOAD};

/// 单帧在线上占的字节上限：头 + payload + 尾部 crc。
pub const MAX_FRAME_LEN: usize = HEADER_LEN + MAX_PAYLOAD as usize + 4;

/// 队列默认允许压住的字节数（4 MiB）。
///
/// 挑 4 MiB 的理由：一条 `ApplyConfig` 最大一帧 1 MiB，4 MiB 意味着「连写四帧还没人收」
/// 才触发背压；再大就等于用设置台的堆内存去替内核缓冲，真出问题时分不清是谁慢。
pub const DEFAULT_MAX_QUEUED: usize = 4 * 1024 * 1024;

/// 入队被拒的原因。两种都不会改动队列内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    /// 单帧本身就超过 [`MAX_FRAME_LEN`]。这不是背压，是调用方拿了一坨不该入队的字节。
    TooLarge { frame: usize, limit: usize },
    /// 队列已压住的字节加上这一帧会超过上限。
    Backpressure {
        frame: usize,
        pending: usize,
        limit: usize,
    },
}

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueError::TooLarge { frame, limit } => {
                write!(f, "帧太大：{frame} 字节超过单帧上限 {limit}")
            }
            QueueError::Backpressure {
                frame,
                pending,
                limit,
            } => write!(
                f,
                "背压：队列已压 {pending} 字节，再塞 {frame} 字节会超过上限 {limit}"
            ),
        }
    }
}

impl std::error::Error for QueueError {}

/// 出站字节队列。
#[derive(Debug, Clone)]
pub struct Outbox {
    buf: Vec<u8>,
    head: usize,
    limit: usize,
}

impl Default for Outbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Outbox {
    /// 用默认上限（[`DEFAULT_MAX_QUEUED`]）建一个空队列。
    pub fn new() -> Self {
        Self::with_limit(DEFAULT_MAX_QUEUED)
    }

    /// 用指定上限建一个空队列。上限为 0 时任何非空帧都会被拒。
    pub fn with_limit(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            head: 0,
            limit,
        }
    }

    /// 队里还没写出去的字节数。
    pub fn pending(&self) -> usize {
        self.buf.len() - self.head
    }

    pub fn is_empty(&self) -> bool {
        self.pending() == 0
    }

    /// 队列上限。
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// 排一帧进去。被拒时队列状态不变（不会留下半帧）。
    pub fn queue(&mut self, frame: &[u8]) -> Result<(), QueueError> {
        if frame.len() > MAX_FRAME_LEN {
            return Err(QueueError::TooLarge {
                frame: frame.len(),
                limit: MAX_FRAME_LEN,
            });
        }
        let pending = self.pending();
        if pending + frame.len() > self.limit {
            return Err(QueueError::Backpressure {
                frame: frame.len(),
                pending,
                limit: self.limit,
            });
        }
        self.buf.extend_from_slice(frame);
        Ok(())
    }

    /// 排一条信封进去（先编码）。
    pub fn queue_envelope(&mut self, envelope: &Envelope) -> Result<(), QueueError> {
        self.queue(&envelope.encode())
    }

    /// 往 `sink` 里尽量写。返回本轮实际写出去的字节数。
    ///
    /// - 写不动（`Ok(0)` / `WouldBlock`）→ 返回已写字节数，剩下的留在队里。
    /// - `Interrupted` → 重试，不算失败。
    /// - 其它错误 → 原样返回；**已经写出去的字节照样从队里扣掉了**，
    ///   所以调用方重试不会造成重复帧。
    pub fn flush<W: Write + ?Sized>(&mut self, sink: &mut W) -> io::Result<usize> {
        let mut written = 0usize;
        while self.head < self.buf.len() {
            match sink.write(&self.buf[self.head..]) {
                Ok(0) => break,
                Ok(n) => {
                    self.head += n;
                    written += n;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.compact();
                    return Err(e);
                }
            }
        }
        self.compact();
        Ok(written)
    }

    /// 队头还没写出去的那一段（连续、**不推进游标**）。
    ///
    /// 给覆盖写用：`WriteFile` 要的是一块内存的地址，在它完成之前那块内存不许动。所以这里
    /// 只借出、不扣账；真写出去多少由 [`Outbox::advance`] 事后记。
    pub fn peek(&self) -> &[u8] {
        &self.buf[self.head..]
    }

    /// 记账：报告真写出去 `n` 字节，把它们从队里扣掉。返回剩余字节数。
    ///
    /// `n > pending` 当场 panic：那说明这个数字不是从这条队列里出去的（接线错）。
    /// 静默截断会让队头漂掉，之后写的每一帧都错位——比当场炸难查得多。
    pub fn advance(&mut self, n: usize) -> usize {
        let pending = self.pending();
        assert!(
            n <= pending,
            "报的字节数 {n} 超过队列里压着的 {pending}：接错队列了"
        );
        self.head += n;
        self.compact();
        self.pending()
    }

    /// 把已写出的前缀收掉，避免 `buf` 只增不减。
    fn compact(&mut self) {
        if self.head == 0 {
            return;
        }
        if self.head == self.buf.len() {
            self.buf.clear();
            self.head = 0;
        } else if self.head >= 4096 {
            self.buf.drain(..self.head);
            self.head = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::Decoder;
    use crate::payload::{Request, Response};

    /// 有配额的假 sink：每次 `flush` 前由测试设 `budget`，写满就返回 `Ok(0)`（管道缓冲区满），
    /// `fault_after` 给定时写够这些字节后改报一个真错误（对端断开）。
    struct Stingy {
        got: Vec<u8>,
        budget: usize,
        fault_after: Option<usize>,
    }

    impl Stingy {
        fn new(budget: usize) -> Self {
            Self {
                got: Vec::new(),
                budget,
                fault_after: None,
            }
        }

        fn reload(&mut self, budget: usize) {
            self.budget = budget;
        }
    }

    impl Write for Stingy {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if let Some(limit) = self.fault_after {
                if self.got.len() >= limit {
                    return Err(io::Error::new(ErrorKind::BrokenPipe, "对端断了"));
                }
            }
            let n = buf.len().min(self.budget);
            self.got.extend_from_slice(&buf[..n]);
            self.budget -= n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn frame(n: u32) -> Vec<u8> {
        Envelope::request(n, Request::Seats.encode()).encode()
    }

    #[test]
    fn 空队列冲刷不写也不报错() {
        let mut box_ = Outbox::new();
        let mut sink = Vec::new();
        assert_eq!(box_.flush(&mut sink).unwrap(), 0);
        assert!(sink.is_empty());
        assert_eq!(box_.pending(), 0);
    }

    #[test]
    fn 三帧排队一次写完字节等于三次编码拼接() {
        let (a, b, c) = (frame(1), frame(2), frame(3));
        let mut box_ = Outbox::new();
        box_.queue(&a).unwrap();
        box_.queue(&b).unwrap();
        box_.queue(&c).unwrap();
        assert_eq!(box_.pending(), a.len() + b.len() + c.len());

        let mut sink = Vec::new();
        assert_eq!(box_.flush(&mut sink).unwrap(), a.len() + b.len() + c.len());
        let mut want = a.clone();
        want.extend_from_slice(&b);
        want.extend_from_slice(&c);
        assert_eq!(sink, want);
        assert!(box_.is_empty());
    }

    #[test]
    fn 短写一次只收一字节也不丢不重() {
        let (a, b) = (frame(7), frame(8));
        let mut want = a.clone();
        want.extend_from_slice(&b);

        let mut box_ = Outbox::new();
        box_.queue(&a).unwrap();
        box_.queue(&b).unwrap();

        let mut sink = Stingy::new(1);
        let mut rounds = 0;
        while !box_.is_empty() {
            sink.reload(1);
            box_.flush(&mut sink).unwrap();
            rounds += 1;
            assert!(rounds <= want.len() + 4, "短写循环没收住");
        }
        assert_eq!(sink.got, want);
        assert_eq!(rounds, want.len(), "每次只放行 1 字节，就该正好写这么多轮");
    }

    #[test]
    fn 短写中途停下剩下长度准确且下一轮从断点续写() {
        let a = frame(9);
        let mut box_ = Outbox::new();
        box_.queue(&a).unwrap();

        let mut sink = Stingy::new(3);
        assert_eq!(box_.flush(&mut sink).unwrap(), 3);
        assert_eq!(box_.pending(), a.len() - 3);
        assert_eq!(sink.got, a[..3].to_vec());

        sink.reload(3);
        assert_eq!(box_.flush(&mut sink).unwrap(), 3);
        assert_eq!(box_.pending(), a.len() - 6);
        assert_eq!(sink.got, a[..6].to_vec());

        sink.reload(usize::MAX);
        while !box_.is_empty() {
            box_.flush(&mut sink).unwrap();
        }
        assert_eq!(sink.got, a);
    }

    #[test]
    fn 对端收不下报零字节不算错误() {
        let a = frame(10);
        let mut box_ = Outbox::new();
        box_.queue(&a).unwrap();

        let mut sink = Stingy::new(0);
        assert_eq!(box_.flush(&mut sink).unwrap(), 0);
        assert_eq!(box_.pending(), a.len(), "写不动时队列不该被扣");
    }

    #[test]
    fn 写到一半报错已写出的字节不再重发() {
        let a = frame(11);
        let mut box_ = Outbox::new();
        box_.queue(&a).unwrap();

        let mut sink = Stingy::new(1);
        sink.fault_after = Some(4);
        let mut err = None;
        for _ in 0..a.len() + 2 {
            sink.reload(1);
            match box_.flush(&mut sink) {
                Ok(_) => {}
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        let err = err.expect("写够 4 字节后下一轮应当报断连");
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
        assert_eq!(sink.got, a[..4].to_vec());
        assert_eq!(box_.pending(), a.len() - 4, "已写出去的没扣掉就会重发");

        sink.fault_after = None;
        sink.reload(usize::MAX);
        while !box_.is_empty() {
            box_.flush(&mut sink).unwrap();
        }
        assert_eq!(sink.got, a, "恢复后应接着写而不是从头再来");
    }

    #[test]
    fn 单帧超过上限直接拒且队列不变() {
        let mut box_ = Outbox::new();
        let big = vec![0u8; MAX_FRAME_LEN + 1];
        assert_eq!(
            box_.queue(&big),
            Err(QueueError::TooLarge {
                frame: MAX_FRAME_LEN + 1,
                limit: MAX_FRAME_LEN
            })
        );
        assert_eq!(box_.pending(), 0);
    }

    #[test]
    fn 背压拒收整帧不塞半帧() {
        let mut box_ = Outbox::with_limit(10);
        box_.queue(&[1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(
            box_.queue(&[7, 8, 9, 10, 11, 12]),
            Err(QueueError::Backpressure {
                frame: 6,
                pending: 6,
                limit: 10
            })
        );
        assert_eq!(box_.pending(), 6);
        let mut sink = Vec::new();
        box_.flush(&mut sink).unwrap();
        assert_eq!(sink, vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn 走队列再短写另一端仍可逐帧解开() {
        let mut box_ = Outbox::new();
        box_.queue_envelope(&Envelope::response(
            1,
            Response::Ok("座位".as_bytes().to_vec()).encode(),
        ))
        .unwrap();
        box_.queue_envelope(&Envelope::event(
            0,
            crate::payload::Event::Health(vec![9]).encode(),
        ))
        .unwrap();

        let mut sink = Stingy::new(2);
        while !box_.is_empty() {
            sink.reload(2);
            box_.flush(&mut sink).unwrap();
        }

        let mut dec = Decoder::new();
        dec.push(&sink.got);
        let first = dec.next_frame().unwrap().expect("第一帧");
        assert_eq!(first.kind, crate::envelope::Kind::Response);
        assert_eq!(first.seq, 1);
        assert_eq!(
            Response::decode(&first.payload).unwrap(),
            Response::Ok("座位".as_bytes().to_vec())
        );
        let second = dec.next_frame().unwrap().expect("第二帧");
        assert_eq!(second.kind, crate::envelope::Kind::Event);
        assert!(dec.next_frame().unwrap().is_none(), "不该有第三帧");
    }

    // ---- 借出 / 记账（覆盖写那一路用） ----

    #[test]
    fn 借出的就是队头那一段() {
        let mut box_ = Outbox::new();
        box_.queue(&[1, 2, 3]).unwrap();
        box_.queue(&[4, 5]).unwrap();
        assert_eq!(box_.peek(), &[1, 2, 3, 4, 5], "两帧在队列里是连着的");
        // 借出不动账
        assert_eq!(box_.pending(), 5);
        assert_eq!(box_.peek(), &[1, 2, 3, 4, 5]);
    }

    #[test]
    fn 记账按真写出去的字节扣() {
        let mut box_ = Outbox::new();
        box_.queue(&[1, 2, 3, 4, 5]).unwrap();
        // 短写：只写出去 2 字节
        assert_eq!(box_.advance(2), 3);
        assert_eq!(box_.peek(), &[3, 4, 5], "剩下的是断点之后的那一段");
        assert_eq!(box_.advance(3), 0);
        assert!(box_.is_empty());
        assert_eq!(box_.peek(), &[] as &[u8]);
    }

    #[test]
    #[should_panic(expected = "接错队列")]
    fn 报的字节数超过队里压着的当场炸() {
        let mut box_ = Outbox::new();
        box_.queue(&[1, 2]).unwrap();
        box_.advance(3);
    }
}
