//! Dock 的 present 打点：`present ok …` / `present 失败 …` 的纯文本解析，以及「等它出现」。
//!
//! 为什么单独成模块：自检里那条真机判据（`isle-selftest` 的「Dock 真机窗口」）过去是
//! **读一次日志、只留最后 200 行、读盘失败当空**。窗口在 `UpdateLayeredWindow` 里就已经
//! 可见、也就已经在屏内了，而 `present ok` 这一行是 `present()` 返回**之后**才写盘的 ——
//! 观测点与证据点不是同一个时刻。run `50985302252` 第一次尝试就是这么红的：窗口 rect
//! (347,613)-(677,716) 全对、可见、在任务栏之上，唯独日志里 `present ok 0 条`；同一提交
//! 重跑即绿。所以判定侧要的是「有界等待 + 不截断 + 读盘错误可见」，这三件事都得能在
//! Linux 上单测 —— 而 `isle-selftest` 整个 crate 是 `#![cfg(windows)]`，一行都跑不到。
//!
//! 行格式（`bins/isled/src/dock.rs::log_present` 写，前一帧一条）：
//!
//! ```text
//! 2026-12-22 13:57:00 [dock] present ok 347,613 330x103（第 1 帧） app=85c44dd1
//! 2026-12-22 13:57:00 [dock] present 失败 347,613 330x103（第 1 帧） app=85c44dd1 err=…
//! ```
//!
//! 刻度：坐标与尺寸都是物理像素（DIP 已按 DPI 换算过），`app=` 是当帧外观签名。
//! 解析只认这五个字段，缺一个整行作废 —— 「被别的东西写过」不能靠猜补上。

use std::path::Path;

/// 成功打点的词。
pub const OK_WORD: &str = "present ok";
/// 失败打点的词。
pub const FAIL_WORD: &str = "present 失败";

/// 默认最多等多久（毫秒）。首帧实测 419–580 ms，首个 vblank 偶发卡 1–2.4 s，取 3 s 留余量。
pub const DEFAULT_WAIT_MS: u64 = 3_000;
/// 轮询间隔（毫秒）。
pub const POLL_MS: u64 = 100;

/// 一条 present 打点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Present {
    /// 这一帧提交成功了吗。
    pub ok: bool,
    /// 窗口左上角（物理像素）。
    pub x: i32,
    /// 窗口左上角（物理像素）。
    pub y: i32,
    /// 提交的宽（物理像素）。
    pub w: i32,
    /// 提交的高（物理像素）。
    pub h: i32,
    /// 「第 N 帧」里的 N；行里没写就是 `None`。
    pub frame: Option<u64>,
    /// 当帧外观签名的 8 位十六进制；行里没有 `app=` 就是 `None`（旧格式）。
    pub app: Option<String>,
    /// 失败原因（只有失败行有）。
    pub err: Option<String>,
}

/// 从一行日志里解析一条打点；不是 present 行、或字段缺/坏，返回 `None`。
///
/// 只扫「`present ok` / `present 失败` 之后」的部分，所以 `[dock]` 前缀、时间戳、
/// 日志级别都不参与解析。
pub fn parse_line(raw: &str) -> Option<Present> {
    let line = raw.trim_end_matches(['\n', '\r']);
    let (ok, rest) = if let Some(pos) = line.find(OK_WORD) {
        (true, &line[pos + OK_WORD.len()..])
    } else {
        let pos = line.find(FAIL_WORD)?;
        (false, &line[pos + FAIL_WORD.len()..])
    };
    let bytes = rest.as_bytes();
    let mut i = 0usize;

    // 跳空白。
    let skip = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i] == b' ' || bytes[*i] == b'\t') {
            *i += 1;
        }
    };
    // 读一串十进制数字。
    let digits = |i: &mut usize| -> Option<i64> {
        let start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        if *i == start {
            return None;
        }
        std::str::from_utf8(&bytes[start..*i]).ok()?.parse().ok()
    };

    skip(&mut i);
    let x = digits(&mut i)?;
    if bytes.get(i) != Some(&b',') {
        return None;
    }
    i += 1;
    let y = digits(&mut i)?;
    skip(&mut i);
    let w = digits(&mut i)?;
    if bytes.get(i) != Some(&b'x') {
        return None;
    }
    i += 1;
    let h = digits(&mut i)?;

    Some(Present {
        ok,
        x: i32::try_from(x).ok()?,
        y: i32::try_from(y).ok()?,
        w: i32::try_from(w).ok()?,
        h: i32::try_from(h).ok()?,
        frame: field_u64(line, "第 ", " 帧）"),
        app: field_hex8(line, "app="),
        err: (!ok).then(|| field_text(line, "err=")).flatten(),
    })
}

/// `第 <N> 帧）` 里的 N。
fn field_u64(line: &str, open: &str, close: &str) -> Option<u64> {
    let pos = line.find(open)? + open.len();
    let rest = &line[pos..];
    let end = rest.find(close)?;
    rest[..end].trim().parse().ok()
}

/// `app=` 之后的第一个 8 位十六进制（与旧的 `log_extract_app` 同一口径）。
fn field_hex8(line: &str, key: &str) -> Option<String> {
    let pos = line.find(key)? + key.len();
    let mut hex = String::new();
    for ch in line[pos..].chars() {
        if ch.is_ascii_hexdigit() {
            hex.push(ch);
            if hex.len() == 8 {
                return Some(hex);
            }
        } else if !hex.is_empty() || !ch.is_whitespace() {
            // 吃到一半就不是 8 位了；还没开吃却碰到非空白，说明 `app=` 后面不是凭证。
            return None;
        }
    }
    None
}

/// `key=` 之后到行尾的文本（失败行的 `err=` 可能带空格）。
fn field_text(line: &str, key: &str) -> Option<String> {
    let pos = line.find(key)? + key.len();
    let text = line[pos..].trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 一段文本里的全部打点统计。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// 读到的总行数（含与 present 无关的行）—— 判红时用它说明「到底读到了什么」。
    pub lines: usize,
    /// `present ok` 条数。
    pub ok: usize,
    /// `present 失败` 条数。
    pub fail: usize,
    /// 每条 `present ok` 的 `app=` 凭证，按文件顺序。
    pub apps: Vec<String>,
    /// 第一条成功的打点。
    pub first_ok: Option<Present>,
    /// 第一条失败的打点。
    pub first_fail: Option<Present>,
}

impl Tally {
    /// 扫一段文本。**不截断**：`present ok` 只在前三帧打、之后每 120 帧一条，
    /// 它可能落在段首，按行数砍尾部就会把它砍掉。
    pub fn scan(text: &str) -> Self {
        let mut t = Tally::default();
        for line in text.lines() {
            t.lines += 1;
            let Some(p) = parse_line(line) else { continue };
            if p.ok {
                t.ok += 1;
                if let Some(app) = p.app.clone() {
                    t.apps.push(app);
                }
                if t.first_ok.is_none() {
                    t.first_ok = Some(p);
                }
            } else {
                t.fail += 1;
                if t.first_fail.is_none() {
                    t.first_fail = Some(p);
                }
            }
        }
        t
    }

    /// 所有 `present ok` 的 `app=` 是否字面相同（0 条或 1 条都算相同）。
    pub fn apps_agree(&self) -> bool {
        self.apps.windows(2).all(|w| w[0] == w[1])
    }

    /// 已经有结论了吗（成功或失败任一条都算）—— 等待循环的提前退出条件。
    pub fn settled(&self) -> bool {
        self.ok > 0 || self.fail > 0
    }
}

/// 只取 `baseline` 之后的内容。
///
/// **越界或落在字符边界中间时退回整段**，这是刻意的：启动时 `log_rotate` 会把上一份
/// `isled.log` 改名成 `.1`，于是 `baseline` 记下的长度必然大于新文件 —— 此时整段就是
/// 新文件，内容全是本次运行，退回整段才是对的。日志恰好在读的时刻被轮转，也不该因此
/// 判成「没有证据」。
pub fn after(text: &str, baseline: u64) -> &str {
    let b = usize::try_from(baseline).unwrap_or(usize::MAX);
    text.get(b..).unwrap_or(text)
}

/// 读文件并只统计 `baseline` 之后的部分。读盘失败往上抛，**不吞**。
pub fn read_after(path: &Path, baseline: u64) -> std::io::Result<Tally> {
    let text = std::fs::read_to_string(path)?;
    Ok(Tally::scan(after(&text, baseline)))
}

/// 有界等待：先读一次，没结论就按 `poll_ms` 睡、再读，直到有结论或到 `deadline_ms`。
///
/// 返回（最后一次统计，实际等了多久）。`sleep` 是参数而不是直接调 `thread::sleep`，
/// 所以这套时序在 Linux 单测里可以一次跑完、不真睡。
pub fn wait_until<R, S>(mut read: R, mut sleep: S, deadline_ms: u64, poll_ms: u64) -> (Tally, u64)
where
    R: FnMut() -> Tally,
    S: FnMut(u64),
{
    let poll = poll_ms.max(1);
    let mut waited = 0u64;
    let mut tally = read();
    while !tally.settled() && waited < deadline_ms {
        sleep(poll);
        waited = waited.saturating_add(poll);
        tally = read();
    }
    (tally, waited)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CI 日志原文（run `50985302252` 通过那次的行）。
    const OK_CI: &str =
        "2026-12-22 13:57:00 [dock] present ok 347,613 330x103（第 1 帧） app=85c44dd1";
    const FAIL_CI: &str = "2026-12-22 13:57:00 [dock] present 失败 347,613 330x103（第 1 帧） app=85c44dd1 err=UpdateLayeredWindow(源矩形越界)";

    #[test]
    fn ok_行能解析() {
        let p = parse_line(OK_CI).unwrap();
        assert!(p.ok);
        assert_eq!((p.x, p.y, p.w, p.h), (347, 613, 330, 103));
        assert_eq!(p.frame, Some(1));
        assert_eq!(p.app.as_deref(), Some("85c44dd1"));
        assert_eq!(p.err, None);
    }

    #[test]
    fn 失败行能解析并带原因() {
        let p = parse_line(FAIL_CI).unwrap();
        assert!(!p.ok);
        assert_eq!((p.x, p.y, p.w, p.h), (347, 613, 330, 103));
        assert_eq!(p.app.as_deref(), Some("85c44dd1"));
        assert_eq!(p.err.as_deref(), Some("UpdateLayeredWindow(源矩形越界)"));
    }

    #[test]
    fn 坐标缺一半整行作废() {
        assert_eq!(
            parse_line("present ok 347 330x103（第 1 帧） app=85c44dd1"),
            None
        );
    }

    #[test]
    fn 尺寸写法错整行作废() {
        assert_eq!(
            parse_line("present ok 347,613 330*103（第 1 帧） app=85c44dd1"),
            None
        );
        assert_eq!(
            parse_line("present ok 347,613（第 1 帧） app=85c44dd1"),
            None
        );
    }

    #[test]
    fn 与present无关的行不算() {
        assert_eq!(
            parse_line("2026-12-22 13:57:00 [dock] Dock 已创建（5 个图标）"),
            None
        );
        assert_eq!(parse_line("2026-12-22 13:57:00 [dock] present 失败"), None);
    }

    #[test]
    fn 旧格式没有_app_也能认() {
        let p = parse_line("present ok 1032,1207 495x155（第 2 帧）").unwrap();
        assert_eq!((p.x, p.y, p.w, p.h), (1032, 1207, 495, 155));
        assert_eq!(p.frame, Some(2));
        assert_eq!(p.app, None);
    }

    #[test]
    fn 不按行数砍尾巴() {
        // 首帧那条落在段首，后面跟着 240 行噪音：只留最后 200 行就会把它砍掉（旧实现的坑）。
        let mut text = String::from(OK_CI);
        text.push('\n');
        for i in 0..240 {
            text.push_str(&format!("noise {i}\n"));
        }
        let t = Tally::scan(&text);
        assert_eq!(t.ok, 1);
        assert_eq!(t.fail, 0);
        assert_eq!(t.lines, 241);
        assert_eq!(t.first_ok.unwrap().frame, Some(1));
    }

    #[test]
    fn app_一致性() {
        let same = format!("{OK_CI}\n{}\n", OK_CI.replace("第 1 帧", "第 2 帧"));
        assert!(Tally::scan(&same).apps_agree());
        let diff = format!("{OK_CI}\n{}\n", OK_CI.replace("85c44dd1", "0badf00d"));
        let t = Tally::scan(&diff);
        assert!(!t.apps_agree());
        assert_eq!(t.apps, vec!["85c44dd1".to_string(), "0badf00d".to_string()]);
    }

    #[test]
    fn 失败也算有结论() {
        let t = Tally::scan(FAIL_CI);
        assert!(t.settled());
        assert_eq!(t.fail, 1);
        assert_eq!(t.ok, 0);
        assert!(t.first_fail.is_some());
    }

    #[test]
    fn 空文本不算有结论() {
        let t = Tally::scan("");
        assert!(!t.settled());
        assert_eq!(t.lines, 0);
    }

    #[test]
    fn after_取基线之后() {
        let text = "old\nold2\npresent ok 1,2 3x4（第 1 帧） app=85c44dd1\n";
        let base = "old\nold2\n".len() as u64;
        assert_eq!(after(text, base).lines().count(), 1);
    }

    #[test]
    fn after_越界退回整段() {
        let text = "present ok 1,2 3x4（第 1 帧） app=85c44dd1\n";
        assert_eq!(after(text, 9_999).lines().count(), 1);
    }

    #[test]
    fn after_落在字符边界中间也退回整段() {
        let text = "日志\npresent ok 1,2 3x4（第 1 帧） app=85c44dd1\n";
        // 1 字节落在「日」的 UTF-8 中间。
        assert_eq!(after(text, 1).lines().count(), 2);
    }

    #[test]
    fn 等到了就停() {
        let mut queue = vec![Tally::default(), Tally::scan(OK_CI)].into_iter();
        let mut slept = Vec::new();
        let (t, waited) = wait_until(
            || queue.next().unwrap_or_default(),
            |ms| slept.push(ms),
            3_000,
            100,
        );
        assert_eq!(t.ok, 1);
        assert_eq!(waited, 100);
        assert_eq!(slept, vec![100]);
    }

    #[test]
    fn 第一次就有结论不睡() {
        let mut slept = Vec::new();
        let (t, waited) = wait_until(|| Tally::scan(OK_CI), |ms| slept.push(ms), 3_000, 100);
        assert_eq!(t.ok, 1);
        assert_eq!(waited, 0);
        assert!(slept.is_empty());
    }

    #[test]
    fn 等不到就到点收工() {
        let mut slept = Vec::new();
        let (t, waited) = wait_until(|| Tally::scan("noise\n"), |ms| slept.push(ms), 300, 100);
        assert!(!t.settled());
        assert_eq!(waited, 300);
        assert_eq!(slept, vec![100, 100, 100]);
    }

    #[test]
    fn 读盘只数基线之后() {
        let dir = std::env::temp_dir().join(format!("isled-present-log-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("isled.log");
        let _ = std::fs::remove_file(&path);
        std::fs::write(
            &path,
            "old run\npresent ok 9,9 1x1（第 1 帧） app=deadbeef\n",
        )
        .unwrap();
        let baseline = std::fs::metadata(&path).unwrap().len();
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            writeln!(f, "{OK_CI}").unwrap();
        }
        let t = read_after(&path, baseline).unwrap();
        assert_eq!(t.ok, 1);
        assert_eq!(t.apps, vec!["85c44dd1".to_string()]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn 读不到文件要报错不是空() {
        let missing = std::env::temp_dir().join("isled-present-log-does-not-exist.log");
        let _ = std::fs::remove_file(&missing);
        assert!(read_after(&missing, 0).is_err());
    }
}
