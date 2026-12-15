//! QA 注入通道协议（v1）的纯逻辑编解码。
//!
//! 契约：`docs/qa/inject-protocol-v1.md`。本模块平台中立、不依赖任何 Win32
//! 调用，只负责：一行 JSON → [`Request`]，[`Response`] → 一行 JSON。
//! 管道生命周期、`PostMessageW`、几何采集在 `isle-win32::qa_pipe`。
//!
//! 纪律：
//! - 不引入 serde 等新依赖；这里只实现本协议所需的扁平 JSON
//!   （对象 / 字符串 / 整数 / 布尔 / 数组 / null），解析失败回 [`ErrorCode`]，
//!   绝不 panic。
//! - 字段名与契约逐字对齐：`ok/cmd/err/msg/hwnd/lparam/x/y/button/msgs/rect/
//!   client/workArea/dpi/path/bytes/proto/pid`。

/// 协议版本号（契约 §8：破坏性变更才升版）。
pub const PROTO_VERSION: u32 = 1;

/// 单行上限：8 KiB（契约 §2）。超长直接 `bad_json` 并断连。
pub const MAX_LINE_BYTES: usize = 8192;

// ---------------------------------------------------------------------------
// 错误码
// ---------------------------------------------------------------------------

pub const ERR_BAD_JSON: &str = "bad_json";
pub const ERR_BAD_CMD: &str = "bad_cmd";
pub const ERR_BAD_ARGS: &str = "bad_args";
pub const ERR_NO_HWND: &str = "no_hwnd";
pub const ERR_POST_FAILED: &str = "post_failed";
pub const ERR_DUMP_FAILED: &str = "dump_failed";
pub const ERR_UNSUPPORTED: &str = "unsupported";
pub const ERR_IO_ERROR: &str = "io_error";

/// 协议错误码（与契约 §4 表格一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// 行不是合法 JSON，或顶层不是对象。
    BadJson,
    /// 缺 `cmd` 字段，或命令名未知。
    BadCmd,
    /// 字段缺失 / 类型不符 / 取值越界。
    BadArgs,
    /// 目标窗口句柄已失效（`IsWindow(hwnd)==false`）。
    NoHwnd,
    /// `PostMessageW` 返回 0。
    PostFailed,
    /// 表面导出失败（含 `path` 不可写）。
    DumpFailed,
    /// 命令名已预留但本版本未实现。
    Unsupported,
    /// 管道读写失败。
    IoError,
}

impl ErrorCode {
    /// 全部错误码（顺序与契约表格一致）。
    pub const ALL: [ErrorCode; 8] = [
        Self::BadJson,
        Self::BadCmd,
        Self::BadArgs,
        Self::NoHwnd,
        Self::PostFailed,
        Self::DumpFailed,
        Self::Unsupported,
        Self::IoError,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadJson => ERR_BAD_JSON,
            Self::BadCmd => ERR_BAD_CMD,
            Self::BadArgs => ERR_BAD_ARGS,
            Self::NoHwnd => ERR_NO_HWND,
            Self::PostFailed => ERR_POST_FAILED,
            Self::DumpFailed => ERR_DUMP_FAILED,
            Self::Unsupported => ERR_UNSUPPORTED,
            Self::IoError => ERR_IO_ERROR,
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            ERR_BAD_JSON => Self::BadJson,
            ERR_BAD_CMD => Self::BadCmd,
            ERR_BAD_ARGS => Self::BadArgs,
            ERR_NO_HWND => Self::NoHwnd,
            ERR_POST_FAILED => Self::PostFailed,
            ERR_DUMP_FAILED => Self::DumpFailed,
            ERR_UNSUPPORTED => Self::Unsupported,
            ERR_IO_ERROR => Self::IoError,
            _ => return None,
        })
    }
}

/// 解析失败：错误码 + 可读消息（消息只进日志 / 响应 `msg`，不参与判定）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub code: ErrorCode,
    pub msg: String,
}

impl ParseError {
    pub fn new(code: ErrorCode, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// 命令参数模型
// ---------------------------------------------------------------------------

/// 鼠标按键（契约 §3.3）。`left` 为缺省值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}

impl Button {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return None,
        })
    }
}

/// 一条注入请求。坐标均为 dock 窗口客户区物理像素。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// `pointer.move`：投递 `WM_MOUSEMOVE`。
    PointerMove { x: i32, y: i32 },
    /// `pointer.leave`：投递 `WM_MOUSELEAVE`。
    PointerLeave,
    /// `pointer.click`：同坐标按下 + 抬起。
    PointerClick { x: i32, y: i32, button: Button },
    /// `window.rect`：回传窗口 / 客户区 / 工作区几何与 DPI。
    WindowRect,
    /// `surface.dump`：触发一次表面导出；`path` 可省。
    SurfaceDump { path: Option<String> },
    /// `ping`：探活 + 协议版本协商。
    Ping,
}

impl Request {
    /// 命令名（响应 `cmd` 字段原样回显）。
    pub fn cmd_name(&self) -> &'static str {
        match self {
            Self::PointerMove { .. } => "pointer.move",
            Self::PointerLeave => "pointer.leave",
            Self::PointerClick { .. } => "pointer.click",
            Self::WindowRect => "window.rect",
            Self::SurfaceDump { .. } => "surface.dump",
            Self::Ping => "ping",
        }
    }
}

// ---------------------------------------------------------------------------
// 扁平 JSON 值模型与手写解析器
// ---------------------------------------------------------------------------

/// 本协议所需的 JSON 值类型。对象用键值数组保留书写顺序（响应序列化不依赖顺序）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// 按键取对象字段；非对象 / 缺键返回 `None`。
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(v) => Some(v.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            s: text.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.s.get(self.pos) {
            match b {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn err(&self, code: ErrorCode, msg: impl Into<String>) -> ParseError {
        ParseError::new(code, msg)
    }

    fn parse_value(&mut self) -> Result<Json, ParseError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b't') => self.parse_lit("true", Json::Bool(true)),
            Some(b'f') => self.parse_lit("false", Json::Bool(false)),
            Some(b'n') => self.parse_lit("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(_) => Err(self.err(ErrorCode::BadJson, "无法识别的 JSON 值")),
            None => Err(self.err(ErrorCode::BadJson, "JSON 意外结束")),
        }
    }

    fn parse_lit(&mut self, lit: &str, value: Json) -> Result<Json, ParseError> {
        let bytes = lit.as_bytes();
        if self.s.get(self.pos..self.pos + bytes.len()) == Some(bytes) {
            self.pos += bytes.len();
            Ok(value)
        } else {
            Err(self.err(ErrorCode::BadJson, format!("字面量应为 {lit}")))
        }
    }

    fn parse_object(&mut self) -> Result<Json, ParseError> {
        self.pos += 1; // `{`
        let mut pairs: Vec<(String, Json)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(pairs));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err(ErrorCode::BadJson, "对象键后应为 ':'"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            pairs.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.err(ErrorCode::BadJson, "对象成员后应为 ',' 或 '}'")),
            }
        }
        Ok(Json::Object(pairs))
    }

    fn parse_array(&mut self) -> Result<Json, ParseError> {
        self.pos += 1; // `[`
        let mut items: Vec<Json> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.err(ErrorCode::BadJson, "数组成员后应为 ',' 或 ']'")),
            }
        }
        Ok(Json::Array(items))
    }

    fn parse_string(&mut self) -> Result<String, ParseError> {
        if self.peek() != Some(b'"') {
            return Err(self.err(ErrorCode::BadJson, "字符串应以 '\"' 开头"));
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let b = self
                .peek()
                .ok_or_else(|| self.err(ErrorCode::BadJson, "字符串意外结束"))?;
            match b {
                b'"' => {
                    self.pos += 1;
                    break;
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| self.err(ErrorCode::BadJson, "转义序列意外结束"))?;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b't' => out.push('\t'),
                        b'r' => out.push('\r'),
                        b'u' => {
                            self.pos += 1; // 消费 `u`
                            let code = self.parse_hex4()?;
                            let ch = if (0xD800..=0xDBFF).contains(&code) {
                                // 高代理：必须紧跟一对低代理 `\uXXXX`。
                                if self.peek() == Some(b'\\') {
                                    self.pos += 1;
                                    if self.peek() == Some(b'u') {
                                        self.pos += 1;
                                        let low = self.parse_hex4()?;
                                        if (0xDC00..=0xDFFF).contains(&low) {
                                            let cp =
                                                0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                            char::from_u32(cp).unwrap_or('\u{FFFD}')
                                        } else {
                                            '\u{FFFD}'
                                        }
                                    } else {
                                        '\u{FFFD}'
                                    }
                                } else {
                                    '\u{FFFD}'
                                }
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                '\u{FFFD}'
                            } else {
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            };
                            out.push(ch);
                            continue;
                        }
                        _ => return Err(self.err(ErrorCode::BadJson, "未知字符串转义")),
                    }
                    self.pos += 1;
                }
                _ => {
                    // 直接按 UTF-8 字节透传（字符串本身已是 UTF-8）。
                    let len = utf8_len(b);
                    let chunk = self
                        .s
                        .get(self.pos..self.pos + len)
                        .ok_or_else(|| self.err(ErrorCode::BadJson, "UTF-8 序列截断"))?;
                    out.push_str(
                        std::str::from_utf8(chunk)
                            .map_err(|_| self.err(ErrorCode::BadJson, "字符串含非法 UTF-8"))?,
                    );
                    self.pos += len;
                }
            }
        }
        Ok(out)
    }

    fn parse_hex4(&mut self) -> Result<u32, ParseError> {
        let mut code: u32 = 0;
        for _ in 0..4 {
            let b = self
                .peek()
                .ok_or_else(|| self.err(ErrorCode::BadJson, "\\u 后应为 4 位十六进制"))?;
            let digit = (b as char)
                .to_digit(16)
                .ok_or_else(|| self.err(ErrorCode::BadJson, "\\u 转义包含非十六进制字符"))?;
            code = (code << 4) | digit;
            self.pos += 1;
        }
        Ok(code)
    }

    fn parse_number(&mut self) -> Result<Json, ParseError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut digits = 0;
        while let Some(b) = self.peek() {
            match b {
                b'0'..=b'9' => {
                    self.pos += 1;
                    digits += 1;
                }
                _ => break,
            }
        }
        if digits == 0 {
            return Err(self.err(ErrorCode::BadJson, "数字格式非法"));
        }
        if matches!(self.peek(), Some(b'.') | Some(b'e') | Some(b'E')) {
            return Err(self.err(ErrorCode::BadJson, "本协议只支持整数，不接受浮点 / 指数"));
        }
        let text = std::str::from_utf8(self.s.get(start..self.pos).unwrap_or(&[]))
            .map_err(|_| self.err(ErrorCode::BadJson, "数字含非法 UTF-8"))?;
        let value = text
            .parse::<i64>()
            .map_err(|_| self.err(ErrorCode::BadJson, "整数超出 i64 范围"))?;
        Ok(Json::Int(value))
    }
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

/// 解析一行协议 JSON。
///
/// 失败返回 [`ParseError`]：JSON 层失败为 `bad_json`（流已失步，调用方应断连），
/// 命令 / 参数层失败为 `bad_cmd` / `bad_args`（逐条响应，不断连）。
pub fn parse_line(line: &str) -> Result<Request, ParseError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(ParseError::new(
            ErrorCode::BadJson,
            format!("单行超过 {MAX_LINE_BYTES} 字节"),
        ));
    }
    let json = parse_json(line)?;
    let Json::Object(_) = json else {
        return Err(ParseError::new(ErrorCode::BadJson, "顶层必须是 JSON 对象"));
    };
    parse_request(&json)
}

/// 解析任意 JSON 文本（顶层对象约束由 [`parse_line`] 施加）。
pub fn parse_json(text: &str) -> Result<Json, ParseError> {
    let mut p = Parser::new(text);
    let value = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.s.len() {
        return Err(ParseError::new(ErrorCode::BadJson, "JSON 尾部有多余字符"));
    }
    Ok(value)
}

fn arg_int(obj: &Json, key: &str) -> Result<i32, ParseError> {
    match obj.get(key) {
        Some(Json::Int(v)) => {
            let v = *v;
            if !(0..=65535).contains(&v) {
                return Err(ParseError::new(
                    ErrorCode::BadArgs,
                    format!("{key} 必须在 0..=65535 之间，收到 {v}"),
                ));
            }
            Ok(v as i32)
        }
        Some(_) => Err(ParseError::new(
            ErrorCode::BadArgs,
            format!("{key} 必须是整数"),
        )),
        None => Err(ParseError::new(
            ErrorCode::BadArgs,
            format!("缺少字段 {key}"),
        )),
    }
}

fn parse_request(obj: &Json) -> Result<Request, ParseError> {
    let cmd = match obj.get("cmd") {
        Some(Json::Str(c)) => c.as_str(),
        Some(_) => {
            return Err(ParseError::new(ErrorCode::BadCmd, "cmd 必须是字符串"));
        }
        None => return Err(ParseError::new(ErrorCode::BadCmd, "缺少字段 cmd")),
    };

    match cmd {
        "pointer.move" => {
            let x = arg_int(obj, "x")?;
            let y = arg_int(obj, "y")?;
            Ok(Request::PointerMove { x, y })
        }
        "pointer.leave" => Ok(Request::PointerLeave),
        "pointer.click" => {
            let x = arg_int(obj, "x")?;
            let y = arg_int(obj, "y")?;
            let button = match obj.get("button") {
                None => Button::Left,
                Some(Json::Str(b)) => Button::from_name(b).ok_or_else(|| {
                    ParseError::new(
                        ErrorCode::BadArgs,
                        format!("button 只接受 left/right，收到 {b}"),
                    )
                })?,
                Some(_) => {
                    return Err(ParseError::new(ErrorCode::BadArgs, "button 必须是字符串"));
                }
            };
            Ok(Request::PointerClick { x, y, button })
        }
        "window.rect" => Ok(Request::WindowRect),
        "surface.dump" => {
            let path = match obj.get("path") {
                None => None,
                Some(Json::Str(p)) => Some(p.clone()),
                Some(_) => {
                    return Err(ParseError::new(ErrorCode::BadArgs, "path 必须是字符串"));
                }
            };
            Ok(Request::SurfaceDump { path })
        }
        "ping" => Ok(Request::Ping),
        _ => Err(ParseError::new(
            ErrorCode::BadCmd,
            format!("未知命令 {cmd}"),
        )),
    }
}

// ---------------------------------------------------------------------------
// 响应模型与序列化
// ---------------------------------------------------------------------------

/// 一个矩形几何（物理像素，左上原点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectGeo {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectGeo {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
}

/// 一条协议响应。字段名 / 顺序与契约 §3 对齐。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// `ping`：`{proto, pid}`。
    Ping { proto: u32, pid: u32 },
    /// `pointer.move` 成功。
    PointerMove {
        hwnd: u32,
        msg: &'static str,
        lparam: u32,
        x: i32,
        y: i32,
    },
    /// `pointer.leave` 成功。
    PointerLeave { hwnd: u32, msg: &'static str },
    /// `pointer.click` 成功。
    PointerClick {
        button: &'static str,
        hwnd: u32,
        msgs: [&'static str; 2],
        lparam: u32,
        x: i32,
        y: i32,
    },
    /// `window.rect` 成功。
    WindowRect {
        hwnd: u32,
        rect: RectGeo,
        client: RectGeo,
        work_area: RectGeo,
        dpi: u32,
    },
    /// `surface.dump` 成功。
    Dump { path: String, bytes: u64 },
    /// 失败响应：`{ok:false, cmd, err, msg}`。
    Error {
        cmd: String,
        code: ErrorCode,
        msg: String,
    },
}

/// `MAKELPARAM`：低 16 位 x、高 16 位 y（与 Win32 同名宏同口径）。
pub const fn make_lparam(x: i32, y: i32) -> u32 {
    let x = (x as u32) & 0xFFFF;
    let y = (y as u32) & 0xFFFF;
    (y << 16) | x
}

/// 把响应序列化成一行 JSON（不含末尾换行）。
pub fn serialize(resp: &Response) -> String {
    let mut out = String::new();
    match resp {
        Response::Ping { proto, pid } => {
            out.push_str("{\"ok\":true,\"cmd\":\"ping\",\"proto\":");
            out.push_str(&proto.to_string());
            out.push_str(",\"pid\":");
            out.push_str(&pid.to_string());
            out.push('}');
        }
        Response::PointerMove {
            hwnd,
            msg,
            lparam,
            x,
            y,
        } => {
            out.push_str("{\"ok\":true,\"cmd\":\"pointer.move\",\"hwnd\":");
            push_hwnd(&mut out, *hwnd);
            out.push_str(",\"msg\":");
            push_str(&mut out, msg);
            out.push_str(",\"lparam\":");
            out.push_str(&lparam.to_string());
            out.push_str(",\"x\":");
            out.push_str(&x.to_string());
            out.push_str(",\"y\":");
            out.push_str(&y.to_string());
            out.push('}');
        }
        Response::PointerLeave { hwnd, msg } => {
            out.push_str("{\"ok\":true,\"cmd\":\"pointer.leave\",\"hwnd\":");
            push_hwnd(&mut out, *hwnd);
            out.push_str(",\"msg\":");
            push_str(&mut out, msg);
            out.push('}');
        }
        Response::PointerClick {
            button,
            hwnd,
            msgs,
            lparam,
            x,
            y,
        } => {
            out.push_str("{\"ok\":true,\"cmd\":\"pointer.click\",\"button\":");
            push_str(&mut out, button);
            out.push_str(",\"hwnd\":");
            push_hwnd(&mut out, *hwnd);
            out.push_str(",\"msgs\":[");
            push_str(&mut out, msgs[0]);
            out.push(',');
            push_str(&mut out, msgs[1]);
            out.push_str("],\"lparam\":");
            out.push_str(&lparam.to_string());
            out.push_str(",\"x\":");
            out.push_str(&x.to_string());
            out.push_str(",\"y\":");
            out.push_str(&y.to_string());
            out.push('}');
        }
        Response::WindowRect {
            hwnd,
            rect,
            client,
            work_area,
            dpi,
        } => {
            out.push_str("{\"ok\":true,\"cmd\":\"window.rect\",\"hwnd\":");
            push_hwnd(&mut out, *hwnd);
            out.push_str(",\"rect\":");
            push_rect(&mut out, rect);
            out.push_str(",\"client\":");
            push_rect(&mut out, client);
            out.push_str(",\"workArea\":");
            push_rect(&mut out, work_area);
            out.push_str(",\"dpi\":");
            out.push_str(&dpi.to_string());
            out.push('}');
        }
        Response::Dump { path, bytes } => {
            out.push_str("{\"ok\":true,\"cmd\":\"surface.dump\",\"path\":");
            push_str(&mut out, path);
            out.push_str(",\"bytes\":");
            out.push_str(&bytes.to_string());
            out.push('}');
        }
        Response::Error { cmd, code, msg } => {
            out.push_str("{\"ok\":false,\"cmd\":");
            push_str(&mut out, cmd);
            out.push_str(",\"err\":");
            push_str(&mut out, code.as_str());
            out.push_str(",\"msg\":");
            push_str(&mut out, msg);
            out.push('}');
        }
    }
    out
}

fn push_hwnd(out: &mut String, hwnd: u32) {
    out.push_str("\"0x");
    out.push_str(&format!("{hwnd:08X}"));
    out.push('"');
}

fn push_rect(out: &mut String, r: &RectGeo) {
    out.push_str("{\"x\":");
    out.push_str(&r.x.to_string());
    out.push_str(",\"y\":");
    out.push_str(&r.y.to_string());
    out.push_str(",\"w\":");
    out.push_str(&r.w.to_string());
    out.push_str(",\"h\":");
    out.push_str(&r.h.to_string());
    out.push('}');
}

fn push_str(out: &mut String, s: &str) {
    out.push('"');
    push_escaped(out, s);
    out.push('"');
}

/// JSON 字符串转义：`"` `\` `\n` `\t` `\r` 及其余控制字符按 `\uXXXX`。
pub fn push_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Request, ParseError> {
        parse_line(line)
    }

    #[test]
    fn pointer_move_正常解析() {
        let req = parse(r#"{"cmd":"pointer.move","x":120,"y":48}"#).unwrap();
        assert_eq!(req, Request::PointerMove { x: 120, y: 48 });
        assert_eq!(req.cmd_name(), "pointer.move");
    }

    #[test]
    fn 缺字段回bad_args() {
        let e = parse(r#"{"cmd":"pointer.move","x":120}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadArgs);
        assert!(e.msg.contains("y"));

        let e = parse(r#"{"cmd":"pointer.click","x":1,"y":2,"button":"middle"}"#);
        // 先校验 button：middle 属于 bad_args。
        assert_eq!(e.unwrap_err().code, ErrorCode::BadArgs);
    }

    #[test]
    fn 缺cmd回bad_cmd() {
        let e = parse(r#"{"x":120,"y":48}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadCmd);
    }

    #[test]
    fn 类型不对回bad_args() {
        let e = parse(r#"{"cmd":"pointer.move","x":"120","y":48}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadArgs);
        let e = parse(r#"{"cmd":"pointer.move","x":120,"y":true}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadArgs);
    }

    #[test]
    fn xy越界回bad_args() {
        for line in [
            r#"{"cmd":"pointer.move","x":-1,"y":48}"#,
            r#"{"cmd":"pointer.move","x":120,"y":65536}"#,
            r#"{"cmd":"pointer.move","x":70000,"y":48}"#,
        ] {
            assert_eq!(parse(line).unwrap_err().code, ErrorCode::BadArgs, "{line}");
        }
    }

    #[test]
    fn button非left_right回bad_args() {
        let e = parse(r#"{"cmd":"pointer.click","x":1,"y":2,"button":"middle"}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadArgs);
        // 缺省 button = left。
        let req = parse(r#"{"cmd":"pointer.click","x":1,"y":2}"#).unwrap();
        assert_eq!(
            req,
            Request::PointerClick {
                x: 1,
                y: 2,
                button: Button::Left
            }
        );
        let req = parse(r#"{"cmd":"pointer.click","x":1,"y":2,"button":"right"}"#).unwrap();
        assert_eq!(
            req,
            Request::PointerClick {
                x: 1,
                y: 2,
                button: Button::Right
            }
        );
    }

    #[test]
    fn 未知cmd回bad_cmd() {
        let e = parse(r#"{"cmd":"foo.bar"}"#).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadCmd);
    }

    #[test]
    fn 非法json回bad_json() {
        for line in ["{not json", r#"{"cmd":"pointer.move","x":}"#, "[1,2]"] {
            assert_eq!(parse(line).unwrap_err().code, ErrorCode::BadJson, "{line}");
        }
    }

    #[test]
    fn 超长行回bad_json() {
        let big = format!(r#"{{"cmd":"ping","pad":"{}"}}"#, "x".repeat(MAX_LINE_BYTES));
        let e = parse(&big).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadJson);
    }

    #[test]
    fn 其余命令解析() {
        assert_eq!(
            parse(r#"{"cmd":"pointer.leave"}"#).unwrap(),
            Request::PointerLeave
        );
        assert_eq!(
            parse(r#"{"cmd":"window.rect"}"#).unwrap(),
            Request::WindowRect
        );
        assert_eq!(parse(r#"{"cmd":"ping"}"#).unwrap(), Request::Ping);
        let req = parse(r#"{"cmd":"surface.dump","path":"C:\\tmp\\a.png"}"#).unwrap();
        assert_eq!(
            req,
            Request::SurfaceDump {
                path: Some(r"C:\tmp\a.png".to_string())
            }
        );
        let req = parse(r#"{"cmd":"surface.dump"}"#).unwrap();
        assert_eq!(req, Request::SurfaceDump { path: None });
    }

    #[test]
    fn 字符串转义解析() {
        // `\\` 解成反斜杠，其后的 n/t 是字面字符；`\"` 解成引号。
        let v = parse_json(r#"{"s":"a\\nb\\tc\"d\\e"}"#).unwrap();
        assert_eq!(v.get("s").unwrap().as_str(), Some("a\\nb\\tc\"d\\e"));
        let v = parse_json(r#"{"s":"line1\nline2"}"#).unwrap();
        assert_eq!(v.get("s").unwrap().as_str(), Some("line1\nline2"));
        let v = parse_json(r#"{"s":"\u4E2D\u6587"}"#).unwrap();
        assert_eq!(v.get("s").unwrap().as_str(), Some("中文"));
    }

    #[test]
    fn 响应序列化字段齐全() {
        let resp = Response::PointerMove {
            hwnd: 0x0012_0A3C,
            msg: "WM_MOUSEMOVE",
            lparam: make_lparam(120, 48),
            x: 120,
            y: 48,
        };
        let line = serialize(&resp);
        for field in [
            "\"ok\":true",
            "\"cmd\":\"pointer.move\"",
            "\"hwnd\":",
            "\"msg\":",
            "\"lparam\":",
            "\"x\":",
            "\"y\":",
        ] {
            assert!(line.contains(field), "缺字段 {field}: {line}");
        }
        assert!(line.contains("\"hwnd\":\"0x00120A3C\""));
    }

    #[test]
    fn ping响应带proto版本号与pid() {
        let resp = Response::Ping {
            proto: PROTO_VERSION,
            pid: 41436,
        };
        let line = serialize(&resp);
        assert!(line.contains("\"proto\":1"));
        assert!(line.contains("\"pid\":41436"));
        let v = parse_json(&line).unwrap();
        assert_eq!(v.get("proto").unwrap().as_i64(), Some(1));
        assert_eq!(v.get("pid").unwrap().as_i64(), Some(41436));
    }

    #[test]
    fn makelparam组合含边界() {
        assert_eq!(make_lparam(120, 48), 0x0030_0078);
        assert_eq!(make_lparam(0, 0), 0);
        assert_eq!(make_lparam(65535, 65535), u32::MAX);
        assert_eq!(make_lparam(65535, 0), 0x0000_FFFF);
        assert_eq!(make_lparam(0, 65535), 0xFFFF_0000);
    }

    #[test]
    fn 错误响应格式() {
        let resp = Response::Error {
            cmd: "pointer.move".to_string(),
            code: ErrorCode::BadArgs,
            msg: "x 必须是整数".to_string(),
        };
        let line = serialize(&resp);
        let v = parse_json(&line).unwrap();
        assert_eq!(v.get("ok").unwrap().as_bool(), Some(false));
        assert_eq!(v.get("cmd").unwrap().as_str(), Some("pointer.move"));
        assert_eq!(v.get("err").unwrap().as_str(), Some("bad_args"));
        assert_eq!(v.get("msg").unwrap().as_str(), Some("x 必须是整数"));
    }

    #[test]
    fn 错误码枚举与字符串双向对齐() {
        for code in ErrorCode::ALL {
            let s = code.as_str();
            assert_eq!(ErrorCode::from_name(s), Some(code));
        }
        assert_eq!(ErrorCode::from_name("nope"), None);
        assert_eq!(ErrorCode::BadJson.as_str(), "bad_json");
    }
}
