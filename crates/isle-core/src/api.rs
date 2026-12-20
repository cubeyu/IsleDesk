//! 设置台那一侧：把请求写成字节，把答复读回成结构。
//!
//! [`respond`](crate::respond) 只保证"内核这么答"，此前**没有任何东西保证"设置台这么读"**。
//! 两侧各照文档写一份布局，写法一错就是静默错位——第五十三批的 `Health` 答复体就错过
//! 一次：文档按 52 字节算，真布局是 56（`Response::Ok` 编码是 `[kind][u32 len][blob]`，
//! 那一层不算在内）。那一回是单测抓出来的，可单测只管服务端自己。
//!
//! 这一层把两侧放进同一份测试里互校：请求由这边造、答复由 [`KernelResponder`] 真答，
//! 解析器必须原样读回服务端刚写进去的值。布局一漂，测试立刻红，而不是等到设置台上
//! 显示"配置版本 0"。
//!
//! [`KernelResponder`]: crate::respond::KernelResponder
//!
//! ## 三条定死
//!
//! 1. **布局版本不认识就拒，不猜**。`Seats` / `Health` 答复体第一个字节是布局版本，
//!    不等于本文件认识的 [`SEATS_LAYOUT`] / [`HEALTH_LAYOUT`] 一律报
//!    [`ApiError::Layout`]。按"多出来的字节应该不影响"去读，出来的数字比报错更坏。
//! 2. **长度必须严丝合缝**。截断、尾随字节都拒——`Seats` 也拒索引重复，因为重复索引
//!    意味着"两块表面挤在同一个格子里"，读下去会把 Dock 的数标到岛头上。
//! 3. **错误码原样透出，不改写**。内核给的四个码（[`ERR_BAD_CHORD`] 等）是稳定契约，
//!    设置台按码分支、按 message 显示；这一层只是把它们包成 [`ErrorInfo`]，不重新
//!    解释，也不把码翻译成别的数。

use isle_ipc::payload::{Request, Response};

use crate::components::Surface;
use crate::respond::{HEALTH_LAYOUT, SEATS_LAYOUT};

/// 热键串不合法（含系统保留组合）。与 [`crate::respond::ERR_BAD_CHORD`] 同值。
pub use crate::respond::ERR_BAD_CHORD;
/// 配置 blob 不是合法 TOML。与 [`crate::respond::ERR_BAD_CONFIG`] 同值。
pub use crate::respond::ERR_BAD_CONFIG;
/// 键已被别的动作占着。与 [`crate::respond::ERR_CHORD_TAKEN`] 同值。
pub use crate::respond::ERR_CHORD_TAKEN;
/// 请求体解不出。与 [`crate::respond::ERR_UNKNOWN_REQUEST`] 同值。
pub use crate::respond::ERR_UNKNOWN_REQUEST;

/// `Seats` 答复体里单块席位占的字节数：`[index][enabled][implemented]`。
const SEAT_STRIDE: usize = 3;

/// `Health` 答复体里计数字段的个数。
const HEALTH_FIELDS: usize = 8;

/// 一块表面的席位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seat {
    /// 哪块表面（由答复里的索引字节定位）。
    pub surface: Surface,
    /// 内核里这块开着没有。
    pub enabled: bool,
    /// 这个版本里这块真有实现没有。`widgets` 恒 `false`。
    pub implemented: bool,
}

/// `Seats` 答复读回来的样子：固定五块，顺序同 [`Surface::ALL`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seats {
    /// 五块席位，顺序与内核 [`Surface::ALL`] 一致。
    pub seats: [Seat; 5],
}

impl Seats {
    /// 按表面取那一块。五块恒在，所以一定取得到。
    pub fn get(&self, surface: Surface) -> &Seat {
        &self.seats[surface as usize]
    }
}

/// `Health` 答复读回来的样子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    /// 配置版本，`ApplyConfig` 每成功一次加一。
    pub config_rev: u32,
    /// 当前挂着几个热键。
    pub keybinds: u32,
    /// 最近一次收下的配置报了几条 issue。
    pub issues: u32,
    /// 应答因出站队列满被拒的次数。
    pub refused: u32,
    /// 处理过几个连接。
    pub sessions: u32,
    /// 解出过几帧。
    pub frames: u32,
    /// 丢过几帧（CRC 错、头部非法等）。
    pub dropped: u32,
    /// IO 失败次数。
    pub failures: u32,
}

/// 内核回的错误：码给程序，文案给人。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorInfo {
    /// 四个稳定码之一。
    pub code: u16,
    /// 内核给的原文，直接显示，不重写。
    pub message: String,
}

/// 读答复时出的错。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// 内核明确拒了：带码与文案，属于"请求没错、内核不同意"。
    Refused(ErrorInfo),
    /// 答复体布局版本不认识。
    Layout(u8),
    /// 答复体长度不对、字段越界、索引重复等。
    Malformed(&'static str),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(e) => write!(f, "内核拒绝：码 {}，{}", e.code, e.message),
            Self::Layout(v) => write!(f, "答复布局版本 {v} 这个客户端不认识"),
            Self::Malformed(why) => write!(f, "答复体解不出：{why}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ErrorInfo> for ApiError {
    fn from(e: ErrorInfo) -> Self {
        Self::Refused(e)
    }
}

/// 席位查询的请求字节。
pub fn ask_seats() -> Vec<u8> {
    Request::Seats.encode()
}

/// 健康查询的请求字节。
pub fn ask_health() -> Vec<u8> {
    Request::Health.encode()
}

/// 配置下发的请求字节。`config` 是 TOML 文本本体（UTF-8）。
pub fn apply_config(config: &str) -> Vec<u8> {
    Request::ApplyConfig(config.as_bytes().to_vec()).encode()
}

/// 热键申请的请求字节。
pub fn claim_keybind(action: &str, chord: &str) -> Vec<u8> {
    Request::KeybindClaim {
        action: action.to_owned(),
        chord: chord.to_owned(),
    }
    .encode()
}

/// 热键释放的请求字节。
pub fn release_keybind(action: &str) -> Vec<u8> {
    Request::KeybindRelease {
        action: action.to_owned(),
    }
    .encode()
}

/// 只要"成了没有"的答复（`ApplyConfig` / `Keybind*` 的答复体是空的）。
pub fn ack(reply: &Response) -> Result<(), ApiError> {
    match ok_body(reply)? {
        [] => Ok(()),
        _ => Err(ApiError::Malformed("这类请求的成功答复不该带 body")),
    }
}

/// `Seats` 请求的答复。
pub fn seats(reply: &Response) -> Result<Seats, ApiError> {
    parse_seats(ok_body(reply)?)
}

/// `Health` 请求的答复。
pub fn health(reply: &Response) -> Result<Health, ApiError> {
    parse_health(ok_body(reply)?)
}

/// 成功答复的 body；失败答复转成 [`ApiError::Refused`]。
fn ok_body(reply: &Response) -> Result<&[u8], ApiError> {
    match reply {
        Response::Ok(body) => Ok(body),
        Response::Err { code, message } => Err(ApiError::Refused(ErrorInfo {
            code: *code,
            message: message.clone(),
        })),
    }
}

/// `Seats` 答复体的解析。
///
/// 布局：`[layout u8][count u8]([index u8][enabled u8][implemented u8])*`。
/// `count` 必须等于 [`Surface::ALL`] 的长度，`index` 必须按位置从 0 递增——布局版本 1
/// 把顺序定死在内核那份 [`Surface::ALL`] 上，乱序说明有人改了编码器却没加版本号。
pub fn parse_seats(body: &[u8]) -> Result<Seats, ApiError> {
    let (&layout, rest) = body
        .split_first()
        .ok_or(ApiError::Malformed("答复体是空的"))?;
    if layout != SEATS_LAYOUT {
        return Err(ApiError::Layout(layout));
    }
    let (&count, rest) = rest
        .split_first()
        .ok_or(ApiError::Malformed("席位答复缺块数"))?;
    let want = Surface::ALL.len();
    if usize::from(count) != want {
        return Err(ApiError::Malformed("席位块数与这一版不符"));
    }
    if rest.len() != want * SEAT_STRIDE {
        return Err(ApiError::Malformed("席位答复长度对不上块数"));
    }
    let mut seats = [Seat {
        surface: Surface::Bar,
        enabled: false,
        implemented: false,
    }; 5];
    for (position, chunk) in rest.chunks_exact(SEAT_STRIDE).enumerate() {
        let index = usize::from(chunk[0]);
        if index != position {
            return Err(ApiError::Malformed("席位索引重复或乱序"));
        }
        seats[position] = Seat {
            surface: Surface::ALL[position],
            enabled: chunk[1] != 0,
            implemented: chunk[2] != 0,
        };
    }
    Ok(Seats { seats })
}

/// `Health` 答复体的解析。
///
/// 布局：`[layout u8]` + 八个 `u32`（小端）：
/// `config_rev` / `keybinds` / `issues` / `refused` /
/// `sessions` / `frames` / `dropped` / `failures`。
pub fn parse_health(body: &[u8]) -> Result<Health, ApiError> {
    let (&layout, rest) = body
        .split_first()
        .ok_or(ApiError::Malformed("答复体是空的"))?;
    if layout != HEALTH_LAYOUT {
        return Err(ApiError::Layout(layout));
    }
    if rest.len() != HEALTH_FIELDS * 4 {
        return Err(ApiError::Malformed("健康答复长度对不上八个计数"));
    }
    let mut v = [0u32; HEALTH_FIELDS];
    for (slot, chunk) in v.iter_mut().zip(rest.chunks_exact(4)) {
        *slot = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    Ok(Health {
        config_rev: v[0],
        keybinds: v[1],
        issues: v[2],
        refused: v[3],
        sessions: v[4],
        frames: v[5],
        dropped: v[6],
        failures: v[7],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::components::{Components, SurfaceToggle};
    use crate::ipc_host::Host;
    use crate::respond::KernelResponder;
    use isle_ipc::Envelope;

    /// 拿一条请求去问真应答者，返回它的答复。
    fn ask(r: &mut KernelResponder, seq: u32, payload: Vec<u8>) -> Response {
        let req = Envelope::request(seq, payload);
        r.reply_to(&req, &Host::new())
    }

    #[test]
    fn 五条请求都落在这个版本认得的变体上() {
        assert_eq!(
            Request::decode(&ask_seats()),
            Ok(Request::Seats),
            "席位查询解回来不是一个变体"
        );
        assert_eq!(Request::decode(&ask_health()), Ok(Request::Health));
        assert_eq!(
            Request::decode(&apply_config("schema = 1\n")),
            Ok(Request::ApplyConfig(b"schema = 1\n".to_vec()))
        );
        assert_eq!(
            Request::decode(&claim_keybind("island.toggle", "Ctrl+Alt+I")),
            Ok(Request::KeybindClaim {
                action: "island.toggle".to_owned(),
                chord: "Ctrl+Alt+I".to_owned(),
            })
        );
        assert_eq!(
            Request::decode(&release_keybind("island.toggle")),
            Ok(Request::KeybindRelease {
                action: "island.toggle".to_owned()
            })
        );
    }

    #[test]
    fn 席位答复读回来与内核那五块一一对上() {
        let mut r = KernelResponder::new();
        let reply = ask(&mut r, 1, ask_seats());
        let parsed = seats(&reply).expect("刚写出来的席位答复该解得出");
        // 默认全开；widgets 有开关没实现。
        for (i, seat) in parsed.seats.iter().enumerate() {
            assert_eq!(seat.surface, Surface::ALL[i], "第 {i} 块的表面认错了");
            assert!(seat.enabled, "{} 默认该是开的", seat.surface);
            assert_eq!(seat.implemented, Surface::ALL[i].implemented());
        }
        assert!(!parsed.get(Surface::Widgets).implemented);
        assert!(parsed.get(Surface::Dock).implemented);
    }

    #[test]
    fn 关掉的表面读出来是关着不是不存在() {
        let components = Components {
            widgets: SurfaceToggle { enabled: false },
            ..Components::default()
        };
        let mut r = KernelResponder::with_components(components);
        let body = api_ok(ask(&mut r, 1, ask_seats()));
        let parsed = parse_seats(&body).expect("刚写出来的席位答复该解得出");
        assert!(!parsed.get(Surface::Widgets).enabled, "关掉的块读成了开着");
        assert_eq!(parsed.seats.len(), Surface::ALL.len());
    }

    #[test]
    fn 健康答复读回来与内核记的数一样() {
        let mut r = KernelResponder::with_components(Components::default());
        // 先铺一点可数的状态：一次成功下发 + 一次申请 + 一次坏请求。
        api_ok(ask(
            &mut r,
            1,
            apply_config("schema = 1\n[bar]\nenabled = true\n"),
        ));
        api_ok(ask(&mut r, 2, claim_keybind("island.toggle", "Ctrl+Alt+I")));
        let _ = ask(&mut r, 3, vec![0x7F]);

        let body = api_ok(ask(&mut r, 4, ask_health()));
        let h = parse_health(&body).expect("刚写出来的健康答复该解得出");
        assert_eq!(h.config_rev, r.config_rev(), "配置版本对不上");
        assert_eq!(h.keybinds, 1, "热键数对不上");
        assert_eq!(h.refused, r.refused() as u32);
        assert_eq!(h.sessions, 0, "内存里没起过连接");
        assert_eq!(h.frames, 0);
        assert_eq!(h.dropped, 0);
        assert_eq!(h.failures, 0);
    }

    #[test]
    fn 申请保留键读回码1且文案不丢() {
        let mut r = KernelResponder::new();
        let reply = ask(&mut r, 1, claim_keybind("island.toggle", "Win+D"));
        let err = ack(&reply).expect_err("系统保留键该被拒");
        match err {
            ApiError::Refused(info) => {
                assert_eq!(info.code, ERR_BAD_CHORD);
                assert!(!info.message.is_empty(), "内核给了码却没给文案");
            }
            other => panic!("该是 Refused，实际 {other:?}"),
        }
    }

    #[test]
    fn 成功答复只要成了没有() {
        // 释放热键幂等：一个没申请过的动作也回成功、body 为空。
        let mut r = KernelResponder::new();
        let reply = ask(&mut r, 1, release_keybind("nobody.owns.this"));
        assert_eq!(ack(&reply), Ok(()));
    }

    #[test]
    fn 不认识的布局版本要拒不要猜() {
        assert_eq!(parse_seats(&[9, 0]), Err(ApiError::Layout(9)));
        assert_eq!(
            parse_health(&[2]),
            Err(ApiError::Layout(2)),
            "健康答复版本 2 该被拒"
        );
    }

    #[test]
    fn 截断尾随与乱序索引都要拒() {
        let mut r = KernelResponder::new();
        let good = api_ok(ask(&mut r, 1, ask_seats()));

        // 截断：少一个字节。
        assert!(matches!(
            parse_seats(&good[..good.len() - 1]),
            Err(ApiError::Malformed(_))
        ));
        // 尾随：多一个字节。
        let mut longer = good.clone();
        longer.push(0);
        assert!(matches!(parse_seats(&longer), Err(ApiError::Malformed(_))));
        // 乱序：把第一块的索引改成 1。
        let mut scrambled = good.clone();
        scrambled[2] = 1;
        assert!(matches!(
            parse_seats(&scrambled),
            Err(ApiError::Malformed(_))
        ));
        // 块数对不上：表头写 4。
        let mut short = good.clone();
        short[1] = 4;
        assert!(matches!(parse_seats(&short), Err(ApiError::Malformed(_))));

        let health_body = api_ok(ask(&mut r, 2, ask_health()));
        assert!(matches!(
            parse_health(&health_body[..health_body.len() - 4]),
            Err(ApiError::Malformed(_))
        ));
        assert_eq!(parse_seats(&[]), Err(ApiError::Malformed("答复体是空的")));
    }

    // —— 下面这个只把「成功」摊平成 body，不引入新语义 ——

    fn api_ok(reply: Response) -> Vec<u8> {
        match reply {
            Response::Ok(body) => body,
            Response::Err { code, message } => panic!("内核拒了：{code} {message}"),
        }
    }
}
