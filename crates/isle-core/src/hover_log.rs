//! 岛的指针进出见证：`WM_MOUSEMOVE` 首次命中 / `WM_MOUSELEAVE` 各自记一行。
//!
//! 为什么需要：A–D ③ 里「快速划过不展开」与「短暂划出不收起」这两条的通过证据是**宽度没变**，
//! 而「指针压根没进过窗口」给出的也是宽度没变 —— 两种情形在纯宽度采样里长得一模一样。判定层
//! （`verify_rig::timing`）早就要求采样文件里带 `t=<ms>\te=<enter|leave>` 的见证行，缺见证一律
//! 判「未核实」，可**产品从来没写过这种行**：判官有，证人没有。于是在真机上无论怎么采，sweep /
//! blip 两段永远只能判未核实。这个模块补的就是这一行。
//!
//! 三条口径：
//!
//! 1. **只在岛自己真的看见时写**：写入点在窗口过程里 `hovering` 由假变真那一刻、与
//!    `WM_MOUSELEAVE` 到达那一刻。不按采样器的猜测补写 —— 见证的全部价值就是它是「岛看见的」
//!    而不是「采样器以为的」。
//! 2. **时钟与采样器同一个**：`t=` 写 `GetTickCount64` 的毫秒数，与 `verify_rig::evidence::now_ms`
//!    和读数行的 `t=` 同一个计数器。采集器把段起点换成 0 时只需减去段起点的同一读数。
//! 3. **变量没设就一行不写**：生产环境默认不落盘（与 `ISLED_MEDIA_LOG` / `ISLED_TRANSPORT_LOG`
//!    同一口径），不给正常使用加无谓的文件写入。
//!
//! 行格式只有两个键：`t=<ms>\te=<enter|leave>`。多一个键、少一个键、词不认识，整行作废 ——
//! 「被别的东西写过」这类损坏要判未核实，不能靠猜补上。

use std::io::Write;
use std::path::{Path, PathBuf};

/// 见证文件路径变量。未设 / 空 → 不写（生产环境默认不写盘）。
pub const LOG_ENV: &str = "ISLED_HOVER_LOG";

/// 岛看见的两种事件。词形与 `verify_rig::timing` 解析的 `e=` 取值一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Witness {
    /// 指针进了岛体（窗口侧 `hovering` 由假变真）。
    Enter,
    /// 指针离开岛（`WM_MOUSELEAVE`）。
    Leave,
}

impl Witness {
    /// 落盘用的词。
    pub fn word(self) -> &'static str {
        match self {
            Witness::Enter => "enter",
            Witness::Leave => "leave",
        }
    }

    /// 从词还原；不认识返回 `None`。
    pub fn from_word(s: &str) -> Option<Self> {
        match s {
            "enter" => Some(Witness::Enter),
            "leave" => Some(Witness::Leave),
            _ => None,
        }
    }
}

/// 落盘的一行见证。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// `GetTickCount64` 毫秒（与采集器同一个计数器）。
    pub at_ms: u64,
    /// 看见了什么。
    pub what: Witness,
}

impl Line {
    /// 造一行。
    pub fn new(at_ms: u64, what: Witness) -> Self {
        Self { at_ms, what }
    }
}

/// 见证文件路径：变量未设 / 为空 → `None`（与 `media_log::log_path` 同一口径）。
pub fn log_path() -> Option<PathBuf> {
    let raw = std::env::var_os(LOG_ENV)?;
    if raw.is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

/// 一行文本：`t=<ms>\te=<enter|leave>`
pub fn line(l: Line) -> String {
    format!("t={}\te={}\n", l.at_ms, l.what.word())
}

/// 解析一行。两个键各一次、`t` 是十进制、`e` 认得 —— 任一不符返回 `None`。
pub fn parse_line(raw: &str) -> Option<Line> {
    let raw = raw.trim_end_matches('\n');
    if raw.is_empty() {
        return None;
    }
    let mut at_ms: Option<u64> = None;
    let mut what: Option<Witness> = None;
    for field in raw.split('\t') {
        let (key, value) = field.split_once('=')?;
        match key {
            "t" => {
                if at_ms.is_some() {
                    return None;
                }
                at_ms = Some(value.parse().ok()?);
            }
            "e" => {
                if what.is_some() {
                    return None;
                }
                what = Some(Witness::from_word(value)?);
            }
            _ => return None,
        }
    }
    Some(Line::new(at_ms?, what?))
}

/// 整段内容里的全部完整行，按文件顺序（坏行与末尾半行一律丢弃）。
pub fn entries(text: &str) -> Vec<Line> {
    text.lines().filter_map(parse_line).collect()
}

/// 最后一条完整行。
pub fn last(text: &str) -> Option<Line> {
    entries(text).pop()
}

/// 窗口 `[lo, hi)` 内的见证，保持文件顺序（左闭右开）。
///
/// 采集器把一段的起点记作 `lo`、终点记作 `hi`，只要这一段的见证。半开区间是有意的：
/// 相邻两段的交界时刻只属于后一段，不然一次离开会在两段里各算一次。
pub fn between(text: &str, lo: u64, hi: u64) -> Vec<Line> {
    entries(text)
        .into_iter()
        .filter(|l| l.at_ms >= lo && l.at_ms < hi)
        .collect()
}

/// 追加一行（create + append）。**父目录不建** —— 路径写错要当场报错，不替它猜。
pub fn append(path: &Path, l: Line) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line(l).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 写出来能读回去() {
        for what in [Witness::Enter, Witness::Leave] {
            let l = Line::new(1234, what);
            assert_eq!(parse_line(&line(l)), Some(l));
        }
    }

    #[test]
    fn 词形与判定层一致() {
        assert_eq!(Witness::Enter.word(), "enter");
        assert_eq!(Witness::Leave.word(), "leave");
        assert_eq!(Witness::from_word("enter"), Some(Witness::Enter));
        assert_eq!(Witness::from_word("leave"), Some(Witness::Leave));
        assert_eq!(Witness::from_word("Enter"), None);
    }

    #[test]
    fn 不认识的词整行作废() {
        assert_eq!(parse_line("t=5\te=hover"), None);
        assert_eq!(parse_line("t=5\te="), None);
    }

    #[test]
    fn 少一个键就作废() {
        assert_eq!(parse_line("t=5"), None);
        assert_eq!(parse_line("e=enter"), None);
        assert_eq!(parse_line("t=5\te=enter\tw=480"), None);
    }

    #[test]
    fn 同一个键出现两次作废() {
        assert_eq!(parse_line("t=5\tt=6\te=enter"), None);
        assert_eq!(parse_line("t=5\te=enter\te=leave"), None);
    }

    #[test]
    fn t_不是十进制数作废() {
        assert_eq!(parse_line("t=abc\te=enter"), None);
        assert_eq!(parse_line("t=-1\te=enter"), None);
        assert_eq!(parse_line("t=\te=enter"), None);
    }

    #[test]
    fn 坏行跳过好行留下() {
        let text = "t=0\te=enter\nt=25\te=bogus\nt=50\te=leave\n";
        let got = entries(text);
        assert_eq!(
            got,
            vec![Line::new(0, Witness::Enter), Line::new(50, Witness::Leave)]
        );
    }

    #[test]
    fn 末尾半行丢弃() {
        let text = "t=0\te=enter\nt=25\te=lea";
        assert_eq!(last(text), Some(Line::new(0, Witness::Enter)));
    }

    #[test]
    fn 窗口左闭右开() {
        let text = "t=99\te=enter\nt=100\te=leave\nt=199\te=enter\nt=200\te=leave\n";
        let got = between(text, 100, 200);
        assert_eq!(
            got,
            vec![
                Line::new(100, Witness::Leave),
                Line::new(199, Witness::Enter)
            ]
        );
    }

    #[test]
    fn 一行落盘后能读回() {
        let dir = std::env::temp_dir().join(format!("isled-hover-log-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("hover.log");
        let _ = std::fs::remove_file(&path);
        append(&path, Line::new(7, Witness::Enter)).unwrap();
        append(&path, Line::new(9, Witness::Leave)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            entries(&text),
            vec![Line::new(7, Witness::Enter), Line::new(9, Witness::Leave)]
        );
        let _ = std::fs::remove_file(&path);
    }
}
