//! 四条验收的编排：**取证调 `evidence`，判定调 `judge`**，这里不做任何判定。
//!
//! A–D 与 `docs/进度.md` §1 快照里那四条判据对应：
//! - A 启窗：四表面窗口都在、`isled.exe` 进程在（**不自己起进程**，起进程仍归人工）；
//! - B 玻璃活性：同一窗口两帧的像素差；
//! - C 悬停时序：`WM_MOUSEMOVE` 直投后按 25 ms 采宽，看多久到 480 / 回 192；
//! - D 读数对账：`isle_core::sysctl::mem_percent(read_memory())` 与外部给的同一时刻值比。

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
            "all" => {
                reports.push(check_a(&args));
                reports.push(check_b(&args));
                reports.push(check_c(&args));
                reports.push(check_d(&args));
            }
            other => {
                eprintln!("不认识的项 `{other}`（只认 a / b / c / d / all）");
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
        let detail = match &r.verdict {
            Verdict::Pass => "判据满足".to_string(),
            Verdict::Fail { expected, actual } => format!("期望 {expected}；实得 {actual}"),
            Verdict::Unverified { why } => format!("未核实：{why}"),
        };
        println!("{:<6}{:<8}{}", r.name, r.verdict.label(), detail);
        for line in &r.evidence {
            println!("        · {line}");
        }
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
    let ours = isle_win32::sysctl::read_memory()
        .and_then(|(avail, total)| isle_core::sysctl::mem_percent(avail, total));
    evidence.push(format!("本机读数 mem_percent = {ours:?}"));
    evidence.push(match args.mem_external {
        Some(v) => format!("外部（任务管理器）同一时刻值 = {v:.1}%"),
        None => "外部值没给（`--mem-external <百分点>`）".to_string(),
    });
    let verdict = judge::mem_verdict(ours, args.mem_external);
    Report {
        name: "D 读数".to_string(),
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
