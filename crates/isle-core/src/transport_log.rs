//! 传输指令落盘：岛每发一手播放/暂停 / 上一首 / 下一首，就记一行「什么时候、哪一手、会话怎么答的」。
//!
//! 存在的理由与 `media_log` 同一条，但记的是另一件事：A–D ② 的判据原文是「只有日志没有播放器
//! 反应 = 未控制住」。于是「有日志」与「有反应」必须是两份能分开看的证据 ——
//!
//! - **这一份只交代请求**：哪一手、什么时候发的、会话怎么答的（接受 / 拒绝 / 失败 / 未完成 / 没有会话）；
//! - **反应看 `media_log`**：点前点后那两行的状态词 / 曲名有没有真变。
//!
//! 把两件事混进一行，就等于让「日志写了接受」自己去证明「播放器动了」—— 那正是 ② 要防的假绿。
//!
//! 两条口径：
//!
//! 1. **不重建 `TransportOutcome`**：它的 `Failed { stage }` 是 `&'static str`，从文件里读回来
//!    要么丢阶段名、要么现编一个。落盘只留判定要用的那个字（`accepted` / `rejected` / …）加失败
//!    时的原始 HRESULT，`stage` 留在屏幕上那句日志里（`describe()` 是唯一出处）。
//! 2. **词表在 core 定死**：`Cmd` / `Outcome` 的短词只在这里写一遍，产品侧与判定侧都从这里取。
//!    `isle-win32::media::Transport` 只做一次映射 —— 两边各写一套拼写，就会出现「产品写 `prev`、
//!    判定认 `previous`」这种各自自洽却对不上的窗口。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::media::{hresult_hex, TransportOutcome};

/// 记录文件的路径变量。空 / 未设 → 不记（生产环境默认不写盘）。
pub const LOG_ENV: &str = "ISLED_TRANSPORT_LOG";

/// 「这一格是空」的写法（只用于 `hr`）。
pub const BLANK: &str = "—";

/// 三手指令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// 播放 / 暂停
    Toggle,
    /// 上一首
    Previous,
    /// 下一首
    Next,
}

impl Cmd {
    /// 落盘用的短词。
    pub fn word(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Previous => "prev",
            Self::Next => "next",
        }
    }

    /// 短词 → 指令。只认这三个（大小写、别名一律当不认识）。
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "toggle" => Some(Self::Toggle),
            "prev" => Some(Self::Previous),
            "next" => Some(Self::Next),
            _ => None,
        }
    }
}

impl From<crate::media::Transport> for Cmd {
    /// 三手指令 → 落盘短词。映射只此一处：产品侧与判定侧都从这一份取。
    fn from(t: crate::media::Transport) -> Self {
        match t {
            crate::media::Transport::TogglePlayPause => Self::Toggle,
            crate::media::Transport::Next => Self::Next,
            crate::media::Transport::Previous => Self::Previous,
        }
    }
}

/// 会话的答复（`TransportOutcome` 的可落盘部分）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// `TryXxxAsync` 完成，返回 true
    Accepted,
    /// 完成但返回 false：会话收到了，它不收这一手
    Rejected,
    /// 调用失败（原因见屏幕那句 `describe()`；这里只把 HRESULT 记下来）
    Failed,
    /// 期限内没到 `Completed`，已取消 —— **没有结论**
    Pending,
    /// 没有会话，指令没送到任何播放器
    NoSession,
}

impl Outcome {
    /// 落盘用的短词。
    pub fn word(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::Pending => "pending",
            Self::NoSession => "nosession",
        }
    }

    /// 短词 → 答复。只认这五个。
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "accepted" => Some(Self::Accepted),
            "rejected" => Some(Self::Rejected),
            "failed" => Some(Self::Failed),
            "pending" => Some(Self::Pending),
            "nosession" => Some(Self::NoSession),
            _ => None,
        }
    }

    /// 会话真的收下了。其余四种全不是 —— ② 的判定只认这一个为「送到了」。
    pub fn is_accepted(self) -> bool {
        matches!(self, Self::Accepted)
    }
}

/// 一串 `TransportOutcome` → 落盘要的两格（答复 + 失败时的原始 HRESULT）。
///
/// 只有 `Failed` 带 HRESULT；其余四种的 `hr` 是 `None` —— 不拿 0 代表「没失败」，
/// 那会和真正的 `0x00000000` 混成同一个值。
pub fn from_outcome(outcome: TransportOutcome) -> (Outcome, Option<i32>) {
    match outcome {
        TransportOutcome::Accepted => (Outcome::Accepted, None),
        TransportOutcome::Rejected => (Outcome::Rejected, None),
        TransportOutcome::Failed { hr, .. } => (Outcome::Failed, Some(hr)),
        TransportOutcome::Pending => (Outcome::Pending, None),
        TransportOutcome::NoSession => (Outcome::NoSession, None),
    }
}

/// 落盘的一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// 哪一手
    pub cmd: Cmd,
    /// 会话怎么答的
    pub outcome: Outcome,
    /// 失败时的原始 HRESULT（负数）；其余情形 `None`
    pub hr: Option<i32>,
}

impl Line {
    /// 拼一行。`hr` 只在 `Failed` 时有意义；传了别的组合就照写 —— 校验错误是解析侧的事，
    /// 写入侧不做「猜用户想干什么」。
    pub fn new(cmd: Cmd, outcome: Outcome, hr: Option<i32>) -> Self {
        Self { cmd, outcome, hr }
    }
}

/// 记录文件路径：变量未设 / 为空 → `None`（与 `media_log::log_path` 同一口径）。
pub fn log_path() -> Option<PathBuf> {
    let raw = std::env::var_os(LOG_ENV)?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// 一行文本：`t=<ms>\tcmd=<word>\tresult=<word>\thr=<0xXXXXXXXX|—>`
pub fn line(ms: u64, l: &Line) -> String {
    let hr = match l.hr {
        Some(code) => hresult_hex(code),
        None => BLANK.to_string(),
    };
    format!(
        "t={ms}\tcmd={}\tresult={}\thr={hr}\n",
        l.cmd.word(),
        l.outcome.word()
    )
}

/// 解析一行。四键各一次、值不许空 —— 任一不符就是「文件被别的东西写过」，返回 `None`
/// （调用方据此判未核实，而不是把一个猜出来的值当真）。
pub fn parse_line(raw: &str) -> Option<(u64, Line)> {
    let raw = raw.trim_end_matches('\n');
    if raw.is_empty() {
        return None;
    }
    let mut at_ms: Option<u64> = None;
    let mut cmd: Option<Cmd> = None;
    let mut outcome: Option<Outcome> = None;
    let mut hr: Option<Option<i32>> = None;

    for field in raw.split('\t') {
        let (key, value) = field.split_once('=')?;
        match key {
            "t" => {
                if at_ms.is_some() {
                    return None;
                }
                at_ms = Some(value.parse().ok()?);
            }
            "cmd" => {
                if cmd.is_some() {
                    return None;
                }
                cmd = Some(Cmd::from_word(value)?);
            }
            "result" => {
                if outcome.is_some() {
                    return None;
                }
                outcome = Some(Outcome::from_word(value)?);
            }
            "hr" => {
                if hr.is_some() {
                    return None;
                }
                hr = Some(parse_hr(value)?);
            }
            _ => return None,
        }
    }

    Some((
        at_ms?,
        Line {
            cmd: cmd?,
            outcome: outcome?,
            hr: hr?,
        },
    ))
}

/// `—` → `None`；`0x` + 1–8 位十六进制 → 负数 `i32`。其余（含裸十进制、带符号）不认。
fn parse_hr(value: &str) -> Option<Option<i32>> {
    if value == BLANK {
        return Some(None);
    }
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bits = u32::from_str_radix(hex, 16).ok()?;
    Some(Some(bits as i32))
}

/// 整段文件内容里的全部完整行，按文件顺序（坏行、末尾半行一律丢弃）。
///
/// ② 的判定要挑「最后一次**被接受**的指令」，不是「最后一行」—— 点完可能还有人点了一次没
/// 送到的，那一行不能顶替真正进播放器的那一手。`last` 由它定义，口径只写一遍。
pub fn entries(text: &str) -> Vec<(u64, Line)> {
    text.lines().filter_map(parse_line).collect()
}

/// 文件里最后一条完整行。空文件 / 全是坏行 → `None`。
pub fn last(text: &str) -> Option<(u64, Line)> {
    entries(text).pop()
}

/// 追加一行（create + append；父目录不建 —— 路径给了就得存在，建目录是调用方的事）。
pub fn append(path: &Path, ms: u64, l: &Line) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line(ms, l).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::TransportOutcome;

    fn sample() -> Line {
        Line::new(Cmd::Toggle, Outcome::Accepted, None)
    }

    #[test]
    fn 指令短词三向互转且别名不认() {
        for c in [Cmd::Toggle, Cmd::Previous, Cmd::Next] {
            assert_eq!(Cmd::from_word(c.word()), Some(c));
        }
        for bad in ["Toggle", "TOGGLE", "previous", "prev ", "", "上一首"] {
            assert_eq!(Cmd::from_word(bad), None);
        }
    }

    #[test]
    fn 答复短词五向互转且别名不认() {
        for o in [
            Outcome::Accepted,
            Outcome::Rejected,
            Outcome::Failed,
            Outcome::Pending,
            Outcome::NoSession,
        ] {
            assert_eq!(Outcome::from_word(o.word()), Some(o));
        }
        for bad in ["Accepted", "no_session", "ok", ""] {
            assert_eq!(Outcome::from_word(bad), None);
        }
    }

    #[test]
    fn 三手指令映射到短词() {
        use crate::media::Transport;
        assert_eq!(Cmd::from(Transport::TogglePlayPause), Cmd::Toggle);
        assert_eq!(Cmd::from(Transport::Next), Cmd::Next);
        assert_eq!(Cmd::from(Transport::Previous), Cmd::Previous);
    }

    #[test]
    fn 只有接受算送到() {
        assert!(Outcome::Accepted.is_accepted());
        for o in [
            Outcome::Rejected,
            Outcome::Failed,
            Outcome::Pending,
            Outcome::NoSession,
        ] {
            assert!(!o.is_accepted());
        }
    }

    #[test]
    fn 写出来能读回去() {
        let cases = [
            (Cmd::Toggle, Outcome::Accepted, None),
            (Cmd::Next, Outcome::Rejected, None),
            (Cmd::Previous, Outcome::Failed, Some(-2147023170)),
            (Cmd::Toggle, Outcome::Pending, None),
            (Cmd::Next, Outcome::NoSession, None),
        ];
        for (cmd, outcome, hr) in cases {
            let l = Line::new(cmd, outcome, hr);
            let text = line(1234, &l);
            assert_eq!(parse_line(&text), Some((1234, l)));
        }
    }

    #[test]
    fn 失败的原始_hresult_按八位大写写() {
        let text = line(
            1,
            &Line::new(Cmd::Next, Outcome::Failed, Some(0x8007_0490_u32 as i32)),
        );
        assert!(text.contains("hr=0x80070490"), "{text}");
        // 非失败不写码，写横线
        assert!(line(1, &sample()).contains("hr=—"));
    }

    #[test]
    fn 缺键多键重复键一律不给() {
        let good = "t=1\tcmd=next\tresult=accepted\thr=—";
        assert!(parse_line(good).is_some());
        for bad in [
            "t=1\tcmd=next\tresult=accepted",                 // 缺 hr
            "t=1\tcmd=next\tresult=accepted\thr=—\textra=x",  // 多键
            "t=1\tt=2\tcmd=next\tresult=accepted\thr=—",      // 重复 t
            "cmd=next\tresult=accepted\thr=—",                // 缺 t
            "t=abc\tcmd=next\tresult=accepted\thr=—",         // t 不是数
            "t=1\tcmd=next\tresult=accepted\thr=",            // 空值
            "t=1\tcmd=next\tresult=accepted\thr=-1",          // 裸十进制
            "t=1\tcmd=next\tresult=accepted\thr=0x123456789", // 超 8 位
            "t=1\tcmd=next\tresult=accepted\thr=0x",          // 空十六进制
            "t=1\tcmd=last\tresult=accepted\thr=—",           // 不认识的手
            "t=1\tcmd=next\tresult=ok\thr=—",                 // 不认识的答复
        ] {
            assert_eq!(parse_line(bad), None, "应作废：{bad}");
        }
    }

    #[test]
    fn 取最后一条完整行() {
        let a = line(10, &Line::new(Cmd::Toggle, Outcome::Accepted, None));
        let b = line(20, &Line::new(Cmd::Next, Outcome::Rejected, None));
        let text = format!("{a}{b}t=30\tcmd=next\tresult=ok\thr=—\n");
        assert_eq!(
            last(&text).map(|(ms, l)| (ms, l.cmd)),
            Some((20, Cmd::Next))
        );
        assert_eq!(last(""), None);
        assert_eq!(last("垃圾\n"), None);
    }

    #[test]
    fn 答复映射带出失败码() {
        assert_eq!(
            from_outcome(TransportOutcome::Accepted),
            (Outcome::Accepted, None)
        );
        assert_eq!(
            from_outcome(TransportOutcome::NoSession),
            (Outcome::NoSession, None)
        );
        assert_eq!(
            from_outcome(TransportOutcome::Failed {
                stage: "GetCurrentSession",
                hr: -2147023170,
            }),
            (Outcome::Failed, Some(-2147023170))
        );
    }
}
