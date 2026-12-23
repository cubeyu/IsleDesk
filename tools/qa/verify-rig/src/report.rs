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

/// 读文件失败时说清是哪一种失败。
///
/// `No such file or directory (os error 2)` 这种原文对拿命令的人没用：他要知道的是
/// 「路径写错了」还是「产品从没往这里写过」，这两件跟「没有权限」又是三件事。
fn read_note(what: &str, path: &Path, e: &std::io::Error) -> String {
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

/// 读一份落盘日志，并告诉调用方**文件到底在不在**。
///
/// 判定层要分开「文件不存在」与「文件在、但没有完整行」：前者是路径或产品的问题，
/// 后者才是「真的没点过」。两种都判未核实，但对人说的时候不是一件事。
fn read_log_tracked(
    path: Option<&Path>,
    what: &str,
    env: &str,
    evidence: &mut Vec<String>,
) -> (String, bool) {
    match path {
        None => {
            evidence.push(format!("{what}没给（`{env}` 未设、也没传路径）"));
            (String::new(), false)
        }
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => {
                evidence.push(format!("{what} {}", p.display()));
                (text, true)
            }
            Err(e) => {
                evidence.push(read_note(what, p, &e));
                (String::new(), false)
            }
        },
    }
}

/// 读一份落盘日志：没给路径 / 读不了都只记一行证据、交空串（判定侧会判未核实）。
pub fn read_log(path: Option<&Path>, what: &str, env: &str, evidence: &mut Vec<String>) -> String {
    read_log_tracked(path, what, env, evidence).0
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
    let (transport, transport_ok) = read_log_tracked(
        transport_path,
        "传输指令文件",
        transport_log::LOG_ENV,
        &mut evidence,
    );
    let (media, _media_ok) = read_log_tracked(
        media_path,
        "媒体读数文件",
        media_log::LOG_ENV,
        &mut evidence,
    );

    // 传输指令文件读不到时，判定的前提就不成立：这时再说「没有一条完整行（没点过 / 被别的
    // 进程写过）」是冤枉人 —— 真正的原因是路径不对，或产品这一路从没写过。分开说。
    if !transport_ok {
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

    // ② 问的是「三枚传输按钮是否真控制住」。只看最后被接受的那一手，只按播放暂停就能判绿，
    // 上一首 / 下一首一次没测也跟着绿 —— 逐手各记一本账，缺哪手点名。
    let cov = crate::transport::coverage_of(&transport, &media);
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
    let media = read_log(
        media_path,
        "媒体读数文件",
        media_log::LOG_ENV,
        &mut evidence,
    );
    if let Some((ms, line)) = media_log::last(&media) {
        evidence.push(format!(
            "媒体读数最后一行（t={ms}）：state={} ratio={:?} line1={} line2={:?}",
            line.state.word(),
            line.ratio_pct,
            line.line1,
            line.line2
        ));
    }
    let system = crate::media::system_of_snapshot(snap);
    let verdict = crate::media::media_log_verdict(&media, snap.taken_ms, &system);
    evidence.push(format!("① 对账：{} {}", verdict.label(), detail(&verdict)));
    // 单拍对上不等于判据过：① 要的是「暂停 / 切歌 / 直播流」三种情形都真出现过。
    // 只放一首歌循环，最后一拍当然对得上 —— 那样整条绿等于把没测的三样一起判过了。
    let cov = crate::media::coverage_of(&media);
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
    let screen_text = read_log(readout_path, "读数文件", readout::LOG_ENV, &mut evidence);
    let line = readout::last(&screen_text);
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
    let readout_verdict = crate::judge::readout_verdict(screen.as_ref(), &system, snap.taken_ms);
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
    let (verdict, mut more) = crate::timing::timing_verdict(&text);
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
                "h" => reports.push(check_timing(paths.timing.as_deref())),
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
}
