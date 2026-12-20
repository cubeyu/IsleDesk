//! 四条验收的编排：**取证调 `evidence`，判定调 `judge`**，这里不做任何判定。
//!
//! A–D 与 `docs/进度.md` §1 快照里那四条判据对应：
//! - A 启窗：四表面窗口都在、`isled.exe` 进程在（**不自己起进程**，起进程仍归人工）；
//! - B 玻璃活性：同一窗口两帧的像素差；
//! - C 悬停时序：`WM_MOUSEMOVE` 直投后按 25 ms 采宽，看多久到 480 / 回 192；
//! - D 读数对账：两条判据合成一格 —— ① `isle_core::sysctl::mem_percent(read_memory())` 与外部
//!   给的同一时刻值比；② 顶栏三枚读数（电量 / 音量 / Wi-Fi）与系统三侧比。第②条屏上那一侧
//!   读 `ISLED_READOUT_LOG` 那行（顶栏自己落的同一份文本），**不靠 OCR**。
//! - M 媒体对账（A–D ① 的另一半）：岛屏上两行 / 状态 / 进度比，与 `isle_win32::media::snapshot()`
//!   同一时刻的 GSMTC 读数比。屏上那一侧读 `ISLED_MEDIA_LOG` 的最后一条完整行，同样不靠 OCR。

use std::io::Write;
use std::path::{Path, PathBuf};

use verify_rig::evidence;
use verify_rig::judge::{self, Verdict};

/// 四表面的窗口类名（GPU 上真出现的名字，见各 crate 的 `RegisterClassW`）。
pub const SURFACES: [&str; 4] = [
    "IsleDeskBarSurface",
    "IsleDeskIslandSurface",
    "IsleDeskDockSurface",
    "IsleDeskStageSurface",
];

/// 岛收起 / 展开的物理宽度（144 dpi 下 128 / 320 DIP）。
pub const ISLAND_REST_W: u32 = 192;
pub const ISLAND_EXPAND_W: u32 = 480;

pub struct Args {
    pub which: Vec<String>,
    pub evidence_dir: PathBuf,
    pub mem_external: Option<f64>,
    /// 顶栏读数行文件（`--readout`，缺省取 `ISLED_READOUT_LOG`）。
    pub readout_log: Option<PathBuf>,
    /// 媒体读数行文件（`--media-log`，缺省取 `ISLED_MEDIA_LOG`）。
    pub media_log: Option<PathBuf>,
}

struct Report {
    name: String,
    verdict: Verdict,
    evidence: Vec<String>,
}

pub fn go(args: Args) -> i32 {
    evidence::dpi_aware();
    if let Err(e) = std::fs::create_dir_all(&args.evidence_dir) {
        eprintln!("建证据目录失败 {}: {e}", args.evidence_dir.display());
        return 9;
    }
    let mut reports: Vec<Report> = Vec::new();
    for w in &args.which {
        match w.as_str() {
            "a" => reports.push(check_a(&args)),
            "b" => reports.push(check_b(&args)),
            "c" => reports.push(check_c(&args)),
            "d" => reports.push(check_d(&args)),
            "m" => reports.push(check_media(&args)),
            "all" => {
                reports.push(check_a(&args));
                reports.push(check_b(&args));
                reports.push(check_c(&args));
                reports.push(check_d(&args));
                reports.push(check_media(&args));
            }
            other => {
                eprintln!("不认识的项 `{other}`（只认 a / b / c / d / m / all）");
                return 9;
            }
        }
    }
    print_table(&reports);
    write_log(&args.evidence_dir, &reports);
    summary_code(&reports)
}

fn print_table(reports: &[Report]) {
    println!("{:<6}{:<8}说明", "项", "结论");
    for r in reports {
        println!(
            "{:<6}{:<8}{}",
            r.name,
            r.verdict.label(),
            detail(&r.verdict)
        );
        for line in &r.evidence {
            println!("        · {line}");
        }
    }
}

/// 一条判定的说明文本。打印表与证据行共用一份，别让两处各写一遍措辞。
fn detail(v: &Verdict) -> String {
    match v {
        Verdict::Pass => "判据满足".to_string(),
        Verdict::Fail { expected, actual } => format!("期望 {expected}；实得 {actual}"),
        Verdict::Unverified { why } => format!("未核实：{why}"),
    }
}

fn write_log(dir: &Path, reports: &[Report]) {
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

fn summary_code(reports: &[Report]) -> i32 {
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

fn check_a(args: &Args) -> Report {
    let mut evidence = Vec::new();
    let pids = evidence::pids_named("isled.exe");
    evidence.push(format!("isled.exe 进程：{:?}", pids));
    let mut missing = Vec::new();
    for class in SURFACES {
        let wins = evidence::windows_of_class(class);
        evidence.push(format!("{class}: {} 个窗口", wins.len()));
        if wins.is_empty() {
            missing.push(class);
        }
    }
    let verdict = if missing.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail {
            expected: format!("四表面窗口都在（{}）", SURFACES.join(" / ")),
            actual: format!("缺 {}", missing.join(" / ")),
        }
    };
    let _ = args;
    Report {
        name: "A 启窗".to_string(),
        verdict,
        evidence,
    }
}

fn check_b(args: &Args) -> Report {
    let mut evidence = Vec::new();
    let hwnd = match evidence::wait_for_window("IsleDeskBarSurface", 3_000) {
        Some(h) => h,
        None => {
            return Report {
                name: "B 活性".to_string(),
                verdict: Verdict::unverified("3 s 内没等到 IsleDeskBarSurface，没帧可抓"),
                evidence,
            }
        }
    };
    let (first, tries1) = unsafe { evidence::capture_stable(hwnd, 5) };
    evidence.push(format!("第一次抓帧：用了 {tries1} 次尝试"));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let (second, tries2) = unsafe { evidence::capture_stable(hwnd, 5) };
    evidence.push(format!("第二次抓帧：用了 {tries2} 次尝试"));
    let verdict = match (first, second) {
        (Some(a), Some(b)) => {
            let (w, h) = (a.width, a.height);
            let delta = judge::frame_delta(&a.bgra, &b.bgra);
            match delta {
                Some((changed, max)) => {
                    evidence.push(format!(
                        "两帧 {w}×{h}，changed_px = {changed}、max_delta = {max}"
                    ));
                    dump(dir_of(args), "bar-frame-a.bgra", &a.bgra);
                    dump(dir_of(args), "bar-frame-b.bgra", &b.bgra);
                    judge::activity_verdict(Some(changed), Some(max))
                }
                None => judge::activity_verdict(None, None),
            }
        }
        _ => judge::activity_verdict(None, None),
    };
    Report {
        name: "B 活性".to_string(),
        verdict,
        evidence,
    }
}

fn check_c(_args: &Args) -> Report {
    let mut evidence = Vec::new();
    let hwnd = match evidence::wait_for_window("IsleDeskIslandSurface", 3_000) {
        Some(h) => h,
        None => {
            return Report {
                name: "C 时序".to_string(),
                verdict: Verdict::unverified("3 s 内没等到 IsleDeskIslandSurface"),
                evidence,
            }
        }
    };
    // 岛的命中区在中心：坐标要打进 72 px 高的窗口内部，别贴边。
    unsafe { evidence::mouse_move(hwnd, 96, 36) };
    let series = unsafe { evidence::sample_widths(hwnd, 24, 25) };
    evidence.push(format!(
        "展开采样（25 ms × {} 拍）：{:?}",
        series.len(),
        series
    ));
    let expand = judge::expand_verdict(&series, ISLAND_EXPAND_W, judge::HOVER_EXPAND_BUDGET_MS);
    // 收回这一段产不出证据：`WM_MOUSELEAVE` 由系统按真实光标位置合成，`SendMessageW` 造不出来。
    let collapse = Verdict::unverified(format!(
        "收回需要真实的 WM_MOUSELEAVE（系统按光标位置合成），本 rig 造不出，静息宽 {ISLAND_REST_W} px 未采到"
    ));
    evidence.push(format!("收回：{}", collapse.label()));
    let verdict = match (expand.is_pass(), collapse.is_pass()) {
        (true, _) => Verdict::unverified("展开已过；收回未核实（缺 WM_MOUSELEAVE）"),
        (false, _) => expand,
    };
    Report {
        name: "C 时序".to_string(),
        verdict,
        evidence,
    }
}

fn check_d(args: &Args) -> Report {
    let mut evidence = Vec::new();

    // ① 内存：我们的读数对任务管理器同一时刻的值（外部值只能人工给）。
    let ours = isle_win32::sysctl::read_memory()
        .and_then(|(avail, total)| isle_core::sysctl::mem_percent(avail, total));
    evidence.push(format!("本机读数 mem_percent = {ours:?}"));
    evidence.push(match args.mem_external {
        Some(v) => format!("外部（任务管理器）同一时刻值 = {v:.1}%"),
        None => "外部值没给（`--mem-external <百分点>`）".to_string(),
    });
    let mem = judge::mem_verdict(ours, args.mem_external);
    evidence.push(format!("内存：{} {}", mem.label(), detail(&mem)));

    // ② 顶栏三枚：屏上那一侧读顶栏自己落的那行，不再靠 OCR（抓帧里是像素，没有 OCR 就没有
    // 「屏上写的是几」；第二十一批起顶栏把同一份 SystemTexts 落进 ISLED_READOUT_LOG）。
    let (line, where_from) = match args.readout_log.as_deref() {
        None => (
            None,
            format!(
                "读数文件没给（`--readout <路径>` 或环境变量 {}）",
                isle_core::readout::LOG_ENV
            ),
        ),
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => (
                isle_core::readout::last(&text),
                format!("读数文件 {}", p.display()),
            ),
            Err(e) => (None, format!("读数文件 {} 读不了：{e}", p.display())),
        },
    };
    evidence.push(where_from);
    let screen = line.as_ref().map(|(ms, r)| judge::ScreenSide::of(*ms, r));
    if let Some((ms, r)) = &line {
        evidence.push(format!(
            "屏上读数（t={ms}）：power={} volume={} wifi={}",
            r.power, r.volume, r.wifi
        ));
    }
    let system = judge::SystemSide {
        power: evidence::power_status(),
        volume: evidence::volume_percent(),
        wifi: evidence::wifi_link(),
    };
    evidence.push(format!(
        "系统侧：电量 {:?} / 音量 {:?} / 无线 {:?}",
        system.power, system.volume, system.wifi
    ));
    let readout = judge::readout_verdict(screen.as_ref(), &system, evidence::now_ms());
    evidence.push(format!(
        "顶栏三读数：{} {}",
        readout.label(),
        detail(&readout)
    ));

    let verdict = judge::all_of(&[("内存", mem), ("顶栏三读数", readout)]);
    Report {
        name: "D 读数".to_string(),
        verdict,
        evidence,
    }
}

/// GSMTC 读数 → 判定侧的系统值。空字符串一律当缺失（GSMTC 常给空串而不是 `None`）。
fn system_media_of(np: &isle_win32::media::NowPlaying) -> verify_rig::media::SystemMedia {
    let opt = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    verify_rig::media::SystemMedia {
        track: isle_core::media::Track {
            title: np.title.clone(),
            artist: opt(&np.artist),
            album: opt(&np.album),
        },
        playback: isle_core::media::Playback::from_status(np.status),
        position_s: np.position,
        duration_s: np.duration,
    }
}

/// A–D ① 的另一半：屏上两行 / 状态 / 进度比 对同一次 GSMTC 读数。
///
/// 屏上那一侧不抓帧、不 OCR：岛自己把画出去的那两行落进 `ISLED_MEDIA_LOG`（第六十四批），
/// 这里读最后一条完整行。行龄与「状态词可解」由 `media::media_log_verdict` 先过一遍 ——
/// 过期或不合法的行判「未核实」，不拿它和此刻的系统值比。
fn check_media(args: &Args) -> Report {
    let mut evidence = Vec::new();

    let (text, where_from) = match args.media_log.as_deref() {
        None => (
            None,
            format!(
                "媒体读数文件没给（`--media-log <路径>` 或环境变量 {}）",
                isle_core::media_log::LOG_ENV
            ),
        ),
        Some(p) => match std::fs::read_to_string(p) {
            Ok(text) => (Some(text), format!("媒体读数文件 {}", p.display())),
            Err(e) => (None, format!("媒体读数文件 {} 读不了：{e}", p.display())),
        },
    };
    evidence.push(where_from);
    if let Some((ms, line)) = text.as_deref().and_then(isle_core::media_log::last) {
        evidence.push(format!(
            "落盘（t={ms}）：state={} ratio={:?} line1={} line2={:?}",
            line.state.word(),
            line.ratio_pct,
            line.line1,
            line.line2
        ));
    }

    let now = match isle_win32::media::snapshot() {
        Some(np) => {
            evidence.push(format!(
                "GSMTC：status={} title={} artist={:?} album={:?} pos={:.1}s dur={:.1}s",
                np.status, np.title, np.artist, np.album, np.position, np.duration
            ));
            np
        }
        None => {
            evidence.push("GSMTC 这次没有会话说得出在放什么（`snapshot()` 返回 None）".to_string());
            return Report {
                name: "M 媒体".to_string(),
                verdict: Verdict::unverified("系统侧读不到当前曲目 —— 先在本机放一首歌再跑这一项"),
                evidence,
            };
        }
    };

    let system = system_media_of(&now);
    let text = match &text {
        Some(t) => t.as_str(),
        None => "",
    };
    let verdict = verify_rig::media::media_log_verdict(text, evidence::now_ms(), &system);
    evidence.push(format!(
        "媒体对账：{} {}",
        verdict.label(),
        detail(&verdict)
    ));
    Report {
        name: "M 媒体".to_string(),
        verdict,
        evidence,
    }
}

fn dir_of(args: &Args) -> &Path {
    args.evidence_dir.as_path()
}

fn dump(dir: &Path, name: &str, bytes: &[u8]) {
    let _ = std::fs::write(dir.join(name), bytes);
}
