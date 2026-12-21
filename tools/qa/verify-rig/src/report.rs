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
use std::path::Path;

use isle_core::{media_log, transport_log};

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

pub fn print_table(reports: &[Report]) {
    println!("{:<6}{:<12}说明", "项", "结论");
    for r in reports {
        println!(
            "{:<6}{:<12}{}",
            r.name,
            r.verdict.label(),
            detail(&r.verdict)
        );
        for line in &r.evidence {
            println!("        · {line}");
        }
    }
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
        println!("\n证据写到 {}", path.display());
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

/// 读一份落盘日志：没给路径 / 读不了都只记一行证据、交空串（判定侧会判未核实）。
pub fn read_log(path: Option<&Path>, what: &str, env: &str, evidence: &mut Vec<String>) -> String {
    match path {
        None => {
            evidence.push(format!("{what}没给（`{env}` 未设、也没传路径）"));
            String::new()
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => {
                evidence.push(format!("{what} {}", p.display()));
                text
            }
            Err(e) => {
                evidence.push(format!("{what} {} 读不了：{e}", p.display()));
                String::new()
            }
        },
    }
}

/// A–D ②：岛上三枚按钮按下去，播放器动没动。
///
/// 这一项**不抓帧、不投消息**：两份证据都是产品自己落的盘（`ISLED_TRANSPORT_LOG` 记请求、
/// `ISLED_MEDIA_LOG` 记屏上读数），判定在 [`crate::transport::reaction_verdict`] 里是纯函数，
/// 这里只负责把两个文件读进来、把摘要打出来。
pub fn check_transport(transport_path: Option<&Path>, media_path: Option<&Path>) -> Report {
    let mut evidence = Vec::new();
    let transport = read_log(
        transport_path,
        "传输指令文件",
        transport_log::LOG_ENV,
        &mut evidence,
    );
    let media = read_log(
        media_path,
        "媒体读数文件",
        media_log::LOG_ENV,
        &mut evidence,
    );

    match crate::transport::last_accepted(&transport) {
        Some((ms, line)) => evidence.push(format!(
            "取最后一次 accepted 的指令（t={ms}）：cmd={} result={} hr={:?}",
            line.cmd.word(),
            line.outcome.word(),
            line.hr
        )),
        None => evidence.push("传输指令文件里没有一行 accepted".to_string()),
    }
    if let Some((ms, line)) = media_log::last(&media) {
        evidence.push(format!(
            "媒体读数最后一行（t={ms}）：state={} line1={} ratio={:?}",
            line.state.word(),
            line.line1,
            line.ratio_pct
        ));
    }

    let verdict = crate::transport::reaction_verdict(&transport, &media);
    evidence.push(format!("② 对账：{} {}", verdict.label(), detail(&verdict)));
    Report {
        name: "T 传输".to_string(),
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
    let mut evidence = Vec::new();
    let text = match timing_path {
        None => {
            evidence.push("时序采样文件没给（`--timing <路径>`）".to_string());
            String::new()
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(t) => {
                evidence.push(format!("时序采样文件 {}", p.display()));
                t
            }
            Err(e) => {
                evidence.push(format!("时序采样文件 {} 读不了：{e}", p.display()));
                String::new()
            }
        },
    };
    let (verdict, mut more) = crate::timing::timing_verdict(&text);
    evidence.append(&mut more);
    evidence.push(format!("③ 时序：{} {}", verdict.label(), detail(&verdict)));
    Report {
        name: "H 时序".to_string(),
        verdict,
        evidence,
    }
}

/// 跑一批「只读日志」的项：打表、落证据、给退出码。
///
/// 只在 [`needs_desktop`] 判 `false` 的项上可用；碰到要桌面的项返回 `Err`，由调用方决定
/// 是报「这台机器没取证能力」还是干脆没批准。
pub fn run_log_checks(
    which: &[String],
    transport_path: Option<&Path>,
    media_path: Option<&Path>,
    timing_path: Option<&Path>,
    evidence_dir: &Path,
) -> Result<i32, String> {
    let mut reports: Vec<Report> = Vec::new();
    for w in which {
        match needs_desktop(w) {
            Some(false) => match w.as_str() {
                "t" => reports.push(check_transport(transport_path, media_path)),
                "h" => reports.push(check_timing(timing_path)),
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

    #[test]
    fn t项读两份日志能出pass并落证据() {
        let dir = temp_dir("pass");
        let cmds = dir.join("transport.log");
        let media = dir.join("media.log");
        let mut m = media_line(900, Playback::Playing, "晴天", Some(25));
        m.push_str(&media_line(1_400, Playback::Paused, "晴天", Some(25)));
        std::fs::write(&cmds, cmd_line(1_000, Cmd::Toggle, Outcome::Accepted)).unwrap();
        std::fs::write(&media, m).unwrap();

        let which = vec!["t".to_string()];
        let code =
            run_log_checks(&which, Some(&cmds), Some(&media), None, &dir).expect("只读项要能跑");
        assert_eq!(code, 0, "状态词从 playing 变 paused，判据满足");
        let log = std::fs::read_to_string(dir.join("verify-rig.log")).expect("证据文件");
        assert!(log.contains("T 传输 PASS"), "{log}");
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
        let code =
            run_log_checks(&which, Some(&cmds), Some(&media), None, &dir).expect("只读项要能跑");
        assert_eq!(code, 4, "accepted 之后屏上没反应 = 没控制住");
    }

    #[test]
    fn t项没给日志判未核实而不是通过() {
        let dir = temp_dir("unverified");
        let which = vec!["t".to_string()];
        let code = run_log_checks(&which, None, None, None, &dir).expect("只读项要能跑");
        assert_eq!(code, 3, "两份日志都没有时只能判未核实");
    }

    #[test]
    fn 要桌面的项不许从只读通道混进来() {
        let dir = temp_dir("reject");
        let which = vec!["t".to_string(), "b".to_string()];
        assert!(run_log_checks(&which, None, None, None, &dir).is_err());
        let empty: Vec<String> = Vec::new();
        assert!(run_log_checks(&empty, None, None, None, &dir).is_err());
    }
}
