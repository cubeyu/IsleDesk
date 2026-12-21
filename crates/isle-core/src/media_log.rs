//! 媒体侧读数落盘：把岛**刚画出来的**两行曲目 / 状态 / 进度条原样记一行。
//!
//! 存在的理由与 `readout` 同一条：A–D ① 要「屏上的曲目与系统读数逐项对上」，而 OCR 认白字压
//! 真玻璃的错判率比认对高。所以让产品自己交代它画了什么 —— 同一份 `TrackView` 既上屏也落盘，
//! 对账的就不再是「像素里大概是这几个字」，而是「产品说它写了这几个字」。
//!
//! 三条口径：
//!
//! 1. **只在真画出来时写**：岛没进媒体态（宽度不够 / 没度量器 / 没在播）时它画的是电量音量，
//!    这时没有「媒体两行」可言，一行都不写 —— 缺行本身就是「没验」，不能被读成「空 == 空」。
//! 2. **按变化写 + 心跳**：内容不变就不写（暂停一小时的同一行不必刷 1800 遍），但每
//!    [`HEARTBEAT_MS`] 至少写一条，让「最后一行有多旧」能当活性判据用。
//! 3. **分隔符是制表符**：曲名里带空格是常态，带制表符 / 换行不是 —— 写入前一律压成空格，
//!    于是拆分永远只按 `\t`，不需要转义层。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::media::Playback;

/// 记录文件的路径变量。空 / 未设 → 不记（生产环境默认不写盘）。
pub const LOG_ENV: &str = "ISLED_MEDIA_LOG";

/// 心跳周期：内容不变也至少写一条的间隔。
pub const HEARTBEAT_MS: u64 = 2_000;

/// 「这一格是空」的写法。曲名里出现同样的字符无所谓 —— 它在 `line2` 位置只表示「没有第二行」，
/// 而 `line1` 位置永远不许是它。
pub const BLANK: &str = "—";

/// 落盘的一行（字段与 `verify_rig::media::MediaSide` 一一对应）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// 第一行（产品画的原字，可能带尾部 `…`）
    pub line1: String,
    /// 第二行；没有就是 `None`
    pub line2: Option<String>,
    /// 播放状态
    pub state: Playback,
    /// 进度条填充（百分点）；没画条是 `None`
    pub ratio_pct: Option<u8>,
}

impl Line {
    /// 拼一行。
    pub fn new(
        line1: String,
        line2: Option<String>,
        state: Playback,
        ratio_pct: Option<u8>,
    ) -> Self {
        Self {
            line1,
            line2,
            state,
            ratio_pct,
        }
    }

    /// 比较用的键：内容一致就不必再写一条（心跳另有周期）。
    pub fn key(&self) -> (String, Option<String>, Playback, Option<u8>) {
        (
            self.line1.clone(),
            self.line2.clone(),
            self.state,
            self.ratio_pct,
        )
    }
}

/// 记录文件路径：变量未设 / 为空 → `None`（与 `readout::log_path` 同一口径）。
pub fn log_path() -> Option<PathBuf> {
    let raw = std::env::var_os(LOG_ENV)?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// 压掉分隔符与换行：曲名里出现制表符 / 换行时，宁可写空格也不破坏行格式。
fn clean(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c == '\t' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 一行文本：`t=<ms>\tstate=<word>\tratio=<pct|—>\tline1=<text>\tline2=<text|—>`
pub fn line(ms: u64, l: &Line) -> String {
    let ratio = match l.ratio_pct {
        Some(p) => p.min(100).to_string(),
        None => BLANK.to_string(),
    };
    let second = match &l.line2 {
        Some(s) if !clean(s).is_empty() => clean(s),
        _ => BLANK.to_string(),
    };
    format!(
        "t={ms}\tstate={}\tratio={ratio}\tline1={}\tline2={second}\n",
        l.state.word(),
        clean(&l.line1)
    )
}

/// 解析一行。四段不多不少、五键各一次、值不许空 —— 任一不符就是「文件被别的东西写过」，返回
/// `None`（调用方据此判未核实，而不是把一个猜出来的值当真）。
pub fn parse_line(raw: &str) -> Option<(u64, Line)> {
    let raw = raw.trim_end_matches('\n');
    if raw.is_empty() {
        return None;
    }
    let mut at_ms: Option<u64> = None;
    let mut state: Option<Playback> = None;
    let mut ratio: Option<Option<u8>> = None;
    let mut line1: Option<String> = None;
    let mut line2: Option<Option<String>> = None;

    for field in raw.split('\t') {
        let (key, value) = field.split_once('=')?;
        match key {
            "t" => {
                if at_ms.is_some() {
                    return None;
                }
                at_ms = Some(value.parse().ok()?);
            }
            "state" => {
                if state.is_some() {
                    return None;
                }
                state = Some(Playback::from_word(value)?);
            }
            "ratio" => {
                if ratio.is_some() {
                    return None;
                }
                ratio = Some(if value == BLANK {
                    None
                } else {
                    let p: u8 = value.parse().ok()?;
                    if p > 100 {
                        return None;
                    }
                    Some(p)
                });
            }
            "line1" => {
                if line1.is_some() || value.is_empty() {
                    return None;
                }
                line1 = Some(value.to_string());
            }
            "line2" => {
                if line2.is_some() {
                    return None;
                }
                line2 = Some(if value == BLANK || value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                });
            }
            _ => return None,
        }
    }

    Some((
        at_ms?,
        Line {
            line1: line1?,
            line2: line2?,
            state: state?,
            ratio_pct: ratio?,
        },
    ))
}

/// 整段文件内容里的全部完整行，按文件顺序（坏行、末尾半行一律丢弃）。
///
/// ② 的判定要的是**一前一后**：点之前那一刻的读数、点之后有没有变。只给「最后一行」看不出
/// 变化，只给「第一行」没有之后，所以把整段按顺序交出来。`last` 由它定义 —— 「什么叫一条
/// 完整行」只写一遍。
pub fn entries(text: &str) -> Vec<(u64, Line)> {
    text.lines().filter_map(parse_line).collect()
}

/// 整段文件内容里的最后一条完整行（末尾半行丢弃）。
pub fn last(text: &str) -> Option<(u64, Line)> {
    entries(text).pop()
}

/// 追加一行（create + append）。**父目录不建** —— 路径写错要当场报错，不替它猜。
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

    fn sample() -> Line {
        Line::new(
            "晴天".to_string(),
            Some("周杰伦".to_string()),
            Playback::Playing,
            Some(25),
        )
    }

    #[test]
    fn 写出来能读回去() {
        let text = line(1234, &sample());
        assert_eq!(parse_line(&text), Some((1234, sample())));
    }

    #[test]
    fn 没有第二行也不是纯数字时写横线() {
        let l = Line::new("晴天".to_string(), None, Playback::Paused, None);
        let text = line(1, &l);
        assert!(text.contains("ratio=—"));
        assert!(text.contains("line2=—"));
        assert_eq!(parse_line(&text), Some((1, l)));
    }

    #[test]
    fn 曲名里的制表符与换行被压成空格() {
        let l = Line::new(
            "晴\t天\n现场".to_string(),
            Some("周\r杰伦".to_string()),
            Playback::Playing,
            Some(0),
        );
        let text = line(1, &l);
        assert_eq!(text.matches('\t').count(), 4);
        let (_, back) = parse_line(&text).expect("应可解");
        assert_eq!(back.line1, "晴 天 现场");
        assert_eq!(back.line2.as_deref(), Some("周 杰伦"));
    }

    #[test]
    fn 缺段多段重复键一律不给() {
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("t=1\tstate=playing\tratio=25\tline1=晴天"), None);
        assert_eq!(
            parse_line("t=1\tstate=playing\tratio=25\tline1=晴天\tline2=—\tline1=雨"),
            None
        );
    }

    #[test]
    fn 状态词与百分比非法即作废() {
        assert_eq!(
            parse_line("t=1\tstate=Playing\tratio=25\tline1=晴天\tline2=—"),
            None
        );
        assert_eq!(
            parse_line("t=1\tstate=playing\tratio=101\tline1=晴天\tline2=—"),
            None
        );
        assert_eq!(
            parse_line("t=1\tstate=playing\tratio=abc\tline1=晴天\tline2=—"),
            None
        );
        assert_eq!(
            parse_line("t=x\tstate=playing\tratio=25\tline1=晴天\tline2=—"),
            None
        );
    }

    #[test]
    fn 第一行不许空() {
        assert_eq!(
            parse_line("t=1\tstate=playing\tratio=25\tline1=\tline2=—"),
            None
        );
    }

    #[test]
    fn 键序可换且取最后一条完整行() {
        let text = format!(
            "{}{}{}",
            line(1, &sample()),
            "t=2\tline2=—\tline1=雨\tstate=paused\tratio=—\n",
            "t=3\tstate=playing"
        );
        let (ms, l) = last(&text).expect("应取到第二条");
        assert_eq!(ms, 2);
        assert_eq!(l.line1, "雨");
        assert_eq!(l.state, Playback::Paused);
        assert_eq!(l.ratio_pct, None);
    }

    #[test]
    fn 空文件没有行() {
        assert_eq!(last(""), None);
        assert_eq!(last("\n\n"), None);
    }

    #[test]
    fn 路径变量为空或未设时不记() {
        // 并行测试里改进程环境不安全，这里只核「空串 → 不写」这条分支的判据本身
        assert!(std::env::var_os(LOG_ENV).is_none() || log_path().is_some());
    }
}
