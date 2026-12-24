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

use verify_rig::report::{pad_cols, text_cols, wrap_cols, NAME_COLS, TABLE_COLS};
use verify_rig::{say, sayf};

#[cfg(windows)]
mod run;

const APPROVE: &str = "--i-approve-desktop-takeover";

/// 一行显示宽超了 `cols` 就按显示列折开，续行沿用这一行原有的前导空格。
///
/// 用法正文里那段「用法：」是手写对齐的（续行靠 37 个空格怼到参数列），不能整段重排；
/// 但正文段落是自然语言，控制台按 80/120 列硬折会从中间断词、续行顶格，看着像另起一段。
/// 所以只对「本来就超宽」的行动手：够窄的行一个字节都不碰。
fn wrap_block(text: &str, cols: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if text_cols(line) <= cols {
            out.push(line.to_string());
            continue;
        }
        let indent = line.chars().take_while(|c| *c == ' ').count();
        let body = &line[indent..];
        // 缩进再深也不许把可用宽度压没（一行两三个字），所以缩进封顶到半宽。
        // 首行也用封顶后的缩进：原缩进 90 列的行硬留 90 列，折出来还是 140 列。
        let hang = indent.min(cols / 2);
        let avail = (cols - hang).max(20);
        for part in wrap_cols(body, avail) {
            out.push(format!("{}{}", " ".repeat(hang), part));
        }
    }
    out
}

/// 一条验收说明的成品行：标签补到 `NAME_COLS` 列、后接「：」，说明按显示列折到 `TABLE_COLS`，
/// 续行缩进到说明起始那一列（不然第二行顶到最左，一条像两条）。
fn entry_lines(tag: &str, body: &str) -> Vec<String> {
    let mut head = pad_cols(tag, NAME_COLS);
    head.push('：');
    let hang = text_cols(&head);
    let avail = (TABLE_COLS - hang).max(20);
    let mut out: Vec<String> = Vec::new();
    for (i, part) in wrap_cols(body, avail).iter().enumerate() {
        if i == 0 {
            out.push(format!("{head}{part}"));
        } else {
            out.push(format!("{}{}", " ".repeat(hang), part));
        }
    }
    out
}

fn usage() {
    for line in wrap_block(&usage_text(), TABLE_COLS) {
        say!("{line}");
    }
}

/// 用法正文。**不要**在这里手数空格对齐：超宽的行交给 [`wrap_block`]。
fn usage_text() -> String {
    format!(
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
                                     [--dpi 120]（③ 采样那一台的真实 dpi，采样文件没写头时补尺子）\n\
           verify-rig compose --beats <拍文件> --hover-log <ISLED_HOVER_LOG 文件> --windows <窗口文件> --out <采样文件>\n\
                                     （四个参数缺一不可；先声明窗口，再合成）\n\
           verify-rig cursor --script <路径文件> --rect <x,y,w,h> [--product-hover <见证文件>] [--tol 50]\n\
                                     （③ 的指针那一半：按几何算该看见哪些进出，再与产品见证对账）\n\
           verify-rig collect --script <路径文件> --beats-out <拍文件> --windows-out <窗口文件>\n\
                                     {APPROVE} [--period 25]\n\
                                     （③ 的采集器：挪真光标、按周期量宽；只有 Windows 能跑）\n\
           verify-rig drill [--script <路径文件> | --rect <x,y,w,h> [--segs …] [--base 1000] [--park left|right]]
                                     --hover-log <ISLED_HOVER_LOG 文件>
                                     （--evidence-dir <目录> | --beats-out <拍文件> --windows-out <窗口文件> --timing-out <采样文件>）
                                     {APPROVE} [--period 25] [--lead 1500] [--tol 50] [--script-out <生成脚本写到哪>]
                                     （③ 的一键演练：脚本可选现场生成 → 重定基线 → 采集 → 清场 → 回读 → 对账 → 合成 → check h）\n\
           verify-rig script --rect <x,y,w,h> [--segs expand,collapse,sweep,blip] [--base 1000]\n\
                                     [--park left|right] [--out <路径文件>]\n\
                                     （③ 的路径脚本生成器：坐标与 base= 由矩形和段长推出来，生成即自检）\n\
           verify-rig screen                  打印自动取屏取到的那块屏（矩形 / 来源 / 取不到的原因）\n\
                                     （真机第一眼核对用；不抓屏、不发消息。取不到退 2）\n\
         \n\
         参数：\n\
           --evidence-dir DIR   证据目录。`check` 写 *.bgra 帧与 verify-rig.log（默认 .\\verify-rig-evidence）；\n\
                                `drill` 给这一个目录就按固定名字写全这一趟的产物 + index.txt 清单\n\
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
         退出码：0 全 PASS / 3 有 UNVERIFIED（没测到）/ 4 有 FAIL /\n\
         9 用法错（缺参数 / 等号后面空着 / 认不出的开关 / 同一个开关给了两遍 / 多出来的位置参数 / 数值参数不认识或超范围 / 互斥选项同给）\n\
         \n\
         认不出的开关不退让：任何子命令收到不在自己名单里的 `--x` 都当场退 9、点名是哪个，\n\
         不会静默当成「这个开关没给」。`--x <值>` 与 `--x=<值>` 两种写法都认。\n\
         等号后面空着也退 9：`--rect=` 里的空串要走到解矩形、`--out=` 要走到落盘那一刻才炸，\n\
         报出来的是「实得 \"\"」「写不了 ``」，看着像报错本身坏了，看不出是没给值。\n\
         同一个开关给两遍也退 9：取值开关只读第一份，第二份起会被静默丢掉，不说清就等于改错了也不知道。\n\
         多出来的位置参数也退 9：compose / cursor / collect / drill / script 的值只能挂在开关上，\n\
         裸写的 `864,0,192,36` 没人认领，只会被丢掉。\n\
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
         然后退 2（没有 Win32 就没有 SetCursorPos）。批准开关没有值，只认原样那一个词：写成
\
         `{APPROVE}=1` 不算批准，分派之前就退 9 并说明是那截等号挡的。\n\
         \n\
         drill（③ 的一键演练，只有 Windows 能跑）：把 collect → compose → check h 串成一条。脚本里的
\
         `base=` 是绝对刻度（GetTickCount64），手写必然过期，所以先按「现在 + `--lead`（默认 1500 ms）」
\
         整体平移，段与段的间隔一个不改。采完先把指针挪到岛体下方（`--rect` 给的矩形下缘再 40 px），
\
         等 800 ms 量一次静息宽 —— 回到 192 才算收干净；采集中止也走这一步，中止不等于桌面干净。
\
         然后回读自检（刚落盘的拍与窗口必须能被 compose 原样读回）、读见证、合成，最后交 `check h`
\
         同一套判定打表。每个阶段各留一行账，卡在哪一步当场点名。\n\
         \n\
         compose（③ 的采样文件从哪来）：宽度拍与见证都是**绝对**毫秒，采样文件的 `t=` 是段内\n\
         相对 —— 换算在这里做，不靠手抄。见证只取落在本窗口内的行，窗口外的一律丢弃并计数，\n\
         缺见证的段不补造（判官照旧判未核实）。不碰桌面，任何平台能跑。\n\
         \n\
         未验：a / b / c / m 一次、d 的现场读一次都没在 Windows 上跑过（无隔离桌面），见 docs/进度.md 第二十五批；
         t / h 已在本机能跑的地方真跑过（构造的日志分别出 PASS / FAIL / 未核实），但没吃过真机数据。"
    )
}

/// 七条判据的标签与说明。标签补列与折行都交 [`entry_lines`]。
fn list_entries() -> [(&'static str, &'static str); 7] {
    [
        (
            "A 启窗",
            "四表面窗口（IsleDeskBarSurface / Island / Dock / Stage）都在、isled.exe 进程在",
        ),
        (
            "B 活性",
            "同一窗口两帧的像素差 —— changed_px >= 1419 且 max_delta >= 64（阈值见 judge.rs）",
        ),
        (
            "M 媒体",
            "岛屏上两行 / 状态词 / 进度比 对系统侧同一时刻读数；四项逐项比，行龄 <= 3.5 s；\
             屏上那一侧读 --media-log（缺省 ISLED_MEDIA_LOG）里 t <= 快照时刻的最后一条完整行，\
             系统那一侧现场读 GSMTC，或读 --media-system 给的快照行（给了就只读文件，任何平台能跑）",
        ),
        (
            "C 时序",
            "WM_MOUSEMOVE 直投后按 25 ms 采宽，<= 500 ms 到 480 px 算过；收回需真 WM_MOUSELEAVE，未核实",
        ),
        (
            "T 传输",
            "岛上三枚按钮按下去播放器动没动 —— 取 --transport-log 里最后一次 accepted 的指令（t），\
             与 --media-log 里点前最后一行比：点后 2 s 内状态词 / 曲目变了、或进度退回才算控制住；\
             进度往前走不算（那只是时间在过）。两份缺省取 ISLED_TRANSPORT_LOG / ISLED_MEDIA_LOG",
        ),
        (
            "H 时序",
            "③ 的四条 —— 展开到位 / 收回到位 / 快速划过不展开 / 短暂划出不收起。\
             输入是 --timing 给的采样文件：`seg=expand|collapse|sweep|blip` 分段，段内 `t=… w=…` 是 \
             25 ms 一拍宽度，`t=… e=enter|leave` 是岛自己看见指针进出的见证（没有见证的「宽度没变」\
             判未核实 — 指针可能压根没进去）。不碰桌面，任何平台能跑",
        ),
        (
            "D 读数",
            "① 内存 —— 本机读数与本机 --mem-external 值比，|差| <= 3.0 pp；\
             ② 顶栏三读数 —— 电量 / 音量 / Wi-Fi 对系统侧同一时刻读数，屏上那一侧读 --readout\
             （缺省 ISLED_READOUT_LOG）里的最后一行，行龄按互比的时刻算 <= 2 s；\
             系统那一侧现场读，或读 --readout-system 给的快照行（给了就只读文件，任何平台能跑）",
        ),
    ]
}

fn list() {
    for (tag, body) in list_entries() {
        for line in entry_lines(tag, body) {
            say!("{line}");
        }
    }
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
    // 只剩开关、后面没跟值：当场报缺值，不许当成「这个开关没给」往下跑。
    // 放在分派之前，六个子命令一处兜住；`--help` / `--list` 已在上头各自处理完，不受影响。
    if let Some(flag) = dangling_value_flag(&args) {
        eprintln!(
            "`{flag}` 后面没跟值：要么给一个值（`{flag} <值>`，或 `{flag}=<值>`），要么整个去掉。\
             当成「没给」会让这一趟按默认值跑，事后只能从结果倒着猜"
        );
        if let Some(line) = enum_values_line(flag) {
            eprintln!("{line}");
        }
        std::process::exit(9);
    }
    // 带了等号、等号后面空着：`arg_value` 读回来的是空串，与「给了个空值」同形 ——
    // `--rect=` 要走到解矩形那一刻才炸成「实得 ""」，`--out=` 更晚，要落盘才炸。
    // 两处报出来的都不是「没给值」。与上一道同属「值压根没给」，排在未知开关之前。
    if let Some((flag, at)) = empty_equals_value(&args) {
        let sub = known_sub(&args).unwrap_or("verify-rig");
        eprintln!(
            "`{sub}` 的 `{flag}`（第 {} 个参数）带了等号，等号后面一个字符都没有。",
            at + 1
        );
        eprintln!(
            "等号后面空着不算给了值：它会变成一个空串一路往下走，直到解值或落盘那一刻才炸，\
             报出来的还不是「没给值」。"
        );
        if let Some(line) = enum_values_line(flag) {
            eprintln!("{line}");
        }
        eprintln!(
            "要么把值补在等号后面（`{flag}=<值>`），要么去掉等号、把值放在下一个词（`{flag} <值>`）。"
        );
        std::process::exit(9);
    }
    // 批准开关带了等号：它没有值，判定是「那一整个词恰好等于这个开关」。带等号就等于没带，
    // 可报出来的是「缺 `--i-approve-desktop-takeover`」—— 写命令的人明明写了，只会怀疑自己
    // 复制漏了。拦在分派之前，说清是「那截等号」在挡路。
    if let Some(at) = approve_with_equals(&args) {
        eprintln!(
            "`{APPROVE}`（第 {} 个参数）后面跟了等号：这个开关没有值，只认原样那一个词。",
            at + 1
        );
        eprintln!(
            "写成 `{}` 等于没批准：各子命令的闸只会回一句「缺 `{APPROVE}`」，\
             看着像自己漏写了，其实是那截等号把整词撑得对不上了。",
            args[at]
        );
        eprintln!("去掉等号后面那一截，只留 `{APPROVE}`。");
        std::process::exit(9);
    }
    // 整趟按默认值跑还退 0。这一道把它拦在分派之前，七个入口一处兜住。
    if let Some(sub) = known_sub(&args) {
        if let Some((at, bad)) = unknown_flag(&args, sub) {
            eprintln!("{}", unknown_flag_note(sub, &bad, &args, at));
            std::process::exit(9);
        }
    }
    // 开关的值位置上站着另一个开关：`--rect --segs expand` 里 `--segs` 被当成 `--rect` 的值，
    // `--segs` 等于没给，而真正的裸词 `expand` 反倒成了被点名的那一个。上一道管「认不认得出」，
    // 这一道管「这个值的位置是不是被别的开关占了」，排在重复闸前面 —— 两个开关挨着时先骂没跟值。
    if let Some((flag, at, taken)) = value_taken_by_flag(&args) {
        let sub = args.first().map(String::as_str).unwrap_or("verify-rig");
        eprintln!(
            "`{sub}` 的 `{flag}`（第 {} 个参数）在等一个值，可后面紧跟的是开关 `{taken}`（第 {} 个参数）。",
            at + 1,
            at + 2
        );
        eprintln!("开关不能当值：`{taken}` 被当成了 `{flag}` 的值，`{taken}` 这一趟等于没给。");
        eprintln!("要是值真以 `--` 开头，写成 `{flag}=<值>` 这种带等号的形式。");
        std::process::exit(9);
    }
    // 同一个取值开关给两遍：`arg_value` 只读第一份，第二份往后全被静默丢掉。
    // 上一道只管「值有没有被别的开关占掉」，这一道管「同一个开关给了几次」。
    if let Some((name, first, second)) = duplicate_value_flag(&args) {
        let sub = args.first().map(String::as_str).unwrap_or("verify-rig");
        eprintln!(
            "`{sub}` 的 `{name}` 给了两遍（第 {} 个、第 {} 个参数）。",
            first + 1,
            second + 1
        );
        eprintln!(
            "只有第一份会被读（{}），第二份（{}）会被静默丢掉。只留一份再跑。",
            flag_value_at(&args, first),
            flag_value_at(&args, second)
        );
        std::process::exit(9);
    }
    // 多出来的位置参数：`arg_value` 只往开关后面找值，前面没人认领的词一句不提就丢了。
    // 上一道管「同一个开关给了几次」，这一道管「这个词压根没有开关」。
    if let Some(sub) = known_sub(&args) {
        if let Some((at, bad)) = leftover_positional(&args, sub) {
            let prev = at
                .checked_sub(1)
                .and_then(|i| args.get(i))
                .map(String::as_str);
            eprintln!("{}", leftover_positional_note(sub, &bad, at, prev));
            std::process::exit(9);
        }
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
    if args.first().map(String::as_str) == Some("drill") {
        std::process::exit(drill_cli(&args));
    }
    if args.first().map(String::as_str) == Some("script") {
        std::process::exit(script_cli(&args));
    }
    if args.first().map(String::as_str) == Some("screen") {
        std::process::exit(screen_cli(&args));
    }
    if args.first().map(String::as_str) != Some("check") {
        eprintln!(
            "只认 `--list`、`check <a|b|c|d|m|t|h|all>`、`compose`、`cursor`、`collect`、`drill`、`script` 与 `screen`，其余一律拒绝执行。"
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
    // `--dpi`：采样那一台的真实 dpi，不是缩放百分比（100% = 96、150% = 144）。
    // 采样文件没写头时（`compose` 在非 Windows 上写不出头）靠它补尺子，给了就压过文件头。
    let dpi = match arg_value(&args, "--dpi") {
        None => None,
        Some(v) => match v.parse::<u32>() {
            Ok(n) => Some(n),
            Err(e) => {
                eprintln!(
                    "--dpi `{v}` 不是非负整数：{e}\n\
                     这里要的是采样那一台的真实 dpi（96 / 120 / 144 / 168 / 192 …），不是缩放百分比。"
                );
                std::process::exit(9);
            }
        },
    };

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
            dpi,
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
                 `verify-rig check h --timing <路径> [--dpi <n>]`、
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
            dpi,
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
    let composed = match verify_rig::compose::compose(&beats, &seen, &windows, probe_dpi()) {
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
    say!(
        "OK 写出 {out}：拍 {} / 见证 {} / 窗口 {}",
        beats.len(),
        seen.len(),
        windows.len()
    );
    for note in &composed.notes {
        say!("  附注：{note}");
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
        say!(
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
            say!("  对账：{}（段外产品行 {dropped} 条丢弃）", cc.summary());
            total.agreed += cc.agreed;
            total.max_skew_ms = total.max_skew_ms.max(cc.max_skew_ms);
            total.only_cursor.extend(cc.only_cursor);
            total.only_product.extend(cc.only_product);
        }
    }
    if product.is_none() {
        say!("OK 只算了几何见证；要对账请给 --product-hover（产品 ISLED_HOVER_LOG）");
        return 0;
    }
    say!("合计：{}", total.summary());
    if total.clean() {
        0
    } else {
        3
    }
}

/// `--period` 出了区间时的那句话；区间内返回 `None`。
///
/// 与 `--tol` 同一套口径：命令行解完就拦、退 9。库里 [`verify_rig::collect::plan`] 那道留着
/// 兜底，但走到那里时前面的活已经做了一半 —— `collect` 是先读脚本文件（读不到就报「读不了」，
/// 参数错被文件错整个遮住），`drill` 是先取屏、生成脚本、往证据目录里落 `script.txt`。
/// 参数错就该在动手之前说清。
fn period_range_note(period_ms: u32) -> Option<String> {
    if verify_rig::collect::period_in_range(period_ms) {
        return None;
    }
    Some(format!(
        "--period `{period_ms}` 出了区间 {}…{}：比 {} ms 还密，Windows 默认定时器（15.6 ms 一拍）\
         排不开，只会整段迟到；比 {} ms 还疏，展开曲线只剩几拍，「到宽 480 用了多久」就没有分辨率了",
        verify_rig::collect::MIN_PERIOD_MS,
        verify_rig::collect::MAX_PERIOD_MS,
        verify_rig::collect::MIN_PERIOD_MS,
        verify_rig::collect::MAX_PERIOD_MS
    ))
}

/// `--lead` 越界的说法。区间下限随采样周期走，所以这里要把周期带进来一起说清。
fn lead_range_note(lead_ms: u64, period_ms: u32) -> Option<String> {
    if verify_rig::drill::lead_in_range(lead_ms, period_ms) {
        return None;
    }
    let min = verify_rig::drill::min_lead_ms(period_ms);
    let max = verify_rig::drill::MAX_LEAD_MS;
    if lead_ms < min {
        return Some(format!(
            "--lead `{lead_ms}` 出了区间 {min}…{max}：提前量要比一个采样周期（{period_ms} ms）\
             再多 {fix} ms，否则驱动还没把光标摆好、第一拍就已经到期，真机上只会报「迟到超过两拍」，\
             看不出是提前量给小了",
            fix = verify_rig::drill::MIN_LEAD_MS
        ));
    }
    Some(format!(
        "--lead `{lead_ms}` 出了区间 {min}…{max}：提前量只管「开跑前还要等多一会儿」，\
         一分钟以后才开始采，「刚打开的那一下」早过去了；真要卡某个时刻再跑是另一件事，\
         别拿提前量凑"
    ))
}

/// `collect`：③ 的采集器 —— 把脚本编成时间表，再在真桌面上挪光标、按周期量宽。
///
/// 参数解不开 / 脚本解不开 / 编不出时间表 → 2；缺批准开关 → 3；缺参数或数值超范围 → 9；采完 → 0。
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
             规模       一张计划最多排 2,000,000 步（一拍最多两步：挪光标 + 量宽）。段长 ÷ 周期\n\
                        就决定步数，脚本里 `t=` 写多长就排多少；超了直接退 2、点名是哪一段。\n\
                        这个数是量出来的：排满 2,000,000 步要 1.14 s、峰值 90 MB（约 47 B/步），\n\
                        超限报错把步数按这个折成 MB 一起报\n\
             \n\
             只有 Windows 能跑：Linux 上会解脚本、编时间表、打出来，然后退 2。\n\
             缺 `{APPROVE}` 退 3 —— 这一条会在桌面上真挪光标。\n\
             退出码：0 采完 / 2 输入或环境解不开 / 3 没批准 / 9 缺参数、`--period` 出了 5…1000 或不是数"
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
    if let Some(note) = period_range_note(period) {
        eprintln!("{note}");
        return 9;
    }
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
    say!("计划：{}", plan.summary());
    for w in &plan.windows {
        say!("  段 {}：{}…{}", w.seg.name(), w.from_ms, w.to_ms);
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
    let waited = verify_rig::evidence::wait_for_window("IsleDeskIslandSurface", 3_000);
    // 等满 3 s 有两种：看清了确实没有，和那几轮枚举本身没走完（没看清）。
    if let Some(v) =
        verify_rig::judge::wait_guard("IsleDeskIslandSurface", waited.rounds, waited.blind)
    {
        eprintln!("{}", v.why());
        return 3;
    }
    let Some(hwnd) = waited.hwnd else {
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
    say!("{}", got.summary.line());
    say!("拍文件 `{beats_out}` / 窗口文件 `{windows_out}`");
    say!(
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

/// `drill`：③ 的一键演练 —— 重定基线 → 采集 → 清场 → 回读 → 见证 → 合成 → 判定。
///
/// 参数解不开 / 脚本解不开 / `--rect` 解不开 → 2 或 9；缺批准开关 → 3；采集中止 → 2；
/// 清场发现岛没收回 → 4（这是一条真结论）；其余交 `check h` 那套退出码。
fn drill_cli(args: &[String]) -> i32 {
    let usage = || {
        eprintln!(
            "用法：verify-rig drill [--script <路径文件> | --rect <x,y,w,h> [--segs …] [--base 1000] [--park left|right] [--screen <x,y,w,h>]]\n\
                        --hover-log <ISLED_HOVER_LOG 文件>\n\
                        （--evidence-dir <目录> | --beats-out <拍文件> --windows-out <窗口文件> --timing-out <采样文件>）\n\
                        {APPROVE} [--period 25] [--lead 1500] [--tol 50] [--script-out <生成脚本写到哪>]\n\
             \n\
             脚本来源    给了 `--script` 就用它；没给就按 `--rect` + `--segs` 现场生成（等价于先跑 `script`）。\n\
                         两种来源不能同时给：说不清真跑的是哪一份，证据就记到另一份上了\n\
             见证文件    产品落的 `ISLED_HOVER_LOG`（岛看见指针进出那一份）；读不了按「没有见证」走\n\
             产物出口    两条路选一条：\n\
               --evidence-dir  一个目录按固定名字装下这一趟全部产物（script / beats / windows / timing / report）\n\
                               外加一份 index.txt 清单；缺哪件、为什么缺，清单里点名。真机跑完整个目录拷回来\n\
               三个出口        拍 / 窗口 / 采样文本分别指路径；采样文本就是 `check h` 吃的那份\n\
             两条路不能混：同一份产物既在目录里又在外面写一份，拷回来就分不清哪份是这一趟的\n\
             --rect      岛体矩形（屏幕物理像素）。现场生成要靠它推坐标；给了才做收尾清场核对\n\
             --segs      现场生成的段名，逗号分隔；默认全部四段。只在没给 `--script` 时有效\n\
             --base      现场生成的名义起点（默认 1000），演练会把整条时间线重定到「现在 + lead」\n\
             --park      现场生成的停车侧；不给就取左边，左边出屏才换右边。明确要 left 而左边出屏\n\
                         直接报错，不悄悄改边\n\
             --screen    屏幕矩形（物理像素，右开下开）。给了就校验停车点落在屏内：贴屏右缘的岛\n\
                         右停车点会整块出屏，Windows 把光标夹回最后一列、那一列还压在岛上，\n\
                         「划出去」在真机上根本没发生。不给就自己问系统（Windows 取虚拟桌面外接\n\
                         矩形）；取不到时只按非负校验 —— 报表的「坐标框架」行会写明是哪一种\n\
                         （外接矩形不等于光标能到的每个点：显示器排列有空洞时落在空洞里的停车点\n\
                         会被夹到最近的屏上，这一层本工具分不出来）\n\
             --script-out 把现场生成的那份正文写下来：真机出了问题得能拿回当初跑的脚本\n\
             --lead      重定基线留的提前量（毫秒，默认 1500）：下界是「一个采样周期 + 100 ms」，\n\
                         比它还小，驱动还没摆好光标第一拍就到期了，真机上只会报「迟到超过两拍」；\n\
                         上界 60000 ms，再长就是「等到某个时刻再跑」的另件事，别拿提前量凑\n\
             --tol       分段对账的容差（毫秒，1…1000，默认 50）：只影响几何与见证能不能配成一对，\n\
                         两边时刻一个都不动。默认值只有 Linux 假探针的数据撑着，真机上按报表里的\n\
                         「本趟见证最大偏差」调\n\
             规模        现场生成只有四段：25 ms 周期 359 步、5 ms 周期 1,756 步（实测）；给了\n\
                         `--script` 就按那份的段长 ÷ `--period` 排，一张计划上限 2,000,000 步，\n\
                         超了退 2 并点名哪一段、折合多少 MB\n\
             \n\
             只有 Windows 能跑：Linux 上会解脚本、校验时间表、打出来，然后退 2。\n\
             退出码：0 判定全过 / 2 采集或环境解不开、值解不开（矩形、屏幕、段名、停车侧） /\n\
                     3 没批准或未核实 / 4 有判据不过 / 9 缺参数、只剩开关没跟值，或数值参数不认识、超范围"
        );
        9
    };

    let Some(hover_log) = arg_value(args, "--hover-log") else {
        return usage();
    };
    let evidence_dir = arg_value(args, "--evidence-dir");
    let script_path = arg_value(args, "--script");
    let segs_arg = arg_value(args, "--segs");
    let base_arg = arg_value(args, "--base");
    let park_arg = arg_value(args, "--park");
    let screen_arg = arg_value(args, "--screen");
    let script_out = arg_value(args, "--script-out");
    let beats_flag = arg_value(args, "--beats-out");
    let windows_flag = arg_value(args, "--windows-out");
    let timing_flag = arg_value(args, "--timing-out");
    // 产物出口二选一。两条都给时同一份产物会有两份，拷回来分不清哪份是这一趟的；一条都不给就没处落。
    let (beats_out, windows_out, timing_out) = match (
        &evidence_dir,
        &beats_flag,
        &windows_flag,
        &timing_flag,
    ) {
        (Some(dir), None, None, None) => (
            format!("{dir}/{}", verify_rig::drill::EVID_BEATS),
            format!("{dir}/{}", verify_rig::drill::EVID_WINDOWS),
            format!("{dir}/{}", verify_rig::drill::EVID_TIMING),
        ),
        (Some(_), _, _, _) => {
            eprintln!(
                "给了 `--evidence-dir` 就不能再给 `--beats-out` / `--windows-out` / `--timing-out`：\
                 证据目录里已经按固定名字放好这一趟的产物，外面再写一份就分不清哪份是这一趟的"
            );
            return 9;
        }
        (None, Some(b), Some(w), Some(t)) => (b.clone(), w.clone(), t.clone()),
        _ => return usage(),
    };
    if evidence_dir.is_some() && script_out.is_some() {
        eprintln!("`--script-out` 与 `--evidence-dir` 重复：证据目录里的 script.txt 就是这一趟真跑的那份脚本");
        return 9;
    }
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
    if let Some(note) = period_range_note(period) {
        eprintln!("{note}");
        return 9;
    }
    let lead = match arg_value(args, "--lead") {
        None => verify_rig::drill::DEFAULT_LEAD_MS,
        Some(v) => match v.parse::<u64>() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("--lead `{v}` 不是非负整数：{e}");
                return 9;
            }
        },
    };
    if let Some(note) = lead_range_note(lead, period) {
        eprintln!("{note}");
        return 9;
    }
    let tol = match arg_value(args, "--tol") {
        None => verify_rig::drill::RECON_TOL_MS,
        Some(v) => match v.parse::<u64>() {
            Ok(n) if verify_rig::drill::tol_in_range(n) => n,
            Ok(n) => {
                eprintln!(
                    "--tol `{n}` 出了区间 {}…{}：容差 0 等于要求两拍落在同一毫秒（真机上不可能），\
                     容差放大到段间沉降那个量级（{} ms）配出来的「对齐」也不再说明什么",
                    verify_rig::drill::RECON_TOL_MIN_MS,
                    verify_rig::drill::RECON_TOL_MAX_MS,
                    verify_rig::script::SEG_GAP_MS
                );
                return 9;
            }
            Err(e) => {
                eprintln!("--tol `{v}` 不是非负整数：{e}");
                return 9;
            }
        },
    };
    let island = match arg_value(args, "--rect") {
        None => None,
        Some(v) => match verify_rig::cursor::Rect::parse(&v) {
            Ok(r) => Some(r),
            Err(e) => {
                eprintln!("--rect `{v}` 解不开：{e}");
                return 2;
            }
        },
    };
    // 屏幕矩形只影响现场生成那一路的停车点校验；人手写脚本自带坐标，给了也管不着它。
    // 没给就问系统：忘了写 `--screen` 就退回「只按非负校验」，贴右缘的假进出会悄悄回来，
    // 而报表上看不出少了一道校验。取不到时把原因带进「坐标框架」行，不假装校验过。
    let pick = match screen_arg.as_deref() {
        Some(v) => match verify_rig::cursor::Rect::parse(v) {
            Ok(r) => verify_rig::screen::Pick::Given(r),
            Err(e) => {
                eprintln!("--screen `{v}` 解不开：{e}");
                return 2;
            }
        },
        None => verify_rig::screen::Pick::Auto(verify_rig::screen::probe()),
    };
    let screen = pick.rect();
    // 两种来源不许混：同时给时无法判断「真跑的那份」是哪个，静默挑一个就是把证据挂错脚本。
    if script_path.is_some() {
        for (name, hit) in [
            ("--segs", segs_arg.is_some()),
            ("--base", base_arg.is_some()),
            ("--park", park_arg.is_some()),
            ("--screen", screen_arg.is_some()),
            ("--script-out", script_out.is_some()),
        ] {
            if hit {
                eprintln!(
                    "给了 `--script` 就不能再给 `{name}`：一份手写脚本 + 一份现场生成的，说不清真跑的是哪一份"
                );
                return 9;
            }
        }
    }
    // 这一趟真跑的那份脚本正文：证据目录里的 `script.txt` 就是它，人手写的与现场生成的都算。
    let mut script_text = String::new();
    let resolved = match script_path {
        Some(path) => {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("读不了脚本 `{path}`：{e}");
                    return 2;
                }
            };
            script_text = text.clone();
            verify_rig::drill::resolve(verify_rig::drill::Origin::Text(&text))
        }
        None => {
            let Some(rect) = island else {
                eprintln!(
                    "既没给 `--script` 也没给 `--rect`：不知道岛在哪，坐标推不出来。\
                     给 `--rect x,y,w,h` 现场生成，或者 `--script` 指一份现成的脚本"
                );
                return 9;
            };
            if matches!(&pick, verify_rig::screen::Pick::Auto(_)) {
                match pick.rect() {
                    // 取到了：告诉人这是自动来的，不想用它校验就给一个显式的。
                    Some(_) => {
                        say!("自动取屏：{}；不想用它校验就显式给 `--screen`", pick.note())
                    }
                    // 取不到：note 里已经写了「要校验就手给 `--screen`」，别再说第二遍。
                    None => say!("自动取屏：{}", pick.note()),
                }
            }
            let segs = match segs_arg {
                None => verify_rig::script::segments().to_vec(),
                Some(v) => match verify_rig::script::parse_segs(&v) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("--segs 有问题：{e}");
                        return 2;
                    }
                },
            };
            let base = match base_arg {
                None => verify_rig::script::LEAD_MS,
                Some(v) => match v.parse::<u64>() {
                    Ok(n) => n,
                    Err(e) => {
                        eprintln!("--base `{v}` 不是非负整数：{e}");
                        return 9;
                    }
                },
            };
            let park = match park_arg {
                None => None,
                Some(v) => match verify_rig::script::Park::parse(&v) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        eprintln!("--park 有问题：{e}");
                        return 2;
                    }
                },
            };
            verify_rig::drill::resolve(verify_rig::drill::Origin::Rect {
                rect,
                base_ms: base,
                segs: &segs,
                park,
                screen,
            })
        }
    };
    let resolved = match resolved {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if let Some(generated) = &resolved.generated {
        // 现场生成的那份正文就是这一趟真跑的脚本 —— 证据目录里要留的是它，不是 `--rect` 长什么样。
        script_text = generated.text.clone();
        if let Some(out) = &script_out {
            if let Err(e) = std::fs::write(out, &generated.text) {
                eprintln!("写不了 `{out}`：{e}");
                return 2;
            }
            say!("现场生成的脚本写到 `{out}`（{} B）", generated.text.len());
        }
        say!("现场生成脚本：{}", generated.summary());
        if let Some(rect) = island {
            for line in generated.expect(rect) {
                say!("  按几何该看见 {line}");
            }
        }
    } else if script_out.is_some() {
        // 走不到这里：`--script` 与 `--script-out` 同时给在前面就被拒了。留着是为了别让
        // 以后有人删掉那段互斥检查时，`--script-out` 变成静默无效的选项。
        eprintln!("`--script-out` 只对现场生成的脚本有效（这一趟给了 `--script`，没有生成动作）");
        return 9;
    }
    // 与 `compose` 用同一个解析器（`hover_log::entries`）：两侧对「哪一行算数」只有一套口径。
    // 读不了时原因要跟着往下走（`WitnessSrc`）：只说「0 行」就等于把「文件读不到」说成
    // 「产品一行都没写」，报表拿回去看不出区别。
    let (witness, witness_src) = match std::fs::read_to_string(&hover_log) {
        Ok(text) => {
            let lines = isle_core::hover_log::entries(&text);
            let src = verify_rig::drill::WitnessSrc::Read(lines.len());
            (lines, src)
        }
        Err(e) => {
            let why =
                verify_rig::report::read_note("见证文件", std::path::Path::new(&hover_log), &e);
            eprintln!("{why}：当作没有见证往下走，判定会判未核实");
            (Vec::new(), verify_rig::drill::WitnessSrc::Unreadable(why))
        }
    };
    // 坐标框架这一句进报表：报表因此永远能回答「这套坐标校验到什么程度」，不必回头翻命令行。
    // 三种来源（显式给 / 自动取到 / 自动也取不到）各是一句话，见 `drill::frame_line`。
    let frame = if resolved.generated.is_none() {
        verify_rig::drill::frame_line(verify_rig::drill::FrameSrc::Handwritten)
    } else {
        match &pick {
            verify_rig::screen::Pick::Given(r) => {
                verify_rig::drill::frame_line(verify_rig::drill::FrameSrc::Given { screen: *r })
            }
            verify_rig::screen::Pick::Auto(p) => match p.rect {
                Some(r) => verify_rig::drill::frame_line(verify_rig::drill::FrameSrc::Auto {
                    screen: r,
                    source: p.why,
                }),
                None => verify_rig::drill::frame_line(verify_rig::drill::FrameSrc::Missing {
                    why: p.why,
                }),
            },
        }
    };
    let inputs = verify_rig::drill::Inputs {
        paths: &resolved.paths,
        period_ms: period,
        island,
        witness: &witness,
        witness_src,
        lead_ms: lead,
        tol_ms: tol,
        frame: Some(&frame),
        // 这一层不读 dpi：CLI 在 Linux 上也跑，`drill_desktop` 到 Windows 那一支才填真值。
        dpi: None,
    };
    drill_desktop(
        inputs,
        &script_text,
        &beats_out,
        &windows_out,
        &timing_out,
        evidence_dir.as_deref(),
        args,
    )
}

/// 合成侧要写的 dpi 头：Windows 上先声明 DPI 感知再读，别的平台读不到（`None`）。
///
/// 单跑 `compose` 的人只有这一台的信息；判定侧另说 —— 它读的是文件头，不是这一台。
fn probe_dpi() -> Option<u32> {
    #[cfg(windows)]
    {
        verify_rig::evidence::dpi_aware();
        verify_rig::evidence::system_dpi()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn script_cli(args: &[String]) -> i32 {
    let Some(rect_text) = arg_value(args, "--rect") else {
        eprintln!(
            "用法：verify-rig script --rect <x,y,w,h> [--segs expand,collapse,sweep,blip]\n\
                        [--base 1000] [--park left|right] [--screen <x,y,w,h>] [--out <路径文件>]\n\
             \n\
             --rect   岛体静息矩形（屏幕物理像素，右开下开）：岛心与停车点全由它推出来\n\
             --segs   段名，逗号分隔、顺序保留、不许重复；默认全部四段（expand,collapse,sweep,blip）\n\
             --base   第一段的绝对毫秒名义起点（默认 1000）。真跑 `drill` 会把整条时间线重定到「现在 + lead」；\n\
                      直接跑 `collect` 才要自己填成当前 GetTickCount64 的未来值\n\
             --park   停车侧；不给就取左边，左边出屏才换右边。明确要 left 而左边出屏直接报错，不悄悄改边\n\
             --screen 屏幕矩形（物理像素，右开下开）。给了就校验停车点落在屏内：贴右缘的岛右停车点会\n\
                      整块落到屏外、真光标被夹回屏内最后一列而「划出去」根本没发生。不给就问系统\n\
                      （Windows 取虚拟桌面外接矩形），取不到才只按非负校验；屏从哪来打在摘要前一行\n\
             --out    写到文件；不给就打到 stdout（人看的账走 stderr，不污染管道）\n\
             \n\
             坐标与段内相对毫秒都由矩形与段长算，不用手写绝对毫秒。生成即自检：正文解不回原段数、\n\
             或者编不出时间表，直接报错不出货。\n\
             退出码：0 生成成功 / 2 值解不开（矩形、屏幕、段名、停车侧）或自检不过 /\n\
                     9 缺参数、只剩开关没跟值，或数值参数不认识、超范围"
        );
        return 9;
    };
    let rect = match verify_rig::cursor::Rect::parse(&rect_text) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("--rect `{rect_text}` 解不开：{e}");
            return 2;
        }
    };
    let segs = match arg_value(args, "--segs") {
        None => verify_rig::script::segments().to_vec(),
        Some(v) => match verify_rig::script::parse_segs(&v) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("--segs 有问题：{e}");
                return 2;
            }
        },
    };
    let base = match arg_value(args, "--base") {
        None => verify_rig::script::LEAD_MS,
        Some(v) => match v.parse::<u64>() {
            Ok(n) => n,
            Err(e) => {
                eprintln!("--base `{v}` 不是非负整数：{e}");
                return 9;
            }
        },
    };
    let park = match arg_value(args, "--park") {
        None => None,
        Some(v) => match verify_rig::script::Park::parse(&v) {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("--park 有问题：{e}");
                return 2;
            }
        },
    };
    // 没给就问系统（与 `drill` 共用同一份探测）：忘了写就会退回只按非负校验，摘要里只留
    // 「未给屏幕」四个字，看不出少了一道校验。屏从哪来单独打一行，取不到也打一行。
    let pick = match arg_value(args, "--screen") {
        Some(v) => match verify_rig::cursor::Rect::parse(&v) {
            Ok(r) => verify_rig::screen::Pick::Given(r),
            Err(e) => {
                eprintln!("--screen `{v}` 解不开：{e}");
                return 2;
            }
        },
        None => verify_rig::screen::Pick::Auto(verify_rig::screen::probe()),
    };
    let screen = pick.rect();
    let script = match verify_rig::script::generate_within(rect, base, &segs, park, screen) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("生成失败：{e}");
            return 2;
        }
    };
    let mut notes = Vec::new();
    if matches!(&pick, verify_rig::screen::Pick::Auto(_)) {
        notes.push(format!("屏从哪来：{}", pick.note()));
    }
    notes.push(script.summary());
    match verify_rig::collect::plan(&script.paths, verify_rig::collect::DEFAULT_PERIOD_MS) {
        Ok(p) => notes.push(p.summary()),
        Err(e) => notes.push(format!("时间表编不出来（{e}）")),
    }
    notes.extend(
        script
            .expect(rect)
            .into_iter()
            .map(|line| format!("  按几何该看见 {line}")),
    );
    match arg_value(args, "--out") {
        Some(out) => {
            if let Err(e) = std::fs::write(&out, &script.text) {
                eprintln!("写不了 `{out}`：{e}");
                return 2;
            }
            say!("写 {out}（{} B）", script.text.len());
            for n in notes {
                say!("{n}");
            }
        }
        None => {
            sayf!("{}", script.text);
            for n in notes {
                eprintln!("{n}");
            }
        }
    }
    0
}

/// `screen`：只把「自动取屏」这一个动作单独暴露出来。
///
/// 为什么需要它：自动取屏现在是在 `script` / `drill` 里默不作声生效的，真机上取到多大只能等
/// 跑完整条生成流程再从那两行里间接看。这条子命令不抓屏、不投消息、不建窗口，只读全局度量 ——
/// 非 Windows 上也照样跑，打「非 Windows 目标」并退 2，好让 CI 里能钉住「不许编一个屏」。
fn screen_cli(args: &[String]) -> i32 {
    // 不吃任何参数：能在这里改屏就等于多了个没人审的屏来源，宁可退 9。
    if args.len() > 1 {
        eprintln!(
            "screen 不吃参数（它只报系统当前给的那块屏）：{}",
            args[1..].join(" ")
        );
        return 9;
    }
    let p = verify_rig::screen::probe();
    for line in verify_rig::screen::report(&p) {
        say!("{line}");
    }
    match p.rect {
        Some(_) => 0,
        None => 2,
    }
}

#[cfg(windows)]
fn drill_desktop(
    inputs: verify_rig::drill::Inputs<'_>,
    script_text: &str,
    beats_out: &str,
    windows_out: &str,
    timing_out: &str,
    evidence: Option<&str>,
    args: &[String],
) -> i32 {
    if !args.iter().any(|a| a == APPROVE) {
        eprintln!(
            "拒绝执行：缺 `{APPROVE}`。这一条会在桌面上真挪光标、按 25 ms 量宽、最后把指针停到岛外，\
             只在用户明确批准的隔离桌面上跑。"
        );
        return 3;
    }
    // 与 `collect` 同一条坑：不先声明 DPI 感知，坐标是缩放过的，挪过去的点不是岛中心。
    verify_rig::evidence::dpi_aware();
    // dpi 必须在这一行之后读：声明感知前读到的是缩放过的值。读到了就按它换算宽口径，
    // 读不到（`None`）就让报表与采样文件头明说「按 144 基准」。
    let mut inputs = inputs;
    inputs.dpi = verify_rig::evidence::system_dpi();
    let waited = verify_rig::evidence::wait_for_window("IsleDeskIslandSurface", 3_000);
    // 等满 3 s 有两种：看清了确实没有，和那几轮枚举本身没走完（没看清）。
    if let Some(v) =
        verify_rig::judge::wait_guard("IsleDeskIslandSurface", waited.rounds, waited.blind)
    {
        eprintln!("{}", v.why());
        return 3;
    }
    let Some(hwnd) = waited.hwnd else {
        eprintln!("3 秒内没找到 `IsleDeskIslandSurface`：isled 没起来，或者岛不在这个桌面上");
        return 2;
    };
    let mut probe = verify_rig::collect::DesktopProbe::new(hwnd);
    let drilled = verify_rig::drill::run(inputs, &mut probe);
    sayf!("{}", drilled.report());
    if let Some(dir) = evidence {
        // 一个目录装全：真机跑完整个目录拷回来，不必再按命令行的路径去猜哪份是哪份。
        match verify_rig::drill::write_evidence(std::path::Path::new(dir), script_text, &drilled) {
            Ok(wrote) => {
                let bytes: u64 = wrote.iter().map(|(_, b)| *b).sum();
                let names: Vec<&str> = wrote.iter().map(|(n, _)| n.as_str()).collect();
                say!(
                    "证据目录 `{dir}`：{} 件 / 共 {bytes} B（{}）",
                    wrote.len(),
                    names.join(" ")
                );
            }
            Err(e) => {
                eprintln!("{e}");
                return 2;
            }
        }
    } else {
        for (path, text) in [
            (beats_out, &drilled.beats),
            (windows_out, &drilled.windows),
            (timing_out, &drilled.timing),
        ] {
            if text.is_empty() {
                continue;
            }
            if let Err(e) = std::fs::write(path, text) {
                eprintln!("写不了 `{path}`：{e}");
                return 2;
            }
        }
        if drilled.has_timing() {
            say!("拍 `{beats_out}` / 窗口 `{windows_out}` / 采样 `{timing_out}`");
        }
    }
    match drilled.first_trouble {
        // 清场判不过是一条真结论（进岛不回位），不是环境问题：照样把 ③ 的判定打出来再退 4。
        Some(verify_rig::drill::Stage::Settle) => {
            if drilled.has_timing() {
                let rep = verify_rig::report::check_timing(Some(std::path::Path::new(timing_out)));
                verify_rig::report::print_table(std::slice::from_ref(&rep));
            }
            4
        }
        Some(_) => 2,
        None => {
            let rep = verify_rig::report::check_timing(Some(std::path::Path::new(timing_out)));
            let code = verify_rig::report::summary_code(std::slice::from_ref(&rep));
            verify_rig::report::print_table(std::slice::from_ref(&rep));
            code
        }
    }
}

#[cfg(not(windows))]
fn drill_desktop(
    inputs: verify_rig::drill::Inputs<'_>,
    script_text: &str,
    _beats_out: &str,
    _windows_out: &str,
    _timing_out: &str,
    evidence: Option<&str>,
    _args: &[String],
) -> i32 {
    // 坐标框架这一句在 Windows 上是报表的一部分（stdout，并落进 `report.txt`）。这一台不出报表，
    // 但「这套坐标校验到哪一步」是 CLI 在动桌面之前就定下的事实，跟有没有 SetCursorPos 无关；
    // 不打出来，Linux 侧就永远看不见「显式给屏 / 自动取到 / 自动也取不到」这三种到底选了哪个，
    // 只能靠读 `main.rs` 反推。通道跟这一支的其他账一致：stderr。
    if let Some(frame) = inputs.frame {
        eprintln!("坐标框架：{frame}");
    }
    // 能验的先验掉：重定基线 + 编表都是纯逻辑，脚本写错不该等到切到 Windows 那台才发现。
    match verify_rig::drill::rebase(inputs.paths, 0, inputs.lead_ms) {
        Ok(shifted) => match verify_rig::collect::plan(&shifted, inputs.period_ms) {
            Ok(plan) => eprintln!(
                "这一台不是 Windows：没有 SetCursorPos，演练跑不了。计划已解出并校验过（{}）；\
                 按 `--lead {} ms` 平移后各段落在 {}…{}（Linux 上不读真钟，这两个绝对毫秒只做结构校验，\
                 真值由 Windows 的 GetTickCount64 定）。分段对账会用容差 {} ms。要在隔离的 Windows 上跑。",
                plan.summary(),
                inputs.lead_ms,
                plan.from_ms,
                plan.to_ms,
                inputs.tol_ms
            ),
            Err(e) => eprintln!("编不出时间表：{e}"),
        },
        Err(e) => eprintln!("重定基线失败：{e}"),
    }
    // 证据目录这一手是纯文件：真机跑失败时最要紧的就是脚本正文，在这一台先把它落好、顺手验目录可写。
    // 拍 / 窗口 / 采样 / 报表一份都不产，也就不写清单 —— 清单里写满「缺件」只会骗人。
    if let Some(dir) = evidence {
        let root = std::path::Path::new(dir);
        if let Err(e) = std::fs::create_dir_all(root) {
            eprintln!("证据目录写不了：建不了 `{dir}`（{e}）");
            return 2;
        }
        let path = root.join(verify_rig::drill::EVID_SCRIPT);
        match std::fs::write(&path, script_text) {
            Ok(()) => eprintln!(
                "脚本正文已写到 `{}`（{} B）；这一台不产拍 / 窗口 / 采样 / 报表，也就没有清单",
                path.display(),
                script_text.len()
            ),
            Err(e) => {
                eprintln!("证据目录写不了：`{}`（{e}）", path.display());
                return 2;
            }
        }
    }
    2
}

/// 带值的开关：`--x <值>` 或 `--x=<值>`。这份清单是 `arg_value` 的调用点的全集，
/// 由 `tools/qa/arg_guard_smoke.sh` 逐条比对源码，加了新开关却忘了登记会当场判红。
///
/// 为什么要有这份清单：`arg_value` 找不到值就返回 `None`，与「这个开关没给」长得一模一样。
/// 于是 `--segs` 写在末尾会被当成没给、悄悄跑满四段；`--screen` 写在末尾会被当成没给、
/// 悄悄退回自动取屏。两种都只能从报表倒着猜这一趟到底按什么跑的。
const VALUE_FLAGS: &[&str] = &[
    "--base",
    "--beats",
    "--beats-out",
    "--dpi",
    "--evidence-dir",
    "--hover-log",
    "--lead",
    "--media-log",
    "--media-system",
    "--mem-external",
    "--out",
    "--park",
    "--period",
    "--product-hover",
    "--readout",
    "--readout-system",
    "--rect",
    "--screen",
    "--script",
    "--script-out",
    "--segs",
    "--timing",
    "--timing-out",
    "--tol",
    "--transport-log",
    "--windows",
    "--windows-out",
];

/// 取值是闭集的那几个开关：`(开关, 全部合法值, 一句话说明)`。
///
/// 为什么要单列一张表：这些开关原先各自在解值那一步报「实得 `xxx`（只认 …）」，可值是
/// **空串**的时候压根走不到解值那一步 —— 缺值闸与等号空值闸先把它接走了，而这两道闸
/// 只说得清「你没给值」，说不清「这个开关认哪些值」。第一百二十四批之后 `--segs=`
/// 的报错里一个段名都不剩，写命令的人得再去翻 `usage()`。这张表把那句话还给闸。
///
/// 只登记「取值是闭集」的开关：路径类、数值类、矩形类没有可枚举的取值，给了也是误导。
const ENUM_VALUES: &[(&str, &[&str], &str)] = &[
    ("--park", &["left", "right"], "停车侧只认这两个词"),
    (
        "--segs",
        &["expand", "collapse", "sweep", "blip"],
        "段名，多个用逗号隔开",
    ),
];

/// `--segs` 这类闭集开关的「认哪些值」那一行；不是闭集开关就返回 `None`。
fn enum_values_line(flag: &str) -> Option<String> {
    let (_, values, hint) = ENUM_VALUES.iter().find(|(f, _, _)| *f == flag)?;
    Some(format!(
        "`{flag}` 认的值（{hint}）：{}。",
        values.join(" / ")
    ))
}

/// 命令行末尾那个「只剩开关、后面没跟值」的开关。`None` 表示没有这种情况。
///
/// 只看最后一个词：`--x --y` 这种中间态在 `arg_value` 那里本来就解不出值，
/// 不用在这里替它兜。
fn dangling_value_flag(args: &[String]) -> Option<&str> {
    let last = args.last()?;
    VALUE_FLAGS
        .iter()
        .copied()
        .find(|flag| *flag == last.as_str())
}

/// 带了等号、等号后面一个字符都没有的开关：`(开关名, 下标)`。`None` 表示没有这种情况。
///
/// `arg_value` 对 `--rect=` 返回 `Some("")`，与「给了个空值」同形：`--rect=` 一路走到
/// 解矩形那一步才炸成「矩形要四个数，实得 ""」，`--out=` 更晚，要落盘那一刻才炸成
/// 「写不了 ``：No such file or directory」。错的对象是那个空串，不是「没给值」，
/// 写命令的人看不出该往哪儿改。它与「只剩开关没跟值」同属「值压根没给」，排在最前面。
///
/// 只看取值开关：布尔开关带等号（`--i-approve-desktop-takeover=`）不归这一道 ——
/// 它没有值可缺，由 [`approve_with_equals`] 单独说清（第一百三十二批）。
fn empty_equals_value(args: &[String]) -> Option<(&str, usize)> {
    args.iter().enumerate().find_map(|(i, a)| {
        let (name, value) = a.split_once('=')?;
        let flag = VALUE_FLAGS.iter().copied().find(|f| *f == name)?;
        value.is_empty().then_some((flag, i))
    })
}

/// 批准开关带了等号：`(下标)`。`None` 表示没这么写。
///
/// 这个开关没有值，判定就是「那一整个词恰好等于 `{APPROVE}`」。写成
/// `--i-approve-desktop-takeover=1` 时它既不进 `VALUE_FLAGS`（没有值可缺），
/// 也不会被 [`unknown_flag`] 认成陌生开关（判的是等号左边那段名字），于是一路走到
/// 各子命令自己的批准闸，报出来的是「缺 `--i-approve-desktop-takeover`」—— 写命令的人
/// 明明写了，会去怀疑自己拼错、复制漏了，而不是怀疑那截等号。
///
/// 第一百三十二批之前就是这样：Linux 上它退 2「这一台不是 Windows」，Windows 上退 3
/// 「缺批准」，两个说法都指不到「等号」上。这一道在分派之前把话说明。
fn approve_with_equals(args: &[String]) -> Option<usize> {
    args.iter()
        .position(|a| a.split_once('=').is_some_and(|(name, _)| name == APPROVE))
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

/// 同一个取值开关给了两遍：`(开关名, 第一次下标, 第二次下标)`。
///
/// `arg_value` 读第一个匹配就返回，第二份往后的值全被丢掉，报表上一个字不提。
/// 于是 `script --rect 864,0,192,36 --rect 1000,0,192,36` 会按 864 生成、退 0，
/// 而写命令的人以为改成了 1000。这一道把它拦在分派之前。
fn duplicate_value_flag(args: &[String]) -> Option<(String, usize, usize)> {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for (i, a) in args.iter().enumerate() {
        let name = a.split('=').next().unwrap_or(a.as_str());
        if !VALUE_FLAGS.contains(&name) {
            continue;
        }
        if let Some((_, first)) = seen.iter().find(|(n, _)| *n == name) {
            return Some((name.to_string(), *first, i));
        }
        seen.push((name, i));
    }
    None
}

/// 某个开关那一份的值，只用于把「哪份被用了」说清楚。解不出来就照实写。
fn flag_value_at(args: &[String], at: usize) -> String {
    let a = &args[at];
    if let Some((_, v)) = a.split_once('=') {
        return v.to_string();
    }
    args.get(at + 1)
        .cloned()
        .unwrap_or_else(|| "（后面没跟值）".to_string())
}

/// 取值开关的值位置上，站着的是另一个开关：`(开关名, 它的下标, 被当成值的那个词)`。
///
/// `arg_value` 只认位置、不问下一个词长什么样，于是 `script --rect --segs expand` 里
/// `--segs` 被当成 `--rect` 的值，`--segs` 这一趟等于没给，`expand` 反倒成了没人认领的裸词 ——
/// 报出来的话骂的是 `expand`，真问题「`--rect` 没跟值」一个字不提。
///
/// 值真以 `--` 开头（例如路径）走等号写法，那一路由 `arg_value` 的 `--x=v` 分支负责，这里不碰。
fn value_taken_by_flag(args: &[String]) -> Option<(&str, usize, &str)> {
    args.iter().enumerate().skip(1).find_map(|(i, a)| {
        if a.split_once('=').is_some() || !VALUE_FLAGS.contains(&a.as_str()) {
            return None;
        }
        let next = args.get(i + 1)?;
        next.starts_with("--")
            .then_some((a.as_str(), i, next.as_str()))
    })
}

/// 完全不收位置参数的子命令：`check` 吃项名（`check d …`）、`screen` 自己拦，两边都不归这里管。
const NO_POSITIONAL: &[&str] = &["collect", "compose", "cursor", "drill", "script"];

/// 多出来的位置参数：`(它在 args 里的下标, 原文)`。
///
/// `arg_value` 只在开关后面找值，从不问「这个词是谁的」。于是
/// `script 864,0,192,36 --rect 1000,0,192,36` 会把前半截无声丢掉、按 1000 生成、还退 0 ——
/// 写命令的人以为自己改成了 1000，而真正想改的那份 864 从来没进过账。
fn leftover_positional(args: &[String], sub: &str) -> Option<(usize, String)> {
    if !NO_POSITIONAL.contains(&sub) {
        return None;
    }
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if a.starts_with("--") {
            // 等号写法自带值，不占下一个词；空格写法吃掉下一个词，哪怕它长得像开关
            // （那种情况由 `unknown_flag_note` 指路）。
            let takes_next = a.split_once('=').is_none() && VALUE_FLAGS.contains(&a);
            i += if takes_next { 2 } else { 1 };
            continue;
        }
        return Some((i, a.to_string()));
    }
    None
}

/// 把「多出来的位置参数」说清楚：它不是开关，也不是谁的值，值必须挂在开关上。
///
/// `prev` 是它前面那个词：批准开关后面跟了一个词（`… --i-approve-desktop-takeover 1`）时，
/// 得点明那个开关不吃值 —— 否则这条话只说「`1` 没有归属」，写命令的人会以为少写了开关名。
fn leftover_positional_note(sub: &str, bad: &str, at: usize, prev: Option<&str>) -> String {
    let (_, known) = SUB_FLAGS
        .iter()
        .find(|(name, _)| *name == sub)
        .copied()
        .unwrap_or((sub, &[]));
    let mut out = format!(
        "`{sub}` 不吃位置参数：第 {} 个参数 `{bad}` 没有归属，会被静默忽略。",
        at + 1
    );
    if prev == Some(APPROVE) {
        out.push_str(&format!(
            "\n它前面那个 `{APPROVE}` 也不吃值：这个开关没有值，只认原样那一个词，后面跟的词不会被它收下。"
        ));
    } else if looks_rect(bad) {
        out.push_str(&format!(
            "\n它看起来是个矩形，大概漏写了开关名：`--rect {bad}`。"
        ));
    }
    let flags: Vec<&str> = known.iter().copied().filter(|f| *f != APPROVE).collect();
    out.push_str(&format!(
        "\n`{sub}` 的值只能跟在开关后面，它认：{}。",
        flags.join(" ")
    ));
    out
}

/// 四个逗号分隔的整数（`x,y,w,h`）。只用来挑更贴边的指路话，不参与任何校验。
fn looks_rect(s: &str) -> bool {
    let parts: Vec<&str> = s.split(',').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<i64>().is_ok())
}

/// 每个子命令自己认哪些开关。表里没有的 `--x` 一律当场拒，不许静默忽略。
///
/// 为什么非得逐个子命令登记：`arg_value` 对任何拼错的开关都只会返回 `None`，与
/// 「这个开关没给」长得一模一样。于是 `script --rect 864,0,192,36 --seg expand`
/// （`--segs` 少打一个字母）会当成没给、悄悄按默认四段跑、还退 0；`drill … --scren`
/// 会悄悄退回自动取屏。手滑一个字母，证据就换了口径，报表上一个字都不提。
///
/// `VALUE_FLAGS` 是「带值的开关」全集，这里是「每个子命令认其中哪些」的分表 ——
/// 两者都由 `tools/qa/arg_guard_smoke.sh` 跟源码逐条比对，漏登记一面就判红。
const SUB_FLAGS: &[(&str, &[&str])] = &[
    (
        "check",
        &[
            APPROVE,
            "--dpi",
            "--evidence-dir",
            "--media-log",
            "--media-system",
            "--mem-external",
            "--readout",
            "--readout-system",
            "--timing",
            "--transport-log",
        ],
    ),
    (
        "collect",
        &[
            "--beats-out",
            "--period",
            "--script",
            "--windows-out",
            APPROVE,
        ],
    ),
    ("compose", &["--beats", "--hover-log", "--out", "--windows"]),
    (
        "cursor",
        &["--product-hover", "--rect", "--script", "--tol"],
    ),
    (
        "drill",
        &[
            APPROVE,
            "--base",
            "--beats-out",
            "--evidence-dir",
            "--hover-log",
            "--lead",
            "--park",
            "--period",
            "--rect",
            "--screen",
            "--script",
            "--script-out",
            "--segs",
            "--timing-out",
            "--tol",
            "--windows-out",
        ],
    ),
    ("screen", &[]),
    (
        "script",
        &["--base", "--out", "--park", "--rect", "--screen", "--segs"],
    ),
];

/// 第一个词是不是认得的子命令。不是的（含 `check`）交给原来那道兜底。
fn known_sub(args: &[String]) -> Option<&str> {
    let first = args.first()?.as_str();
    SUB_FLAGS
        .iter()
        .find(|(name, _)| *name == first)
        .map(|(name, _)| *name)
}

/// 这个子命令不认识的第一个开关：`(它在 args 里的下标, 开关名)`。
///
/// 只认 `--x` 与 `--x=v` 两种写法；`-h` 之类的单横线不归这里管，`--help` 早已在分派前
/// 被短路。值本身不会被误判 —— 除非那个值真以 `--` 开头，那时候由 `unknown_flag_note`
/// 提示改用等号写法。
fn unknown_flag(args: &[String], sub: &str) -> Option<(usize, String)> {
    let (_, known) = SUB_FLAGS.iter().find(|(name, _)| *name == sub)?;
    args.iter().enumerate().skip(1).find_map(|(i, a)| {
        let name = a.split('=').next().unwrap_or(a.as_str());
        let bad = name.starts_with("--") && !known.contains(&name);
        bad.then(|| (i, name.to_string()))
    })
}

/// 把「不认识的开关」说清楚：它属于谁、这个子命令认什么、最可能是想写哪个。
fn unknown_flag_note(sub: &str, bad: &str, args: &[String], at: usize) -> String {
    let (_, known) = SUB_FLAGS
        .iter()
        .find(|(name, _)| *name == sub)
        .copied()
        .unwrap_or((sub, &[]));
    let owns = |flag: &str| {
        SUB_FLAGS
            .iter()
            .filter(|(_, f)| f.contains(&flag))
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
    };
    let hint = if at > 0 && VALUE_FLAGS.contains(&args[at - 1].as_str()) {
        format!(
            "`{}` 在等一个值，`{bad}` 就被当成了那个值。要是路径真以 `--` 开头，写成 `{}=…` 这种带等号的形式。",
            args[at - 1],
            args[at - 1]
        )
    } else {
        let owners = owns(bad);
        if !owners.is_empty() {
            format!(
                "`{bad}` 是 `{}` 的开关，`{sub}` 不吃它。",
                owners.join("` / `")
            )
        } else if let Some(near) = nearest(known, bad) {
            format!("最接近的是 `{near}`。一个字母之差就会被当成「这个开关没给」，整趟按默认值跑。")
        } else {
            "拼错的开关会被当成「这个开关没给」，整趟按默认值跑，事后只能从结果倒着猜。".to_string()
        }
    };
    let list = if known.is_empty() {
        "它什么都不吃，只认 `-h` / `--help`。".to_string()
    } else {
        format!("它只认：`{}`。", known.join(" "))
    };
    format!("`{sub}` 不认识的开关 `{bad}`。\n{list}\n{hint}")
}

/// 编辑距离最近的那个开关，只认 ≤ 2 且唯一最近的；差太远就不猜。
fn nearest<'a>(known: &[&'a str], bad: &str) -> Option<&'a str> {
    let mut hit: Option<(usize, &str)> = None;
    for cand in known {
        let d = edit_distance(bad, cand);
        if d <= 2 && hit.map_or(true, |(best, _)| d < best) {
            hit = Some((d, cand));
        }
    }
    hit.map(|(_, c)| c)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    /// 去空白比对：折行只许动空格与换行，一个字都不许丢。
    fn squash(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    #[test]
    fn 够窄的用法行一个字节都不动() {
        let text = "第一行\n  缩进的第二行\n\n  短\n";
        let out = wrap_block(text, 100);
        assert_eq!(out, vec!["第一行", "  缩进的第二行", "", "  短"]);
    }

    #[test]
    fn 超宽行按显示列折且续行沿用缩进() {
        // 30 个汉字 = 60 列，前面 20 个空格 → 一行 80 列，塞进 60 列就得折
        let body = "一二三四五六七八九十".repeat(3);
        let text = format!("{}{}", " ".repeat(20), body);
        let out = wrap_block(&text, 60);
        assert!(out.len() > 1, "该折成多行：{out:?}");
        for line in &out {
            assert!(
                text_cols(line) <= 60,
                "超宽了：{} 列 {line:?}",
                text_cols(line)
            );
        }
        assert!(out[0].starts_with(&" ".repeat(20)), "首行缩进要留住");
        assert!(
            out[1].starts_with(&" ".repeat(20)),
            "续行要沿用同一个缩进，不然看着像另起一段：{:?}",
            out[1]
        );
        assert_eq!(squash(&out.concat()), squash(&text), "一个字都不许丢");
    }

    #[test]
    fn 缩进深到把可用宽度压没时也不肯折成一两个字一行() {
        let text = format!("{}{}", " ".repeat(90), "甲".repeat(40));
        let out = wrap_block(&text, 100);
        for line in &out {
            assert!(text_cols(line) <= 100, "{} 列", text_cols(line));
        }
        // 可用列至少留 20，所以每行至少 10 个汉字
        assert!(out.iter().all(|l| squash(l).len() >= 10), "{out:?}");
    }

    #[test]
    fn 用法正文没有一行超宽() {
        let text = usage_text();
        let out = wrap_block(&text, TABLE_COLS);
        for line in &out {
            assert!(
                text_cols(line) <= TABLE_COLS,
                "第 {} 列：{line:?}",
                text_cols(line)
            );
        }
        assert_eq!(
            squash(&out.concat()),
            squash(&text),
            "折行只许动空白，正文一个字都不许丢"
        );
    }

    #[test]
    fn 七条判据都在表宽以内且标签补到同一列() {
        let entries = list_entries();
        assert_eq!(entries.len(), 7);
        for (tag, body) in entries {
            let lines = entry_lines(tag, body);
            for line in &lines {
                assert!(
                    text_cols(line) <= TABLE_COLS,
                    "{tag} 超宽：{} 列 {line:?}",
                    text_cols(line)
                );
            }
            let head = &lines[0];
            let colon = head.find('：').expect("首行要有全角冒号");
            assert_eq!(
                text_cols(&head[..colon]),
                NAME_COLS,
                "{tag} 的说明没落在第 {NAME_COLS} 列：{head:?}"
            );
            assert_eq!(
                squash(&lines.concat()),
                squash(&format!("{tag}：{body}")),
                "{tag} 折行丢了字"
            );
            for line in &lines[1..] {
                assert!(
                    line.starts_with(&" ".repeat(NAME_COLS + 2)),
                    "{tag} 续行缩进不对：{line:?}"
                );
            }
        }
    }

    #[test]
    fn 拼错一个字母当场拦下并指路() {
        let a = argv("script --rect 864,0,192,36 --seg expand");
        let (at, bad) = unknown_flag(&a, "script").expect("`--seg` 必须被认出来");
        assert_eq!((at, bad.as_str()), (3, "--seg"));
        let note = unknown_flag_note("script", "--seg", &a, at);
        assert!(note.contains("不认识的开关 `--seg`"), "{note}");
        assert!(note.contains("最接近的是 `--segs`"), "{note}");
        assert!(
            note.contains("`--base --out --park --rect --screen --segs`"),
            "白名单要原样列出来：{note}"
        );
    }

    #[test]
    fn 别的子命令的开关不会被当成拼错() {
        let a = argv("script --rect 1,2,3,4 --timing /tmp/t");
        let (at, bad) = unknown_flag(&a, "script").expect("`--timing` 不是 script 的");
        let note = unknown_flag_note("script", &bad, &a, at);
        assert!(note.contains("`--timing` 是 `check` 的开关"), "{note}");
        assert!(!note.contains("最接近"), "已经知道归属就不该再猜：{note}");
    }

    #[test]
    fn 等号写法与空格写法算同一个开关() {
        assert!(unknown_flag(
            &argv("compose --beats=a --hover-log b --windows c --out d"),
            "compose"
        )
        .is_none());
        assert!(unknown_flag(
            &argv("compose --beats a --hover-log b --windows c --out d"),
            "compose"
        )
        .is_none());
    }

    #[test]
    fn 值以双横线开头时提示改用等号() {
        let a = argv("script --rect 1,2,3,4 --out --weird");
        let (at, bad) = unknown_flag(&a, "script").expect("`--weird` 落在值的位置上");
        assert_eq!(bad, "--weird");
        let note = unknown_flag_note("script", &bad, &a, at);
        assert!(note.contains("在等一个值"), "{note}");
        assert!(note.contains("`--out=…`"), "{note}");
    }

    #[test]
    fn screen_什么都不吃() {
        let a = argv("screen --rect 1,2,3,4");
        let (at, bad) = unknown_flag(&a, "screen").expect("`screen` 不吃任何开关");
        let note = unknown_flag_note("screen", &bad, &a, at);
        assert!(note.contains("什么都不吃"), "{note}");
    }

    #[test]
    fn 差太远就不猜() {
        let a = argv("script --rect 1,2,3,4 --zzzzzzz 1");
        let (at, bad) = unknown_flag(&a, "script").expect("不认识的开关");
        let note = unknown_flag_note("script", &bad, &a, at);
        assert!(!note.contains("最接近"), "{note}");
        assert!(
            !note.contains("的开关，`script` 不吃"),
            "不属于任何子命令就别乱认：{note}"
        );
        assert!(note.contains("按默认值跑"), "{note}");
    }

    #[test]
    fn 认得的组合一个都不误伤() {
        assert!(unknown_flag(
            &argv("check d --mem-external 61.5 --readout /tmp/r"),
            "check"
        )
        .is_none());
        assert!(unknown_flag(&argv("check a --i-approve-desktop-takeover"), "check").is_none());
        assert!(unknown_flag(
            &argv("drill --rect 1,2,3,4 --segs expand --screen 0,0,2560,1440 --tol 50"),
            "drill"
        )
        .is_none());
        assert!(unknown_flag(
            &argv("collect --script s --beats-out b --windows-out w --period 25"),
            "collect"
        )
        .is_none());
        assert!(unknown_flag(
            &argv("cursor --script s --rect 1,2,3,4 --product-hover h --tol 50"),
            "cursor"
        )
        .is_none());
    }

    #[test]
    fn 七个入口各有白名单且与取值开关清单对得上() {
        assert_eq!(SUB_FLAGS.len(), 7, "认得的子命令就这七个");
        for (name, known) in SUB_FLAGS {
            for f in *known {
                assert!(
                    *f == APPROVE || VALUE_FLAGS.contains(f),
                    "`{name}` 登记了 `{f}`，但它既不是批准开关也不在 VALUE_FLAGS 里"
                );
            }
        }
        for f in VALUE_FLAGS {
            assert!(
                SUB_FLAGS.iter().any(|(_, known)| known.contains(f)),
                "`{f}` 在 VALUE_FLAGS 里，却没有任何子命令登记它 —— 那它就是个死开关"
            );
        }
        let mut all: Vec<&str> = SUB_FLAGS
            .iter()
            .flat_map(|(_, k)| k.iter().copied())
            .collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(
            all.len(),
            VALUE_FLAGS.len() + 1,
            "去重后应恰好是 26 个取值开关 + 批准开关"
        );
    }

    #[test]
    fn 同一个开关给两遍当场拦下并说清哪份被用() {
        let a = argv("script --rect 864,0,192,36 --rect 1000,0,192,36 --out /tmp/x.txt");
        let (name, first, second) = duplicate_value_flag(&a).expect("`--rect` 给了两遍");
        assert_eq!((name.as_str(), first, second), ("--rect", 1, 3));
        assert_eq!(flag_value_at(&a, first), "864,0,192,36");
        assert_eq!(flag_value_at(&a, second), "1000,0,192,36");
    }

    #[test]
    fn 等号写法与空格写法混着来也算两遍() {
        let a = argv("script --rect=864,0,192,36 --out /tmp/x.txt --rect 1000,0,192,36");
        let (_, first, second) = duplicate_value_flag(&a).expect("两种写法是同一个开关");
        assert_eq!((first, second), (1, 4));
    }

    #[test]
    fn 开关各给一遍不误伤() {
        let a = argv(
            "drill --rect 1,2,3,4 --segs expand --screen 0,0,2560,1440 --tol 50 --park left \
             --base 1000 --lead 1500 --period 25 --hover-log /tmp/h",
        );
        assert!(duplicate_value_flag(&a).is_none());
        let b = argv("check d --mem-external 61.5 --readout /tmp/r --timing /tmp/t");
        assert!(duplicate_value_flag(&b).is_none());
    }

    #[test]
    fn 批准开关不是取值开关重复也不算() {
        assert!(!VALUE_FLAGS.contains(&APPROVE));
        let a = argv(&format!("drill {APPROVE} {APPROVE} --hover-log /tmp/h"));
        assert!(duplicate_value_flag(&a).is_none());
    }

    #[test]
    fn 编辑距离只为指路() {
        assert_eq!(edit_distance("--seg", "--segs"), 1);
        assert_eq!(edit_distance("--rekt", "--rect"), 1);
        assert_eq!(edit_distance("--zzzzzzz", "--rect"), 7);
        assert_eq!(nearest(&["--segs", "--screen"], "--segn"), Some("--segs"));
        assert_eq!(nearest(&["--segs", "--screen"], "--zzzzzzz"), None);
    }

    #[test]
    fn 多出来的位置参数当场拦下并指路() {
        let a = argv("script 864,0,192,36 --rect 1000,0,192,36 --out /tmp/x.txt");
        let (at, bad) = leftover_positional(&a, "script").expect("`864,0,192,36` 没人认领");
        assert_eq!((at, bad.as_str()), (1, "864,0,192,36"));
        let note = leftover_positional_note("script", &bad, at, None);
        assert!(note.contains("第 2 个参数 `864,0,192,36`"), "{note}");
        assert!(note.contains("大概漏写了开关名"), "{note}");
        assert!(note.contains("`--rect 864,0,192,36`"), "{note}");
        assert!(
            note.contains("--base --out --park --rect --screen --segs"),
            "白名单要原样列出来：{note}"
        );
    }

    #[test]
    fn 批准开关不吃值也不吃等号() {
        // 等号写法：分派之前就点名是那截等号在挡路
        assert_eq!(
            approve_with_equals(&argv(
                "drill --i-approve-desktop-takeover=1 --rect 1,2,3,4 --tol 50"
            )),
            Some(1)
        );
        assert_eq!(
            approve_with_equals(&argv("check d --i-approve-desktop-takeover=")),
            Some(2),
            "等号后面空着也是带了等号"
        );
        // 原样一个词、以及别的开关带等号，都不归这一道
        assert!(
            approve_with_equals(&argv("drill --i-approve-desktop-takeover --tol=50")).is_none()
        );
        assert!(approve_with_equals(&argv("drill --i-approve-desktop-takeovers=1")).is_none());

        // 空格写法：那个词成了没人认领的位置参数，得点明前面那个开关不吃值
        let a = argv("drill --i-approve-desktop-takeover 1 --rect 1,2,3,4 --segs expand");
        let (at, bad) = leftover_positional(&a, "drill").expect("`1` 没人认领");
        assert_eq!((at, bad.as_str()), (2, "1"));
        let note = leftover_positional_note("drill", &bad, at, Some(APPROVE));
        assert!(note.contains("不吃值"), "{note}");
        assert!(note.contains("只认原样那一个词"), "{note}");
        assert!(!note.contains("大概漏写了开关名"), "别指错方向：{note}");
    }

    #[test]
    fn 开关的值不算位置参数() {
        assert!(
            leftover_positional(&argv("script --rect 1,2,3,4 --out /tmp/x"), "script").is_none()
        );
        // 等号写法自带值，不占下一个词 —— 后面的词才是没人认领的那个
        let a = argv("script --rect=1,2,3,4 /tmp/x");
        assert_eq!(leftover_positional(&a, "script").map(|(i, _)| i), Some(2));
        let b = argv("drill --i-approve-desktop-takeover --rect 1,2,3,4 --segs expand --tol 50");
        assert!(leftover_positional(&b, "drill").is_none(), "批准开关不吞值");
    }

    #[test]
    fn check_的项名不归位置闸管() {
        assert!(!NO_POSITIONAL.contains(&"check"));
        assert!(!NO_POSITIONAL.contains(&"screen"));
        let a = argv("check d --readout /tmp/r --mem-external 61.5");
        assert!(leftover_positional(&a, "check").is_none());
        assert_eq!(NO_POSITIONAL.len(), 5);
    }

    #[test]
    fn 值的位置上站着另一个开关当场拦下() {
        let a = argv("script --rect --segs expand");
        assert_eq!(
            value_taken_by_flag(&a),
            Some(("--rect", 1, "--segs")),
            "`--segs` 占了 `--rect` 的值位"
        );
        let b = argv("script --rect 864,0,192,36 --out --park left");
        assert_eq!(value_taken_by_flag(&b), Some(("--out", 3, "--park")));
        let c = argv("script --rect 864,0,192,36 --base --park left");
        assert_eq!(value_taken_by_flag(&c), Some(("--base", 3, "--park")));
    }

    #[test]
    fn 值不是开关就放过() {
        assert!(value_taken_by_flag(&argv("script --rect 864,0,192,36 --out /tmp/x")).is_none());
        // 等号写法自带值，下一个词再怎么像开关也不算它的值
        assert!(value_taken_by_flag(&argv("script --rect=864,0,192,36 --segs expand")).is_none());
        // 值真以 `--` 开头只能走等号写法
        assert!(value_taken_by_flag(&argv("script --out=--x.txt")).is_none());
        // 布尔开关不吞值，后面跟开关是正常的
        assert!(
            value_taken_by_flag(&argv("drill --i-approve-desktop-takeover --rect 1,2,3,4"))
                .is_none()
        );
        // 只剩开关没跟值归缺值闸，这里不重复报
        assert!(value_taken_by_flag(&argv("script --rect")).is_none());
    }

    #[test]
    fn 两个开关挨着时先骂没跟值() {
        // 同一个开关连给两遍也是「第一份没跟值」，重复闸排在它后面才有意义
        let a = argv("script --rect --rect 1000,0,192,36");
        assert_eq!(value_taken_by_flag(&a), Some(("--rect", 1, "--rect")));
        assert!(duplicate_value_flag(&a).is_some(), "重复闸照旧认得出");
    }

    #[test]
    fn 等号后面空着当场拦下() {
        // 三条实测病态：`--rect=` 要走到解矩形才炸「实得 ""」，`--out=` 要走到落盘才炸
        assert_eq!(
            empty_equals_value(&argv("script --rect= --out /tmp/x")),
            Some(("--rect", 1))
        );
        assert_eq!(
            empty_equals_value(&argv("script --out= --rect 864,0,192,36")),
            Some(("--out", 1)),
            "落盘那一刻才炸的那一例也拦得住"
        );
        // 段名有自己的空表文案，但闸更早，同样当场拦
        assert_eq!(
            empty_equals_value(&argv("script --segs= --rect 864,0,192,36 --out /tmp/x")),
            Some(("--segs", 1))
        );
    }

    #[test]
    fn 等号后面有东西就不归这道闸() {
        // 正常等号写法 / 空格写法都不许误报
        assert!(empty_equals_value(&argv("script --rect=864,0,192,36 --out /tmp/x")).is_none());
        assert!(empty_equals_value(&argv("script --rect 864,0,192,36 --out /tmp/x")).is_none());
        // 空串就是空：`--park=` 与 `--rect=` 一样拦
        assert_eq!(
            empty_equals_value(&argv("script --rect 864,0,192,36 --park=")),
            Some(("--park", 3))
        );
        // 只剩开关没跟值归缺值闸；值与开关之间有等号的归值被占闸
        assert!(empty_equals_value(&argv("script --rect")).is_none());
        assert!(empty_equals_value(&argv("script --rect --segs expand")).is_none());
        // 布尔开关带等号不是缺值
        assert!(
            empty_equals_value(&argv("drill --i-approve-desktop-takeover= --rect 1,2,3,4"))
                .is_none()
        );
        // 认不出的开关带等号归未知开关那道，不由这儿冒名
        assert!(empty_equals_value(&argv("script --rectt= --rect 864,0,192,36")).is_none());
    }

    #[test]
    fn 等号空值闸排在缺值之后未知开关之前() {
        // 只剩开关没跟值：缺值闸先报，报的不是「等号后面空着」
        let a = argv("script --rect");
        assert!(dangling_value_flag(&a).is_some());
        assert!(empty_equals_value(&a).is_none());
        // 未知开关与空值同时出现：未知闸认得出 `--shape`，空值闸认得出 `--rect=`，
        // 两个都在 main 里先后排 —— 先报「值压根没给」，再报「认不出的开关」
        let b = argv("script --shape --rect=");
        assert!(unknown_flag(&b, "script").is_some());
        assert_eq!(empty_equals_value(&b), Some(("--rect", 2)));
    }

    #[test]
    fn 闭集开关的空值文案要把可取值还回去() {
        // 第一百二十四批的代价：`--segs=` 原先报「段名列表是空的：至少给一段
        // （expand / collapse / sweep / blip）」，被等号空值闸接走之后一个段名都不剩。
        let segs = enum_values_line("--segs").expect("--segs 是闭集开关");
        for word in ["expand", "collapse", "sweep", "blip"] {
            assert!(segs.contains(word), "缺了 {word}：{segs}");
        }
        assert!(segs.contains("逗号"), "该说清多段怎么写：{segs}");
        assert!(segs.contains("`--segs` 认的值"), "该点名是哪个开关：{segs}");
        // 停车侧同源：原先「停车侧只认 left / right，实得 ``」也被接走了
        let park = enum_values_line("--park").expect("--park 是闭集开关");
        assert_eq!(
            park,
            "`--park` 认的值（停车侧只认这两个词）：left / right。"
        );
        // 路径 / 数值 / 矩形没有可枚举的取值，不许替它们编一句
        for flag in ["--rect", "--out", "--tol", "--screen"] {
            assert!(enum_values_line(flag).is_none(), "{flag} 不是闭集开关");
        }
    }

    #[test]
    fn 闭集表里的开关都在取值开关清单里() {
        // `enum_values_line` 只有走得到那两道闸才有用，而那两道闸只认 `VALUE_FLAGS`。
        // 登记了一个不在清单里的开关，等于写了一张永远用不上的表。
        for (flag, values, hint) in ENUM_VALUES {
            assert!(
                VALUE_FLAGS.contains(flag),
                "{flag} 不在 VALUE_FLAGS 里，这张表用不上"
            );
            assert!(!values.is_empty(), "{flag} 一个值都没登记");
            assert!(!hint.is_empty(), "{flag} 没说清这些值是什么");
        }
        // 表里不许有重复登记
        let mut seen: Vec<&str> = Vec::new();
        for (flag, _, _) in ENUM_VALUES {
            assert!(!seen.contains(flag), "{flag} 登记了两遍");
            seen.push(flag);
        }
    }

    #[test]
    fn 只有四个整数才认成矩形() {
        assert!(looks_rect("864,0,192,36"));
        assert!(looks_rect("-100,0,192,36"));
        assert!(!looks_rect("864,0,192"));
        assert!(!looks_rect("a,b,c,d"));
        assert!(!looks_rect("/tmp/x.txt"));
    }

    #[test]
    fn 周期越界在命令行就拦下并说清两头() {
        for bad in [0u32, 3, 4, 1_001, 99_999] {
            let note = period_range_note(bad).unwrap_or_else(|| format!("{bad} 越界却没拦"));
            assert!(note.contains(&format!("`{bad}`")), "要点名给的值：{note}");
            assert!(note.contains("5…1000"), "要点名区间：{note}");
            assert!(note.contains("15.6"), "下限的理由是默认定时器：{note}");
            assert!(note.contains("分辨率"), "上限的理由是分辨率：{note}");
        }
        for good in [5u32, 25, 999, 1_000] {
            assert!(period_range_note(good).is_none(), "{good} 在区间里不该拦");
        }
    }

    #[test]
    fn 周期区间与库层那份是同一份() {
        assert_eq!(verify_rig::collect::MIN_PERIOD_MS, 5);
        assert_eq!(verify_rig::collect::MAX_PERIOD_MS, 1_000);
        for ok in [5u32, 25, 1_000] {
            assert!(verify_rig::collect::period_in_range(ok), "{ok} 该在区间里");
        }
        for bad in [0u32, 4, 1_001] {
            assert!(
                !verify_rig::collect::period_in_range(bad),
                "{bad} 不该在区间里"
            );
        }
        // 库层那道兜底也得还认这同一份区间：命令行绕过去时 `plan` 自己拦。
        assert!(verify_rig::collect::plan(&[], 3)
            .unwrap_err()
            .contains("5…1000"));
    }

    #[test]
    fn 提前量越界在命令行就拦下并说清两头() {
        // 下界随周期走：25 ms 采样 → 125。
        for bad in [0u64, 1, 124, 60_001, u64::MAX] {
            let note = lead_range_note(bad, 25).unwrap_or_else(|| format!("{bad} 越界却没拦"));
            assert!(note.contains(&format!("`{bad}`")), "要点名给的值：{note}");
            assert!(note.contains("125…60000"), "要点名区间：{note}");
        }
        let low = lead_range_note(0, 25).expect("0 该拦");
        assert!(low.contains("迟到超过两拍"), "下限要说清症状：{low}");
        assert!(
            low.contains("一个采样周期（25 ms）"),
            "下限要带上周期：{low}"
        );
        let high = lead_range_note(60_001, 25).expect("60001 该拦");
        assert!(
            high.contains("真要卡某个时刻"),
            "上限要说清不是这件事：{high}"
        );
        for good in [125u64, 1_500, 60_000] {
            assert!(lead_range_note(good, 25).is_none(), "{good} 在区间里不该拦");
        }
        // 周期变了，下界跟着走。
        assert!(
            lead_range_note(1_099, 1_000).is_some(),
            "周期 1000 时下限是 1100"
        );
        assert!(lead_range_note(1_100, 1_000).is_none());
    }

    #[test]
    fn 提前量区间与库层那份是同一份() {
        assert_eq!(verify_rig::drill::DEFAULT_LEAD_MS, 1_500);
        assert_eq!(verify_rig::drill::MIN_LEAD_MS, 100);
        assert_eq!(verify_rig::drill::MAX_LEAD_MS, 60_000);
        for period in [5u32, 25, 1_000] {
            let min = verify_rig::drill::min_lead_ms(period);
            assert!(
                verify_rig::drill::lead_in_range(min, period),
                "{min} 该在下界上"
            );
            assert!(
                !verify_rig::drill::lead_in_range(min - 1, period),
                "{} 不该在区间里",
                min - 1
            );
            assert!(verify_rig::drill::lead_in_range(1_500, period));
            assert!(!verify_rig::drill::lead_in_range(60_001, period));
        }
    }
}
