//! 四条验收的编排：**取证调 `evidence`，判定调 `judge`，打表调 `report`**，这里不做任何判定。
//!
//! 本文件整体 `#[cfg(windows)]`：留下的是**真要桌面**的那几项。只读落盘日志的 `T 传输` 已经
//! 搬进跨平台的 [`verify_rig::report`]，Linux 上也能真跑（`check t`）。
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

use std::path::{Path, PathBuf};

use verify_rig::evidence;
use verify_rig::judge;
use verify_rig::report::{self, Report, Verdict};
use verify_rig::timing;

/// 四表面的窗口类名（GPU 上真出现的名字，见各 crate 的 `RegisterClassW`）。
pub const SURFACES: [&str; 4] = [
    "IsleDeskBarSurface",
    "IsleDeskIslandSurface",
    "IsleDeskDockSurface",
    "IsleDeskStageSurface",
];

/// 岛收起 / 展开的物理宽度（144 dpi 下 128 / 320 DIP）——与判定侧同源，不在这里写第二份。
pub use verify_rig::timing::ISLAND_REST_W;

/// 一次抓帧的结果：`Ok(帧)`，或者「为什么没成」的那一种原因。
type Shot = Result<evidence::Frame, judge::CaptureFail>;

/// 一次抓帧的账：成功写试了几次、拿到多大；失败直接把原因念出来。
///
/// 原来无论成败都只写「用了 N 次尝试」，`N` 顶到重试上限时读的人还得自己去猜是没画、
/// 还是句柄没了。六种原因各有各的下一步，证据行不替人猜。
fn shot_line(what: &str, shot: &Shot, tries: u32) -> String {
    match shot {
        Ok(f) => format!(
            "{what}抓帧：用了 {tries} 次尝试（{}×{}）",
            f.width, f.height
        ),
        Err(fail) => format!("{what}抓帧：{}", judge::capture_fail_line(*fail, tries)),
    }
}

pub struct Args {
    pub which: Vec<String>,
    pub evidence_dir: PathBuf,
    pub mem_external: Option<f64>,
    /// 顶栏读数行文件（`--readout`，缺省取 `ISLED_READOUT_LOG`）。
    pub readout_log: Option<PathBuf>,
    /// 媒体读数行文件（`--media-log`，缺省取 `ISLED_MEDIA_LOG`）。
    pub media_log: Option<PathBuf>,
    /// 传输指令行文件（`--transport-log`，缺省取 `ISLED_TRANSPORT_LOG`）。
    pub transport_log: Option<PathBuf>,
    /// ③ 时序采样文件（`--timing`）。
    pub timing: Option<PathBuf>,
    /// ③ 采样那一台的真实 dpi（`--dpi`）：采样文件没写头时补尺子，给了就压过文件头。
    pub dpi: Option<u32>,
    /// ④ 的系统侧读数快照（`--readout-system`，`isled.exe --dump-readout` 写的）。
    pub readout_system: Option<PathBuf>,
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
            "t" => reports.push(check_transport(&args)),
            "h" => reports.push(report::check_timing_with(args.timing.as_deref(), args.dpi)),
            "all" => {
                reports.push(check_a(&args));
                reports.push(check_b(&args));
                reports.push(check_c(&args));
                reports.push(check_d(&args));
                reports.push(check_media(&args));
                reports.push(check_transport(&args));
                reports.push(report::check_timing_with(args.timing.as_deref(), args.dpi));
            }
            other => {
                eprintln!("不认识的项 `{other}`（只认 a / b / c / d / m / t / h / all）");
                return 9;
            }
        }
    }
    report::print_table(&reports);
    report::write_log(&args.evidence_dir, &reports);
    report::summary_code(&reports)
}

fn check_a(args: &Args) -> Report {
    let mut evidence = Vec::new();
    let scan_pids = evidence::pids_named("isled.exe");
    evidence.push(match scan_pids.stop {
        None => format!("isled.exe 进程：{:?}", scan_pids.pids),
        // 枚举断了就照实说「没数清」，别让半截名单读成「它没在跑」。
        Some(step) => format!(
            "isled.exe 进程：{}（枚举没走完，只收到 {:?}）",
            step.label(),
            scan_pids.pids
        ),
    });
    let mut missing = Vec::new();
    // 枚举本身没走完的那一类：这时 `found` 是空的或半截，判「这个表面不在」就是冤枉它。
    let mut broke: Option<(String, Verdict)> = None;
    for class in SURFACES {
        let scan = evidence::windows_of_class(class);
        match judge::enum_guard(class, scan.complete, scan.found.len()) {
            Some(v) => {
                evidence.push(format!(
                    "{class}: {} 个窗口（枚举没走完，这一项不作数）",
                    scan.found.len()
                ));
                if broke.is_none() {
                    broke = Some((class.to_string(), v));
                }
            }
            None => {
                evidence.push(format!("{class}: {} 个窗口", scan.found.len()));
                if scan.found.is_empty() {
                    missing.push(class);
                }
            }
        }
    }
    let verdict = match broke {
        Some((_, v)) => v,
        None if missing.is_empty() => Verdict::Pass,
        // 表面缺了，但进程名单本身没数清：这时「缺 X」可能是它没起来，也可能是压根没看清。
        None => match judge::pid_guard("isled.exe", scan_pids.stop, scan_pids.pids.len()) {
            Some(v) => v,
            None => Verdict::Fail {
                expected: format!("四表面窗口都在（{}）", SURFACES.join(" / ")),
                actual: format!("缺 {}", missing.join(" / ")),
            },
        },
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
    let wait = evidence::wait_for_window("IsleDeskBarSurface", 3_000);
    evidence.push(format!(
        "等 IsleDeskBarSurface：{} 轮，其中 {} 轮枚举没走完",
        wait.rounds, wait.blind
    ));
    let hwnd = match wait.hwnd {
        Some(h) => h,
        None => {
            // 等满 3 s 没等到有两种：看清了确实没有，和那几轮根本没看清。
            let verdict = judge::wait_guard("IsleDeskBarSurface", wait.rounds, wait.blind)
                .unwrap_or_else(|| {
                    Verdict::unverified("3 s 内没等到 IsleDeskBarSurface，没帧可抓")
                });
            return Report {
                name: "B 活性".to_string(),
                verdict,
                evidence,
            };
        }
    };
    let (first, tries1) = unsafe { evidence::capture_stable(hwnd, 5) };
    evidence.push(shot_line("第一次", &first, tries1));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let (second, tries2) = unsafe { evidence::capture_stable(hwnd, 5) };
    evidence.push(shot_line("第二次", &second, tries2));
    // 「一次没抓到 / 只抓到一帧 / 两帧尺寸不同」三件事分开说，别都落进「抓帧失败」一句；
    // 没抓到的那一侧还要说清是六种原因里的哪一种。
    let size = |f: &Shot| f.as_ref().ok().map(|f| (f.width as u32, f.height as u32));
    let fail = |f: &Shot| f.as_ref().err().copied();
    let verdict = match judge::pair_guard_why(
        size(&first),
        size(&second),
        (tries1, tries2),
        (fail(&first), fail(&second)),
    ) {
        Some(v) => v,
        None => match (&first, &second) {
            (Ok(a), Ok(b)) => {
                let (w, h) = (a.width, a.height);
                match judge::frame_delta(&a.bgra, &b.bgra) {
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
        },
    };
    Report {
        name: "B 活性".to_string(),
        verdict,
        evidence,
    }
}

fn check_c(_args: &Args) -> Report {
    let mut evidence = Vec::new();
    // 先过尺子闸：`ISLAND_REST_W` / `ISLAND_EXPAND_W` 只在 144 dpi 下成立，产品是按 dpi 缩放算宽
    // 的（128 / 320 DIP）。96 dpi 的机器上岛就是 128 / 320 px，拿 480 去量永远量不上 —— 那是尺子
    // 不对，不是「岛没展开」。所以 dpi 不对就**不采也不判**，只把应然宽交出去。
    let dpi = evidence::system_dpi();
    evidence.push(match dpi {
        Some(d) => format!("系统 dpi：{d}（宽口径基准 {}）", timing::WIDTH_BASE_DPI),
        None => "系统 dpi：读不到".to_string(),
    });
    if let Some(v) = timing::dpi_guard(dpi) {
        if let Some(d) = dpi {
            let (rest, expand) = timing::island_widths(d);
            evidence.push(format!(
                "按 {d} dpi 这一台岛的宽应是 {rest} / {expand} px；本次不注入、不采样"
            ));
        }
        return Report {
            name: "C 时序".to_string(),
            verdict: v,
            evidence,
        };
    }
    let wait = evidence::wait_for_window("IsleDeskIslandSurface", 3_000);
    evidence.push(format!(
        "等 IsleDeskIslandSurface：{} 轮，其中 {} 轮枚举没走完",
        wait.rounds, wait.blind
    ));
    let hwnd = match wait.hwnd {
        Some(h) => h,
        None => {
            // 与 `check_b` 同一条：等满 3 s 不等于「窗口不存在」，盲等的那几轮不算数。
            let verdict = judge::wait_guard("IsleDeskIslandSurface", wait.rounds, wait.blind)
                .unwrap_or_else(|| Verdict::unverified("3 s 内没等到 IsleDeskIslandSurface"));
            return Report {
                name: "C 时序".to_string(),
                verdict,
                evidence,
            };
        }
    };
    // 岛的命中区在中心：坐标要打进 72 px 高的窗口内部，别贴边。
    //
    // 投之前先确认窗口还在：`SendMessageW` 对已销毁的句柄直接返回 0，与正常投递分不开，
    // 所以「注入有没有落到窗口上」只能靠这一眼。注入没落上，后面的宽度序列是静息值，
    // 会被判成「岛没展开」—— 缺数被说成产品没做到。
    if unsafe { evidence::window_width(hwnd) }.is_none() {
        return Report {
            name: "C 时序".to_string(),
            verdict: Verdict::unverified(
                "注入前窗口就没了（`GetWindowRect` 失败）：`WM_MOUSEMOVE` 一个都没送到 —— 这不是「岛没展开」",
            ),
            evidence,
        };
    }
    unsafe { evidence::mouse_move(hwnd, 96, 36) };
    let run = unsafe { evidence::sample_widths(hwnd, 24, 25) };
    evidence.push(format!(
        "展开采样（要 {} 拍，采到 {} 拍）：{:?}",
        run.asked,
        run.samples.len(),
        run.samples
    ));
    if let Some(stop) = run.stop {
        evidence.push(format!(
            "采样在第 {} 拍收手：{}",
            run.stopped_at(),
            stop.note()
        ));
    }
    // 采不满就是采集这一侧断了：已采的几拍只作证据，不当结论。
    if let Some(v) = verify_rig::timing::run_guard(&run) {
        evidence.push(
            "判定：采集不完整，本条记未核实（已采部分只作证据，不当「岛没展开」）".to_string(),
        );
        return Report {
            name: "C 时序".to_string(),
            verdict: v,
            evidence,
        };
    }
    let series = run.samples.clone();
    // 预算取判定侧那份（悬停门槛 + 展开时长 + 余量）：这里原来自带 500 ms，漏了悬停门槛，
    // 健康产品从「指针进入」起算要 540 ms 才到满宽，永远判不过 —— 见 §3 第七十批。
    // 宽口径按这一台的 dpi 换算（走到这里 dpi 必是 144，不是的闸已经交出去了）；不写死一对常数。
    let widths = verify_rig::timing::Widths::of(dpi);
    let expand = verify_rig::timing::expand_track_verdict(
        &verify_rig::timing::Track {
            kind: Some(verify_rig::timing::Seg::Expand),
            samples: series,
            seen: Vec::new(),
        },
        widths,
    );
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
    // 给了系统侧快照就只读文件 —— 与 ① 的 `--media-system` 同一条路：判定只有一份实现，
    // 离线（任何平台）与真机走的都是 `report::check_readout_against`。
    if args.readout_system.is_some() {
        return report::check_readout(
            args.readout_log.as_deref(),
            args.readout_system.as_deref(),
            args.mem_external,
        );
    }
    let snap = live_readout();
    let evidence = vec![format!(
        "系统侧：现场读（未给 `--readout-system`），t={}",
        snap.taken_ms
    )];
    report::check_readout_against(
        args.readout_log.as_deref(),
        &snap,
        args.mem_external,
        evidence,
    )
}

/// 现场拍一份系统侧读数。
///
/// 走的是 `isled.exe --dump-readout` 调的那同一批读取入口（`sysstat::power_reading` /
/// `wireless_adapters` / `volume_percent` / `sysctl::read_memory`），于是「现场判」与
/// 「离线判」的系统那一侧不是两套口径 —— 顶栏自己也是从这几个入口取数的。
fn live_readout() -> isle_core::system_readout::Snapshot {
    let power = isle_core::system_readout::Power::from_status(
        isle_win32::sysstat::power_reading().as_ref(),
    );
    let wifi =
        isle_core::system_readout::Wifi::from_probe(isle_win32::sysstat::wireless_adapters());
    let mem = isle_win32::sysctl::read_memory()
        .and_then(|(avail, total)| isle_core::sysctl::mem_percent(avail, total));
    isle_core::system_readout::Snapshot::new(
        evidence::now_ms(),
        power,
        isle_win32::sysstat::volume_percent(),
        wifi,
        mem,
    )
}

/// A–D ① 的另一半：屏上两行 / 状态 / 进度比 对同一次 GSMTC 读数。
///
/// 屏上那一侧不抓帧、不 OCR：岛自己把画出去的那两行落进 `ISLED_MEDIA_LOG`（第六十四批）。
/// 系统那一侧现场读 GSMTC，再当成一份「此刻的快照」交给跨平台报表层 —— 与离线跑
/// `--media-system` 用的是同一条判定（`report::check_media_against`），口径只有一份。
fn check_media(args: &Args) -> Report {
    let mut evidence = Vec::new();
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

    // 现场读到的系统侧就当一份「此刻的快照」交给跨平台那半段 —— 与 `--media-system` 走的
    // 是同一条判定，不许有第二套口径。
    let snap = snapshot_of(&now, evidence::now_ms());
    report::check_media_against(args.media_log.as_deref(), &snap, evidence)
}

/// GSMTC 读数 → 快照行（`isle_core::system_media::Snapshot`）。
fn snapshot_of(
    np: &isle_win32::media::NowPlaying,
    taken_ms: u64,
) -> isle_core::system_media::Snapshot {
    let opt = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    isle_core::system_media::Snapshot::new(
        taken_ms,
        isle_core::media::Playback::from_status(np.status),
        isle_core::media::Track {
            title: np.title.clone(),
            artist: opt(&np.artist),
            album: opt(&np.album),
        },
        np.position,
        np.duration,
    )
}

/// A–D ②：转调跨平台的 [`report::check_transport`] —— 这一项的证据全在落盘日志里，
/// 不需要本文件里的任何 Windows 取证。
fn check_transport(args: &Args) -> Report {
    report::check_transport(args.transport_log.as_deref(), args.media_log.as_deref())
}

fn dir_of(args: &Args) -> &Path {
    args.evidence_dir.as_path()
}

fn dump(dir: &Path, name: &str, bytes: &[u8]) {
    let _ = std::fs::write(dir.join(name), bytes);
}
