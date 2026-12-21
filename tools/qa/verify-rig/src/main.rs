//! `verify-rig` —— 把 A–D 四条实机验收做成一条命令出结论。
//!
//! ⚠️ **红线：需要桌面取证的项会接管桌面四表面**（抓窗口帧、往窗口里投 `WM_MOUSEMOVE`、读系统读数）。
//! 没有用户明确批准的**隔离桌面**，一次都不许跑 —— 所以那些项默认不带
//! `--i-approve-desktop-takeover` 时只打印用法并退出（rc 3），一个系统调用都不发。
//!
//! 例外是 `check t`（A–D ②）：它只读两分产品自己落的盘（`ISLED_TRANSPORT_LOG` /
//! `ISLED_MEDIA_LOG`），不碰桌面，因此**不要批准开关、任何平台都能跑** —— 判定逻辑得先在
//! 能跑的地方真跑过，再谈真机。
//!
//! `AUTOSTART_WRITE_ALLOWED` / `OVERLAY_ALLOWED` 两个红线常量本 crate 既不读也不写。

use std::path::PathBuf;

#[cfg(windows)]
mod run;

const APPROVE: &str = "--i-approve-desktop-takeover";

fn usage() {
    println!(
        "verify-rig —— IsleDesk 实机验收台（A 启窗 / B 玻璃活性 / C 悬停时序 / D 读数对账）\n\
         \n\
         ⚠️ 此程序会接管桌面四表面：抓窗口帧、向窗口投 WM_MOUSEMOVE、读系统读数。\n\
         只在用户明确批准的隔离桌面上运行；在用户自己正在用的桌面上运行会干扰输入与截图。\n\
         \n\
         用法：\n\
           verify-rig --list                 只列四条验收的判据，不碰系统\n\
           verify-rig check <a|b|c|d|m|t|h|all> {APPROVE} [--evidence-dir DIR] [--mem-external PCT]\n\
                                     [--readout 路径] [--readout-system 路径] [--media-log 路径]\n\
                                     [--media-system 路径] [--transport-log 路径] [--timing 路径]\n\
         \n\
         参数：\n\
           --evidence-dir DIR   证据目录（默认 .\\verify-rig-evidence），写 *.bgra 帧与 verify-rig.log\n\
           --mem-external PCT   D 项对账用：任务管理器同一时刻的内存百分比\n\
           --readout 路径       D 项对账用：顶栏读数行文件（缺省取环境变量 ISLED_READOUT_LOG）\n\
           --media-log 路径     M 项与 T 项对账用：媒体读数行文件（缺省取环境变量 ISLED_MEDIA_LOG）\n\
           --readout-system 路径 D 项对账用：系统侧读数快照（真机上 `isled.exe --dump-readout <路径>` 写的）；\n\
                                给了它，D 项就只读文件、不再现场读电量 / 音量 / 无线 / 内存，也就不需要批准开关\n\
           --media-system 路径  M 项对账用：系统侧快照行文件（真机上 `isled.exe --dump-media <路径>` 写的）；\n\
                                给了它，M 项就只读文件、不再现场读 GSMTC，也就不需要批准开关\n\
           --transport-log 路径 T 项对账用：传输指令行文件（缺省取环境变量 ISLED_TRANSPORT_LOG）\n\
           --timing 路径        H 项对账用：③ 的时序采样文件（`seg=…` 分段 + `t=… w=…` 拍 + `t=… e=…` 见证）\n\
         \n\
         退出码：0 全 PASS / 3 有 UNVERIFIED（没测到）/ 4 有 FAIL / 9 用法错\n\
         \n\
         未验：a / b / c / m 一次、d 的现场读一次都没在 Windows 上跑过（无隔离桌面），见 docs/进度.md 第二十五批；
         t / h 已在本机能跑的地方真跑过（构造的日志分别出 PASS / FAIL / 未核实），但没吃过真机数据。"
    );
}

fn list() {
    println!(
        "A 启窗   ：四表面窗口（IsleDeskBarSurface / Island / Dock / Stage）都在、isled.exe 进程在"
    );
    println!("B 活性   ：同一窗口两帧的像素差 —— changed_px >= 1419 且 max_delta >= 64（阈值见 judge.rs）");
    println!(
        "M 媒体   ：岛屏上两行 / 状态词 / 进度比 对系统侧同一时刻读数；四项逐项比，行龄 <= 3.5 s；\
         屏上那一侧读 --media-log（缺省 ISLED_MEDIA_LOG）里 t <= 快照时刻的最后一条完整行，\
         系统那一侧现场读 GSMTC，或读 --media-system 给的快照行（给了就只读文件，任何平台能跑）"
    );
    println!("C 时序   ：WM_MOUSEMOVE 直投后按 25 ms 采宽，<= 500 ms 到 480 px 算过；收回需真 WM_MOUSELEAVE，未核实");
    println!(
        "T 传输   ：岛上三枚按钮按下去播放器动没动 —— 取 --transport-log 里最后一次 accepted 的指令（t），\
         与 --media-log 里点前最后一行比：点后 2 s 内状态词 / 曲目变了、或进度退回才算控制住；\
         进度往前走不算（那只是时间在过）。两份缺省取 ISLED_TRANSPORT_LOG / ISLED_MEDIA_LOG"
    );
    println!(
        "H 时序   ：③ 的四条 —— 展开到位 / 收回到位 / 快速划过不展开 / 短暂划出不收起。\
         输入是 --timing 给的采样文件：`seg=expand|collapse|sweep|blip` 分段，段内 `t=… w=…` 是\
         25 ms 一拍宽度，`t=… e=enter|leave` 是岛自己看见指针进出的见证（没有见证的「宽度没变」\
         判未核实 — 指针可能压根没进去）。不碰桌面，任何平台能跑"
    );
    println!(
        "D 读数   ：① 内存 —— 本机读数与本机 --mem-external 值比，|差| <= 3.0 pp；\
         ② 顶栏三读数 —— 电量 / 音量 / Wi-Fi 对系统侧同一时刻读数，屏上那一侧读 --readout\
         （缺省 ISLED_READOUT_LOG）里的最后一行，行龄按互比的时刻算 <= 2 s；\
         系统那一侧现场读，或读 --readout-system 给的快照行（给了就只读文件，任何平台能跑）"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        usage();
        return;
    }
    if args.iter().any(|a| a == "--list") {
        list();
        return;
    }
    if args.first().map(String::as_str) != Some("check") {
        eprintln!("只认 `--list` 与 `check <a|b|c|d|m|t|h|all>`，其余一律拒绝执行。");
        usage();
        std::process::exit(9);
    }
    // 项名只取 `check` 之后、第一个 `--选项` 之前的那几个词。原先写的是 `filter` 把
    // `--` 开头的都滤掉，于是 `--transport-log /tmp/x` 的值 `/tmp/x` 也被当成项名
    // （`不认识的项`，rc 9）—— 只要带任何带值选项就一次都跑不起来。
    let which: Vec<String> = args
        .iter()
        .skip(1)
        .take_while(|a| !a.starts_with("--"))
        .flat_map(|a| a.split(',').map(|s| s.to_ascii_lowercase().to_string()))
        .collect();
    let evidence_dir = arg_value(&args, "--evidence-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("verify-rig-evidence"));
    let mem_external = arg_value(&args, "--mem-external").and_then(|v| v.parse::<f64>().ok());
    let readout_log = arg_value(&args, "--readout")
        .map(PathBuf::from)
        .or_else(isle_core::readout::log_path);
    let media_log = arg_value(&args, "--media-log")
        .map(PathBuf::from)
        .or_else(isle_core::media_log::log_path);
    let transport_log = arg_value(&args, "--transport-log")
        .map(PathBuf::from)
        .or_else(isle_core::transport_log::log_path);
    let media_system = arg_value(&args, "--media-system").map(PathBuf::from);
    let readout_system = arg_value(&args, "--readout-system").map(PathBuf::from);
    let timing_log = arg_value(&args, "--timing").map(PathBuf::from);

    // 只有真要桌面的项才拦批准开关：`t` 读两个文件就出结论，把它也拦下来等于让一条
    // 能跑的验收永远没有执行机会。
    let mut needs_desktop = false;
    for w in &which {
        match verify_rig::report::needs_desktop_with(
            w,
            media_system.is_some(),
            readout_system.is_some(),
        ) {
            Some(true) => needs_desktop = true,
            Some(false) => {}
            None => {
                eprintln!("不认识的项 `{w}`（只认 a / b / c / d / m / t / h / all）");
                std::process::exit(9);
            }
        }
    }
    if needs_desktop && !args.iter().any(|a| a == APPROVE) {
        eprintln!(
            "拒绝执行：缺 `{APPROVE}`。\n\
             这一项会在当前桌面上抓帧、投消息、读系统读数；没有你当面的批准，一次都不跑。\n\
             确认在隔离桌面上之后再带上这个开关。（只读日志的 `check t` / `check h`、带 `--media-system` 的 `check m` 与带 `--readout-system` 的 `check d` 不需要它。）"
        );
        std::process::exit(3);
    }

    #[cfg(windows)]
    {
        let code = run::go(run::Args {
            which,
            evidence_dir,
            mem_external,
            readout_log,
            media_log,
            transport_log,
            timing: timing_log,
            readout_system,
        });
        std::process::exit(code);
    }
    #[cfg(not(windows))]
    {
        if needs_desktop {
            eprintln!(
                "这一项只有 Windows 上才有取证能力（抓帧 / 枚举窗口 / 读系统读数）。\n\
                 只读日志的项在任何平台都能跑：
                 `verify-rig check t --transport-log <路径> --media-log <路径>`、
                 `verify-rig check h --timing <路径>`、
                 `verify-rig check m --media-log <路径> --media-system <快照路径>`、
                 `verify-rig check d --readout <读数行> --readout-system <快照路径> [--mem-external <百分点>]`。"
            );
            std::process::exit(2);
        }
        let paths = verify_rig::report::LogPaths {
            transport: transport_log,
            media: media_log,
            media_system,
            timing: timing_log,
            readout: readout_log,
            readout_system,
        };
        match verify_rig::report::run_log_checks(&which, &paths, mem_external, &evidence_dir) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(9);
            }
        }
    }
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == key {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{key}=")) {
            return Some(rest.to_string());
        }
    }
    None
}
