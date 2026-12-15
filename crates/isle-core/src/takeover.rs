//! 任务栏接管账本与守护心跳（纯逻辑，无 Win32，可在 Linux CI 上编译并跑单测）。
//!
//! 对应 ADR-012：
//! - D2 原生任务栏处置：移位前记账（原始矩形 / 原始扩展样式 / z 序参照），恢复时严格按账本还原；
//! - D3 崩溃守护：主进程 500 ms 一次心跳，连续 3 次超时（1.5 s）由守护进程兜底还原。
//!
//! 序列化固定走本模块自带的极小 JSON 写出 / 解析：仓库不引入 `serde_json`，
//! 账本结构又很小，手写解析足以覆盖，且解析失败一律返回明确错误，不 panic。

use std::path::{Path, PathBuf};

use crate::paths::app_data_dir;

/// 账本 schema 版本。结构变更时递增；旧版本账本由加载方判定是否接受。
pub const LEDGER_SCHEMA: u32 = 1;

/// 账本文件名（与 `isled.log` / `config.toml` 同目录，`%APPDATA%\IsleDesk`）。
pub const LEDGER_FILE_NAME: &str = "takeover.json";
/// 手动还原脚本文件名（双击即还原原生任务栏）。
pub const RESTORE_CMD_FILE_NAME: &str = "restore-taskbar.cmd";
/// 主进程心跳文件：内容为 `unix_ms`，每帧节流到约 [`BEAT_MS`] 写一次。
pub const HEARTBEAT_FILE_NAME: &str = "isled.heartbeat";
/// 守护进程日志文件名。
pub const GUARD_LOG_FILE_NAME: &str = "isled-guard.log";

/// 心跳周期（毫秒）：主进程按此节奏写心跳文件。
pub const BEAT_MS: u64 = 500;
/// 连续超时次数上限：第 3 次 miss 即判定主进程已死，触发兜底还原。
pub const MISS_LIMIT: u32 = 3;

// ---------------------------------------------------------------------------
// 结构
// ---------------------------------------------------------------------------

/// 整数矩形（屏幕物理像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectI32 {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// 接管时登记的 AppBar 身份记录（Dock 与顶栏共用一条边缘消费身份）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppBarRecord {
    /// 注册到的边（`ABE_LEFT/TOP/RIGHT/BOTTOM` 的原值，这里以 u32 透传，避免 core 依赖 Win32 常量）。
    pub edge: u32,
    pub rect: RectI32,
    /// `ABM_NEW` / `ABM_SETPOS` 是否成功落定。
    pub registered: bool,
}

/// 接管账本：移位原生任务栏之前记下的全部还原所需信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ledger {
    /// schema 版本（写出固定为 [`LEDGER_SCHEMA`]）。
    pub schema: u32,
    /// 被移走的 `Shell_TrayWnd` 句柄（0 = 未记录到有效句柄）。
    pub taskbar_hwnd: i64,
    /// 任务栏原始矩形。
    pub original_rect: RectI32,
    /// 任务栏原始扩展样式（`GWL_EXSTYLE`）。
    pub original_ex_style: u32,
    /// 原始 z 序参照（`GetWindow(GW_HWNDPREV)` 句柄；0 = 无参照）。
    pub z_above: i64,
    /// AppBar 注册记录；未注册成功时为 `None`。
    pub appbar: Option<AppBarRecord>,
    /// 账本落盘的 unix 秒时间戳。
    pub saved_at_unix: i64,
    /// `restore-taskbar.cmd` 的绝对路径。
    pub restore_cmd: String,
    /// 是否最终走了 `SW_HIDE` 兜底（false = 屏外移位站住；true = 被 explorer 吸回后才隐藏）。
    ///
    /// 还原路径据此先 `SW_SHOW` 再复位矩形；旧账本缺此键时按 `false` 处理（向后兼容）。
    pub hidden: bool,
    /// 隐藏前矩形（仅 `hidden = true` 时有效）：记录 hide 那一刻任务栏还在的位置。
    pub pre_hide_rect: Option<RectI32>,
}

impl Ledger {
    /// 用当前快照构造一份账本（`saved_at_unix` 由调用方传入，便于单测固定时间）。
    ///
    /// 新账本默认 `hidden = false`、`pre_hide_rect = None`；只有移位被吸回、真的走了
    /// `SW_HIDE` 兜底之后，才由 [`mark_hidden`](Self::mark_hidden) 回写账本。
    pub fn new(
        taskbar_hwnd: i64,
        original_rect: RectI32,
        original_ex_style: u32,
        z_above: i64,
        appbar: Option<AppBarRecord>,
        saved_at_unix: i64,
        restore_cmd: String,
    ) -> Self {
        Self {
            schema: LEDGER_SCHEMA,
            taskbar_hwnd,
            original_rect,
            original_ex_style,
            z_above,
            appbar,
            saved_at_unix,
            restore_cmd,
            hidden: false,
            pre_hide_rect: None,
        }
    }

    /// 标记已走 `SW_HIDE` 兜底，并记录隐藏前矩形。
    ///
    /// 调用时机：自检通过、稳定观察结束、屏外移位复核确认被吸回，hide 之前先回写账本
    /// （任何 hide 之前账本必须已落盘）。
    pub fn mark_hidden(&mut self, pre_hide: RectI32) {
        self.hidden = true;
        self.pre_hide_rect = Some(pre_hide);
    }
}

// ---------------------------------------------------------------------------
// 路径推导
// ---------------------------------------------------------------------------

/// 账本路径：`%APPDATA%\IsleDesk\takeover.json`。
pub fn ledger_path() -> PathBuf {
    app_data_dir().join(LEDGER_FILE_NAME)
}

/// 手动还原脚本路径：`%APPDATA%\IsleDesk\restore-taskbar.cmd`。
pub fn restore_cmd_path() -> PathBuf {
    app_data_dir().join(RESTORE_CMD_FILE_NAME)
}

/// 心跳文件路径：`%APPDATA%\IsleDesk\isled.heartbeat`。
pub fn heartbeat_path() -> PathBuf {
    app_data_dir().join(HEARTBEAT_FILE_NAME)
}

/// 守护进程日志路径：`%APPDATA%\IsleDesk\isled-guard.log`。
pub fn guard_log_path() -> PathBuf {
    app_data_dir().join(GUARD_LOG_FILE_NAME)
}

// ---------------------------------------------------------------------------
// 账本读写：临时文件 + 重命名，掉电不留半截文件
// ---------------------------------------------------------------------------

/// 账本加载 / 保存错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LedgerError {
    /// 文件不存在 / 读取 IO 失败。
    #[error("读取账本失败：{0}")]
    Io(String),
    /// JSON 语法损坏或字段缺失 / 类型不符。
    #[error("解析账本失败：{0}")]
    Parse(String),
}

impl From<std::io::Error> for LedgerError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl Ledger {
    /// 原子落盘：先写 `<path>.tmp-<pid>`，再重命名覆盖目标路径。
    ///
    /// 掉电 / 崩溃时目标路径要么是旧完整文件，要么是新完整文件，不会出现半截 JSON。
    pub fn atomic_save(&self, path: &Path) -> Result<(), LedgerError> {
        if let Some(parent) = path.parent() {
            crate::paths::ensure_dir(parent)?;
        }
        let text = self.to_json();
        let tmp = atomic_tmp_path(path);
        std::fs::write(&tmp, text.as_bytes())?;
        // rename 在同目录下是原子操作；Windows 上 `rename` 覆盖已存在目标需要
        // `MoveFileEx` 的 `MOVEFILE_REPLACE_EXISTING`，`std::fs::rename` 已带该语义。
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// 读取并解析账本；文件不存在时返回 [`LedgerError::Io`]（由调用方区分"无账本"）。
    pub fn load(path: &Path) -> Result<Self, LedgerError> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json(&text)
    }

    /// 删除账本（还原完成后调用；本来不存在也算成功）。
    pub fn clear(path: &Path) -> Result<(), LedgerError> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// 临时文件路径：同目录 + `.tmp-<pid>` 后缀。
fn atomic_tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp-{}", std::process::id()));
    path.with_file_name(name)
}

// ---------------------------------------------------------------------------
// 手写 JSON：写出
// ---------------------------------------------------------------------------

impl Ledger {
    /// 序列化为固定 schema 的 JSON 文本。
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        out.push_str("{\n");
        out.push_str(&format!("  \"schema\": {},\n", self.schema));
        out.push_str(&format!("  \"taskbar_hwnd\": {},\n", self.taskbar_hwnd));
        out.push_str(&format!(
            "  \"original_rect\": {{\"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}}},\n",
            self.original_rect.x, self.original_rect.y, self.original_rect.w, self.original_rect.h
        ));
        out.push_str(&format!(
            "  \"original_ex_style\": {},\n",
            self.original_ex_style
        ));
        out.push_str(&format!("  \"z_above\": {},\n", self.z_above));
        match &self.appbar {
            Some(ab) => out.push_str(&format!(
                "  \"appbar\": {{\"edge\": {}, \"rect\": {{\"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}}}, \"registered\": {}}},\n",
                ab.edge, ab.rect.x, ab.rect.y, ab.rect.w, ab.rect.h, ab.registered
            )),
            None => out.push_str("  \"appbar\": null,\n"),
        }
        out.push_str(&format!("  \"saved_at_unix\": {},\n", self.saved_at_unix));
        out.push_str(&format!(
            "  \"restore_cmd\": \"{}\",\n",
            escape_json(&self.restore_cmd)
        ));
        out.push_str(&format!("  \"hidden\": {},\n", self.hidden));
        match &self.pre_hide_rect {
            Some(r) => out.push_str(&format!(
                "  \"pre_hide_rect\": {{\"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}}}\n",
                r.x, r.y, r.w, r.h
            )),
            None => out.push_str("  \"pre_hide_rect\": null\n"),
        }
        out.push_str("}\n");
        out
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 手写 JSON：解析（只支持本结构用到的对象 / 字符串 / 数字 / 布尔 / null）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(i64),
    Str(String),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            JsonValue::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            JsonValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn err(&self, msg: &str) -> LedgerError {
        LedgerError::Parse(format!("{msg}（offset {}）", self.pos))
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b' ' || b == b'\t' || b == b'\n' || b == b'\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, b: u8) -> Result<(), LedgerError> {
        match self.peek() {
            Some(c) if c == b => {
                self.pos += 1;
                Ok(())
            }
            _ => Err(self.err(&format!("期望 '{}'", b as char))),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, LedgerError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'"') => Ok(JsonValue::Str(self.parse_string()?)),
            Some(b't') => self.parse_literal("true", JsonValue::Bool(true)),
            Some(b'f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some(b'n') => self.parse_literal("null", JsonValue::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err(self.err("无法识别的 JSON 值")),
        }
    }

    fn parse_literal(&mut self, lit: &str, value: JsonValue) -> Result<JsonValue, LedgerError> {
        if self.bytes[self.pos..].starts_with(lit.as_bytes()) {
            self.pos += lit.len();
            Ok(value)
        } else {
            Err(self.err(&format!("字面量损坏，期望 {lit}")))
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue, LedgerError> {
        let start = self.pos;
        if matches!(self.peek(), Some(b'-')) {
            self.pos += 1;
        }
        let mut digits = 0;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
            digits += 1;
        }
        if digits == 0 {
            return Err(self.err("数字损坏"));
        }
        // 本账本只用整数；遇到小数点 / 指数直接拒绝，避免静默截断。
        if matches!(self.peek(), Some(b'.') | Some(b'e') | Some(b'E')) {
            return Err(self.err("本账本只接受整数数字"));
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.err("数字非 UTF-8"))?;
        let n: i64 = text.parse().map_err(|_| self.err("整数越界"))?;
        Ok(JsonValue::Number(n))
    }

    fn parse_string(&mut self) -> Result<String, LedgerError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("字符串未闭合")),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'"') => out.push('"'),
                        Some(b'\\') => out.push('\\'),
                        Some(b'/') => out.push('/'),
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'b') => out.push('\u{0008}'),
                        Some(b'f') => out.push('\u{000C}'),
                        Some(b'u') => {
                            self.pos += 1;
                            let code = self.parse_hex4()?;
                            out.push(
                                char::from_u32(code)
                                    .ok_or_else(|| self.err("非法 Unicode 转义"))?,
                            );
                            continue;
                        }
                        _ => return Err(self.err("非法转义序列")),
                    }
                    self.pos += 1;
                }
                Some(_) => {
                    // 逐字节拷贝，UTF-8 序列保持完整。
                    let start = self.pos;
                    while let Some(c) = self.peek() {
                        if c == b'"' || c == b'\\' {
                            break;
                        }
                        self.pos += 1;
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| self.err("字符串非 UTF-8"))?;
                    out.push_str(slice);
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, LedgerError> {
        let mut code: u32 = 0;
        for _ in 0..4 {
            let b = self.peek().ok_or_else(|| self.err("\\u 转义截断"))?;
            let digit = (b as char)
                .to_digit(16)
                .ok_or_else(|| self.err("\\u 转义非十六进制"))?;
            code = code * 16 + digit;
            self.pos += 1;
        }
        Ok(code)
    }

    fn parse_object(&mut self) -> Result<JsonValue, LedgerError> {
        self.expect(b'{')?;
        let mut entries: Vec<(String, JsonValue)> = Vec::new();
        self.skip_ws();
        if matches!(self.peek(), Some(b'}')) {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':')?;
            let value = self.parse_value()?;
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.err("对象条目之间应为 ',' 或 '}'")),
            }
        }
        Ok(JsonValue::Object(entries))
    }
}

impl Ledger {
    /// 从 JSON 文本解析；缺字段 / 类型不符 / 脏数据都返回明确错误，不 panic。
    pub fn from_json(text: &str) -> Result<Self, LedgerError> {
        let mut parser = Parser::new(text);
        let root = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos != parser.bytes.len() {
            return Err(parser.err("JSON 末尾有多余内容"));
        }

        let schema = root
            .get("schema")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse("缺字段 schema".into()))?;
        if schema != i64::from(LEDGER_SCHEMA) {
            return Err(LedgerError::Parse(format!(
                "账本 schema {schema} 不支持（本程序支持 {}）",
                LEDGER_SCHEMA
            )));
        }

        let taskbar_hwnd = root
            .get("taskbar_hwnd")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse("缺字段 taskbar_hwnd".into()))?;
        let original_rect = parse_rect(root.get("original_rect"), "original_rect")?;
        let original_ex_style = root
            .get("original_ex_style")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse("缺字段 original_ex_style".into()))?
            .try_into()
            .map_err(|_| LedgerError::Parse("original_ex_style 越界".into()))?;
        let z_above = root
            .get("z_above")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse("缺字段 z_above".into()))?;
        let saved_at_unix = root
            .get("saved_at_unix")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse("缺字段 saved_at_unix".into()))?;
        let restore_cmd = root
            .get("restore_cmd")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| LedgerError::Parse("缺字段 restore_cmd".into()))?
            .to_string();

        let appbar = match root.get("appbar") {
            None | Some(JsonValue::Null) => None,
            Some(value) => {
                let edge = value
                    .get("edge")
                    .and_then(JsonValue::as_i64)
                    .ok_or_else(|| LedgerError::Parse("appbar.edge 缺失".into()))?
                    .try_into()
                    .map_err(|_| LedgerError::Parse("appbar.edge 越界".into()))?;
                let rect = parse_rect(value.get("rect"), "appbar.rect")?;
                let registered = value
                    .get("registered")
                    .and_then(JsonValue::as_bool)
                    .ok_or_else(|| LedgerError::Parse("appbar.registered 缺失".into()))?;
                Some(AppBarRecord {
                    edge,
                    rect,
                    registered,
                })
            }
        };

        // `hidden` / `pre_hide_rect` 为可选键：旧版本账本没有这两个字段，
        // 按"未走 hide 兜底"处理，保证旧账本仍能被读回。
        let hidden = root
            .get("hidden")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let pre_hide_rect = match root.get("pre_hide_rect") {
            None | Some(JsonValue::Null) => None,
            Some(value) => Some(parse_rect(Some(value), "pre_hide_rect")?),
        };

        Ok(Self {
            schema: LEDGER_SCHEMA,
            taskbar_hwnd,
            original_rect,
            original_ex_style,
            z_above,
            appbar,
            saved_at_unix,
            restore_cmd,
            hidden,
            pre_hide_rect,
        })
    }
}

fn parse_rect(value: Option<&JsonValue>, name: &str) -> Result<RectI32, LedgerError> {
    let value = value.ok_or_else(|| LedgerError::Parse(format!("缺字段 {name}")))?;
    let field = |key: &str| -> Result<i32, LedgerError> {
        let n = value
            .get(key)
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| LedgerError::Parse(format!("{name}.{key} 缺失或类型不符")))?;
        n.try_into()
            .map_err(|_| LedgerError::Parse(format!("{name}.{key} 越界")))
    };
    Ok(RectI32 {
        x: field("x")?,
        y: field("y")?,
        w: field("w")?,
        h: field("h")?,
    })
}

// ---------------------------------------------------------------------------
// 探针判定
// ---------------------------------------------------------------------------

/// 探针结果：对照账本与当前任务栏状态，决定接管方 / 守护进程该走哪条路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// 无账本，或任务栏可见且句柄一致：什么都不用做。
    NothingToDo,
    /// 有账本，但任务栏不在屏上或句柄变了：需要按账本还原。
    NeedsRestore,
    /// 有账本，但任务栏已经回到原位：只需清掉账本，不必还原。
    StaleLedger,
}

/// 探针判定。
///
/// - `ledger`：当前账本（`None` = 没有接管记录）。
/// - `taskbar_visible_on_screen`：任务栏可见区域与显示器矩形相交非空。
/// - `taskbar_hwnd_matches`：当前 `Shell_TrayWnd` 句柄与账本记录一致。
pub fn probe(
    ledger: Option<&Ledger>,
    taskbar_visible_on_screen: bool,
    taskbar_hwnd_matches: bool,
) -> Probe {
    match ledger {
        None => Probe::NothingToDo,
        Some(_) => {
            if taskbar_visible_on_screen && taskbar_hwnd_matches {
                Probe::StaleLedger
            } else {
                Probe::NeedsRestore
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 心跳状态机
// ---------------------------------------------------------------------------

/// 心跳状态：主进程仍在服务，或已连续超时达到上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeartbeatState {
    Serving,
    Expired,
}

/// 心跳计数：`beat` 记录一次活信号；`check` 按超时窗口累计 miss，达到 [`MISS_LIMIT`] 判死。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heartbeat {
    last_beat_ms: u64,
    misses: u32,
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Heartbeat {
    /// 构造一个尚未收到心跳的状态（`last_beat_ms = 0`）。
    pub fn new(now_ms: u64) -> Self {
        Self {
            last_beat_ms: now_ms,
            misses: 0,
        }
    }

    /// 记录一次心跳（重置 miss 计数）。
    pub fn beat(&mut self, now_ms: u64) {
        self.last_beat_ms = now_ms;
        self.misses = 0;
    }

    /// 检查当前是否存活：超过 [`BEAT_MS`] 未收到心跳记一次 miss；
    /// 连续 miss 达到 [`MISS_LIMIT`] 返回 [`HeartbeatState::Expired`]，否则 [`Serving`](HeartbeatState::Serving)。
    pub fn check(&mut self, now_ms: u64) -> HeartbeatState {
        let elapsed = now_ms.saturating_sub(self.last_beat_ms);
        if elapsed > BEAT_MS {
            self.misses = self.misses.saturating_add(1);
        } else {
            self.misses = 0;
        }
        if self.misses >= MISS_LIMIT {
            HeartbeatState::Expired
        } else {
            HeartbeatState::Serving
        }
    }

    /// 已连续超时次数（诊断用）。
    pub fn misses(&self) -> u32 {
        self.misses
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ledger() -> Ledger {
        Ledger::new(
            123_456,
            RectI32 {
                x: 0,
                y: 1040,
                w: 1920,
                h: 40,
            },
            0x0000_0080,
            987_654,
            Some(AppBarRecord {
                edge: 3,
                rect: RectI32 {
                    x: 0,
                    y: 1040,
                    w: 1920,
                    h: 40,
                },
                registered: true,
            }),
            1_734_200_000,
            r"C:\Users\test\AppData\Roaming\IsleDesk\restore-taskbar.cmd".to_string(),
        )
    }

    fn tmp_path(name: &str) -> PathBuf {
        let mut dir = std::env::temp_dir();
        dir.push(format!("isledesk-takeover-{}-{name}", std::process::id()));
        dir
    }

    #[test]
    fn json_roundtrip() {
        let ledger = sample_ledger();
        let text = ledger.to_json();
        let back = Ledger::from_json(&text).expect("合法 JSON 应解析成功");
        assert_eq!(ledger, back);
        assert_eq!(back.schema, LEDGER_SCHEMA);
        assert!(back.appbar.unwrap().registered);
    }

    #[test]
    fn json_roundtrip_without_appbar() {
        let mut ledger = sample_ledger();
        ledger.appbar = None;
        let back = Ledger::from_json(&ledger.to_json()).expect("解析成功");
        assert_eq!(ledger, back);
        assert_eq!(back.appbar, None);
    }

    #[test]
    fn hidden_mark_roundtrip() {
        let mut ledger = sample_ledger();
        let pre_hide = RectI32 {
            x: 0,
            y: 1000,
            w: 1920,
            h: 40,
        };
        ledger.mark_hidden(pre_hide);
        assert!(ledger.hidden);
        assert_eq!(ledger.pre_hide_rect, Some(pre_hide));
        let back = Ledger::from_json(&ledger.to_json()).expect("解析成功");
        assert_eq!(ledger, back);
        assert!(back.hidden);
        assert_eq!(back.pre_hide_rect, Some(pre_hide));
    }

    #[test]
    fn old_ledger_without_hidden_fields_defaults() {
        // 旧版本账本没有 hidden / pre_hide_rect 键：解析成功，默认 false / None。
        let text = r#"{
            "schema": 1,
            "taskbar_hwnd": 123,
            "original_rect": {"x": 0, "y": 1040, "w": 1920, "h": 40},
            "original_ex_style": 128,
            "z_above": 9,
            "appbar": null,
            "saved_at_unix": 1700,
            "restore_cmd": "C:\\x\\restore-taskbar.cmd"
        }"#;
        let back = Ledger::from_json(text).expect("旧账本应向后兼容");
        assert!(!back.hidden);
        assert_eq!(back.pre_hide_rect, None);
    }

    #[test]
    fn atomic_save_and_load() {
        let path = tmp_path("ledger.json");
        let _ = std::fs::remove_file(&path);
        let ledger = sample_ledger();
        ledger.atomic_save(&path).expect("落盘成功");
        let back = Ledger::load(&path).expect("读回成功");
        assert_eq!(ledger, back);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_missing_file_is_io_error() {
        let path = tmp_path("does-not-exist-ledger.json");
        let _ = std::fs::remove_file(&path);
        match Ledger::load(&path) {
            Err(LedgerError::Io(_)) => {}
            other => panic!("应为 IO 错误，实际 {other:?}"),
        }
    }

    #[test]
    fn missing_field_is_parse_error() {
        // 缺 restore_cmd。
        let text = r#"{
            "schema": 1,
            "taskbar_hwnd": 1,
            "original_rect": {"x": 0, "y": 0, "w": 100, "h": 40},
            "original_ex_style": 0,
            "z_above": 0,
            "appbar": null,
            "saved_at_unix": 1700
        }"#;
        match Ledger::from_json(text) {
            Err(LedgerError::Parse(_)) => {}
            other => panic!("应为解析错误，实际 {other:?}"),
        }
    }

    #[test]
    fn dirty_data_is_parse_error() {
        for text in [
            "this is not json [[[",
            "{ \"schema\": 1, ",
            r#"{"schema": "not-a-number"}"#,
            r#"{"schema": 1, "taskbar_hwnd": 1.5}"#,
        ] {
            match Ledger::from_json(text) {
                Err(LedgerError::Parse(_)) => {}
                other => panic!("脏数据应解析失败：{text:?} → {other:?}"),
            }
        }
    }

    #[test]
    fn empty_file_is_parse_error() {
        match Ledger::from_json("") {
            Err(LedgerError::Parse(_)) => {}
            other => panic!("空文件应解析失败，实际 {other:?}"),
        }
    }

    #[test]
    fn clear_ledger_missing_is_ok() {
        let path = tmp_path("clear-missing.json");
        let _ = std::fs::remove_file(&path);
        Ledger::clear(&path).expect("不存在也算成功");
    }

    #[test]
    fn probe_states() {
        let ledger = Some(sample_ledger());
        // 无账本 → NothingToDo
        assert_eq!(probe(None, false, false), Probe::NothingToDo);
        assert_eq!(probe(None, true, true), Probe::NothingToDo);
        // 有账本，任务栏在屏且句柄一致 → StaleLedger
        assert_eq!(probe(ledger.as_ref(), true, true), Probe::StaleLedger);
        // 有账本，任务栏不在屏 → NeedsRestore
        assert_eq!(probe(ledger.as_ref(), false, true), Probe::NeedsRestore);
        // 有账本，句柄变了 → NeedsRestore
        assert_eq!(probe(ledger.as_ref(), true, false), Probe::NeedsRestore);
        assert_eq!(probe(ledger.as_ref(), false, false), Probe::NeedsRestore);
    }

    #[test]
    fn heartbeat_boundary_misses() {
        let mut hb = Heartbeat::new(0);
        hb.beat(0);
        // 第 1 次超时：miss=1，仍 Serving。
        assert_eq!(hb.check(BEAT_MS + 1), HeartbeatState::Serving);
        assert_eq!(hb.misses(), 1);
        // 第 2 次超时：miss=2，仍 Serving。
        assert_eq!(hb.check(2 * BEAT_MS + 2), HeartbeatState::Serving);
        assert_eq!(hb.misses(), 2);
        // 第 3 次超时：miss=3，Expired。
        assert_eq!(hb.check(3 * BEAT_MS + 3), HeartbeatState::Expired);
        assert_eq!(hb.misses(), MISS_LIMIT);
    }

    #[test]
    fn heartbeat_fresh_within_window_serves() {
        let mut hb = Heartbeat::new(1_000);
        hb.beat(1_000);
        assert_eq!(hb.check(1_000 + BEAT_MS), HeartbeatState::Serving);
        assert_eq!(hb.misses(), 0);
    }

    #[test]
    fn heartbeat_beat_resets_misses() {
        let mut hb = Heartbeat::new(0);
        hb.beat(0);
        hb.check(BEAT_MS + 1);
        hb.check(2 * BEAT_MS + 2);
        assert_eq!(hb.misses(), 2);
        // 收到新心跳，miss 清零。
        hb.beat(3 * BEAT_MS + 3);
        assert_eq!(hb.misses(), 0);
        assert_eq!(hb.check(3 * BEAT_MS + 3 + BEAT_MS), HeartbeatState::Serving);
    }
}
