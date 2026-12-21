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
           verify-rig compose --beats <拍文件> --hover-log <ISLED_HOVER_LOG 文件> [--windows <窗口文件>] [--out <采样文件>]\n\
                                     （四个参数缺一不可；先声明窗口，再合成）\n\
           verify-rig cursor --script <路径文件> --rect <x,y,w,h> [--product-hover <见证文件>] [--tol 50]\n\
                                     （③ 的指针那一半：按几何算该看见哪些进出，再与产品见证对账）\n\
           verify-rig collect --script <路径文件> --beats-out <拍文件> --windows-out <窗口文件>\n\
                                     {APPROVE} [--period 25]\n\
                                     （③ 的采集器：挪真光标、按周期量宽；只有 Windows 能跑）\n\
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
         cursor（③ 的指针那一半）：把脚本化的指针路径（`seg=… base=… t=… x=… y=…`）按岛体矩形\n\
         逐毫秒算一遍 —— 这一段按几何该看见哪几个 enter / leave。给了 `--product-hover` 就与产品\n\
         `ISLED_HOVER_LOG` 对账：对不上判未核实（rc 3），因为「指针没送进窗口」与「岛没收到」\n\
         在这一层分不出来。几何算出来的行**不许**拿去喂 compose 合成采样，那会把\n\
         「采集器认为指针进去了」冒充成「岛看见了」。不碰桌面，任何平台能跑。\n\
         \n\
         collect（③ 的采集器，只有 Windows 能跑）：按脚本把光标一格一格挪过去、每 25 ms 量一次
\
         岛体宽度，落两个文件 —— 宽度拍（`t=<绝对毫秒>\tw=<像素>`）与段窗口（`seg=… from=… to=…`），
\
         正是 compose 与 check h 吃的那两种输入。`t=` 取真钟不取计划表；某个动作迟到超过两拍
\
         就中止，一个文件都不写（少半截的证据比没有证据更危险）。`--period` 默认 25 ms。
\
         这一条会在用户桌面上真挪光标，所以缺 `{APPROVE}` 直接退 3；在 Linux 上只解脚本、编时间表，
\
         然后退 2（没有 Win32 就没有 SetCursorPos）。\n\
         \n\
         compose（③ 的采样文件从哪来）：宽度拍与见证都是**绝对**毫秒，采样文件的 `t=` 是段内\n\
         相对 —— 换算在这里做，不靠手抄。见证只取落在本窗口内的行，窗口外的一律丢弃并计数，\n\
         缺见证的段不补造（判官照旧判未核实）。不碰桌面，任何平台能跑。\n\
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
    if args.first().map(String::as_str) == Some("compose") {
        std::process::exit(compose_cli(&args));
    }
    if args.first().map(String::as_str) == Some("cursor") {
        std::process::exit(cursor_cli(&args));
    }
    if args.first().map(String::as_str) == Some("collect") {
        std::process::exit(collect_cli(&args));
    }
    if args.first().map(String::as_str) != Some("check") {
        eprintln!(
            "只认 `--list`、`check <a|b|c|d|m|t|h|all>`、`compose`、`cursor` 与 `collect`，其余一律拒绝执行。"
        );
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

/// `compose`：把绝对时刻的宽度拍与产品 `ISLED_HOVER_LOG` 的见证合成一份采样文件。
///
/// 不碰桌面、不查环境变量（三个输入都必须显式给路径），任何平台都能跑：这一步是取证之后的
/// 记账，混进「读哪个环境变量」只会让同一份原始流在两台机器上合出两份文件。
fn compose_cli(args: &[String]) -> i32 {
    let (Some(beats), Some(hover), Some(windows), Some(out)) = (
        arg_value(args, "--beats"),
        arg_value(args, "--hover-log"),
        arg_value(args, "--windows"),
        arg_value(args, "--out"),
    ) else {
        eprintln!(
            "用法：verify-rig compose --beats <拍文件> --hover-log <见证文件> --windows <窗口文件> --out <采样文件>\n\
             \n\
             拍文件   每行 `t=<绝对毫秒>\tw=<像素>`（宽度采样器原本怎么采就怎么写）\n\
             见证文件 产品 `ISLED_HOVER_LOG` 的原文件，每行 `t=<绝对毫秒>\te=enter|leave`\n\
             窗口文件 每行 `seg=<expand|collapse|sweep|blip>\tfrom=<绝对毫秒>\tto=<绝对毫秒>`，\n\
                      按时刻升序、互不重叠、段名不重复；左闭右开\n\
             采样文件 段内相对毫秒，直接喂 `check h --timing <它>`\n\
             \n\
             退出码：0 写出 / 2 输入解不开 / 9 缺参数"
        );
        return 9;
    };
    let read = |p: &str| match std::fs::read_to_string(p) {
        Ok(s) => Ok(s),
        Err(e) => Err(format!("读不了 `{p}`：{e}")),
    };
    let (beats_raw, hover_raw, windows_raw) = match (read(&beats), read(&hover), read(&windows)) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let beats = match verify_rig::compose::parse_beats(&beats_raw) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("拍文件有问题：{e}");
            return 2;
        }
    };
    let windows = match verify_rig::compose::parse_windows(&windows_raw) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("窗口文件有问题：{e}");
            return 2;
        }
    };
    // 见证那一侧用产品自己的解析器：坏行怎么处理，两侧不能有两种口径。
    let seen = isle_core::hover_log::entries(&hover_raw);
    let composed = match verify_rig::compose::compose(&beats, &seen, &windows) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("合不出来：{e}");
            return 2;
        }
    };
    if let Err(e) = std::fs::write(&out, &composed.text) {
        eprintln!("写不了 `{out}`：{e}");
        return 2;
    }
    println!(
        "OK 写出 {out}：拍 {} / 见证 {} / 窗口 {}",
        beats.len(),
        seen.len(),
        windows.len()
    );
    for note in &composed.notes {
        println!("  附注：{note}");
    }
    0
}

/// `cursor`：按几何算这一段该看见哪些进出，并与产品 `ISLED_HOVER_LOG` 对账。
///
/// 不碰桌面、不查环境变量：脚本与矩形都必须显式给。退出码 0 对账一致（没给见证文件时即
/// 「算完了」）/ 2 输入解不开 / 3 对不上（未核实）/ 9 缺参数。
///
/// 对不上为什么不是 4：产品少写一行，可能是采集器没把指针送进窗口，也可能是岛没收到消息，
/// 这一层分不出来；判失败等于把采集器自己的毛病记到产品账上。
fn cursor_cli(args: &[String]) -> i32 {
    let (Some(script), Some(rect_text)) = (arg_value(args, "--script"), arg_value(args, "--rect"))
    else {
        eprintln!(
            "用法：verify-rig cursor --script <路径文件> --rect <x,y,w,h> [--product-hover <见证文件>] [--tol 50]\n\
             \n\
             路径文件 每行 `seg=<expand|collapse|sweep|blip>\tbase=<绝对毫秒>\tt=<段内毫秒>\tx=<像素>\ty=<像素>`，\n\
                      四个键顺序无关；`base=` 只在段首写（缺省 0），`t=` 不倒退，段与段按 `base+t` 的绝对刻度不重叠\n\
             矩形     岛体在屏幕上的物理像素矩形，右开下开（与 GetWindowRect 同坐标）\n\
             见证文件 产品 `ISLED_HOVER_LOG` 的原文件；给了就对账，段外的行丢弃并计数\n\
             容差     默认 50 ms（两拍），只影响配对，不改任何一行的时刻\n\
             \n\
             几何算出来的行只用于对账，不许喂 `compose` 合成采样文件。\n\
             退出码：0 算完（或对账一致） / 2 输入解不开 / 3 对不上（未核实） / 9 缺参数"
        );
        return 9;
    };
    let tol = match arg_value(args, "--tol") {
        None => verify_rig::cursor::DEFAULT_SKEW_MS,
        Some(v) => match v.parse::<u64>() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("--tol `{v}` 不是非负整数：{e}");
                return 9;
            }
        },
    };
    let rect = match verify_rig::cursor::Rect::parse(&rect_text) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("矩形有问题：{e}");
            return 2;
        }
    };
    let script_raw = match std::fs::read_to_string(&script) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("读不了 `{script}`：{e}");
            return 2;
        }
    };
    let paths = match verify_rig::cursor::parse_paths(&script_raw) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("路径文件有问题：{e}");
            return 2;
        }
    };
    let product: Option<Vec<isle_core::hover_log::Line>> = match arg_value(args, "--product-hover")
    {
        None => None,
        Some(p) => match std::fs::read_to_string(&p) {
            Ok(text) => Some(verify_rig::cursor::product_lines(&text)),
            Err(e) => {
                eprintln!("读不了 `{p}`：{e}");
                return 2;
            }
        },
    };
    let mut total = verify_rig::cursor::CrossCheck::default();
    for path in &paths {
        let cur = verify_rig::cursor::crossings(path, rect);
        println!(
            "段 {}（base {}，{} → {} ms）：几何见证 {} 条{}",
            path.seg.name(),
            path.base_ms,
            path.points.first().map(|p| p.at_ms).unwrap_or(0),
            path.span_ms(),
            cur.len(),
            if cur.is_empty() {
                String::new()
            } else {
                format!(
                    "（{}）",
                    cur.iter()
                        .map(|l| format!("{}@{}", l.what.word(), l.at_ms))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            }
        );
        if let Some(product) = &product {
            let (dropped, rel) = verify_rig::cursor::product_relative(
                product,
                path.base_ms,
                path.start_ms(),
                path.span_ms(),
            );
            let cc = verify_rig::cursor::cross_check(&cur, &rel, tol);
            println!("  对账：{}（段外产品行 {dropped} 条丢弃）", cc.summary());
            total.agreed += cc.agreed;
            total.max_skew_ms = total.max_skew_ms.max(cc.max_skew_ms);
            total.only_cursor.extend(cc.only_cursor);
            total.only_product.extend(cc.only_product);
        }
    }
    if product.is_none() {
        println!("OK 只算了几何见证；要对账请给 --product-hover（产品 ISLED_HOVER_LOG）");
        return 0;
    }
    println!("合计：{}", total.summary());
    if total.clean() {
        0
    } else {
        3
    }
}

/// `collect`：③ 的采集器 —— 把脚本编成时间表，再在真桌面上挪光标、按周期量宽。
///
/// 参数解不开 / 脚本解不开 / 编不出时间表 → 2；缺批准开关 → 3；缺参数 → 9；采完 → 0。
///
/// 这一条与 `cursor` 分工：`cursor` 只算「按几何该看见什么」并可对账（不碰桌面，任何平台）；
/// `collect` 是那个「谁去动光标」（只有 Windows 有 `SetCursorPos`）。
fn collect_cli(args: &[String]) -> i32 {
    let (Some(script), Some(beats_out), Some(windows_out)) = (
        arg_value(args, "--script"),
        arg_value(args, "--beats-out"),
        arg_value(args, "--windows-out"),
    ) else {
        eprintln!(
            "用法：verify-rig collect --script <路径文件> --beats-out <拍文件> --windows-out <窗口文件> {APPROVE} [--period 25]\n\
             \n\
             路径文件   每行 `seg=<expand|collapse|sweep|blip>\tbase=<绝对毫秒>\tt=<段内毫秒>\tx=<像素>\ty=<像素>`，\n\
                        与 `cursor` 同一个脚本格式；`base=` 必填（段内毫秒要落到 GetTickCount64 上）\n\
             拍文件     宽度拍，`t=<绝对毫秒>\tw=<像素>`，喂 `compose --beats`\n\
             窗口文件   段窗口，`seg=<名>\tfrom=<绝对毫秒>\tto=<绝对毫秒>`，喂 `compose --windows`\n\
             周期       默认 25 ms（与真机实测口径同一套），允许 5…1000 ms\n\
             \n\
             只有 Windows 能跑：Linux 上会解脚本、编时间表、打出来，然后退 2。\n\
             缺 `{APPROVE}` 退 3 —— 这一条会在桌面上真挪光标。\n\
             退出码：0 采完 / 2 输入或环境解不开 / 3 没批准 / 9 缺参数"
        );
        return 9;
    };
    let period = match arg_value(args, "--period") {
        None => verify_rig::collect::DEFAULT_PERIOD_MS,
        Some(v) => match v.parse::<u32>() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("--period `{v}` 不是非负整数：{e}");
                return 9;
            }
        },
    };
    let script_raw = match std::fs::read_to_string(&script) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("读不了 `{script}`：{e}");
            return 2;
        }
    };
    let paths = match verify_rig::cursor::parse_paths(&script_raw) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("路径文件有问题：{e}");
            return 2;
        }
    };
    let plan = match verify_rig::collect::plan(&paths, period) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("编不出时间表：{e}");
            return 2;
        }
    };
    println!("计划：{}", plan.summary());
    for w in &plan.windows {
        println!("  段 {}：{}…{}", w.seg.name(), w.from_ms, w.to_ms);
    }
    collect_desktop(&plan, &beats_out, &windows_out, args)
}

#[cfg(windows)]
fn collect_desktop(
    plan: &verify_rig::collect::Plan,
    beats_out: &str,
    windows_out: &str,
    args: &[String],
) -> i32 {
    if !args.iter().any(|a| a == APPROVE) {
        eprintln!(
            "拒绝执行：缺 `{APPROVE}`。这一条会在桌面上真挪光标、按 25 ms 量宽，\
             只在用户明确批准的隔离桌面上跑。"
        );
        return 3;
    }
    // 坐标是屏幕物理像素：不先声明 DPI 感知，SetCursorPos 拿到的是被缩放过的虚拟坐标，
    // 移到「岛中心」实际落在别处 —— 几何对账会把它记成「岛体矩形或坐标不对」。
    verify_rig::evidence::dpi_aware();
    let Some(hwnd) = verify_rig::evidence::wait_for_window("IsleDeskIslandSurface", 3_000) else {
        eprintln!("3 秒内没找到 `IsleDeskIslandSurface`：isled 没起来，或者岛不在这个桌面上");
        return 2;
    };
    let mut probe = verify_rig::collect::DesktopProbe::new(hwnd);
    let got = match verify_rig::collect::run(plan, &mut probe) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("采集中止：{e}");
            return 2;
        }
    };
    for (path, text) in [(beats_out, &got.beats), (windows_out, &got.windows)] {
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("写不了 `{path}`：{e}");
            return 2;
        }
    }
    println!("{}", got.summary.line());
    println!("拍文件 `{beats_out}` / 窗口文件 `{windows_out}`");
    println!(
        "下一步：verify-rig compose --beats {beats_out} --hover-log <ISLED_HOVER_LOG 文件> \
         --windows {windows_out} --out <采样文件>，再 verify-rig check h --timing <采样文件>"
    );
    0
}

#[cfg(not(windows))]
fn collect_desktop(
    plan: &verify_rig::collect::Plan,
    _beats_out: &str,
    _windows_out: &str,
    _args: &[String],
) -> i32 {
    eprintln!(
        "这一台不是 Windows：没有 SetCursorPos，驱动不了真光标。计划已解出并校验过（{} 段 / {} 步）；\
         要采就去隔离的那台 Windows 上跑，离线那一半用 `cursor`。",
        plan.windows.len(),
        plan.steps.len()
    );
    2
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
