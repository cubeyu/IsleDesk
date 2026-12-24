//! `verify-rig` —— 把 A–D 四条实机验收固化成程序：**取证在 Win32，判定是纯函数**。
//!
//! ⚠️ 这个二进制会在用户桌面上抓窗口帧、发悬停消息、读系统读数。**没有用户明确批准的隔离
//! 桌面，一次都不许跑**（入口在 `main.rs`，没有批准开关直接退 3）。红线常量
//! `AUTOSTART_WRITE_ALLOWED` / `OVERLAY_ALLOWED` 在本 crate 里既不读也不写，原样不动。
//!
//! 分层：
//! - [`judge`]：纯函数判定 + 阈值常量。**Linux 上可单测**。
//! - [`media`]：A–D ① 的对账（两行曲目 / 状态词 / 进度比）。同样是纯函数，期望值取自
//!   `isle_core::media` 里产品画字用的那一份 `track_view`，不另写一套降级规则。
//! - [`transport`]：A–D ② 的对账（点了一次之后播放器动没动）。纯函数，两份证据都是落盘日志。
//! - [`timing`]：A–D ③ 的对账（展开 / 收回 / 快速划过 / 短暂划出四条时序）。纯函数，吃一份
//!   采样文本；`examples/timing_fixture.rs` 用产品自己的 `island_hover` 按 25 ms 拍出 golden。
//! - [`cursor`]：③ 的指针那一半 —— 脚本化的指针路径按几何该看见哪些进出，再与产品
//!   `ISLED_HOVER_LOG` 对账；对不上判未核实（指针没送进窗口 vs 岛没收到，这一层分不出来）。
//!   纯函数，Linux 上可单测。
//! - [`collect`]：③ 的采集器本体 —— 脚本路径 + 采样周期编成动作时间表，用一个可注入的
//!   [`collect::Probe`]（挪光标 / 量宽 / 读钟）执行掉，落宽度拍与段窗口两个文件。循环是纯的，
//!   Linux 上可用假探针整条跑；`SetCursorPos` 那一手在 `#[cfg(windows)]` 里，只有真桌面能回答。
//! - [`compose`]：③ 的采样文本怎么来 —— 把绝对时刻的宽度拍与产品 `ISLED_HOVER_LOG` 的见证
//!   按声明的窗口合成（绝对→段内相对），不补造见证、不跨段借行。纯函数，Linux 上可单测。
//! - [`drill`]：③ 的一键演练 —— 重定基线（脚本里的绝对 `base=` 总会过期）→ 采集 → 收尾清场
//!   （指针停回岛外、量静息宽）→ 回读自检 → 合成，每步各留一行账。判定仍交 `check h`，
//!   不另立口径。循环只经 [`collect::Probe`]，Linux 上可用假探针整条跑。
//! - [`script`]：③ 的路径脚本生成器 —— 岛矩形 + 段名 → 带 `base=` 的脚本正文，坐标与相对
//!   毫秒全由矩形与段长推出来，省掉真机上手写绝对毫秒。生成即自检（`parse_paths` +
//!   `plan` 两关过不了就报错），纯函数，Linux 上可单测。
//! - [`report`]：判定怎么打表 / 落证据 / 合成退出码。**跨平台** —— `check t` 只读两个文件、
//!   `check h` 只读一份采样，所以它们在 Linux 上也能真跑，不必等隔离桌面。
//! - `evidence`（`#[cfg(windows)]`）：只取证、不判定 —— 抓帧、枚举窗口、发消息、读系统数。
//!
//! `isle-core` 是本 crate 的**跨平台**依赖（第二十一批起）：读数行的解与三枚文本的类型都在
//! 那边，判定复用同一份解析器；`isle-win32` 仍只在 Windows 上用。

/// 往 stdout 打一行，**写不进去就当没事**。
///
/// 为什么不用 `println`：它写失败就 `panic!`，于是最普通的用法 ——
/// `verify-rig --help | head -8`、`check h --timing | head` —— 会在下游关掉管道之后
/// 以 rc=**101** 收场（`failed printing to stdout: Broken pipe`）。147、148 两批的现场
/// 记录里都留着这一条，看起来像程序崩了，其实只是筛行。这里的契约是：下游不要了就不写，
/// 退出码仍由判定结果决定。
///
/// 代价：真正的写失败（磁盘满、stdout 指到坏文件）也不会报 —— 这是本 crate 里唯一
/// 靠退出码之外的通道说话的场合（报表与判定），宁可不报也不假崩。
#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::io::stdout().write_all(format!($($arg)*).as_bytes());
        let _ = ::std::io::stdout().write_all(b"\n");
    }};
}

/// 同 [`say`]，但不换行（`print` 的替身）。
#[macro_export]
macro_rules! sayf {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::io::stdout().write_all(format!($($arg)*).as_bytes());
    }};
}

pub mod collect;
pub mod compose;
pub mod cursor;
pub mod drill;
pub mod judge;
pub mod media;
pub mod report;
pub mod screen;
pub mod script;
pub mod timing;
pub mod transport;

#[cfg(windows)]
pub mod evidence;

pub use timing::{
    blip_verdict, collapse_track_verdict, expand_track_verdict, timing_verdict, tracks, Seen, Seg,
    Track, ISLAND_EXPAND_W, ISLAND_REST_W,
};
pub use transport::{
    coverage_of, coverage_verdict, last_accepted, reaction_of, reaction_verdict, CmdTally,
    Coverage, RATIO_REWIND_PP, REACTION_MS,
};

pub use media::{
    media_log_verdict, media_verdict, parse_state, ratio_pct_verdict, side_of_line, state_word,
    text_matches, MediaSide, SystemMedia, MEDIA_MAX_AGE_MS, MEDIA_TEXT_MAX_PX, RATIO_TOLERANCE_PP,
};

pub use judge::{
    activity_verdict, all_of, battery_of, battery_verdict, collapse_verdict, expand_verdict,
    frame_active, frame_delta, grid_changed_cells, grid_means, icon_verdict,
    icon_verdict_from_pixels, mem_verdict, pearson, pid_diff, readout_verdict, screen_percent,
    screen_wifi, thumbnail_verdict, volume_verdict, wifi_link_of, wifi_verdict, NewPids,
    ScreenSide, ScreenWifi, SystemBattery, SystemSide, Verdict, WifiLink, ACTIVE_CHANGED_PX,
    ACTIVE_MAX_DELTA, BATTERY_TOLERANCE_PP, HOVER_COLLAPSE_BUDGET_MS, HOVER_EXPAND_BUDGET_MS,
    ICON_MIN_R, MEM_TOLERANCE_PP, READOUT_MAX_AGE_MS, THUMB_CELL_MIN_DELTA, THUMB_COLS,
    THUMB_MIN_DIFFERING, THUMB_ROWS, VOLUME_TOLERANCE_PP,
};

#[cfg(test)]
mod tests {
    /// 往 stdout 写字一律走 [`say`] / [`sayf`]，**不许再出现 `println!`**。
    ///
    /// 理由：`println!` 写失败就 panic，`--help | head`、`check h --timing | head` 这类
    /// 最常见的用法会以 rc=101 收场。第一百四十九批把三个文件里的打印点全换掉了，
    /// 这条闸防的是「下次又写回 `println!`」—— 这种事一旦发生，冒烟只在 Linux 上拦得住，
    /// Windows 侧还没有对应的管道用例。
    ///
    /// 只扫生产段（第一个 `#[cfg(test)]` 之前，本模块自己的那条字符串也不算）：
    /// 单测里打调试信息不影响 CLI 的退出码。
    #[test]
    fn 往stdout写字不许用println宏() {
        let files = [
            ("main.rs", include_str!("main.rs")),
            ("report.rs", include_str!("report.rs")),
        ];
        for (name, text) in files {
            let prod = text.split("#[cfg(test)]").next().unwrap_or(text);
            for (i, line) in prod.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                // `eprintln!` 里含 `println!` 这一串字，不能一起判。
                if line.contains("println!") && !line.contains("eprintln!") {
                    panic!(
                        "{name}:{} 里出现 `println!`（写失败会 panic；改用 say!）：{line}",
                        i + 1
                    );
                }
            }
        }
    }
}
