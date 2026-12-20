//! `verify-rig` —— 把 A–D 四条实机验收做成一条命令出结论。
//!
//! ⚠️ **红线：这个二进制会接管桌面四表面**（抓窗口帧、往窗口里投 `WM_MOUSEMOVE`、读系统读数）。
//! 没有用户明确批准的**隔离桌面**，一次都不许跑 —— 所以默认不带 `--i-approve-desktop-takeover`
//! 时它只打印用法并退出（rc 3），一个系统调用都不发。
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
           verify-rig check <a|b|c|d|m|all> {APPROVE} [--evidence-dir DIR] [--mem-external PCT]\n\
                                     [--readout 路径] [--media-log 路径]\n\
         \n\
         参数：\n\
           --evidence-dir DIR   证据目录（默认 .\\verify-rig-evidence），写 *.bgra 帧与 verify-rig.log\n\
           --mem-external PCT   D 项对账用：任务管理器同一时刻的内存百分比\n\
           --readout 路径       D 项对账用：顶栏读数行文件（缺省取环境变量 ISLED_READOUT_LOG）\n\
           --media-log 路径     M 项对账用：媒体读数行文件（缺省取环境变量 ISLED_MEDIA_LOG）\n\
         \n\
         退出码：0 全 PASS / 3 有 UNVERIFIED（没测到）/ 4 有 FAIL / 9 用法错\n\
         \n\
         未验：本二进制一次都没在 Windows 上跑过（无 link.exe、无隔离桌面），见 docs/进度.md 第二十五批。"
    );
}

fn list() {
    println!(
        "A 启窗   ：四表面窗口（IsleDeskBarSurface / Island / Dock / Stage）都在、isled.exe 进程在"
    );
    println!("B 活性   ：同一窗口两帧的像素差 —— changed_px >= 1419 且 max_delta >= 64（阈值见 judge.rs）");
    println!(
        "M 媒体   ：岛屏上两行 / 状态词 / 进度比 对 GSMTC 同一时刻读数；四项逐项比，行龄 <= 3.5 s；\
         屏上那一侧读 --media-log（缺省 ISLED_MEDIA_LOG）里的最后一条完整行"
    );
    println!("C 时序   ：WM_MOUSEMOVE 直投后按 25 ms 采宽，<= 500 ms 到 480 px 算过；收回需真 WM_MOUSELEAVE，未核实");
    println!(
        "D 读数   ：① 内存 —— isle_core::sysctl::mem_percent 与本机 --mem-external 值比，|差| <= 3.0 pp；\
         ② 顶栏三读数 —— 电量 / 音量 / Wi-Fi 对 GetSystemPowerStatus / Core Audio / GetAdaptersAddresses，\
         屏上那一侧读 --readout（缺省 ISLED_READOUT_LOG）里的最后一行，行龄 <= 2 s"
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
        eprintln!("只认 `--list` 与 `check <a|b|c|d|m|all>`，其余一律拒绝执行。");
        usage();
        std::process::exit(9);
    }
    if !args.iter().any(|a| a == APPROVE) {
        eprintln!(
            "拒绝执行：缺 `{APPROVE}`。\n\
             这个程序会在当前桌面上抓帧、投消息；没有你当面的批准，一次都不跑。\n\
             确认在隔离桌面上之后再带上这个开关。"
        );
        std::process::exit(3);
    }

    let which: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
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

    #[cfg(windows)]
    {
        let code = run::go(run::Args {
            which,
            evidence_dir,
            mem_external,
            readout_log,
            media_log,
        });
        std::process::exit(code);
    }
    #[cfg(not(windows))]
    {
        let _ = (which, evidence_dir, mem_external, readout_log, media_log);
        eprintln!(
            "这条命令只有 Windows 上才有取证能力（抓帧 / 枚举窗口 / 读系统读数）。\n\
             判定逻辑本身是纯函数，已在 Linux 上单测：`cargo test -p verify-rig`。"
        );
        std::process::exit(2);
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
