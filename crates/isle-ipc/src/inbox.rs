//! 入站读取：把「真管道的 `Read`」与「只吃完整帧的 [`Decoder`]」之间那条缝补上。
//!
//! [`link`](crate::link) 补的是出站那一半（写不动、短写、背压）；这里是入站那一半。
//! 管道那头不会按帧给你字节：半帧、三帧粘一起、此刻没有、对端已经走了 —— 四种情况
//! 在 `Read` 上只表现为不同的返回值，不处理就会把「暂时没数据」当成「断连」，
//! 或者反过来在一个已经断掉的句柄上空转。
//!
//! ## 规格没写、本文决定的六条
//!
//! 1. **`Ok(0)` / `BrokenPipe` / `ConnectionReset` / `ConnectionAborted` = 对端走了（EOF）**，
//!    不是错误、此后不再读。Windows 命名管道断连时 `ReadFile` 给的是
//!    `ERROR_BROKEN_PIPE`，Rust 映射成 [`ErrorKind::BrokenPipe`]；把它当错误往上传，
//!    调用方每轮都要自己翻译一次。
//! 2. **`WouldBlock` / `TimedOut` = 此刻没数据**，本轮停下，不算错误也不算 EOF。
//!    非阻塞句柄和覆盖 IO 的超时都走这条。
//! 3. **`Interrupted` 重试，但照样扣读预算**。Windows 上 `ERROR_OPERATION_ABORTED`
//!    （句柄在 IO 中被关掉）就落在 [`ErrorKind::Interrupted`]；不计预算的话，
//!    一个可重试错误能让 `pump` 永不返回，直接卡死内核的消息循环。
//! 4. **一轮读有上限**（[`DEFAULT_READS_PER_PUMP`] 次 × [`DEFAULT_READ_BUF`] 字节）。
//!    对端一直有话讲时，一轮 `pump` 也要能及时交还控制权 —— 内核那边还有 `WM_PAINT`。
//! 5. **坏 CRC 只丢那一帧，坏头即作废**（与 [`Decoder`] / 会话层同一条规则：
//!    §5.6 错误表 `E_CRC → 丢弃该消息`，头坏了就不知道下一帧从哪开始）。
//!    `dropped` 只数前者，后者进 `fatal`。
//! 6. **最后一读失败不吞已解出的帧**。`pump` 不回 `Result`：`error` 与 `frames`
//!    同时在场是合法结果 —— 帧已经完整解出来了，凭什么因为下一读报错就丢。
//!
//! 本模块不碰 `windows-sys`、不读时钟、不开线程：`Read` 是个 trait，测试用内存里的
//! 假读取器逐字节喂，所以能在 Linux CI 上跑。

use std::io::{self, ErrorKind, Read};

use crate::envelope::{Decoder, Envelope, Fatal, FrameError};

/// 一次 `read` 的缓冲上限（8 KiB）。管道默认缓冲区是 4 KiB 量级，8 KiB 一次基本读空。
pub const DEFAULT_READ_BUF: usize = 8 * 1024;

/// 一轮 `pump` 最多读几次。挑 8 的理由：8 × 8 KiB 能把一次常规突发读完，
/// 又不至于让一个刷屏的对端把消息循环按住不放。
pub const DEFAULT_READS_PER_PUMP: usize = 8;

/// 一轮 `pump` 的结果。五个字段可以同时成立，见模块文档第 6 条。
#[derive(Debug, Default)]
pub struct Pumped {
    /// 本轮解出的完整帧，按线上顺序。
    pub frames: Vec<Envelope>,
    /// 本轮真的从 `Read` 里读到的原始字节数（含坏帧、含半帧）。
    pub bytes: usize,
    /// 本轮因 CRC 错丢掉的帧数。
    pub dropped: usize,
    /// 对端已走（见模块文档第 1 条）。置上之后不再读。
    pub eof: bool,
    /// 头不合法，连接已作废。置上之后不再读。
    pub fatal: Option<Fatal>,
    /// 本轮最后一个非上面几类的 IO 错误，原样交出。
    pub error: Option<io::Error>,
}

impl Pumped {
    /// 这一轮是不是什么也没发生（没读、没帧、没有新状态）。
    pub fn is_idle(&self) -> bool {
        self.frames.is_empty()
            && self.bytes == 0
            && !self.eof
            && self.fatal.is_none()
            && self.error.is_none()
    }
}

/// 从 `Read` 拉字节、拆成帧的入站口。
#[derive(Debug)]
pub struct Inbox {
    dec: Decoder,
    buf: Vec<u8>,
    max_reads: usize,
    reads: u64,
    bytes: u64,
    dropped: usize,
    eof: bool,
    fatal: Option<Fatal>,
}

impl Default for Inbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Inbox {
    /// 默认缓冲与默认读预算。
    pub fn new() -> Self {
        Self::with_options(DEFAULT_READ_BUF, DEFAULT_READS_PER_PUMP)
    }

    /// 指定单次读缓冲与一轮读次数。两者都被夹到至少 1，免得配出「永不读」的入站口。
    pub fn with_options(read_buf: usize, reads_per_pump: usize) -> Self {
        Self {
            dec: Decoder::new(),
            buf: vec![0; read_buf.max(1)],
            max_reads: reads_per_pump.max(1),
            reads: 0,
            bytes: 0,
            dropped: 0,
            eof: false,
            fatal: None,
        }
    }

    /// 解出但还没被取走的字节（半帧，或本轮读进来的尾巴）。诊断用。
    pub fn buffered(&self) -> usize {
        self.dec.buffered()
    }

    /// 对端是否已走。
    pub fn eof(&self) -> bool {
        self.eof
    }

    /// 头是否已判非法。
    pub fn fatal(&self) -> Option<&Fatal> {
        self.fatal.as_ref()
    }

    /// 这条连接在本侧是否已经结束了 —— EOF 或头非法都算。
    ///
    /// **读取循环必须用它当条件**，不能只写 `!inbox.eof()`：头一旦判非法，
    /// `pump` 每轮都只报 `fatal`、永远不会置 `eof`，只判 EOF 的循环会空转到天荒地老。
    /// （这条是写集成测试时踩出来的：一次坏魔数把测试挂死，才想起来。）
    pub fn finished(&self) -> bool {
        self.eof || self.fatal.is_some()
    }

    /// 累计 `read` 调用次数（含返回 `WouldBlock` / `Interrupted` 的）。
    pub fn reads(&self) -> u64 {
        self.reads
    }

    /// 累计读到的原始字节数。
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 累计因 CRC 错丢掉的帧数。
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    /// 读一轮：最多 `reads_per_pump` 次 `read`，把能解出来的帧都解出来。
    ///
    /// 已 EOF 或已作废时直接返回空结果，**不再碰 `Read`** —— 否则已断的连接会在
    /// 每轮循环里被读一次、每轮都拿到同一个 `BrokenPipe`。
    pub fn pump<R: Read + ?Sized>(&mut self, reader: &mut R) -> Pumped {
        let mut out = Pumped::default();
        if self.eof {
            out.eof = true;
            return out;
        }
        if let Some(fatal) = &self.fatal {
            out.fatal = Some(fatal.clone());
            return out;
        }

        for _ in 0..self.max_reads {
            // `buf` 与 `reader` 是不同对象（结构体字段 + 参数），这里的 `&mut self.buf`
            // 与下面的 `self.bytes` 记账不重叠，故先取长度再放开借用。
            let read = match reader.read(&mut self.buf) {
                Ok(0) => {
                    self.reads += 1;
                    self.eof = true;
                    out.eof = true;
                    break;
                }
                Ok(n) => n,
                Err(err) => {
                    self.reads += 1;
                    match err.kind() {
                        ErrorKind::WouldBlock | ErrorKind::TimedOut => break,
                        ErrorKind::Interrupted => continue,
                        ErrorKind::BrokenPipe
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted => {
                            self.eof = true;
                            out.eof = true;
                            break;
                        }
                        _ => {
                            out.error = Some(err);
                            break;
                        }
                    }
                }
            };
            self.reads += 1;
            self.bytes += read as u64;
            out.bytes += read;
            self.dec.push(&self.buf[..read]);
            if self.drain(&mut out) {
                break;
            }
        }

        out
    }

    /// 把解码器里能出的帧全取出来。返回 `true` 表示头已非法、本轮该停。
    fn drain(&mut self, out: &mut Pumped) -> bool {
        loop {
            match self.dec.next_frame() {
                Ok(None) => return false,
                Ok(Some(env)) => out.frames.push(env),
                Err(FrameError::Checksum { .. }) => {
                    self.dropped += 1;
                    out.dropped += 1;
                }
                Err(FrameError::Fatal(fatal)) => {
                    self.fatal = Some(fatal.clone());
                    out.fatal = Some(fatal);
                    return true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{Envelope, Kind};

    /// 按脚本往外吐字节的假读取器：`plan` 里每一项要么是数据块，要么是一个错误种类，
    /// 或者「此刻没数据」（`None`）；脚本吐完就 EOF。
    struct Scripted {
        plan: Vec<Option<Result<Vec<u8>, ErrorKind>>>,
        at: usize,
    }

    impl Scripted {
        fn new(plan: Vec<Option<Result<Vec<u8>, ErrorKind>>>) -> Self {
            Self { plan, at: 0 }
        }
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(step) = self.plan.get(self.at) else {
                return Ok(0);
            };
            self.at += 1;
            match step {
                None => Err(io::Error::from(ErrorKind::WouldBlock)),
                Some(Ok(bytes)) => {
                    let n = bytes.len().min(buf.len());
                    buf[..n].copy_from_slice(&bytes[..n]);
                    Ok(n)
                }
                Some(Err(kind)) => Err(io::Error::from(*kind)),
            }
        }
    }

    fn data(bytes: &[u8]) -> Option<Result<Vec<u8>, ErrorKind>> {
        Some(Ok(bytes.to_vec()))
    }

    fn req(seq: u32) -> Vec<u8> {
        Envelope::request(seq, b"get_seats".to_vec()).encode()
    }

    #[test]
    fn 此刻没数据不算错也不算断() {
        let mut r = Scripted::new(vec![None]);
        let mut inbox = Inbox::new();
        let out = inbox.pump(&mut r);
        assert!(out.frames.is_empty());
        assert_eq!(out.bytes, 0);
        assert!(!out.eof);
        assert!(out.error.is_none());
        assert!(!inbox.eof());
    }

    #[test]
    fn 一次读进三帧按序拆开() {
        let mut stream = Vec::new();
        for seq in 1..=3 {
            stream.extend_from_slice(&req(seq));
        }
        let mut r = Scripted::new(vec![data(&stream)]);
        let mut inbox = Inbox::new();
        let out = inbox.pump(&mut r);
        let seqs: Vec<u32> = out.frames.iter().map(|f| f.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3]);
        assert_eq!(out.bytes, stream.len());
        assert_eq!(inbox.buffered(), 0);
        assert!(out.frames.iter().all(|f| f.kind == Kind::Request));
    }

    #[test]
    fn 半帧跨两轮留存_不会因为下一截重新开头() {
        let frame = req(7);
        // 一轮只许读一次，第二次「读」才会发生在下一轮 —— `pump` 内部是读到预算用完为止，
        // 不夹预算的话两截会在同一轮里被读光，这条测试就退化成「两截都给了」。
        let mut r = Scripted::new(vec![data(&frame[..7]), data(&frame[7..])]);
        let mut inbox = Inbox::with_options(64, 1);

        let first = inbox.pump(&mut r);
        assert!(first.frames.is_empty());
        assert_eq!(inbox.buffered(), 7);

        let second = inbox.pump(&mut r);
        assert_eq!(second.frames.len(), 1);
        assert_eq!(second.frames[0].seq, 7);
        assert_eq!(inbox.buffered(), 0);
    }

    #[test]
    fn 逐字节投递二十轮拼出一帧() {
        let frame = req(11);
        let plan: Vec<_> = frame.iter().map(|b| data(&[*b])).collect();
        let rounds = plan.len();
        let mut r = Scripted::new(plan);
        let mut inbox = Inbox::with_options(64, 1);
        let mut got = Vec::new();
        for _ in 0..rounds {
            got.extend(inbox.pump(&mut r).frames);
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].seq, 11);
        assert_eq!(inbox.buffered(), 0);
    }

    #[test]
    fn 坏校验只丢那一帧_前后两帧照出() {
        let mut bad = req(2);
        let n = bad.len();
        bad[n - 1] ^= 0xFF; // 改校验尾
        let mut stream = Vec::new();
        stream.extend_from_slice(&req(1));
        stream.extend_from_slice(&bad);
        stream.extend_from_slice(&req(3));

        // 末尾补一个「此刻没数据」：`pump` 内部读到预算用完为止，不补的话同一轮会接着
        // 读到 Ok(0) 把连接判成 EOF —— 那是另一条规则，本用例只测「丢一帧、连接还在」。
        let mut r = Scripted::new(vec![data(&stream), None]);
        let mut inbox = Inbox::new();
        let out = inbox.pump(&mut r);
        let seqs: Vec<u32> = out.frames.iter().map(|f| f.seq).collect();
        assert_eq!(seqs, vec![1, 3]);
        assert_eq!(out.dropped, 1);
        assert_eq!(inbox.dropped(), 1);
        assert!(out.fatal.is_none());
        assert!(!inbox.eof());
    }

    #[test]
    fn 坏魔数作废连接_之后不再读() {
        let mut junk = vec![0u8; 32];
        junk[0..4].copy_from_slice(b"NOPE");
        let mut r = Scripted::new(vec![data(&junk), data(&req(1))]);
        let mut inbox = Inbox::new();

        let out = inbox.pump(&mut r);
        assert!(out.fatal.is_some());
        let reads_after_fatal = inbox.reads();

        let again = inbox.pump(&mut r);
        assert!(again.fatal.is_some());
        assert!(again.frames.is_empty());
        assert_eq!(inbox.reads(), reads_after_fatal, "作废后不许再碰 Read");
        // 作废不置 eof：只写 `while !eof` 的读取循环会在这里空转，故连接结束统一看 finished
        assert!(!inbox.eof());
        assert!(inbox.finished());
    }

    #[test]
    fn 对端关掉算断连不算错误() {
        let mut r = Scripted::new(vec![data(&req(1))]);
        let mut inbox = Inbox::new();

        let first = inbox.pump(&mut r);
        assert_eq!(first.frames.len(), 1);
        // 脚本吐完，下一轮读到 Ok(0)
        let second = inbox.pump(&mut r);
        assert!(second.eof);
        assert!(second.error.is_none());
        assert!(inbox.eof());

        let reads = inbox.reads();
        let third = inbox.pump(&mut r);
        assert!(third.eof);
        assert_eq!(inbox.reads(), reads, "已 EOF 的连接不空转");
    }

    #[test]
    fn 管道断连错误当断连() {
        let mut r = Scripted::new(vec![
            data(&req(5)),
            Some(Err(ErrorKind::BrokenPipe)),
            data(&req(6)),
        ]);
        let mut inbox = Inbox::new();
        let out = inbox.pump(&mut r);
        assert_eq!(out.frames.len(), 1);
        assert!(out.eof);
        assert!(out.error.is_none(), "断连不该作为 IO 错误往上传");
    }

    #[test]
    fn 一轮读次数封顶_剩下的留给下一轮() {
        let mut stream = Vec::new();
        for seq in 1..=100 {
            stream.extend_from_slice(&req(seq));
        }
        // 一次只吐 64 字节，一轮只许读 2 次
        let chunks: Vec<_> = stream.chunks(64).map(data).collect();
        let mut r = Scripted::new(chunks);
        let mut inbox = Inbox::with_options(64, 2);

        let first = inbox.pump(&mut r);
        assert!(inbox.reads() <= 2, "读次数 {}", inbox.reads());
        assert_eq!(first.bytes, 128, "两次读 × 64 字节");

        let mut total = first.frames;
        while !inbox.eof() {
            total.extend(inbox.pump(&mut r).frames);
        }
        assert_eq!(total.len(), 100);
    }

    #[test]
    fn 最后一读失败_已解出的帧照样交出() {
        let mut r = Scripted::new(vec![data(&req(9)), Some(Err(ErrorKind::PermissionDenied))]);
        let mut inbox = Inbox::new();
        let out = inbox.pump(&mut r);
        assert_eq!(out.frames.len(), 1);
        assert_eq!(out.frames[0].seq, 9);
        let err = out.error.expect("要带出 IO 错误");
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert!(!inbox.eof());
        assert!(inbox.fatal().is_none());
    }

    #[test]
    fn 一直被中断会停不会转圈() {
        let plan = vec![Some(Err(ErrorKind::Interrupted)); 64];
        let mut r = Scripted::new(plan);
        let mut inbox = Inbox::with_options(64, 2);
        let out = inbox.pump(&mut r);
        assert_eq!(inbox.reads(), 2, "Interrupted 也要扣预算");
        assert!(!out.eof);
        assert!(out.error.is_none());
        assert!(out.is_idle());
    }

    #[test]
    fn 空连接一轮什么都没发生() {
        let out = Pumped::default();
        assert!(out.is_idle());
        let mut inbox = Inbox::new();
        let mut r = Scripted::new(vec![None]);
        assert!(inbox.pump(&mut r).is_idle());
    }
}
