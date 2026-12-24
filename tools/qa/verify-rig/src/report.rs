//! 报表层：一条判定怎么打表、怎么落盘、怎么合成退出码 —— **与平台无关**。
//!
//! 搬出来的理由：`T 传输`（A–D ②）一项的证据全是产品自己落的盘（`ISLED_TRANSPORT_LOG` 记请求、
//! `ISLED_MEDIA_LOG` 记屏上读数），既不用抓帧也不投消息。判定在 [`crate::transport`] 里是纯函数，
//! 这里只负责读两个文件 + 打表。原先它和抓帧那些项一起待在 `run.rs` 的 `#[cfg(windows)]` 里，
//! 于是这条**在 Linux 上完全能跑**的验收一次都没被执行过 —— 只有 msvc 类型检查。
//!
//! 分工不变：`run.rs` 只管要桌面的取证（抓帧 / 枚举窗口 / 投 `WM_MOUSEMOVE`），本模块管
//! 「判定 → 人看的表 → 证据文件 → 退出码」。两者共用同一份 [`Report`]。

use std::io::Write;
use std::path::{Path, PathBuf};

use isle_core::{media_log, readout, system_media, system_readout, transport_log};

pub use crate::judge::{detail, Verdict};

/// 一次运行的结论表：一项一条。
pub struct Report {
    /// 表里印的名字（`A 启窗` / `T 传输` …）
    pub name: String,
    /// 判定
    pub verdict: Verdict,
    /// 支撑这一判定的证据行（路径、取到的原值、比对摘要）
    pub evidence: Vec<String>,
}

/// 只读落盘日志、不碰桌面的项。其余项一律要 Windows 与用户当面批准。
pub fn needs_desktop(item: &str) -> Option<bool> {
    match item {
        "t" | "h" => Some(false),
        "a" | "b" | "c" | "d" | "m" | "all" => Some(true),
        _ => None,
    }
}

/// 同上，但带上「这一轮有没有给系统侧快照文件」这两个事实。
///
/// `m` / `d` 唯一需要桌面的理由是系统那一侧只能现场读（`m` 是 GSMTC，`d` 是电量 / 音量 /
/// 无线 / 内存）。给了对应的快照文件（`--media-system` / `--readout-system`）之后，它退化成
/// 「读两个文件、算一遍」，和 `t` / `h` 一样任何平台都能跑 —— 于是 A–D ① 与 ④ 的判定可以先在
/// Linux 上被真数据跑过，再谈真机。`all` 里含 `a/b/c`，仍然要桌面。
pub fn needs_desktop_with(
    item: &str,
    has_media_system: bool,
    has_readout_system: bool,
) -> Option<bool> {
    match item {
        "m" if has_media_system => Some(false),
        "d" if has_readout_system => Some(false),
        _ => needs_desktop(item),
    }
}

/// 控制台宽度按**显示列**算，不按 `char` 算：`{:<6}` 数的是字符数，「启窗」两个字的
/// 显示宽是 4 列，于是表头和数据行的「结论」列会差一格；长证据行则交给 Windows 控制台
/// 自己折，折出来的续行顶格，看起来像另一条证据。这里改成按显示列补空格 + 主动折行。
///
/// 折行宽取 100 列：`cmd.exe` 默认 80 列会自己折，但 100 是 PowerShell / Windows Terminal /
/// Linux 终端共同装得下的宽度，且留出「一条证据折成两三行」的余量。
pub const TABLE_COLS: usize = 100;
/// 项名列宽（`A 启窗` 这类 6 列 + 两列余量）。
pub const NAME_COLS: usize = 8;
/// 结论列宽（`UNVERIFIED` 是 10 列）。
const VERDICT_COLS: usize = 12;
/// 证据行前缀 `        · `，10 列。
const EVIDENCE_INDENT: usize = 10;

pub fn print_table(reports: &[Report]) {
    say!(
        "{}{}说明",
        pad_cols("项", NAME_COLS),
        pad_cols("结论", VERDICT_COLS)
    );
    for r in reports {
        let mut parts = wrap_cols(
            &detail(&r.verdict),
            TABLE_COLS.saturating_sub(NAME_COLS + VERDICT_COLS),
        );
        let first = parts.remove(0);
        say!(
            "{}{}{first}",
            pad_cols(&r.name, NAME_COLS),
            pad_cols(r.verdict.label(), VERDICT_COLS),
        );
        let hang = " ".repeat(NAME_COLS + VERDICT_COLS);
        for line in parts {
            say!("{hang}{line}");
        }
        for line in &r.evidence {
            let mut parts = wrap_cols(line, TABLE_COLS.saturating_sub(EVIDENCE_INDENT));
            let first = parts.remove(0);
            say!("{}· {first}", " ".repeat(EVIDENCE_INDENT - 2));
            let hang = " ".repeat(EVIDENCE_INDENT);
            for line in parts {
                say!("{hang}{line}");
            }
        }
    }
}

/// 一个字符占几列：全角/宽字符 2，零宽与组合符 0，其余 1。
///
/// 覆盖中日韩、全角标点与常见 emoji；表里没列到的字符按 1 算 —— 这一份是给人读表格用的，
/// 不追求 Unicode 手册的完整宽度表，遇到表外字符只影响那一行的对齐。
fn char_cols(c: char) -> usize {
    let u = c as u32;
    match u {
        // 组合符、零宽间隔、变体选择符：不占列
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F | 0xFEFF => 0,
        // 韩文、CJK 部首/笔划/假名/谚文/兼容汉字/全角形式
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// 一句字的显示宽（列数）。
pub fn text_cols(s: &str) -> usize {
    s.chars().map(char_cols).sum()
}

/// 补到恰好 `cols` 列；本来就够宽就原样返回，不截断（截断会吃掉「为什么未核实」的理由）。
pub fn pad_cols(s: &str, cols: usize) -> String {
    let w = text_cols(s);
    if w >= cols {
        return s.to_string();
    }
    let mut out = String::from(s);
    out.push_str(&" ".repeat(cols - w));
    out
}

/// 算「单词字符」：ASCII 字母数字与路径 / 变量名里常见的符号。
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | ':' | '`')
}

/// 算「空白」：ASCII 空格、全角空格（U+3000）与 U+2000–U+200A 那几号空格。
///
/// 只认 `' '` 会让全角空格顶到行首（`…九十　后面` 折出来第二行以「　」开头，看着像缩进），
/// 或者留在行尾白占两列。折行的断点判断一律走这里。
fn is_space(c: char) -> bool {
    c == ' ' || matches!(c as u32, 0x2000..=0x200A | 0x3000)
}

/// 去掉行尾的空白（ASCII 空格与全角空格都去）。
fn trim_end_spaces(s: &mut String) {
    while s.chars().next_back().is_some_and(is_space) {
        s.pop();
    }
}

/// 去掉行首的空白。断点带下来的那一截可能以空格开头，不 Trim 就顶出一格缩进。
fn trim_start_spaces(s: &mut String) {
    let n = s.chars().take_while(|c| is_space(*c)).count();
    for _ in 0..n {
        s.remove(0);
    }
}

/// 收一行：行尾空白先摘掉再推出去。
///
/// 只在断点处 Trim 会漏：溢出的那个字符本身就是空白时，那一行是整行推出去的，
/// 行尾就留下一个空格（折出来的行看着多一列）。每个 push 点都走这里。
fn push_line(out: &mut Vec<String>, cur: &mut String) {
    trim_end_spaces(cur);
    out.push(std::mem::take(cur));
}

/// 行尾那一段 ASCII 单词从第几个字节起。整行都是一个词时返回 `None`
/// （再也没有断点，只能按字断，否则行会空转）。
fn ascii_run_start(cur: &str) -> Option<usize> {
    let mut start = cur.len();
    for (idx, c) in cur.char_indices().rev() {
        if is_word(c) {
            start = idx;
        } else {
            break;
        }
    }
    if start == 0 {
        None
    } else {
        Some(start)
    }
}

/// 不能站行首的收尾标点（中文长句按字断时避开，不然一行会以「，」「。」开头）。
fn no_line_start(c: char) -> bool {
    matches!(
        c,
        '。' | '，'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '〕'
            | '］'
            | '｝'
            | '〉'
            | '》'
            | '」'
            | '』'
            | '】'
            | '”'
            | '’'
            | '…'
            | '·'
            | '％'
            | '‰'
            | '℃'
    )
}

/// 不能留在行尾的开引号类（同上，避头尾）。
fn no_line_end(c: char) -> bool {
    matches!(
        c,
        '（' | '〔' | '［' | '｛' | '〈' | '《' | '「' | '『' | '【' | '‘' | '“' | '￥'
    )
}

/// 往回退一个字符的字节边界；已经到 0 就停在 0。
fn back_one(cur: &str, cut: usize) -> usize {
    cur[..cut].char_indices().next_back().map_or(0, |(i, _)| i)
}

/// 按字断的切点：默认就在 `cur` 末尾（撞线这个字整个挪到下一行），
/// 再按避头尾把行首收尾标点、行尾开引号各带一个字下去。
/// 带下去会让下行头一行超宽（`cols` 太窄）时，退回纯按字断。
fn char_cut(cur: &str, c: char, cols: usize) -> usize {
    let mut cut = cur.len();
    if no_line_start(c) {
        cut = back_one(cur, cut);
    }
    if let Some(p) = cur[..cut].chars().next_back() {
        if no_line_end(p) {
            cut = back_one(cur, cut);
        }
    }
    if cut == 0 || text_cols(&cur[cut..]) + char_cols(c) > cols {
        return cur.len();
    }
    cut
}

/// 括号、尖括号、反引号这半边：撞在这两处按字断会把 `<采样文件>` 劈成 `<采样` + `文件>`。
fn is_bracket_open(c: char) -> bool {
    matches!(c, '<' | '(' | '[' | '{' | '`')
}

/// 同上，另半边。
fn is_bracket_close(c: char) -> bool {
    matches!(c, '>' | ')' | ']' | '}' | '`')
}

/// 按显示宽折行，**保证至少返回一行**（空串返回一个空行）。
///
/// 撞线处两侧只要有一侧是宽字符（中日文），就按字断，把这一行填到列宽上限；
/// 撞线落在 ASCII 里时仍优先取行内最后一个空格、没有空格才在词首断 ——
/// ASCII 单词（`ISLED_TRANSPORT_LOG` 这类标识符）不许被切两半。
/// 折完拼回去等于原串（行首空格被吃掉，这是折行的本意）。
pub fn wrap_cols(s: &str, cols: usize) -> Vec<String> {
    if s.is_empty() {
        return vec![String::new()];
    }
    let cols = cols.max(1);
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut w = 0usize;
    for c in s.chars() {
        // 换行后的行首不吃空格：折行本身就在空格处断，再留一个就是缩进错位
        if is_space(c) && cur.is_empty() {
            continue;
        }
        let cw = char_cols(c);
        if w + cw > cols && !cur.is_empty() {
            // 撞线的正好是空格（含全角空格）：本行已经写到列宽，就在这儿收行，不必退回去找上一个空格
            if is_space(c) {
                push_line(&mut out, &mut cur);
                w = 0;
                continue;
            }
            // 中日文没有空格可断：撞线处两侧只要有一侧是宽字符，就按字断把行填满。
            // 老做法一律退回「行内最后一个空格」，中文长句动不动折出半空行（实测 49 列就断）。
            let prev = cur.chars().next_back();
            let cjk_here = char_cols(c) == 2 || prev.is_some_and(|p| char_cols(p) == 2);
            // 撞在 `<` 之后、`>` 之前这种半记号上：按字断会把占位符劈开，退回空格断
            let at_bracket = prev.is_some_and(is_bracket_open) || is_bracket_close(c);
            if cjk_here && !is_word(c) && !at_bracket {
                let cut = char_cut(&cur, c, cols);
                let tail: String = cur[cut..].to_string();
                cur.truncate(cut);
                push_line(&mut out, &mut cur);
                cur = tail;
                trim_start_spaces(&mut cur);
            } else {
                // 断点：优先行内最后一个空格；没有空格时别把 ASCII 标识符切成两半
                // （`ISLED_TRANSPORT_LOG` 断成 `ISL` + `ED_…` 比多留一截空格难读得多）
                // 两种断点差一个字符：在空格断，空格本身扔掉；在词首断，词首那个字符要留着
                let mut keep_from = None;
                let cut = match cur.rfind(' ') {
                    Some(pos) if pos > 0 => Some(pos),
                    _ if is_word(c) => ascii_run_start(&cur).inspect(|p| keep_from = Some(*p)),
                    _ => None,
                };
                match cut {
                    Some(pos) => {
                        let keep = keep_from.unwrap_or(pos + 1);
                        let tail: String = cur[keep..].to_string();
                        cur.truncate(pos);
                        push_line(&mut out, &mut cur);
                        cur = tail;
                        trim_start_spaces(&mut cur);
                    }
                    None => push_line(&mut out, &mut cur),
                }
            }
            w = text_cols(&cur);
            // 空格留在行尾没有意义，折到行首也不行
            if is_space(c) {
                if w >= cols {
                    push_line(&mut out, &mut cur);
                    w = 0;
                }
                continue;
            }
        }
        cur.push(c);
        w += cw;
        // 这里不再「加到正好满宽就立刻换行」：那一刻还没看到下一个字符，
        // 提前换行会把 `ISLED_TRANSPORT_LOG` 这类标识符从中间截断。
        // 满宽留给下一轮的 `w + cw > cols` 判，那里才知道该在空格断还是整枚词挪走。
    }
    trim_end_spaces(&mut cur);
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// 把这一轮的结论写进 `<dir>/verify-rig.log`。写不进去只报一声，不改退出码 ——
/// 证据文件是给人复核用的，不能因为它写失败就把「判据满足」改成别的。
pub fn write_log(dir: &Path, reports: &[Report]) {
    let path = dir.join("verify-rig.log");
    let mut out = String::new();
    out.push_str(&format!("# verify-rig 运行于 {}\n", now_stamp()));
    for r in reports {
        out.push_str(&format!("{} {} ", r.name, r.verdict.label()));
        match &r.verdict {
            Verdict::Pass => out.push_str("ok"),
            Verdict::Fail { expected, actual } => {
                out.push_str(&format!("expected={expected} actual={actual}"))
            }
            Verdict::Unverified { why } => out.push_str(&format!("why={why}")),
        }
        out.push('\n');
        for line in &r.evidence {
            out.push_str(&format!("    {line}\n"));
        }
    }
    if let Ok(mut f) = std::fs::File::create(&path) {
        let _ = f.write_all(out.as_bytes());
        say!("\n证据写到 {}", path.display());
    } else {
        eprintln!("\n证据日志写不进去：{}", path.display());
    }
}

fn now_stamp() -> String {
    // 不引 time crate：这条只给日志抬头用，秒级 epoch 够。
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => format!("epoch+{}s", d.as_secs()),
        Err(_) => "epoch 未知".to_string(),
    }
}

/// 0 全 PASS / 3 有未核实 / 4 有 FAIL。失效优先：一条 FAIL 就盖过其余未核实。
pub fn summary_code(reports: &[Report]) -> i32 {
    if reports
        .iter()
        .any(|r| matches!(r.verdict, Verdict::Fail { .. }))
    {
        return 4;
    }
    if reports
        .iter()
        .any(|r| matches!(r.verdict, Verdict::Unverified { .. }))
    {
        return 3;
    }
    0
}

/// 读文件失败时说清是哪一种失败。
///
/// `No such file or directory (os error 2)` 这种原文对拿命令的人没用：他要知道的是
/// 「路径写错了」还是「产品从没往这里写过」，这两件跟「没有权限」又是三件事。
///
/// `pub` 是因为 `drill` 也要这一句话：见证文件读不了时，报表里的那句原因必须与 `check h`
/// 读日志时说的话一字不差，否则同一份文件在两个子命令里两种说法。
pub fn read_note(what: &str, path: &Path, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "{what} {} 不存在（路径写错，或这一路从没写过文件）",
            path.display()
        ),
        std::io::ErrorKind::PermissionDenied => {
            format!("{what} {} 没有读权限", path.display())
        }
        _ => format!("{what} {} 读不了：{e}", path.display()),
    }
}

/// 「屏上那一侧」的日志读到了没有 —— 三种来路分开记。
///
/// ① ② ④ 三条判定都要读产品自己落的盘（媒体读数 / 顶栏读数行）。以前它们只取正文
/// （[`read_log`]），把「没给路径」与「给了读不到」都压成空串：判定层拿不到行，于是说成
/// 「岛没交代过屏上两行」「顶栏是不是没设 `ISLED_READOUT_LOG`」—— 把**没测到**说成**没做**。
/// 现在读的一侧把来路一起交给判定侧，判定侧先问 [`ScreenLog::why`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenLog {
    /// 没给路径：开关没传，环境变量也没设。
    Missing { env: String },
    /// 给了路径，读不到。`note` 就是 [`read_note`] 那一句（不存在 / 没权限 / 别的错）。
    Unreadable { note: String },
    /// 读到了：正文照交。
    Read(String),
}

impl ScreenLog {
    /// 正文；没读到时是空串（判定侧不该拿它去判）。
    pub fn text(&self) -> &str {
        match self {
            Self::Read(t) => t,
            _ => "",
        }
    }

    /// 读到了没有。
    pub fn ok(&self) -> bool {
        matches!(self, Self::Read(_))
    }

    /// 读不到时那句「这一项为什么判不了」；读到了返回 `None`，调用方照常往下走。
    ///
    /// `head` 是被卡住的那项，`not_equal` 是要当场否掉的误读。两个都由调用方给：
    /// ① 否掉「岛上没画」、② 否掉「按下去没反应」、④ 否掉「顶栏三枚没画」——
    /// 同一句模板，三处各说各自的。
    pub fn why(&self, head: &str, not_equal: &str) -> Option<String> {
        match self {
            Self::Read(_) => None,
            Self::Missing { env } => Some(format!(
                "{head}：这一路一份日志都没拿到（`{env}` 未设、也没传路径）—— \
                 这不等于{not_equal}，先把这一路打开再跑"
            )),
            Self::Unreadable { note } => Some(format!(
                "{head}：{note} —— 这不等于{not_equal}，先把路径对一遍"
            )),
        }
    }
}

/// 读一份「屏上那一侧」的日志，并把来路一起交给调用方。
pub fn read_screen(
    path: Option<&Path>,
    what: &str,
    env: &str,
    evidence: &mut Vec<String>,
) -> ScreenLog {
    match path {
        None => {
            evidence.push(format!("{what}没给（`{env}` 未设、也没传路径）"));
            ScreenLog::Missing {
                env: env.to_string(),
            }
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => {
                evidence.push(format!("{what} {}", p.display()));
                ScreenLog::Read(text)
            }
            Err(e) => {
                let note = read_note(what, p, &e);
                evidence.push(note.clone());
                ScreenLog::Unreadable { note }
            }
        },
    }
}

/// 读系统侧快照文件；拿不到时把原因说成一句能照着做的话。
///
/// 以前两种「拿不到」都落到同一句「没有系统侧读数 —— 传 `--media-system <路径>`」，
/// 于是「路径写错了」被说成「你没传这个参数」：人照着提示再传一遍，还是同一句话。
/// 现在「没给」与「给了读不到」分开说，后者点名路径与写这份文件的命令。
fn snapshot_text(
    what: &str,
    path: Option<&Path>,
    flag: &str,
    dump: &str,
    evidence: &mut Vec<String>,
) -> Result<String, String> {
    let hint = format!("`{flag} <路径>`；真机上 `isled.exe {dump} <路径>` 写的就这一行");
    let Some(p) = path else {
        evidence.push(format!("{what}没给（{hint}）"));
        return Err(format!(
            "没有系统侧读数 —— {what}没给，传 {hint}，或整项留在真机上跑"
        ));
    };
    match std::fs::read_to_string(p) {
        Ok(t) => {
            evidence.push(format!("{what} {}", p.display()));
            Ok(t)
        }
        Err(e) => {
            evidence.push(read_note(what, p, &e));
            Err(format!(
                "{what} {} 读不到：这与「没传 {flag}」不是一件事 —— 先把路径对一遍，\
                 再看 `isled.exe {dump} <路径>` 有没有真写出来",
                p.display()
            ))
        }
    }
}

/// 快照文件读到了、却取不出一条完整行：分清「空文件」与「半截行」，别混成「没传参数」。
fn snapshot_line_why(what: &str, text: &str, dump: &str, evidence: &mut Vec<String>) -> String {
    if text.is_empty() {
        return format!("{what}是空的 —— `isled.exe {dump} <路径>` 还没往里写过，整项留在真机上跑");
    }
    evidence.push(format!(
        "{what}里没有一条完整行（被别的进程写过 / 只写了一半）"
    ));
    format!(
        "{what}在，但一条完整行都没有 —— 重跑 `isled.exe {dump} <路径>` 写一次，或整项留在真机上跑"
    )
}

/// A–D ②：岛上三枚按钮按下去，播放器动没动。
///
/// 这一项**不抓帧、不投消息**：两份证据都是产品自己落的盘（`ISLED_TRANSPORT_LOG` 记请求、
/// `ISLED_MEDIA_LOG` 记屏上读数），判定在 [`crate::transport::reaction_verdict`] 里是纯函数，
/// 这里只负责把两个文件读进来、把摘要打出来。
pub fn check_transport(transport_path: Option<&Path>, media_path: Option<&Path>) -> Report {
    let mut evidence = Vec::new();
    let transport = read_screen(
        transport_path,
        "传输指令文件",
        transport_log::LOG_ENV,
        &mut evidence,
    );
    let media = read_screen(
        media_path,
        "媒体读数文件",
        media_log::LOG_ENV,
        &mut evidence,
    );

    // 传输指令文件读不到时，判定的前提就不成立：这时再说「没有一条完整行（没点过 / 被别的
    // 进程写过）」是冤枉人 —— 真正的原因是路径不对，或产品这一路从没写过。分开说。
    if !transport.ok() {
        return Report {
            name: "T 传输".to_string(),
            verdict: Verdict::Unverified {
                why: "传输指令文件读不到（不存在或没权限）：这不等于「没点过」，先把路径、\
                      `ISLED_TRANSPORT_LOG` 指向的文件对一遍"
                    .to_string(),
            },
            evidence,
        };
    }
    let transport = transport.text();

    let accepted = crate::transport::last_accepted(transport);
    match accepted {
        Some((ms, line)) => evidence.push(format!(
            "取最后一次 accepted 的指令（t={ms}）：cmd={} result={} hr={:?}",
            line.cmd.word(),
            line.outcome.word(),
            line.hr
        )),
        None => evidence.push("传输指令文件里没有一行 accepted".to_string()),
    }
    if let Some((ms, line)) = media_log::last(media.text()) {
        evidence.push(format!(
            "媒体读数最后一行（t={ms}）：state={} line1={} ratio={:?}",
            line.state.word(),
            line.line1,
            line.ratio_pct
        ));
    }

    // 媒体读数读不到：② 的观察窗就没了一半。这一手确实被接受过时先把「没测到 ≠ 没反应」
    // 说清；一手都没被接受时「没点过」才是主句，那句话交给 reaction_verdict 去说。
    if accepted.is_some() {
        if let Some(why) = media.why("② 还判不了", "「按下去没反应」") {
            return Report {
                name: "T 传输".to_string(),
                verdict: Verdict::unverified(why),
                evidence,
            };
        }
    }
    let media = media.text();

    let verdict = crate::transport::reaction_verdict(transport, media);
    evidence.push(format!("② 对账：{} {}", verdict.label(), detail(&verdict)));

    // ② 问的是「三枚传输按钮是否真控制住」。只看最后被接受的那一手，只按播放暂停就能判绿，
    // 上一首 / 下一首一次没测也跟着绿 —— 逐手各记一本账，缺哪手点名。
    let cov = crate::transport::coverage_of(transport, media);
    evidence.push(cov.line());
    let cover = crate::transport::coverage_verdict(&cov);
    evidence.push(format!("② 覆盖判定：{} {}", cover.label(), detail(&cover)));
    // 单拍红就是红；单拍绿而三手没跑全（或某一手被发现没反应）→ 以覆盖面那条为准。
    let verdict = if verdict.is_pass() { cover } else { verdict };
    Report {
        name: "T 传输".to_string(),
        verdict,
        evidence,
    }
}

/// A–D ①：岛屏上两行 / 状态词 / 进度比对系统侧同一时刻的读数。
///
/// 系统侧这一半由调用方给：现场读到的 GSMTC 走 [`check_media_against`]；离线跑则先从
/// `--media-system` 那份快照文件里读出一行（`isle_core::system_media`），再走同一条判定。
/// 两条路共用一份实现 —— 判定只写一遍，才不会出现「离线下绿、真机上红」这种两套口径。
pub fn check_media(media_path: Option<&Path>, system_path: Option<&Path>) -> Report {
    let mut evidence = Vec::new();
    let text = match snapshot_text(
        "系统侧快照文件",
        system_path,
        "--media-system",
        "--dump-media",
        &mut evidence,
    ) {
        Ok(t) => t,
        Err(why) => {
            return Report {
                name: "M 媒体".to_string(),
                verdict: Verdict::unverified(why),
                evidence,
            };
        }
    };
    let snap = match system_media::last(&text) {
        Some(s) => {
            evidence.push(format!(
                "快照（t={}）：state={} title={} artist={:?} album={:?} pos={:.2}s dur={:.2}s",
                s.taken_ms,
                s.playback.word(),
                s.track.title,
                s.track.artist,
                s.track.album,
                s.position_s,
                s.duration_s
            ));
            s
        }
        None => {
            let why = snapshot_line_why("系统侧快照文件", &text, "--dump-media", &mut evidence);
            return Report {
                name: "M 媒体".to_string(),
                verdict: Verdict::unverified(why),
                evidence,
            };
        }
    };
    check_media_against(media_path, &snap, evidence)
}

/// 系统侧读数已知时的那半段：读媒体日志，判行龄与四项，拼成一条报表。
#[allow(clippy::needless_pass_by_value)]
pub fn check_media_against(
    media_path: Option<&Path>,
    snap: &system_media::Snapshot,
    mut evidence: Vec<String>,
) -> Report {
    let media = read_screen(
        media_path,
        "媒体读数文件",
        media_log::LOG_ENV,
        &mut evidence,
    );
    if let Some((ms, line)) = media_log::last(media.text()) {
        evidence.push(format!(
            "媒体读数最后一行（t={ms}）：state={} ratio={:?} line1={} line2={:?}",
            line.state.word(),
            line.ratio_pct,
            line.line1,
            line.line2
        ));
    }
    // 媒体读数读不到时「一条完整行都没有」是冤枉人：那份文件可能压根没打开。先说读不到，
    // 别让 ① 的对账与覆盖面替一份打不开的文件判产品没画。
    if let Some(why) = media.why("① 还判不了", "「岛上没画媒体两行」") {
        return Report {
            name: "M 媒体".to_string(),
            verdict: Verdict::unverified(why),
            evidence,
        };
    }
    let media = media.text();
    let system = crate::media::system_of_snapshot(snap);
    let verdict = crate::media::media_log_verdict(media, snap.taken_ms, &system);
    evidence.push(format!("① 对账：{} {}", verdict.label(), detail(&verdict)));
    // 单拍对上不等于判据过：① 要的是「暂停 / 切歌 / 直播流」三种情形都真出现过。
    // 只放一首歌循环，最后一拍当然对得上 —— 那样整条绿等于把没测的三样一起判过了。
    let cov = crate::media::coverage_of(media);
    evidence.push(format!(
        "① 覆盖：共 {} 行（带曲目 {} / 曲目 {} 首 / 暂停 {} / 没画条 {}）",
        cov.total,
        cov.real,
        cov.tracks.len(),
        cov.paused,
        cov.without_bar
    ));
    let cover = crate::media::coverage_verdict(&cov);
    evidence.push(format!("① 覆盖判定：{} {}", cover.label(), detail(&cover)));
    // 单拍红就是红（那一刻屏上真的错了）；单拍绿而覆盖面没跑全 → 整条留「未核实」。
    let verdict = if verdict.is_pass() { cover } else { verdict };
    Report {
        name: "M 媒体".to_string(),
        verdict,
        evidence,
    }
}

/// A–D ④：顶栏三枚读数 + 本机内存，对系统侧同一时刻的读数。
///
/// 系统侧这一半由调用方给：真机现场读走 [`check_readout_against`]（`run.rs` 先拍一份
/// [`system_readout::Snapshot`]）；离线跑则先从 `--readout-system` 那份快照文件里读一行
/// （`isled.exe --dump-readout <路径>` 写的），再走同一条判定 —— 与 ① 的 `--media-system`
/// 一个套路，判定只有一份实现。
pub fn check_readout(
    readout_path: Option<&Path>,
    system_path: Option<&Path>,
    mem_external: Option<f64>,
) -> Report {
    let mut evidence = Vec::new();
    let text = match snapshot_text(
        "系统侧快照文件",
        system_path,
        "--readout-system",
        "--dump-readout",
        &mut evidence,
    ) {
        Ok(t) => t,
        Err(why) => {
            return Report {
                name: "D 读数".to_string(),
                verdict: Verdict::unverified(why),
                evidence,
            };
        }
    };
    let snap = match system_readout::last(&text) {
        Some(s) => {
            evidence.push(format!(
                "快照（t={}）：power={} volume={} wifi={} mem={}",
                s.taken_ms,
                s.power.word(),
                match s.volume {
                    Some(v) => v.to_string(),
                    None => system_readout::UNKNOWN.to_string(),
                },
                s.wifi.word(),
                match s.mem_percent {
                    Some(v) => format!("{v:.1}"),
                    None => system_readout::UNKNOWN.to_string(),
                }
            ));
            s
        }
        None => {
            let why = snapshot_line_why("系统侧快照文件", &text, "--dump-readout", &mut evidence);
            return Report {
                name: "D 读数".to_string(),
                verdict: Verdict::unverified(why),
                evidence,
            };
        }
    };
    check_readout_against(readout_path, &snap, mem_external, evidence)
}

/// 系统侧读数已知时的那半段：读顶栏读数行，判行龄与三枚，再把内存那条也判上。
pub fn check_readout_against(
    readout_path: Option<&Path>,
    snap: &system_readout::Snapshot,
    mem_external: Option<f64>,
    mut evidence: Vec<String>,
) -> Report {
    let screen_log = read_screen(readout_path, "读数文件", readout::LOG_ENV, &mut evidence);
    let line = readout::last(screen_log.text());
    if let Some((ms, r)) = &line {
        evidence.push(format!(
            "屏上读数（t={ms}）：power={} volume={} wifi={}",
            r.power, r.volume, r.wifi
        ));
    }
    let screen = line
        .as_ref()
        .map(|(ms, r)| crate::judge::ScreenSide::of(*ms, r));
    let system = crate::judge::SystemSide {
        power: crate::judge::battery_of(snap.power),
        volume: snap.volume,
        wifi: crate::judge::wifi_link_of(snap.wifi),
    };
    evidence.push(format!(
        "系统侧（快照 t={}）：电量 {:?} / 音量 {:?} / 无线 {:?}",
        snap.taken_ms, system.power, system.volume, system.wifi
    ));
    // 行龄按「快照时刻」算，不按此刻：离线判读时那一行与快照是同一段时间里的两份记录，
    // 拿运行判定的机器时钟去减，只会把一份好证据判成过期。
    //
    // 读数行读不到时，别让「顶栏三读数」这条去说「没读到读数行 / 是不是没设 ENV」——
    // 那是把「文件打不开」说成「产品没写」。内存那条独立成项，照样判。
    let readout_verdict = match screen_log.why("④ 还判不了", "「顶栏三枚没画」") {
        Some(why) => Verdict::unverified(why),
        None => crate::judge::readout_verdict(screen.as_ref(), &system, snap.taken_ms),
    };
    evidence.push(format!(
        "顶栏三读数：{} {}",
        readout_verdict.label(),
        detail(&readout_verdict)
    ));

    evidence.push(match (snap.mem_percent, mem_external) {
        (Some(ours), Some(ext)) => format!("内存：本机读数 {ours:.1}% / 外部 {ext:.1}%"),
        (Some(ours), None) => {
            format!("内存：本机读数 {ours:.1}%，外部值没给（`--mem-external <百分点>`）")
        }
        (None, _) => "内存：快照里这一路是 `?`（没读到）".to_string(),
    });
    let mem = crate::judge::mem_verdict(snap.mem_percent, mem_external);
    evidence.push(format!("内存：{} {}", mem.label(), detail(&mem)));

    let verdict = crate::judge::all_of(&[("内存", mem), ("顶栏三读数", readout_verdict)]);
    Report {
        name: "D 读数".to_string(),
        verdict,
        evidence,
    }
}

/// A–D ③：岛展开 / 收回 / 快速划过 / 短暂划出四条时序判据。
///
/// 和 `T 传输` 一样**不碰桌面**：输入是一份采样文本（`seg=` 分段 + `t=… w=…` 拍 +
/// `t=… e=enter|leave` 见证），判定在 [`crate::timing`] 里是纯函数。缺文件、缺段、缺见证
/// 一律未核实 —— 「宽度没变」既可能是「没展开」（对），也可能是「指针没进去」（假绿）。
pub fn check_timing(timing_path: Option<&Path>) -> Report {
    check_timing_with(timing_path, None)
}

/// 带尺子覆盖值的版本：`dpi` 是 `check h --dpi` 给的数，优先于采样文件头。
pub fn check_timing_with(timing_path: Option<&Path>, dpi: Option<u32>) -> Report {
    let mut evidence = Vec::new();
    let (text, ok) = match timing_path {
        None => {
            evidence.push("时序采样文件没给（`--timing <路径>`）".to_string());
            (String::new(), false)
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => {
                evidence.push(format!("时序采样文件 {}", p.display()));
                (t, true)
            }
            Err(e) => {
                evidence.push(read_note("时序采样文件", p, &e));
                (String::new(), false)
            }
        },
    };
    // 采样文件读不到时，四段全是「没有这一段」—— 但根子不在段上：没有采样就没有段。
    // 这句要说在前面，否则看表的人会去查产品为什么没展开。
    if !ok {
        return Report {
            name: "H 时序".to_string(),
            verdict: Verdict::Unverified {
                why: "时序采样文件读不到（没给、不存在或没权限）：没有采样就判不了段，\
                      这不等于「没展开 / 没收回」"
                    .to_string(),
            },
            evidence,
        };
    }
    let (verdict, mut more) = crate::timing::timing_verdict_with(&text, dpi);
    evidence.append(&mut more);
    evidence.push(format!("③ 时序：{} {}", verdict.label(), detail(&verdict)));
    Report {
        name: "H 时序".to_string(),
        verdict,
        evidence,
    }
}

/// 只读判读要用的那些文件（`None` = 没给，判定侧判未核实）。
///
/// 原先是六个 `Option<&Path>` 位置参数；A–D ① 与 ④ 各自多出一份「系统侧快照」后到了八个 ——
/// 位置一错就是「拿媒体日志去读 Wi-Fi」，而且 clippy 会先拦下来。收成一个结构体，字段有名。
#[derive(Debug, Default, Clone)]
pub struct LogPaths {
    /// `ISLED_TRANSPORT_LOG`：② 的指令侧
    pub transport: Option<PathBuf>,
    /// `ISLED_MEDIA_LOG`：① 的屏上侧，也是 ② 的观察窗
    pub media: Option<PathBuf>,
    /// `--media-system`：① 的系统侧快照（`isled.exe --dump-media` 写的）
    pub media_system: Option<PathBuf>,
    /// `--timing`：③ 的 25 ms 采样文件
    pub timing: Option<PathBuf>,
    /// `--dpi`：③ 采样那一台的真实 dpi（采样文件没写头时补尺子用，给了就压过文件头）
    pub dpi: Option<u32>,
    /// `--readout` / `ISLED_READOUT_LOG`：④ 的屏上侧
    pub readout: Option<PathBuf>,
    /// `--readout-system`：④ 的系统侧快照（`isled.exe --dump-readout` 写的）
    pub readout_system: Option<PathBuf>,
}

/// 跑一批「只读日志」的项：打表、落证据、给退出码。
///
/// 只在 [`needs_desktop_with`] 判 `false` 的项上可用；碰到要桌面的项返回 `Err`，由调用方决定
/// 是报「这台机器没取证能力」还是干脆没批准。给了 `media_system` / `readout_system` 时
/// `m` / `d` 也算只读。
pub fn run_log_checks(
    which: &[String],
    paths: &LogPaths,
    mem_external: Option<f64>,
    evidence_dir: &Path,
) -> Result<i32, String> {
    let mut reports: Vec<Report> = Vec::new();
    for w in which {
        let offline = needs_desktop_with(
            w,
            paths.media_system.is_some(),
            paths.readout_system.is_some(),
        );
        match offline {
            Some(false) => match w.as_str() {
                "t" => reports.push(check_transport(
                    paths.transport.as_deref(),
                    paths.media.as_deref(),
                )),
                "h" => reports.push(check_timing_with(paths.timing.as_deref(), paths.dpi)),
                "m" => reports.push(check_media(
                    paths.media.as_deref(),
                    paths.media_system.as_deref(),
                )),
                "d" => reports.push(check_readout(
                    paths.readout.as_deref(),
                    paths.readout_system.as_deref(),
                    mem_external,
                )),
                other => return Err(format!("`{other}` 标了只读却没有对应实现")),
            },
            Some(true) => return Err(format!("`{w}` 要桌面取证，不能在只读日志的通道里跑")),
            None => {
                return Err(format!(
                    "不认识的项 `{w}`（只认 a / b / c / d / m / t / h / all）"
                ))
            }
        }
    }
    if reports.is_empty() {
        return Err("没给要跑的项（只认 a / b / c / d / m / t / h / all）".to_string());
    }
    print_table(&reports);
    if let Err(e) = std::fs::create_dir_all(evidence_dir) {
        eprintln!("建证据目录失败 {}: {e}", evidence_dir.display());
        return Ok(summary_code(&reports));
    }
    write_log(evidence_dir, &reports);
    Ok(summary_code(&reports))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::media::Playback;
    use isle_core::transport_log::{Cmd, Line as CmdLine, Outcome};
    use std::path::PathBuf;

    /// 独立的临时目录：同名测试并行时不会互踩。
    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("verify-rig-report-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn media_line(at: u64, state: Playback, title: &str, pct: Option<u8>) -> String {
        media_log::line(
            at,
            &media_log::Line::new(title.to_string(), None, state, pct),
        )
    }

    fn cmd_line(at: u64, cmd: Cmd, outcome: Outcome) -> String {
        transport_log::line(at, &CmdLine::new(cmd, outcome, None))
    }

    #[test]
    fn t与h不用桌面其余都要() {
        assert_eq!(needs_desktop("t"), Some(false));
        assert_eq!(needs_desktop("h"), Some(false));
        for item in ["a", "b", "c", "d", "m", "all"] {
            assert_eq!(needs_desktop(item), Some(true), "{item}");
        }
        assert_eq!(needs_desktop("x"), None);
    }

    /// 路径写错时不许把结论说成「没点过」—— 那是两件事，一个要改路径，一个要动产品。
    #[test]
    fn 传输指令文件不存在时不说成没点过() {
        let dir = temp_dir("t-gone");
        let missing = dir.join("nope.log");
        let r = check_transport(Some(&missing), None);
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读不到"), "{why}");
        assert!(
            !why.contains("被别的进程写过"),
            "路径问题不能说成没点过：{why}"
        );
        assert!(
            r.evidence.iter().any(|l| l.contains("不存在")),
            "证据里要点明文件不存在：{:?}",
            r.evidence
        );
    }

    /// 文件在、但一行都没有 —— 这时「没点过」才是真话，改口径不能把这条也一起改掉。
    #[test]
    fn 文件在但一行都没有仍照实说没点过() {
        let dir = temp_dir("t-empty");
        let p = dir.join("transport.log");
        std::fs::write(&p, "").expect("写空文件");
        let r = check_transport(Some(&p), None);
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(
            why.contains("没点过") || why.contains("没有一条完整行"),
            "{why}"
        );
    }

    /// 采样文件都没有时，别把结论说成「没展开」—— 那是两回事，一个要补采样，一个要查产品。
    #[test]
    fn 采样文件读不到时不说成没展开() {
        let dir = temp_dir("h-gone");
        let missing = dir.join("nope.tsv");
        let r = check_timing(Some(&missing));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读不到"), "{why}");
        assert!(
            !why.contains("没有 expand 段"),
            "别把缺文件说成没展开：{why}"
        );
        assert!(
            why.contains("没展开"),
            "但要防止被读成「就是没展开」：{why}"
        );

        let none = check_timing(None);
        let why = match &none.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读不到"), "没给也要走同一句：{why}");
    }

    /// `m` 的快照路径写错时，别说成「你没传 `--media-system`」—— 人照着再传一遍还是同一句话。
    #[test]
    fn 媒体快照路径写错时不说成没传参数() {
        let dir = temp_dir("m-gone");
        let missing = dir.join("nope.tsv");
        let r = check_media(None, Some(&missing));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读不到"), "{why}");
        assert!(!why.contains("没给"), "参数已经给了，别再说没给：{why}");
        assert!(
            r.evidence.iter().any(|l| l.contains("不存在")),
            "证据里要点明文件不存在：{:?}",
            r.evidence
        );
    }

    /// `d` 同款：① 与 ④ 是两条函数，改口径别只改一条。
    #[test]
    fn 读数快照路径写错时不说成没传参数() {
        let dir = temp_dir("d-gone");
        let missing = dir.join("nope.tsv");
        let r = check_readout(None, Some(&missing), None);
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读不到"), "{why}");
        assert!(!why.contains("没给"), "参数已经给了，别再说没给：{why}");
        assert!(why.contains("--readout-system"), "要点名是哪个开关：{why}");
    }

    /// 文件在、写的是半截行：既不是「没传参数」，也不是「从没写过」。
    #[test]
    fn 快照半截行不说成没传参数() {
        let dir = temp_dir("m-half");
        let p = dir.join("half.tsv");
        std::fs::write(&p, "t=1\tstate=playing").expect("写半截行");
        let r = check_media(None, Some(&p));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("一条完整行都没有"), "{why}");
        assert!(!why.contains("没给"), "{why}");
        assert!(
            r.evidence.iter().any(|l| l.contains("被别的进程写过")),
            "{:?}",
            r.evidence
        );
    }

    /// 空文件与半截行也分开：空文件是「还没写过」，不是「写坏了」。
    #[test]
    fn 快照空文件说成还没写过() {
        let dir = temp_dir("d-empty");
        let p = dir.join("empty.tsv");
        std::fs::write(&p, "").expect("写空文件");
        let r = check_readout(None, Some(&p), None);
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("是空的"), "{why}");
        assert!(!why.contains("一条完整行都没有"), "{why}");
        assert!(!why.contains("没给"), "{why}");
    }

    /// 屏上那一侧的日志：没给路径 / 给了读不到 / 读到了，三种来路各说各的。
    #[test]
    fn 屏上一侧日志三种来路分开说() {
        let dir = temp_dir("side-three");
        let mut ev: Vec<String> = Vec::new();

        let none = read_screen(None, "媒体读数文件", "ISLED_MEDIA_LOG", &mut ev);
        assert!(!none.ok());
        let why = none
            .why("① 还判不了", "「岛上没画媒体两行」")
            .expect("没给也要说");
        assert!(why.contains("ISLED_MEDIA_LOG"), "要点名是哪一路：{why}");
        assert!(!why.contains("不存在"), "没给不是路径错：{why}");

        let gone = read_screen(
            Some(&dir.join("nope.log")),
            "媒体读数文件",
            "ISLED_MEDIA_LOG",
            &mut ev,
        );
        assert!(!gone.ok());
        let why = gone
            .why("① 还判不了", "「岛上没画媒体两行」")
            .expect("读不到也要说");
        assert!(why.contains("不存在"), "{why}");
        assert!(!why.contains("未设"), "路径错不是没开这一路：{why}");

        let p = dir.join("ok.log");
        std::fs::write(&p, "t=1\tstate=playing\tratio=—\tline1=晴天\tline2=—\n").expect("写日志");
        let ok = read_screen(Some(&p), "媒体读数文件", "ISLED_MEDIA_LOG", &mut ev);
        assert!(ok.ok());
        assert!(ok.text().contains("晴天"), "{}", ok.text());
        assert_eq!(ok.why("① 还判不了", "「岛上没画」"), None);
        assert_eq!(ev.len(), 3, "{ev:?}");
    }

    /// ①：媒体读数文件读不到时，别把结论说成「岛上没画媒体两行」。
    #[test]
    fn 媒体读数文件读不到时不说成岛上没画() {
        let dir = temp_dir("m-media-gone");
        let snap = dir.join("snap.tsv");
        std::fs::write(
            &snap,
            "t=1700\tstate=playing\tpos=30.00\tdur=120.00\ttitle=晴天\tartist=周杰伦\talbum=—\n",
        )
        .expect("写快照");
        let media = dir.join("nope-media.log");
        let r = check_media(Some(&media), Some(&snap));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("媒体读数文件"), "{why}");
        assert!(why.contains("不存在"), "{why}");
        assert!(!why.contains("没画过"), "路径问题不能说成屏上没画：{why}");
        assert!(!why.contains("被别的进程写过"), "{why}");
        assert!(why.contains("不等于"), "要把误读当场否掉：{why}");
    }

    /// ②：传输日志有被接受的指令，但媒体读数读不到 —— 别判成「按下去没反应」。
    #[test]
    fn 媒体读数文件读不到时不说成按下去没反应() {
        let dir = temp_dir("t-media-gone");
        let tr = dir.join("transport.log");
        std::fs::write(&tr, "t=1000\tcmd=toggle\tresult=accepted\thr=—\n").expect("写传输");
        let media = dir.join("nope-media.log");
        let r = check_transport(Some(&tr), Some(&media));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("媒体读数文件"), "{why}");
        assert!(why.contains("不存在"), "{why}");
        assert!(!why.contains("岛上没画"), "{why}");
        assert!(why.contains("按下去没反应"), "要把误读当场否掉：{why}");
    }

    /// ④：读数文件给了但读不到 —— 别再说成「顶栏是不是没设 ENV / 没写读数行」。
    /// 内存那一条独立成项，读到快照就该照常判。
    #[test]
    fn 读数文件读不到时不说成没设环境变量() {
        let dir = temp_dir("d-readout-gone");
        let sys = dir.join("rd.tsv");
        std::fs::write(&sys, "t=1700\tpower=61\tvolume=42\twifi=up\tmem=61.5\n").expect("写快照");
        let screen = dir.join("nope-readout.log");
        let r = check_readout(Some(&screen), Some(&sys), Some(61.5));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("读数文件"), "{why}");
        assert!(why.contains("不存在"), "{why}");
        assert!(
            !why.contains("没读到读数行"),
            "别把打不开说成屏上没写：{why}"
        );
        assert!(why.contains("不等于"), "{why}");
        assert!(
            r.evidence.iter().any(|l| l.contains("内存：PASS")),
            "内存那一条要照常判：{:?}",
            r.evidence
        );
    }

    /// 文件读到了、只是一行都没有 —— 这时「没画过」才是真话，口径没被一刀切。
    #[test]
    fn 媒体读数文件在但一行都没有仍照实说没画过() {
        let dir = temp_dir("m-media-empty");
        let snap = dir.join("snap.tsv");
        std::fs::write(
            &snap,
            "t=1700\tstate=playing\tpos=30.00\tdur=120.00\ttitle=晴天\tartist=周杰伦\talbum=—\n",
        )
        .expect("写快照");
        let media = dir.join("empty-media.log");
        std::fs::write(&media, "").expect("写空文件");
        let r = check_media(Some(&media), Some(&snap));
        let why = match &r.verdict {
            Verdict::Unverified { why } => why.clone(),
            other => panic!("应当未核实：{}", detail(other)),
        };
        assert!(why.contains("没有一条完整行"), "{why}");
        assert!(!why.contains("不存在"), "文件是在的：{why}");
    }

    /// 三种读不到要分开说：不存在 / 没权限 / 别的错。措辞不考，考的是别混成一句。
    #[test]
    fn 三种读不到分开说() {
        let p = Path::new("/tmp/x.log");
        let gone = read_note(
            "读数文件",
            p,
            &std::io::Error::from(std::io::ErrorKind::NotFound),
        );
        assert!(gone.contains("不存在"), "{gone}");
        assert!(!gone.contains("os error"), "别再甩 os error 原文：{gone}");
        let deny = read_note(
            "读数文件",
            p,
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert!(deny.contains("没有读权限"), "{deny}");
        let other = read_note(
            "读数文件",
            p,
            &std::io::Error::from(std::io::ErrorKind::InvalidData),
        );
        assert!(other.contains("读不了"), "{other}");
        assert!(other.contains("x.log"), "别的错也要点名是哪个文件：{other}");
    }

    /// 只读判读的文件集合：四个位置的老测试按老习惯填，其余字段用缺省。
    fn logs(
        transport: Option<&Path>,
        media: Option<&Path>,
        media_system: Option<&Path>,
        timing: Option<&Path>,
    ) -> LogPaths {
        LogPaths {
            transport: transport.map(Path::to_path_buf),
            media: media.map(Path::to_path_buf),
            media_system: media_system.map(Path::to_path_buf),
            timing: timing.map(Path::to_path_buf),
            ..LogPaths::default()
        }
    }

    #[test]
    fn 给了系统侧快照m与d项就不用桌面() {
        assert_eq!(needs_desktop_with("m", true, false), Some(false));
        assert_eq!(needs_desktop_with("m", false, false), Some(true));
        assert_eq!(needs_desktop_with("d", false, true), Some(false));
        assert_eq!(needs_desktop_with("d", false, false), Some(true));
        // 两份快照互不顶替：给了媒体的不能替 d 脱桌面
        assert_eq!(needs_desktop_with("d", true, false), Some(true));
        assert_eq!(needs_desktop_with("m", false, true), Some(true));
        // 别的项不受影响：a/b/c 三项本来就要桌面，all 里含它们
        for item in ["a", "b", "c", "all"] {
            assert_eq!(needs_desktop_with(item, true, true), Some(true), "{item}");
        }
        assert_eq!(needs_desktop_with("t", true, true), Some(false));
        assert_eq!(needs_desktop_with("h", true, true), Some(false));
        assert_eq!(needs_desktop_with("x", true, true), None);
    }

    fn system_line(at: u64, state: Playback, title: &str, pos: f64, dur: f64) -> String {
        system_media::line(&system_media::Snapshot::new(
            at,
            state,
            isle_core::media::Track {
                title: title.to_string(),
                artist: None,
                album: None,
            },
            pos,
            dur,
        ))
    }

    #[test]
    fn m项读两份日志能出pass() {
        let dir = temp_dir("m-pass");
        let media = dir.join("media.log");
        let system = dir.join("system.log");
        // ① 要三种情形都真出现过：暂停一行、切一首、再一段直播（不画条），最后停在 25%（30/120）
        std::fs::write(
            &media,
            [
                media_line(800, Playback::Paused, "晴天", Some(25)),
                media_line(900, Playback::Playing, "电台直播", None),
                media_line(1_000, Playback::Playing, "晴天", Some(25)),
            ]
            .concat(),
        )
        .unwrap();
        std::fs::write(
            &system,
            system_line(1_200, Playback::Playing, "晴天", 30.0, 120.0),
        )
        .unwrap();

        let which = vec!["m".to_string()];
        let code = run_log_checks(
            &which,
            &logs(None, Some(&media), Some(&system), None),
            None,
            &dir,
        )
        .expect("给了快照就只读文件");
        assert_eq!(code, 0, "两行与进度比都对得上，覆盖面也齐");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("M 媒体 PASS"), "{log}");
        assert!(log.contains("① 覆盖：共 3 行"), "{log}");
    }

    #[test]
    fn m项单拍对上但覆盖没跑全不算pass() {
        // 一首歌循环：最后一拍与系统侧逐项对得上，但暂停 / 切歌 / 直播一次都没测
        let dir = temp_dir("m-cover");
        let media = dir.join("media.log");
        let system = dir.join("system.log");
        std::fs::write(
            &media,
            media_line(1_000, Playback::Playing, "晴天", Some(25)),
        )
        .unwrap();
        std::fs::write(
            &system,
            system_line(1_200, Playback::Playing, "晴天", 30.0, 120.0),
        )
        .unwrap();
        let code = run_log_checks(
            &["m".to_string()],
            &logs(None, Some(&media), Some(&system), None),
            None,
            &dir,
        )
        .expect("给了快照就只读文件");
        assert_eq!(code, 3, "单拍绿但覆盖面缺三项，只能判未核实");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("M 媒体 UNVERIFIED"), "{log}");
        assert!(log.contains("① 对账：PASS"), "{log}");
        assert!(log.contains("① 覆盖判定：UNVERIFIED"), "{log}");
        assert!(log.contains("直播流"), "{log}");
    }

    #[test]
    fn m项曲名对不上判fail() {
        let dir = temp_dir("m-fail");
        let media = dir.join("media.log");
        let system = dir.join("system.log");
        std::fs::write(
            &media,
            media_line(1_000, Playback::Playing, "七里香", Some(25)),
        )
        .unwrap();
        std::fs::write(
            &system,
            system_line(1_200, Playback::Playing, "晴天", 30.0, 120.0),
        )
        .unwrap();
        let code = run_log_checks(
            &["m".to_string()],
            &logs(None, Some(&media), Some(&system), None),
            None,
            &dir,
        )
        .expect("只读项要能跑");
        assert_eq!(code, 4);
    }

    #[test]
    fn m项行龄过期判未核实() {
        let dir = temp_dir("m-stale");
        let media = dir.join("media.log");
        let system = dir.join("system.log");
        std::fs::write(
            &media,
            media_line(1_000, Playback::Playing, "晴天", Some(25)),
        )
        .unwrap();
        // 快照比屏上那一行晚 5 s：岛早退回电量音量了
        std::fs::write(
            &system,
            system_line(6_000, Playback::Playing, "晴天", 30.0, 120.0),
        )
        .unwrap();
        let code = run_log_checks(
            &["m".to_string()],
            &logs(None, Some(&media), Some(&system), None),
            None,
            &dir,
        )
        .expect("只读项要能跑");
        assert_eq!(code, 3);
    }

    #[test]
    fn 没给快照时m仍算要桌面() {
        let dir = temp_dir("m-nosystem");
        let media = dir.join("media.log");
        std::fs::write(
            &media,
            media_line(1_000, Playback::Playing, "晴天", Some(25)),
        )
        .unwrap();
        assert!(run_log_checks(
            &["m".to_string()],
            &logs(None, Some(&media), None, None),
            None,
            &dir
        )
        .is_err());
    }

    #[test]
    fn t项读两份日志能出pass并落证据() {
        // 三枚按钮各按一回、每回播放器都动过 —— ② 要的就是这三手都测到
        let dir = temp_dir("pass");
        let cmds = dir.join("transport.log");
        let media = dir.join("media.log");
        let mut m = media_line(900, Playback::Playing, "晴天", Some(25));
        m.push_str(&media_line(1_400, Playback::Paused, "晴天", Some(25)));
        m.push_str(&media_line(2_400, Playback::Playing, "七里香", Some(0)));
        m.push_str(&media_line(3_400, Playback::Playing, "晴天", Some(1)));
        let mut c = cmd_line(1_000, Cmd::Toggle, Outcome::Accepted);
        c.push_str(&cmd_line(2_000, Cmd::Next, Outcome::Accepted));
        c.push_str(&cmd_line(3_000, Cmd::Previous, Outcome::Accepted));
        std::fs::write(&cmds, c).unwrap();
        std::fs::write(&media, m).unwrap();

        let which = vec!["t".to_string()];
        let code = run_log_checks(
            &which,
            &logs(Some(&cmds), Some(&media), None, None),
            None,
            &dir,
        )
        .expect("只读项要能跑");
        assert_eq!(code, 0, "三手都有反应，判据满足");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("T 传输 PASS"), "{log}");
        assert!(log.contains("② 覆盖判定：PASS"), "{log}");
    }

    #[test]
    fn t项只按一枚按钮不算pass() {
        // 播放暂停真管用，上一首 / 下一首一次没按 —— ② 问的是三枚，不能按一枚就判绿
        let dir = temp_dir("tcover");
        let cmds = dir.join("transport.log");
        let media = dir.join("media.log");
        let mut m = media_line(900, Playback::Playing, "晴天", Some(25));
        m.push_str(&media_line(1_400, Playback::Paused, "晴天", Some(25)));
        std::fs::write(&cmds, cmd_line(1_000, Cmd::Toggle, Outcome::Accepted)).unwrap();
        std::fs::write(&media, m).unwrap();

        let which = vec!["t".to_string()];
        let code = run_log_checks(
            &which,
            &logs(Some(&cmds), Some(&media), None, None),
            None,
            &dir,
        )
        .expect("只读项要能跑");
        assert_eq!(code, 3, "单拍绿但三手没跑全，只能判未核实");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("T 传输 UNVERIFIED"), "{log}");
        assert!(log.contains("② 对账：PASS"), "{log}");
        assert!(log.contains("② 覆盖判定：UNVERIFIED"), "{log}");
        assert!(log.contains("缺 prev"), "{log}");
    }

    #[test]
    fn t项点后一个字没变判fail() {
        let dir = temp_dir("fail");
        let cmds = dir.join("transport.log");
        let media = dir.join("media.log");
        let mut m = media_line(900, Playback::Playing, "晴天", Some(25));
        // 点后 2 s 的观察窗走完了，状态词与曲名一个字没动，进度只是往前走了 1 个点
        m.push_str(&media_line(2_000, Playback::Playing, "晴天", Some(26)));
        m.push_str(&media_line(3_200, Playback::Playing, "晴天", Some(27)));
        std::fs::write(&cmds, cmd_line(1_000, Cmd::Toggle, Outcome::Accepted)).unwrap();
        std::fs::write(&media, m).unwrap();

        let which = vec!["t".to_string()];
        let code = run_log_checks(
            &which,
            &logs(Some(&cmds), Some(&media), None, None),
            None,
            &dir,
        )
        .expect("只读项要能跑");
        assert_eq!(code, 4, "accepted 之后屏上没反应 = 没控制住");
    }

    #[test]
    fn t项没给日志判未核实而不是通过() {
        let dir = temp_dir("unverified");
        let which = vec!["t".to_string()];
        let code = run_log_checks(&which, &logs(None, None, None, None), None, &dir)
            .expect("只读项要能跑");
        assert_eq!(code, 3, "两份日志都没有时只能判未核实");
    }

    #[test]
    fn 要桌面的项不许从只读通道混进来() {
        let dir = temp_dir("reject");
        let which = vec!["t".to_string(), "b".to_string()];
        assert!(run_log_checks(&which, &logs(None, None, None, None), None, &dir).is_err());
        let empty: Vec<String> = Vec::new();
        assert!(run_log_checks(&empty, &logs(None, None, None, None), None, &dir).is_err());
    }

    fn readout_line(at: u64, power: &str, volume: &str, wifi: &str) -> String {
        readout::line(
            at,
            &readout::Readout {
                power: power.to_string(),
                volume: volume.to_string(),
                wifi: wifi.to_string(),
            },
        )
    }

    fn readout_snap(
        at: u64,
        power: system_readout::Power,
        volume: Option<u8>,
        wifi: system_readout::Wifi,
        mem: Option<f64>,
    ) -> String {
        system_readout::line(&system_readout::Snapshot::new(at, power, volume, wifi, mem))
    }

    #[test]
    fn d项读两份日志能出pass() {
        let dir = temp_dir("d-pass");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        std::fs::write(&readout_path, readout_line(1_000, "61", "10", "连")).unwrap();
        std::fs::write(
            &system,
            readout_snap(
                1_200,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::Up,
                Some(42.7),
            ),
        )
        .unwrap();

        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code = run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir)
            .expect("给了快照就只读文件");
        assert_eq!(code, 0, "三枚与内存都对得上");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("D 读数 PASS"), "{log}");
    }

    #[test]
    fn d项电量对不上判fail() {
        let dir = temp_dir("d-fail");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        std::fs::write(&readout_path, readout_line(1_000, "41", "10", "连")).unwrap();
        std::fs::write(
            &system,
            readout_snap(
                1_200,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::Up,
                Some(42.7),
            ),
        )
        .unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code =
            run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir).expect("只读项要能跑");
        assert_eq!(code, 4, "屏上 41% 与系统 61% 差 20 pp");
    }

    #[test]
    fn d项快照比屏上那一行晚太多判未核实() {
        let dir = temp_dir("d-stale");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        std::fs::write(&readout_path, readout_line(1_000, "61", "10", "连")).unwrap();
        // 快照晚了 5 s：顶栏 1 s 一轮，那一刻屏上早不是这一行了
        std::fs::write(
            &system,
            readout_snap(
                6_000,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::Up,
                Some(42.7),
            ),
        )
        .unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code =
            run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir).expect("只读项要能跑");
        assert_eq!(code, 3);
    }

    #[test]
    fn d项快照早于屏上那一行判未核实() {
        let dir = temp_dir("d-order");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        std::fs::write(&readout_path, readout_line(5_000, "61", "10", "连")).unwrap();
        std::fs::write(
            &system,
            readout_snap(
                1_200,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::Up,
                Some(42.7),
            ),
        )
        .unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code =
            run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir).expect("只读项要能跑");
        assert_eq!(code, 3, "快照拍在屏上变化之前，两边不是同一时刻");
    }

    #[test]
    fn d项没给快照仍算要桌面() {
        let dir = temp_dir("d-nosystem");
        let readout_path = dir.join("readout.log");
        std::fs::write(&readout_path, readout_line(1_000, "61", "10", "连")).unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            ..LogPaths::default()
        };
        assert!(run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir).is_err());
    }

    #[test]
    fn d项内存差超容差判fail() {
        let dir = temp_dir("d-mem");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        std::fs::write(&readout_path, readout_line(1_000, "61", "10", "连")).unwrap();
        std::fs::write(
            &system,
            readout_snap(
                1_200,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::Up,
                Some(42.7),
            ),
        )
        .unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code =
            run_log_checks(&["d".to_string()], &paths, Some(60.0), &dir).expect("只读项要能跑");
        assert_eq!(code, 4, "42.7% 与 60% 差 17.3 pp，超 3 pp 容差");
    }

    #[test]
    fn d项台式机画连判fail而不是放过() {
        let dir = temp_dir("d-noadapter");
        let readout_path = dir.join("readout.log");
        let system = dir.join("system-readout.log");
        // 没有无线网卡的机器上屏上画了「连」
        std::fs::write(&readout_path, readout_line(1_000, "61", "10", "连")).unwrap();
        std::fs::write(
            &system,
            readout_snap(
                1_200,
                system_readout::Power::Percent(61),
                Some(10),
                system_readout::Wifi::NoAdapter,
                Some(42.7),
            ),
        )
        .unwrap();
        let paths = LogPaths {
            readout: Some(readout_path),
            readout_system: Some(system),
            ..LogPaths::default()
        };
        let code =
            run_log_checks(&["d".to_string()], &paths, Some(42.0), &dir).expect("只读项要能跑");
        assert_eq!(code, 4, "一个无线网卡都没有时应画 —");
    }

    #[test]
    fn 中文按显示列算宽不按字符数算() {
        assert_eq!(text_cols("启窗"), 4, "两个汉字占四列");
        assert_eq!(text_cols("A 启窗"), 6, "字母加空格加两个字 = 1+1+4");
        assert_eq!(text_cols("UNVERIFIED"), 10);
        assert_eq!(text_cols("e\u{0301}"), 1, "组合符不占列");
        assert_eq!(text_cols("😀"), 2, "emoji 按宽字符算");
    }

    #[test]
    fn 表头与数据行的结论列起点对齐() {
        // `{:<6}` 数的是字符数：`A 启窗` 只有 4 个字符但要占 6 列，于是行里多补 2 个空格，
        // 结论列比表头右移 1 列。按显示列补宽之后两边必须落同一列。
        let head =
            text_cols(&pad_cols("项", NAME_COLS)) + text_cols(&pad_cols("结论", VERDICT_COLS));
        let row = text_cols(&pad_cols("A 启窗", NAME_COLS))
            + text_cols(&pad_cols("UNVERIFIED", VERDICT_COLS));
        assert_eq!(
            head, row,
            "表头 {head} 列、数据行 {row} 列，差一列就不算对齐"
        );
        assert_eq!(row, NAME_COLS + VERDICT_COLS);
        // 窄的项名与宽的项名落在同一列
        let short = text_cols(&pad_cols("H 时序", NAME_COLS));
        assert_eq!(short, NAME_COLS);
    }

    #[test]
    fn 折行每行不超宽且一个字不丢() {
        let long = "「isled.exe」进程枚举断在 Process32NextW，只收到 6 条 —— \
                    没数清不等于没在跑，这一条判未核实，别当成表面没起来";
        let parts = wrap_cols(long, 40);
        assert!(parts.len() >= 3, "这么长的句子至少要折成三行：{parts:?}");
        for p in &parts {
            assert!(text_cols(p) <= 40, "这一行 {} 列，超了：{p}", text_cols(p));
        }
        let joined: String = parts.concat();
        let plain_src: String = long.chars().filter(|c| *c != ' ').collect();
        let plain_out: String = joined.chars().filter(|c| *c != ' ').collect();
        assert_eq!(
            plain_src, plain_out,
            "折行只许在字间或空格处断开，不许丢字或改字"
        );
    }

    #[test]
    fn 折行优先在空格处断不切开单词() {
        // 7 列刚好装下 "aaa bbb"，不该断成 "aaa bbb" 之外的碎片
        assert_eq!(wrap_cols("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        // 整行没有空格时只能按字断，但也不许超宽
        let parts = wrap_cols("Process32NextW", 8);
        assert_eq!(parts, vec!["Process3", "2NextW"]);
        for p in &parts {
            assert!(text_cols(p) <= 8);
        }
    }

    #[test]
    fn 全角空格不站行首也不留行尾() {
        // 中文句子中间用一个全角空格隔开：撞线正好落在它身上时，老做法把它顶到下一行开头
        let parts = wrap_cols("一二三四五六七八九十一二三四五六七八九十　后面还有字", 20);
        for p in &parts {
            assert!(!p.starts_with('　'), "全角空格站到行首了：{parts:?}");
            assert!(!p.ends_with('　'), "全角空格留在行尾了：{parts:?}");
            assert!(text_cols(p) <= 20, "这一行 {} 列，超了：{p}", text_cols(p));
        }
        let joined: String = parts.concat();
        assert_eq!(
            joined.chars().filter(|c| *c != '　').collect::<String>(),
            "一二三四五六七八九十一二三四五六七八九十后面还有字",
            "空白可以吃掉，字一个都不许丢"
        );
    }

    #[test]
    fn 行首的全角缩进被吃掉() {
        // 行首那一个全角空格是缩进，折行后不该留着（ASCII 空格早就这样了）
        assert_eq!(wrap_cols("　缩进开头的句子", 40), vec!["缩进开头的句子"]);
        // U+2002 en space 也算空白：撞线就地收行，不把空白顶到下一行
        let parts = wrap_cols("一二三\u{2002}四五六", 6);
        assert_eq!(parts, vec!["一二三", "四五六"]);
    }

    #[test]
    fn 中文长句按字断把行填满() {
        // 老做法一律退回「行内最后一个空格」：第 1 行只到 12 列，后面 8 列白空着。
        // 撞线处两侧都是中文，按字断才能填到 20 列。
        let parts = wrap_cols("abcd efghij 这一长串中文没有空格会一直连下去不断", 20);
        assert_eq!(text_cols(&parts[0]), 20, "中文行没填满：{:?}", parts[0]);
        assert_eq!(parts[0], "abcd efghij 这一长串");
    }

    #[test]
    fn 行首不站收尾标点() {
        // 差一个字就要把「，」顶到行首时，连它前面那个字一起带下去（避头尾）
        let parts = wrap_cols("中文中文中，后面还有字", 10);
        for p in &parts {
            assert!(!p.starts_with('，'), "标点站到行首了：{parts:?}");
            assert!(text_cols(p) <= 10, "这一行 {} 列，超了：{p}", text_cols(p));
        }
        assert_eq!(parts[0], "中文中文", "带下去一个字之后第一行该是 8 列");
        assert!(parts[1].starts_with('中'), "断点位置不对：{:?}", parts[1]);
    }

    #[test]
    fn 行尾不留开引号() {
        // 「留在行尾等于下一行从引号后面开始读，读着像少了前半句
        let parts = wrap_cols("中文中文「测试一下这件事", 10);
        for p in &parts {
            assert!(!p.ends_with('「'), "开引号留在行尾了：{parts:?}");
            assert!(!p.ends_with('（'), "开括号留在行尾了：{p}");
            assert!(text_cols(p) <= 10, "这一行 {} 列，超了：{p}", text_cols(p));
        }
        assert!(
            parts[1].starts_with('「'),
            "开引号该跟着下一行走：{parts:?}"
        );
        let joined: String = parts.concat();
        assert_eq!(joined, "中文中文「测试一下这件事", "避头尾不许丢字");
    }

    #[test]
    fn 占位符不许从尖括号里劈开() {
        // 撞线正落在「件」与「>」之间：按字断会得到 `<目录` + `>`，占位符就废了
        let parts = wrap_cols("参数是 <目录>", 12);
        assert_eq!(parts, vec!["参数是", "<目录>"], "占位符被劈开了：{parts:?}");
        // 行内代码同理：反引号那半边也算半记号
        let parts = wrap_cols("看 `--dpi`", 8);
        for p in &parts {
            assert!(
                !p.ends_with('`') || p.matches('`').count() == 2,
                "反引号落单：{parts:?}"
            );
        }
    }

    #[test]
    fn 折行不把标识符切成两半() {
        // 24 列时 `ISLED_TRANSPORT_LOG` 正好在中间撞线：整枚挪到下一行，不许断成 ISL + ED_…
        let parts = wrap_cols("先看 `ISLED_TRANSPORT_LOG` 指的文件", 24);
        for p in &parts {
            assert!(text_cols(p) <= 24, "这一行 {} 列，超了：{p}", text_cols(p));
        }
        assert!(
            parts.iter().any(|p| p.contains("ISLED_TRANSPORT_LOG`")),
            "标识符被切开了：{parts:?}"
        );
        // 词首那个反引号也必须还在（断在词首时容易把它连空格一起吃掉）
        let joined: String = parts.concat();
        assert!(joined.contains('`'), "开头的反引号被吃掉了：{parts:?}");
        assert_eq!(
            joined.chars().filter(|c| *c != ' ').collect::<String>(),
            "先看`ISLED_TRANSPORT_LOG`指的文件",
            "折行不许丢字"
        );
        // 整行只有一个词、比列宽还长：只能按字断，但也不许死循环或丢字
        let parts = wrap_cols("aaaaaaaaaaaaaaaaaaaa", 6);
        assert_eq!(parts, vec!["aaaaaa", "aaaaaa", "aaaaaa", "aa"]);
    }

    #[test]
    fn 空串折行也返回一行() {
        // 调用方拿 `parts.remove(0)` 当首行，空输入不能直接崩
        assert_eq!(wrap_cols("", 40), vec![String::new()]);
    }

    #[test]
    fn 证据行折到表宽以内() {
        let line =
            "A 启窗 · isled.exe 进程枚举没走完（断在 Process32NextW），只收到 [1234, 5678]；\
                    四表面窗口一个都没枚举到，先判未核实再说缺谁";
        let parts = wrap_cols(line, TABLE_COLS - EVIDENCE_INDENT);
        for p in &parts {
            let total = EVIDENCE_INDENT + text_cols(p);
            assert!(
                total <= TABLE_COLS,
                "带缩进 {total} 列，超过表宽 {TABLE_COLS}"
            );
        }
    }

    #[test]
    fn 空格撞线收行不留行尾空白() {
        // 溢出的那个字符正好是空白：这一行是「整行推出」的，只按断点 Trim 会漏
        let parts = wrap_cols("，-_9试结试测._，面 \u{3000}-_桌试", 20);
        assert_eq!(parts[0], "，-_9试结试测._，面", "行尾留了空格：{parts:?}");
        assert_eq!(text_cols(&parts[0]), 19, "摘掉空格后该是 19 列");
        for p in &parts {
            assert!(
                !p.starts_with(is_space) && !p.ends_with(is_space),
                "行首或行尾吃到空白：{parts:?}"
            );
        }
    }

    #[test]
    fn 最后一行也不留行尾空白() {
        // 原串以两个空格结尾：最后一行不能带着空格收尾（终端里看不见，复制出来就是脏数据）
        let parts = wrap_cols("测测桌面_屿a-面岛-a，_，测试b结  ", 4);
        assert_eq!(parts.last().unwrap(), "b结", "末行带了空格：{parts:?}");
        let joined: String = parts.concat();
        assert_eq!(
            joined.chars().filter(|c| !is_space(*c)).collect::<String>(),
            "测测桌面_屿a-面岛-a，_，测试b结",
            "折行不许丢字"
        );
    }

    #[test]
    fn 折行不变量随机扫一遍() {
        // 三条不变量：行首行尾不吃空白、不超宽（单个宽字符允许占 2 列）、只吃空白不丢字。
        // 用确定性 LCG 造样本，失败时打印的那一串能原样复现。
        let pool: Vec<char> = "ab_9 .-/　，。（）"
            .chars()
            .chain("岛屿桌面中文测试结论".chars())
            .collect();
        let mut seed: u64 = 0x1597;
        let next = |seed: &mut u64| {
            *seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (*seed >> 33) as usize
        };
        for _ in 0..4000 {
            let len = 2 + next(&mut seed) % 24;
            let s: String = (0..len)
                .map(|_| pool[next(&mut seed) % pool.len()])
                .collect();
            let cols = 2 + next(&mut seed) % 20;
            let parts = wrap_cols(&s, cols);
            for p in &parts {
                assert!(
                    !p.starts_with(is_space) && !p.ends_with(is_space),
                    "行首或行尾吃到空白：cols={cols} src={s:?} parts={parts:?}"
                );
                assert!(
                    text_cols(p) <= cols.max(2),
                    "这一行 {} 列，超了 {}：cols={cols} src={s:?} parts={parts:?}",
                    text_cols(p),
                    cols.max(2)
                );
            }
            let joined: String = parts.concat();
            assert_eq!(
                joined.chars().filter(|c| !is_space(*c)).collect::<String>(),
                s.chars().filter(|c| !is_space(*c)).collect::<String>(),
                "折行丢了非空白字符：cols={cols} src={s:?} parts={parts:?}"
            );
        }
    }
}
