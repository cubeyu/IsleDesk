//! 消息体 schema（§5.6.2 的 `payload` 字段）。
//!
//! 规格在 §5.6.2 写「payload：消息体（JSON 或二进制 schema，schema 归属 `isle-ipc`）」，
//! §5.6.3 只列了用途（配置下发、热键申请/释放、席位查询、健康查询；事件推送四类），
//! **字段一个都没给**。这一层就是把它定死的地方，否则内核和设置台会各写一套。
//!
//! ## 本层定死的五条
//!
//! 1. **二进制，不是 JSON**。`isle-ipc` 是零依赖 crate，拉一个 JSON 库进来会把
//!    「纯逻辑、能在 Linux CI 上逐字节单测」这个定位换成「跟着解析库的行为走」。
//! 2. **payload = `[kind u8][body...]`**，所有整数小端。`kind` 的空间按消息类别分开
//!    编号（请求 `0x01..`、事件 `0x40..`、响应 `0x80..`），三张表互不重叠，所以
//!    「响应 kind 混进请求」会被 [`Request::decode`] 当未知 kind 拒掉，不需要额外的
//!    类别检查。
//! 3. **配置与状态的「内容」一律用 `bytes` 搬，本层不解**。`ApplyConfig` 里那坨是
//!    `design/tokens.json` 派生出的外观配置，`Seats` / `Health` 的答复是
//!    `isle-core` 的结构 —— 它们的 schema 归各自的 crate。IPC 若在此处再定义一遍
//!    配置字段，就变成第三份真源，改一个间距要同步三处。本层只保证「同一段字节原样
//!    到达对端」。
//! 4. **字符串上限 4096 字节**（[`MAX_STR`]），长度前缀 `u16`；`bytes` 的长度前缀
//!    `u32`，但**解码时先比对剩余字节再分配**，不然对端声称 4 GiB 就能让本端
//!    `with_capacity` 一次性把内存拉满。
//! 5. **解码严格**：截断、尾随字节、未知 kind、非法 UTF-8 全是错误，一个都不静默吞。
//!    尾随字节尤其要报 —— 多出来的字节说明两端对同一条消息的长度理解不一致，吞掉它
//!    会让错位一路带到后面的帧。
//!
//! ## 加字段怎么办
//!
//! 给已有 `kind` 的 body 尾部追加字段是**不兼容**变更（老端会把它算成尾随字节）：
//! 按 §5.6.4 升主版本，双方在握手阶段就会拒。**不要**用一个新 `kind` 冒充「向后兼容
//! 的字段新增」—— 老端收到未知 kind 同样按协议错误处理，而且日志里看不出是版本问题。

use std::fmt;
use std::str;

/// 字符串字段上限：4096 字节（规格未定，本层决定，见模块文档第 4 条）。
pub const MAX_STR: usize = 4096;

/// payload 编解码错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 字节不够：`need` 是这条消息到该字段为止需要的总长，`have` 是实际长度。
    Truncated { need: usize, have: usize },
    /// 解完应有的字段后还剩字节。
    Trailing { extra: usize },
    /// `kind` 不在本类别（请求 / 响应 / 事件）的表里。
    UnknownKind { kind: u8 },
    /// 字符串长度前缀超过 [`MAX_STR`]。
    StrTooLong { len: usize },
    /// 字符串字段不是合法 UTF-8，`offset` 是 payload 内的绝对偏移。
    NotUtf8 { offset: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { need, have } => {
                write!(f, "payload 截断：到该字段需要 {need} 字节，实际 {have}")
            }
            Self::Trailing { extra } => write!(f, "payload 尾部多出 {extra} 字节"),
            Self::UnknownKind { kind } => write!(f, "未知 payload kind 0x{kind:02X}"),
            Self::StrTooLong { len } => write!(f, "字符串长度 {len} 超过上限 {MAX_STR}"),
            Self::NotUtf8 { offset } => write!(f, "字符串字段在偏移 {offset} 处不是合法 UTF-8"),
        }
    }
}

impl std::error::Error for Error {}

/// 设置台 → 内核的请求（§5.6.3「请求-响应」左半边；v1 只走这个方向）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// 配置下发：body 是外观配置 blob（schema 归外观层，见模块文档第 3 条）。
    ApplyConfig(Vec<u8>),
    /// 热键申请：`action` 是动作标识（如 `island.toggle`），`chord` 是按下的键。
    KeybindClaim { action: String, chord: String },
    /// 热键释放：只按动作标识放开。
    KeybindRelease { action: String },
    /// 席位查询：问内核当前四表面各占哪个席位。
    Seats,
    /// 健康查询：问内核各表面 `health` 与最近一次失败原因。
    Health,
}

/// 请求 kind 编码值。
pub const REQ_APPLY_CONFIG: u8 = 0x01;
/// 见 [`REQ_APPLY_CONFIG`]。
pub const REQ_KEYBIND_CLAIM: u8 = 0x02;
/// 见 [`REQ_APPLY_CONFIG`]。
pub const REQ_KEYBIND_RELEASE: u8 = 0x03;
/// 见 [`REQ_APPLY_CONFIG`]。
pub const REQ_SEATS: u8 = 0x04;
/// 见 [`REQ_APPLY_CONFIG`]。
pub const REQ_HEALTH: u8 = 0x05;

/// 对请求的响应（§5.6.3「每请求对应一响应」）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    /// 成功：body 是该请求约定的答复 blob（`Seats` / `Health` 有内容，`ApplyConfig` 为空）。
    Ok(Vec<u8>),
    /// 失败：`code` 是稳定错误码（日志与文案按它分支），`message` 给人看。
    Err { code: u16, message: String },
}

/// 响应 kind 编码值。
pub const RES_OK: u8 = 0x80;
/// 见 [`RES_OK`]。
pub const RES_ERR: u8 = 0x81;

/// 内核 → 设置台的推送（§5.6.3「事件推送」，四类）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// 外观变更（外观总线切了 token 版本）。
    Appearance(Vec<u8>),
    /// 表面健康变化（`health = Degraded / Failed` 时来一条）。
    Health(Vec<u8>),
    /// 席位裁决（谁拿到了哪个席位）。
    Seat(Vec<u8>),
    /// 台账恢复报告（§5.7 的 `Stale` 清理结果）。
    Ledger(Vec<u8>),
}

/// 事件 kind 编码值。
pub const EVT_APPEARANCE: u8 = 0x40;
/// 见 [`EVT_APPEARANCE`]。
pub const EVT_HEALTH: u8 = 0x41;
/// 见 [`EVT_APPEARANCE`]。
pub const EVT_SEAT: u8 = 0x42;
/// 见 [`EVT_APPEARANCE`]。
pub const EVT_LEDGER: u8 = 0x43;

// ---------------------------------------------------------------- 写入

fn put_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    // 超长是编程错误：本端造了一条自己都不该造的消息，panic 比线上截断好查。
    let len = u16::try_from(bytes.len()).expect("字符串超过 u16 上限");
    assert!(
        bytes.len() <= MAX_STR,
        "字符串 {} 字节超过上限 {MAX_STR}",
        bytes.len()
    );
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    let len = u32::try_from(b.len()).expect("blob 超过 4 GiB");
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(b);
}

// ---------------------------------------------------------------- 读取

/// 读游标。只记位置，不复制。
struct Cursor<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(n).ok_or(Error::Truncated {
            need: usize::MAX,
            have: self.buf.len(),
        })?;
        if end > self.buf.len() {
            return Err(Error::Truncated {
                need: end,
                have: self.buf.len(),
            });
        }
        let out = &self.buf[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string(&mut self) -> Result<String, Error> {
        let len = usize::from(self.u16()?);
        if len > MAX_STR {
            return Err(Error::StrTooLong { len });
        }
        let offset = self.at;
        let raw = self.take(len)?;
        let s = str::from_utf8(raw).map_err(|e| Error::NotUtf8 {
            offset: offset + e.valid_up_to(),
        })?;
        Ok(s.to_owned())
    }

    /// 长度前缀的 blob。**先比剩余长度再分配**，见模块文档第 4 条。
    fn blob(&mut self) -> Result<Vec<u8>, Error> {
        let len = self.u32()? as usize;
        // `take` 内部先比较再切片，这里有界分配只有通过比较之后才会发生。
        let raw = self.take(len)?;
        Ok(raw.to_vec())
    }

    fn done(self) -> Result<(), Error> {
        if self.at == self.buf.len() {
            Ok(())
        } else {
            Err(Error::Trailing {
                extra: self.buf.len() - self.at,
            })
        }
    }
}

impl Request {
    /// 编码成 payload 字节。
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::ApplyConfig(blob) => {
                out.push(REQ_APPLY_CONFIG);
                put_bytes(&mut out, blob);
            }
            Self::KeybindClaim { action, chord } => {
                out.push(REQ_KEYBIND_CLAIM);
                put_str(&mut out, action);
                put_str(&mut out, chord);
            }
            Self::KeybindRelease { action } => {
                out.push(REQ_KEYBIND_RELEASE);
                put_str(&mut out, action);
            }
            Self::Seats => out.push(REQ_SEATS),
            Self::Health => out.push(REQ_HEALTH),
        }
        out
    }

    /// 从 payload 字节解一条请求。
    pub fn decode(payload: &[u8]) -> Result<Self, Error> {
        let mut c = Cursor::new(payload);
        let kind = c.u8()?;
        let req = match kind {
            REQ_APPLY_CONFIG => Self::ApplyConfig(c.blob()?),
            REQ_KEYBIND_CLAIM => Self::KeybindClaim {
                action: c.string()?,
                chord: c.string()?,
            },
            REQ_KEYBIND_RELEASE => Self::KeybindRelease {
                action: c.string()?,
            },
            REQ_SEATS => Self::Seats,
            REQ_HEALTH => Self::Health,
            other => return Err(Error::UnknownKind { kind: other }),
        };
        c.done()?;
        Ok(req)
    }
}

impl Response {
    /// 编码成 payload 字节。
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Ok(blob) => {
                out.push(RES_OK);
                put_bytes(&mut out, blob);
            }
            Self::Err { code, message } => {
                out.push(RES_ERR);
                out.extend_from_slice(&code.to_le_bytes());
                put_str(&mut out, message);
            }
        }
        out
    }

    /// 从 payload 字节解一条响应。
    pub fn decode(payload: &[u8]) -> Result<Self, Error> {
        let mut c = Cursor::new(payload);
        let kind = c.u8()?;
        let res = match kind {
            RES_OK => Self::Ok(c.blob()?),
            RES_ERR => Self::Err {
                code: c.u16()?,
                message: c.string()?,
            },
            other => return Err(Error::UnknownKind { kind: other }),
        };
        c.done()?;
        Ok(res)
    }
}

impl Event {
    /// 编码成 payload 字节。
    pub fn encode(&self) -> Vec<u8> {
        let (kind, blob) = match self {
            Self::Appearance(b) => (EVT_APPEARANCE, b),
            Self::Health(b) => (EVT_HEALTH, b),
            Self::Seat(b) => (EVT_SEAT, b),
            Self::Ledger(b) => (EVT_LEDGER, b),
        };
        let mut out = Vec::with_capacity(5 + blob.len());
        out.push(kind);
        put_bytes(&mut out, blob);
        out
    }

    /// 从 payload 字节解一条事件。
    pub fn decode(payload: &[u8]) -> Result<Self, Error> {
        let mut c = Cursor::new(payload);
        let kind = c.u8()?;
        let evt = match kind {
            EVT_APPEARANCE => Self::Appearance(c.blob()?),
            EVT_HEALTH => Self::Health(c.blob()?),
            EVT_SEAT => Self::Seat(c.blob()?),
            EVT_LEDGER => Self::Ledger(c.blob()?),
            other => return Err(Error::UnknownKind { kind: other }),
        };
        c.done()?;
        Ok(evt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt_req(r: Request) -> Request {
        let bytes = r.encode();
        let back = Request::decode(&bytes).expect("同版本编码必须自解");
        assert_eq!(Request::decode(&back.encode()).unwrap(), back, "重编要幂等");
        back
    }

    #[test]
    fn 配置下发往返含空与一兆() {
        assert_eq!(
            rt_req(Request::ApplyConfig(Vec::new())),
            Request::ApplyConfig(vec![])
        );
        let big = vec![0xA5; 1024 * 1024];
        assert_eq!(
            rt_req(Request::ApplyConfig(big.clone())),
            Request::ApplyConfig(big)
        );
    }

    #[test]
    fn 热键申请往返() {
        let r = Request::KeybindClaim {
            action: "island.toggle".into(),
            chord: "Ctrl+Alt+Space".into(),
        };
        assert_eq!(rt_req(r.clone()), r);
    }

    #[test]
    fn 热键释放往返() {
        let r = Request::KeybindRelease {
            action: "dock.reveal".into(),
        };
        assert_eq!(rt_req(r.clone()), r);
    }

    #[test]
    fn 两个无体请求各占一字节() {
        assert_eq!(Request::Seats.encode(), vec![REQ_SEATS]);
        assert_eq!(Request::Health.encode(), vec![REQ_HEALTH]);
    }

    #[test]
    fn 无体请求挂尾随字节要报错() {
        assert_eq!(
            Request::decode(&[REQ_SEATS, 0x00]),
            Err(Error::Trailing { extra: 1 })
        );
    }

    #[test]
    fn 响应成功与失败往返() {
        let ok = Response::Ok(b"{\"seats\":4}".to_vec());
        assert_eq!(Response::decode(&ok.encode()).unwrap(), ok);

        let err = Response::Err {
            code: 0x0A02,
            message: "管道未就绪".into(),
        };
        assert_eq!(Response::decode(&err.encode()).unwrap(), err);
        // 错误码小端：0x0A02 → 02 0A
        assert_eq!(err.encode()[1], 0x02);
        assert_eq!(err.encode()[2], 0x0A);
    }

    #[test]
    fn 四类事件往返() {
        for e in [
            Event::Appearance(b"v2".to_vec()),
            Event::Health(b"dock=Degraded".to_vec()),
            Event::Seat(b"bar".to_vec()),
            Event::Ledger(b"stale=0".to_vec()),
        ] {
            assert_eq!(Event::decode(&e.encode()).unwrap(), e);
        }
    }

    #[test]
    fn 未知请求kind要拒() {
        assert_eq!(
            Request::decode(&[0x7F]),
            Err(Error::UnknownKind { kind: 0x7F })
        );
    }

    #[test]
    fn 类别之间的kind互不认() {
        // 响应 kind 喂给请求解码器、事件 kind 喂给响应解码器，都是未知 kind。
        assert_eq!(
            Request::decode(&[RES_OK, 0, 0, 0, 0]),
            Err(Error::UnknownKind { kind: RES_OK })
        );
        assert_eq!(
            Response::decode(&[EVT_SEAT, 0, 0, 0, 0]),
            Err(Error::UnknownKind { kind: EVT_SEAT })
        );
        assert_eq!(
            Event::decode(&[REQ_SEATS]),
            Err(Error::UnknownKind { kind: REQ_SEATS })
        );
    }

    #[test]
    fn 三张kind表不重叠() {
        let req = [
            REQ_APPLY_CONFIG,
            REQ_KEYBIND_CLAIM,
            REQ_KEYBIND_RELEASE,
            REQ_SEATS,
            REQ_HEALTH,
        ];
        let evt = [EVT_APPEARANCE, EVT_HEALTH, EVT_SEAT, EVT_LEDGER];
        let res = [RES_OK, RES_ERR];
        for a in req {
            assert!(!evt.contains(&a) && !res.contains(&a), "0x{a:02X} 撞号");
            assert!(
                !(0x40..0x80).contains(&a) && a < 0x40,
                "请求段应在 0x00..0x40"
            );
        }
        for a in evt {
            assert!(!res.contains(&a), "0x{a:02X} 撞号");
            assert!((0x40..0x80).contains(&a), "事件段应在 0x40..0x80");
        }
        for a in res {
            assert!(a >= 0x80, "响应段应在 0x80..");
        }
    }

    #[test]
    fn 空payload报截断() {
        assert_eq!(
            Request::decode(&[]),
            Err(Error::Truncated { need: 1, have: 0 })
        );
        assert_eq!(
            Event::decode(&[]),
            Err(Error::Truncated { need: 1, have: 0 })
        );
    }

    #[test]
    fn 只有kind的配置下发报截断() {
        // 需要 1 + 4 字节长度前缀
        assert_eq!(
            Request::decode(&[REQ_APPLY_CONFIG]),
            Err(Error::Truncated { need: 5, have: 1 })
        );
    }

    #[test]
    fn 声称四吉但不给字节只报截断不分配() {
        // len = u32::MAX，实际 0 字节。解码要先比较再分配，所以这里必须是错误而不是 OOM。
        assert_eq!(
            Request::decode(&[REQ_APPLY_CONFIG, 0xFF, 0xFF, 0xFF, 0xFF]),
            Err(Error::Truncated {
                need: 5 + u32::MAX as usize,
                have: 5
            })
        );
    }

    #[test]
    fn 字符串超上限要拒() {
        let mut p = vec![REQ_KEYBIND_RELEASE];
        p.extend_from_slice(&(MAX_STR as u16 + 1).to_le_bytes());
        assert_eq!(
            Request::decode(&p),
            Err(Error::StrTooLong { len: MAX_STR + 1 })
        );
    }

    #[test]
    fn 字符串正好上限能过() {
        let action = "a".repeat(MAX_STR);
        let r = Request::KeybindRelease {
            action: action.clone(),
        };
        assert_eq!(rt_req(r.clone()), r);
    }

    #[test]
    fn 非法utf8报偏移() {
        let mut p = vec![REQ_KEYBIND_RELEASE];
        p.extend_from_slice(&2u16.to_le_bytes());
        p.extend_from_slice(&[0xFF, 0xFE]);
        assert_eq!(Request::decode(&p), Err(Error::NotUtf8 { offset: 3 }));
    }

    #[test]
    fn 热键申请只给一个字符串报截断() {
        let mut p = vec![REQ_KEYBIND_CLAIM];
        put_str(&mut p, "island.toggle");
        // 缺 chord 的 u16 长度前缀
        assert_eq!(
            Request::decode(&p),
            Err(Error::Truncated {
                need: p.len() + 2,
                have: p.len()
            })
        );
    }

    #[test]
    fn 错误文案带得出是哪条() {
        assert_eq!(
            Error::UnknownKind { kind: 0x7F }.to_string(),
            "未知 payload kind 0x7F"
        );
        assert_eq!(
            Error::Trailing { extra: 3 }.to_string(),
            "payload 尾部多出 3 字节"
        );
        assert!(Error::NotUtf8 { offset: 7 }.to_string().contains("偏移 7"));
    }
}
