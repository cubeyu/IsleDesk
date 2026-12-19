//! 消息信封（§5.6.2）编解码与增量拆帧。
//!
//! 服务端和设置台都用这一份：[`Envelope::encode`] 出字节，[`Decoder`] 把管道里来的
//! 字节流拆回 [`Envelope`]。拆帧要能吃「半帧」—— 命名管道读一次拿到多少字节是
//! 系统定的，可能连头部都没齐，也可能是两帧拼在一次读里。

use crate::crc32::crc32;

/// 信封 magic，固定 `0x4953_4C44`（`"ISLD"`，§5.6.2 设计值）。
pub const MAGIC: u32 = 0x4953_4C44;
/// 协议版本，`1`（§5.6.2 设计值）。字段是 `u8`，按 §5.6.4 只表示主版本。
pub const VERSION: u8 = 1;
/// 头部长度：magic(4) + version(1) + seq(4) + type(1) + len(4)。
pub const HEADER_LEN: usize = 14;
/// 单帧 payload 上限：1 MiB。规格未定，见 crate 文档第 2 条。
pub const MAX_PAYLOAD: u32 = 1024 * 1024;

/// 消息类别（§5.6.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 设置台 → 内核，或内核 → 设置台；每请求对应一响应
    Request,
    /// 对某条请求的响应，`seq` 与请求相同
    Response,
    /// 内核 → 设置台，不要求逐条响应
    Event,
}

impl Kind {
    /// 线上编码值。
    pub fn code(self) -> u8 {
        match self {
            Self::Request => 0,
            Self::Response => 1,
            Self::Event => 2,
        }
    }

    /// 线上编码值 → 类别；未知值给 `None`（由调用方按版本不兼容处理）。
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Request),
            1 => Some(Self::Response),
            2 => Some(Self::Event),
            _ => None,
        }
    }

    /// 日志用的稳定名字。
    pub fn name(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
            Self::Event => "event",
        }
    }
}

/// 一条完整消息。
///
/// `Debug` 手写：默认 derive 会把 1 MiB 的 payload 整个打进日志，谁在错误分支里
/// `{:?}` 一下就是一次日志风暴。
#[derive(Clone, PartialEq, Eq)]
pub struct Envelope {
    /// 消息类别
    pub kind: Kind,
    /// 请求序列号；响应与事件回带同一 `seq`
    pub seq: u32,
    /// 消息体（schema 归属本 crate 之外的调用方，这里只搬字节）
    pub payload: Vec<u8>,
}

impl Envelope {
    /// 请求。
    pub fn request(seq: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            kind: Kind::Request,
            seq,
            payload: payload.into(),
        }
    }

    /// 响应（`seq` 必须回带请求的号）。
    pub fn response(seq: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            kind: Kind::Response,
            seq,
            payload: payload.into(),
        }
    }

    /// 事件推送。
    pub fn event(seq: u32, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            kind: Kind::Event,
            seq,
            payload: payload.into(),
        }
    }

    /// payload 超上限时 [`encode`](Self::encode) 会 panic —— 这是**编程错误**而不是
    /// 输入错误：上限的意义是不让对端写进一条我们收不下的帧，本端也不该造。
    pub fn encode(&self) -> Vec<u8> {
        let len = u32::try_from(self.payload.len()).expect("payload 超过 4 GiB");
        assert!(
            len <= MAX_PAYLOAD,
            "payload {len} 字节超过单帧上限 {MAX_PAYLOAD}"
        );
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len() + 4);
        // magic 直写 ASCII「ISLD」：数值与 §5.6.2 的 0x49534C44 相同，见 crate 文档第 1 条
        out.extend_from_slice(&MAGIC.to_be_bytes());
        out.push(VERSION);
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.push(self.kind.code());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&self.payload);
        let sum = crc32(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        out
    }
}

/// 定帧已经不可信的错误：出现即断开连接，不要在同一字节流上继续读。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fatal {
    /// magic 不对（流错位、连到了别的服务、或对端根本不是 IsleDesk）
    BadMagic { got: u32 },
    /// 版本不一致（§5.6.4：主版本不一致即握手拒绝）
    ProtocolMismatch { ours: u8, peer: u8 },
    /// `type` 取值不在 0/1/2 里
    UnknownKind { code: u8 },
    /// `len` 超过 [`MAX_PAYLOAD`]
    PayloadTooLarge { len: u32, max: u32 },
}

impl std::fmt::Display for Fatal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadMagic { got } => {
                write!(f, "信封 magic 不对：0x{got:08X}（期望 0x{MAGIC:08X}）")
            }
            Self::ProtocolMismatch { ours, peer } => {
                write!(f, "protocol_mismatch：本端 v{ours}，对端 v{peer}")
            }
            Self::UnknownKind { code } => write!(f, "未知消息类别：{code}"),
            Self::PayloadTooLarge { len, max } => {
                write!(f, "payload {len} 字节超过上限 {max}")
            }
        }
    }
}

/// 拆一帧的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// CRC 不符：头部自洽、这一帧的边界是对的，**只丢这条**（§5.6 错误表 `E_CRC`）
    Checksum {
        kind: Kind,
        seq: u32,
        expected: u32,
        actual: u32,
    },
    /// 定帧不可信，连接作废
    Fatal(Fatal),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Checksum {
                kind,
                seq,
                expected,
                actual,
            } => write!(
                f,
                "E_CRC：{} #{seq} 期望 0x{expected:08X} 实得 0x{actual:08X}",
                kind.name()
            ),
            Self::Fatal(e) => write!(f, "E_PROTO：{e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// 版本协商（§5.6.4）：`version` 是主版本，相等即兼容。
pub fn negotiate(peer: u8) -> Result<u8, Fatal> {
    if peer == VERSION {
        Ok(VERSION)
    } else {
        Err(Fatal::ProtocolMismatch {
            ours: VERSION,
            peer,
        })
    }
}

/// 增量拆帧器：把管道读到的字节喂进来，吐出完整的 [`Envelope`]。
///
/// 缓冲只在「半帧」时留下未消费的字节；正常帧读完即 `drain`，不会随连接时长涨。
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
    poison: Option<Fatal>,
}

impl Decoder {
    /// 空缓冲。
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否已因 [`FrameError::Fatal`] 作废；作废后所有调用都返回同一个错误。
    pub fn is_poisoned(&self) -> bool {
        self.poison.is_some()
    }

    /// 当前还压着多少未消费字节（诊断用）。
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    /// 喂字节。可以一次喂半帧，也可以一次喂十帧。
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// 取下一帧：`Ok(Some(_))` 有帧、`Ok(None)` 字节还没齐（等下次 `push`）。
    pub fn next_frame(&mut self) -> Result<Option<Envelope>, FrameError> {
        self.next_frame_with_len()
            .map(|frame| frame.map(|(env, _)| env))
    }

    /// 同 [`next_frame`](Self::next_frame)，多回一个「这帧占了多少字节」——
    /// 客户端按读到的字节数记账、或测试要验证拆帧边界时用。
    pub fn next_frame_with_len(&mut self) -> Result<Option<(Envelope, usize)>, FrameError> {
        if let Some(fatal) = &self.poison {
            return Err(FrameError::Fatal(fatal.clone()));
        }
        if self.buf.len() < HEADER_LEN {
            return Ok(None);
        }

        let magic = u32::from_be_bytes(self.buf[0..4].try_into().expect("4 字节"));
        if magic != MAGIC {
            return Err(self.fail(Fatal::BadMagic { got: magic }));
        }
        let version = self.buf[4];
        if version != VERSION {
            return Err(self.fail(Fatal::ProtocolMismatch {
                ours: VERSION,
                peer: version,
            }));
        }
        let seq = u32::from_le_bytes(self.buf[5..9].try_into().expect("4 字节"));
        let kind_code = self.buf[9];
        let Some(kind) = Kind::from_code(kind_code) else {
            return Err(self.fail(Fatal::UnknownKind { code: kind_code }));
        };
        let len = u32::from_le_bytes(self.buf[10..14].try_into().expect("4 字节"));
        if len > MAX_PAYLOAD {
            return Err(self.fail(Fatal::PayloadTooLarge {
                len,
                max: MAX_PAYLOAD,
            }));
        }

        let total = HEADER_LEN + len as usize + 4;
        if self.buf.len() < total {
            return Ok(None);
        }

        let expected = u32::from_le_bytes(self.buf[total - 4..total].try_into().expect("4 字节"));
        let actual = crc32(&self.buf[..total - 4]);
        let payload = self.buf[HEADER_LEN..total - 4].to_vec();
        self.buf.drain(..total);
        if expected != actual {
            return Err(FrameError::Checksum {
                kind,
                seq,
                expected,
                actual,
            });
        }
        Ok(Some((Envelope { kind, seq, payload }, total)))
    }

    fn fail(&mut self, fatal: Fatal) -> FrameError {
        self.poison = Some(fatal.clone());
        self.buf.clear();
        FrameError::Fatal(fatal)
    }
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Envelope")
            .field("kind", &self.kind.name())
            .field("seq", &self.seq)
            .field("payload", &format_args!("{} 字节", self.payload.len()))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 三类消息往返保真() {
        let req = Envelope::request(7, b"{\"op\":\"get_seats\"}".to_vec());
        let bytes = req.encode();
        assert_eq!(bytes.len(), HEADER_LEN + req.payload.len() + 4);
        let mut dec = Decoder::new();
        dec.push(&bytes);
        assert_eq!(dec.next_frame().unwrap(), Some(req));
        assert_eq!(dec.buffered(), 0);
    }

    #[test]
    fn seq_取到_u32_上界也不丢() {
        let env = Envelope::event(u32::MAX, b"x".to_vec());
        let mut dec = Decoder::new();
        dec.push(&env.encode());
        assert_eq!(dec.next_frame().unwrap().unwrap().seq, u32::MAX);
    }

    #[test]
    fn 空_payload_合法() {
        let env = Envelope::response(1, Vec::new());
        let mut dec = Decoder::new();
        dec.push(&env.encode());
        let got = dec.next_frame().unwrap().unwrap();
        assert!(got.payload.is_empty());
        assert_eq!(got.kind, Kind::Response);
    }

    #[test]
    fn 逐字节喂也能拆出来() {
        let bytes = Envelope::request(42, b"payload-1234567890".to_vec()).encode();
        let mut dec = Decoder::new();
        for (i, b) in bytes.iter().enumerate() {
            dec.push(&[*b]);
            let frame = dec.next_frame().unwrap();
            if i + 1 < bytes.len() {
                assert!(frame.is_none(), "第 {} 字节就出了帧", i + 1);
            } else {
                assert_eq!(frame.unwrap().seq, 42);
            }
        }
    }

    #[test]
    fn 半帧残留不被吞() {
        let bytes = Envelope::request(1, b"abcdef".to_vec()).encode();
        let (head, tail) = bytes.split_at(HEADER_LEN + 2);
        let mut dec = Decoder::new();
        dec.push(head);
        assert!(dec.next_frame().unwrap().is_none());
        assert_eq!(dec.buffered(), HEADER_LEN + 2);
        dec.push(tail);
        assert_eq!(dec.next_frame().unwrap().unwrap().payload, b"abcdef");
        assert_eq!(dec.buffered(), 0);
    }

    #[test]
    fn 一次喂三帧按序吐出() {
        let mut stream = Vec::new();
        for seq in 1..=3u32 {
            stream.extend_from_slice(&Envelope::request(seq, vec![seq as u8; 5]).encode());
        }
        let mut dec = Decoder::new();
        dec.push(&stream);
        for seq in 1..=3u32 {
            let (env, used) = dec.next_frame_with_len().unwrap().unwrap();
            assert_eq!(env.seq, seq);
            assert_eq!(used, HEADER_LEN + 5 + 4);
        }
        assert!(dec.next_frame().unwrap().is_none());
    }

    #[test]
    fn crc_坏了只丢这一条_下一条还能读() {
        let good1 = Envelope::request(1, b"one".to_vec()).encode();
        let mut bad = Envelope::request(2, b"two".to_vec()).encode();
        let mid = HEADER_LEN + 1;
        bad[mid] ^= 0xFF;
        let good3 = Envelope::request(3, b"three".to_vec()).encode();

        let mut dec = Decoder::new();
        dec.push(&good1);
        dec.push(&bad);
        dec.push(&good3);

        assert_eq!(dec.next_frame().unwrap().unwrap().seq, 1);
        match dec.next_frame() {
            Err(FrameError::Checksum { seq, kind, .. }) => {
                assert_eq!(seq, 2);
                assert_eq!(kind, Kind::Request);
            }
            other => panic!("期望 E_CRC，实得 {other:?}"),
        }
        assert!(!dec.is_poisoned(), "单条 CRC 错不该作废连接");
        assert_eq!(dec.next_frame().unwrap().unwrap().seq, 3);
    }

    #[test]
    fn magic_不对直接作废() {
        let mut bytes = Envelope::request(9, b"x".to_vec()).encode();
        bytes[0] ^= 0xFF;
        let mut dec = Decoder::new();
        dec.push(&bytes);
        match dec.next_frame() {
            Err(FrameError::Fatal(Fatal::BadMagic { got })) => assert_ne!(got, MAGIC),
            other => panic!("期望 BadMagic，实得 {other:?}"),
        }
        assert!(dec.is_poisoned());
        assert_eq!(dec.buffered(), 0);
        // 作废之后喂什么都不再解析
        dec.push(&Envelope::request(1, b"ok".to_vec()).encode());
        assert!(matches!(dec.next_frame(), Err(FrameError::Fatal(_))));
    }

    #[test]
    fn 版本不一致按协议不兼容处理() {
        let mut bytes = Envelope::request(1, b"x".to_vec()).encode();
        bytes[4] = 2;
        let mut dec = Decoder::new();
        dec.push(&bytes);
        match dec.next_frame() {
            Err(FrameError::Fatal(Fatal::ProtocolMismatch { ours, peer })) => {
                assert_eq!(ours, VERSION);
                assert_eq!(peer, 2);
            }
            other => panic!("期望 ProtocolMismatch，实得 {other:?}"),
        }
    }

    #[test]
    fn 未知类别作废() {
        let mut bytes = Envelope::request(1, b"x".to_vec()).encode();
        bytes[9] = 9;
        let mut dec = Decoder::new();
        dec.push(&bytes);
        assert_eq!(
            dec.next_frame(),
            Err(FrameError::Fatal(Fatal::UnknownKind { code: 9 }))
        );
    }

    #[test]
    fn len_超上限不作分配直接拒() {
        let mut bytes = Envelope::request(1, b"x".to_vec()).encode();
        // 只改头部 len，不真的跟 1 MiB 字节：这正是要拦的那类攻击/错端
        bytes[10..14].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        let mut dec = Decoder::new();
        dec.push(&bytes);
        assert_eq!(
            dec.next_frame(),
            Err(FrameError::Fatal(Fatal::PayloadTooLarge {
                len: MAX_PAYLOAD + 1,
                max: MAX_PAYLOAD
            }))
        );
    }

    #[test]
    fn 恰好上限的帧能过() {
        let env = Envelope::event(5, vec![0xABu8; MAX_PAYLOAD as usize]);
        let mut dec = Decoder::new();
        dec.push(&env.encode());
        let got = dec.next_frame().unwrap().unwrap();
        assert_eq!(got.payload.len(), MAX_PAYLOAD as usize);
    }

    #[test]
    fn 头部只到_13_字节时继续等() {
        let bytes = Envelope::request(1, b"x".to_vec()).encode();
        let mut dec = Decoder::new();
        dec.push(&bytes[..HEADER_LEN - 1]);
        assert!(dec.next_frame().unwrap().is_none());
        assert_eq!(dec.buffered(), HEADER_LEN - 1);
    }

    #[test]
    fn 版本协商只认主版本相等() {
        assert_eq!(negotiate(VERSION), Ok(VERSION));
        assert!(matches!(
            negotiate(2),
            Err(Fatal::ProtocolMismatch { peer: 2, .. })
        ));
        assert!(matches!(
            negotiate(0),
            Err(Fatal::ProtocolMismatch { peer: 0, .. })
        ));
    }

    #[test]
    fn 编码出来的头部布局与规格一致() {
        let bytes = Envelope::request(0x0102_0304, b"hi".to_vec()).encode();
        assert_eq!(&bytes[0..4], b"ISLD", "magic 线上就是 ASCII，不许写成 DLIS");
        assert_eq!(bytes[4], 1);
        assert_eq!(&bytes[5..9], &[0x04, 0x03, 0x02, 0x01], "seq 小端");
        assert_eq!(bytes[9], 0);
        assert_eq!(&bytes[10..14], &[2, 0, 0, 0], "len 小端");
        assert_eq!(&bytes[14..16], b"hi");
        assert_eq!(
            u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            crc32(&bytes[..16])
        );
    }

    #[test]
    fn debug_不打印整段_payload() {
        let text = format!("{:?}", Envelope::event(1, vec![0u8; 4096]));
        assert!(text.contains("4096 字节"));
        assert!(text.len() < 120, "Debug 输出被 payload 撑爆：{text}");
    }
}
