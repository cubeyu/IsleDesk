//! A–D ① 的判定层：**屏上两行曲目 / 状态词 / 进度比** 与系统侧 GSMTC 读数逐项对账。
//!
//! 为什么单开一层：`judge` 里已有电量 / 音量 / Wi-Fi 三项的对账，① 要判的东西不一样 ——
//! 它比的是**文本**（曲名、艺人）和一个**比例**（进度条填充），不是百分比数字。
//!
//! 期望值不从 OCR 猜，也不在本文件里重写一遍降级规则：`track_view` 是产品画字用的同一份
//! 函数（`isle_core::media`），这里传一个「宽到不会截断」的上限去取它本该写出的两行。
//! 于是「产品改了降级规则、判定没跟上」这种漂移在类型层面就不成立。
//!
//! 三条口径：
//!
//! 1. **截断不是错**：真机用 `GdiMeasurer`，这里用估算器，同一个标题可能截在差一个字的位置。
//!    所以屏上文本以 `…` 结尾时按前缀比（`text_matches`），不带省略号则逐字比 —— 这样既不会
//!    放过「写错歌名」，也不会把「量宽方式不同」判成失败。
//! 2. **直播流不画进度**：`duration <= 0` 时产品根本不画条（`media::ratio` 返回 `None`）。
//!    屏上这时有数字才是错，`None` 对 `None` 才算对上。
//! 3. **没显示就是没验**：岛没进媒体态（宽度不够、没度量器、会话已关）时屏上两行根本不存在，
//!    整条判「未核实」并写明原因 —— 不拿「空 == 空」凑一个 PASS。

use isle_core::media::{ratio, track_view, Playback, Track};
use isle_core::media_log;
use isle_core::system_media;

use crate::judge::{all_of, Verdict};

/// 「不截断」的文本宽度上限。产品按真实像素截断，这里只要它本该写出的原字。
pub const MEDIA_TEXT_MAX_PX: i32 = i32::MAX / 2;

/// 进度比的容差（百分点）。条的填充按像素算，1 pp 已是亚像素级差异。
pub const RATIO_TOLERANCE_PP: u8 = 1;

/// 文本被截断时产品补的省略号。
pub const ELLIPSIS: char = '…';

/// 状态词（读数字段里记的那四个小写 token）。
///
/// 词表在 `isle_core::media::Playback::word` 定死，这里只是转一手 —— 判定侧不许另写一套拼写，
/// 否则产品改词、判定没跟上，两边都「自洽」而对不上。
///
/// 产品屏上画的是三角 / 双竖条，不画词 —— 词只进对账文件，供判定与日志用。
pub fn state_word(playback: Playback) -> &'static str {
    playback.word()
}

/// 词 → 状态。只认产品写出去的四个词（大小写、别名一律当不认识）。
pub fn parse_state(word: &str) -> Option<Playback> {
    Playback::from_word(word)
}

/// 屏上（或落盘那一行）媒体侧的读数。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaSide {
    /// 第一行原样
    pub line1: String,
    /// 第二行；产品没画第二行就是 `None`
    pub line2: Option<String>,
    /// 状态
    pub state: Playback,
    /// 进度条填充（百分点）；没画条是 `None`
    pub ratio_pct: Option<u8>,
}

impl MediaSide {
    /// 从落盘字段拼出来。状态词不认识 → `None`（说明文件被别的东西写过，宁可未核实）。
    pub fn of(
        line1: &str,
        line2: Option<&str>,
        state: &str,
        ratio_pct: Option<u8>,
    ) -> Option<Self> {
        let line2 = line2
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some(Self {
            line1: line1.trim().to_string(),
            line2,
            state: parse_state(state)?,
            ratio_pct,
        })
    }
}

/// 系统侧（GSMTC）读数。
#[derive(Clone, Debug)]
pub struct SystemMedia {
    /// 曲目元数据（原样，不预清洗）
    pub track: Track,
    /// 播放状态
    pub playback: Playback,
    /// 位置（秒）。读不到就是 0
    pub position_s: f64,
    /// 时长（秒）。直播流 / 读不到就是 0
    pub duration_s: f64,
}

/// 屏上文本与产品应有的文本是否对得上。
///
/// 不带省略号：逐字比（去首尾空白）。带省略号：按省略号之前的部分比前缀 —— 真机用
/// `GdiMeasurer`、判定用估算器，同一个标题可能差一个字的截断位置，那不是缺陷。
/// 只剩一个省略号（前缀为空）不认：那不是任何标题，是噪声。
pub fn text_matches(screen: &str, actual: &str) -> bool {
    let screen = screen.trim();
    let actual = actual.trim();
    match screen.strip_suffix(ELLIPSIS) {
        Some(prefix) => {
            let prefix = prefix.trim_end();
            !prefix.is_empty() && actual.starts_with(prefix)
        }
        None => screen == actual,
    }
}

/// 产品本该写出的两行（不截断）。
fn expect_lines(system: &SystemMedia) -> (String, Option<String>) {
    let view = track_view(&system.track, system.playback, MEDIA_TEXT_MAX_PX, 96);
    (view.line1, view.line2)
}

/// 进度条该填多少（百分点）。不画条时是 `None`。
fn expect_ratio_pct(system: &SystemMedia) -> Option<u8> {
    if !system.playback.has_track() {
        // 没在播：屏上没有条，`snapshot` 里的旧位置也不该画
        return None;
    }
    let r = ratio(system.position_s, system.duration_s)?;
    Some((r * 100.0).round().clamp(0.0, 100.0) as u8)
}

/// 进度条一格。
pub fn ratio_pct_verdict(screen: Option<u8>, system: &SystemMedia) -> Verdict {
    match (expect_ratio_pct(system), screen) {
        (None, None) => Verdict::Pass,
        (None, Some(p)) => Verdict::Fail {
            expected: "不画进度条（未在播 / 直播流没有时长）".to_string(),
            actual: format!("{p}%"),
        },
        (Some(want), None) => Verdict::Fail {
            expected: format!("{want}%"),
            actual: "没画进度条".to_string(),
        },
        (Some(want), Some(p)) => {
            if p.abs_diff(want) <= RATIO_TOLERANCE_PP {
                Verdict::Pass
            } else {
                Verdict::Fail {
                    expected: format!("{want}%"),
                    actual: format!("{p}%"),
                }
            }
        }
    }
}

/// ①的整条判定：两行 / 状态 / 进度比 四项合成。
///
/// `screen` 为 `None` 时**不拆开判**：岛根本没进媒体态，四项全没有，判一条「未核实」比
/// 判四个「未核实」更接近事实。
pub fn media_verdict(screen: Option<&MediaSide>, system: &SystemMedia) -> Verdict {
    let Some(screen) = screen else {
        return Verdict::unverified(
            "岛没进媒体态（宽度不够 / 没度量器 / 会话已关），屏上没有两行可比",
        );
    };

    let (want1, want2) = expect_lines(system);

    let line1 = if text_matches(&screen.line1, &want1) {
        Verdict::Pass
    } else {
        Verdict::Fail {
            expected: want1.clone(),
            actual: screen.line1.clone(),
        }
    };

    let line2 = match (&want2, &screen.line2) {
        (None, None) => Verdict::Pass,
        (None, Some(got)) => Verdict::Fail {
            expected: "没有第二行".to_string(),
            actual: got.clone(),
        },
        (Some(want), None) => Verdict::Fail {
            expected: want.clone(),
            actual: "没有第二行".to_string(),
        },
        (Some(want), Some(got)) => {
            if text_matches(got, want) {
                Verdict::Pass
            } else {
                Verdict::Fail {
                    expected: want.clone(),
                    actual: got.clone(),
                }
            }
        }
    };

    let state = if screen.state == system.playback {
        Verdict::Pass
    } else {
        Verdict::Fail {
            expected: state_word(system.playback).to_string(),
            actual: state_word(screen.state).to_string(),
        }
    };

    all_of(&[
        ("第一行", line1),
        ("第二行", line2),
        ("状态词", state),
        ("进度条", ratio_pct_verdict(screen.ratio_pct, system)),
    ])
}

/// 落盘那一行的年龄上限（毫秒）。
///
/// 岛写完一行后按 `HEARTBEAT_MS = 2 s` 心跳续写；**退回电量 / 音量时不写空行、只清键**，
/// 于是「最后一行有多旧」正好用来识别「岛此刻画的不是媒体两行」—— 不需要另加一个
/// 「退出媒体态」标记行，也就不会因为标记行漏写而误判。
///
/// 取 3.5 s = 心跳 2 s + 允许漏写一拍 + 1.5 s 调度抖动余量。比 2 s 小会把正常抖动判成过期，
/// 比两拍大则「岛停了」要多等一轮才认。
pub const MEDIA_MAX_AGE_MS: u64 = 3_500;

/// 落盘的一行 → 屏上那一侧。
///
/// 不返回 `Option`：`media_log::parse_line` 已经把「状态词不在词表里」的行整条作废了，
/// 能到这里来的 `Line` 状态一定可解 —— 再加一个永远为 `Some` 的出口只会让人以为那里有分支。
///
/// 这里**不重新拼文本**：`line1` / `line2` 原样搬，`ratio_pct` 原样搬 —— 落盘那份就是岛
/// 画出去的那份，中间任何一次清洗都会让「判定比的对象」和「屏上那块」不是同一个东西。
pub fn side_of_line(line: &media_log::Line) -> MediaSide {
    MediaSide::of(
        &line.line1,
        line.line2.as_deref(),
        line.state.word(),
        line.ratio_pct,
    )
    .expect("parse_line 已保证状态词可解")
}

/// 系统侧快照行 → 系统侧读数。
///
/// 快照是从真机读出来的那一份原值（`isle_core::system_media`），这里只做形状转换，
/// 不补默认值、不修正负数 —— 能拼成一行就说明写之前已经过校验。
pub fn system_of_snapshot(snap: &system_media::Snapshot) -> SystemMedia {
    SystemMedia {
        track: snap.track.clone(),
        playback: snap.playback,
        position_s: snap.position_s,
        duration_s: snap.duration_s,
    }
}

/// `at_ms` 这一刻（含）之前写下的最后一条完整行。
///
/// 为什么要「之后的行不算」：离线下系统侧快照是某一刻拍的，而媒体日志在拍完之后还会继续写
/// 心跳。若直接取文件最后一行，就是拿**更晚**的屏去比**更早**的系统值 —— 这段时间里换过一次
/// 歌，就会判成「第一行对不上」，而产品其实没错。现场读的那条路两边的钟是同一个，取到「之后
/// 的行」也不会发生；但判定只该有一份实现，所以这条口径对两条路一致。
pub fn last_at_or_before(
    entries: &[(u64, media_log::Line)],
    at_ms: u64,
) -> Option<&(u64, media_log::Line)> {
    entries.iter().rev().find(|(t, _)| *t <= at_ms)
}

/// ① 的落盘版：读 `ISLED_MEDIA_LOG` 的正文，先取「系统侧那一刻之前」的最后一条行，
/// 再判行龄，最后拿它比四项。
///
/// 三种情况一律「未核实」而不是「失败」，因为它们说明的是**没测到**，不是**做错了**：
///
/// 1. 文件里没有一条完整行 —— 岛从没真把媒体两行画出来过（或文件被别的进程写过，
///    `parse_line` 严校验把那些行全作废了）；
/// 2. 所有行都比系统侧读数晚 —— 快照拍在屏上变化之前，两边不是同一时刻；
/// 3. 行龄超上限 —— 岛此刻画的不是媒体两行（最常见是退回电量 / 音量）。
///
/// 只有「新鲜且可解」的行才进 [`media_verdict`]，那之后错就是真错了。
pub fn media_log_verdict(text: &str, now_ms: u64, system: &SystemMedia) -> Verdict {
    let entries = media_log::entries(text);
    if entries.is_empty() {
        return Verdict::unverified(
            "媒体读数文件里没有一条完整行（没画过 / 被别的进程写过）—— 岛没交代过屏上两行",
        );
    }
    let Some((at_ms, line)) = last_at_or_before(&entries, now_ms) else {
        return Verdict::unverified(format!(
            "媒体读数最早一条是 t={} 的，比系统侧读数（t={now_ms}）还晚 —— 快照拍在屏上变化之前，两边不是同一时刻",
            entries[0].0
        ));
    };
    let side = side_of_line(line);
    let age = now_ms.saturating_sub(*at_ms);
    if age > MEDIA_MAX_AGE_MS {
        return Verdict::unverified(format!(
            "媒体读数行是 {age} ms 前的（上限 {MEDIA_MAX_AGE_MS} ms）—— 岛此刻画的不是媒体两行"
        ));
    }
    media_verdict(Some(&side), system)
}

/// ① 的覆盖面：判据要的是「暂停 / 切歌 / 直播流」三种情形**都真出现过**，不是随便某一拍对得上。
///
/// 为什么单列一层：[`media_log_verdict`] 只看**最后一拍** —— 那一刻屏上写的对不对。如果跑 ①
/// 时只放了一首歌、没暂停过、没切过、没碰过直播，最后一拍当然对得上，而判据里那三种情形一次
/// 都没测。单拍绿 + 整条绿，就是「数字全绿但没测」。
///
/// 三种情形全从落盘行的**形状**认出来，不需要另记字段：
///
/// - **暂停**：`state` 是 `paused`（曲目可以不变，变的是状态词）；
/// - **切歌**：出现过两首不同曲目（屏上两行那两格的字变了）；
/// - **直播流**：有曲目但**没画进度条**（`media::ratio` 对 `duration <= 0` 返回 `None`，
///   产品这时不画条 —— 画满格等于说「已播完」）。
///
/// 「未在播放」那种占位行不算曲目：岛退回电量音量时它不代表任何一首歌。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// 完整行的条数
    pub total: usize,
    /// 带真曲目的行数
    pub real: usize,
    /// 「未在播放」占位行
    pub idle: usize,
    /// 带真曲目且状态是暂停的行数
    pub paused: usize,
    /// 带真曲目却没画进度条的行数（直播流 / 时长未知）
    pub without_bar: usize,
    /// 去重后的曲目（`line1` + 制表符 + `line2`，按首次出现排序）
    pub tracks: Vec<String>,
}

/// 数一遍日志里各种形状各出现过几行。
pub fn coverage_of(text: &str) -> Coverage {
    let mut cov = Coverage::default();
    for (_, line) in media_log::entries(text) {
        cov.total += 1;
        if !is_real_track(&line.line1) {
            cov.idle += 1;
            continue;
        }
        cov.real += 1;
        if line.state == Playback::Paused {
            cov.paused += 1;
        }
        if line.ratio_pct.is_none() {
            cov.without_bar += 1;
        }
        let key = match &line.line2 {
            Some(second) => format!("{}\t{second}", line.line1),
            None => line.line1.clone(),
        };
        if !cov.tracks.contains(&key) {
            cov.tracks.push(key);
        }
    }
    cov
}

/// 这一行第一格是不是一首真曲目（两个占位词都不算）。
fn is_real_track(line1: &str) -> bool {
    line1 != isle_core::media::PLACEHOLDER_IDLE && line1 != isle_core::media::PLACEHOLDER_TITLE
}

/// 覆盖面判据：三样缺一样就「未核实」，而且点名缺的是哪一样。
///
/// 不判 `Fail`：缺项说明的是**没测到**，不是**做错了**。产品在这三种情形下画得对不对，
/// 得等真机把这三种情形真走一遍再说。
pub fn coverage_verdict(cov: &Coverage) -> Verdict {
    if cov.real == 0 {
        return Verdict::unverified(format!(
            "媒体读数 {} 行里没有一条带曲目的记录（{} 行是「未在播放」）—— ① 一次都没测到",
            cov.total, cov.idle
        ));
    }
    let mut missing: Vec<&str> = Vec::new();
    if cov.paused == 0 {
        missing.push("暂停（曲目不变，只把状态词变成 paused）");
    }
    if cov.tracks.len() < 2 {
        missing.push("切歌（换一首，屏上曲名要变）");
    }
    if cov.without_bar == 0 {
        missing.push("直播流（时长 ≤ 0，产品不画进度条）");
    }
    if missing.is_empty() {
        return Verdict::Pass;
    }
    Verdict::unverified(format!(
        "① 的覆盖面没跑全：缺 {}。已见到 {} 行带曲目 / {} 首曲目 / {} 行暂停 / {} 行没画条（共 {} 行）",
        missing.join("、"),
        cov.real,
        cov.tracks.len(),
        cov.paused,
        cov.without_bar,
        cov.total
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::media::{PLACEHOLDER_IDLE, PLACEHOLDER_TITLE};

    fn track(title: &str, artist: Option<&str>, album: Option<&str>) -> Track {
        Track {
            title: title.to_string(),
            artist: artist.map(str::to_string),
            album: album.map(str::to_string),
        }
    }

    fn playing(title: &str, artist: Option<&str>) -> SystemMedia {
        SystemMedia {
            track: track(title, artist, None),
            playback: Playback::Playing,
            position_s: 30.0,
            duration_s: 120.0,
        }
    }

    fn side(line1: &str, line2: Option<&str>, state: &str, pct: Option<u8>) -> MediaSide {
        MediaSide::of(line1, line2, state, pct).expect("状态词应可解")
    }

    #[test]
    fn 状态词四向互转() {
        for p in [
            Playback::Playing,
            Playback::Paused,
            Playback::Stopped,
            Playback::Closed,
        ] {
            assert_eq!(parse_state(state_word(p)), Some(p));
        }
    }

    #[test]
    fn 状态词不认识的给none() {
        assert_eq!(parse_state("Playing"), None);
        assert_eq!(parse_state("play"), None);
        assert_eq!(parse_state(""), None);
        assert_eq!(MediaSide::of("a", None, "turned-on", None), None);
    }

    #[test]
    fn 逐字比与省略号前缀比() {
        assert!(text_matches("晴天", "晴天"));
        assert!(text_matches("  晴天 ", "晴天"));
        assert!(!text_matches("晴 天", "晴天"));
        assert!(!text_matches("晴天", "晴"));
        // 截断：判定期望按前缀
        assert!(text_matches("周杰伦 - 稻…", "周杰伦 - 稻香"));
        // 只剩省略号不算认
        assert!(!text_matches("…", "周杰伦"));
    }

    #[test]
    fn 在播时四行全对() {
        let sys = playing("晴天", Some("周杰伦"));
        let s = side("晴天", Some("周杰伦"), "playing", Some(25));
        assert!(media_verdict(Some(&s), &sys).is_pass());
    }

    #[test]
    fn 换歌名字对不上要指名第一行() {
        let sys = playing("晴天", Some("周杰伦"));
        let s = side("七里香", Some("周杰伦"), "playing", Some(25));
        match media_verdict(Some(&s), &sys) {
            Verdict::Fail { actual, .. } => assert!(actual.contains("第一行")),
            other => panic!("应判失败，实得 {other:?}"),
        }
    }

    #[test]
    fn 停止时不显示旧标题() {
        let mut sys = playing("晴天", Some("周杰伦"));
        sys.playback = Playback::Stopped;
        sys.position_s = 0.0;
        let s = side(PLACEHOLDER_IDLE, None, "stopped", None);
        assert!(media_verdict(Some(&s), &sys).is_pass());
        // 旧标题留在屏上 → 第一行失败
        let stale = side("晴天", Some("周杰伦"), "stopped", None);
        assert!(!media_verdict(Some(&stale), &sys).is_pass());
    }

    #[test]
    fn 标题空写占位且艺人照填() {
        let mut sys = playing("", Some("周杰伦"));
        sys.track.title = "  ".to_string();
        let s = side(PLACEHOLDER_TITLE, Some("周杰伦"), "playing", Some(25));
        assert!(media_verdict(Some(&s), &sys).is_pass());
    }

    #[test]
    fn 艺人缺失时第二行退回专辑() {
        let mut sys = playing("晴天", None);
        sys.track.album = Some("叶惠美".to_string());
        let s = side("晴天", Some("叶惠美"), "playing", Some(25));
        assert!(media_verdict(Some(&s), &sys).is_pass());
    }

    #[test]
    fn 艺人专辑都缺时只有一行() {
        let sys = playing("晴天", None);
        let two = side("晴天", Some("专辑"), "playing", Some(25));
        assert!(!media_verdict(Some(&two), &sys).is_pass());
        let one = side("晴天", None, "playing", Some(25));
        assert!(media_verdict(Some(&one), &sys).is_pass());
    }

    #[test]
    fn 进度条容差一百分点() {
        let sys = playing("晴天", Some("周杰伦")); // 30 / 120 = 25%
        assert!(ratio_pct_verdict(Some(25), &sys).is_pass());
        assert!(ratio_pct_verdict(Some(26), &sys).is_pass());
        assert!(ratio_pct_verdict(Some(24), &sys).is_pass());
        assert!(!ratio_pct_verdict(Some(27), &sys).is_pass());
    }

    #[test]
    fn 直播流不画条有数字即错() {
        let mut sys = playing("广播", None);
        sys.duration_s = 0.0;
        assert!(ratio_pct_verdict(None, &sys).is_pass());
        assert!(!ratio_pct_verdict(Some(50), &sys).is_pass());
    }

    #[test]
    fn 位置超过时长夹到满格() {
        let mut sys = playing("晴天", Some("周杰伦"));
        sys.position_s = 999.0;
        assert!(ratio_pct_verdict(Some(100), &sys).is_pass());
    }

    #[test]
    fn 岛没进媒体态判未核实() {
        let sys = playing("晴天", Some("周杰伦"));
        match media_verdict(None, &sys) {
            Verdict::Unverified { why } => assert!(why.contains("没进媒体态")),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 截断标题仍算对上() {
        let sys = playing("周杰伦 - 稻香 - 现场版", None);
        let s = side("周杰伦 - 稻香 - 现…", None, "playing", Some(25));
        assert!(media_verdict(Some(&s), &sys).is_pass());
    }

    #[test]
    fn 四项里一项错仍整体失败() {
        let sys = playing("晴天", Some("周杰伦"));
        let s = side("晴天", Some("周杰伦"), "paused", Some(25));
        match media_verdict(Some(&s), &sys) {
            Verdict::Fail { actual, .. } => assert!(actual.contains("状态词")),
            other => panic!("应判失败，实得 {other:?}"),
        }
    }

    #[test]
    fn 屏上带省略号但期望本身更短也算对上() {
        let sys = playing("晴", None);
        let s = side("晴…", None, "playing", Some(25));
        assert!(media_verdict(Some(&s), &sys).is_pass());
    }

    // ---- 落盘版（media_log_verdict）----

    fn line_of(side: &MediaSide, at_ms: u64) -> String {
        media_log::line(at_ms, &logline(side))
    }

    fn logline(side: &MediaSide) -> media_log::Line {
        media_log::Line {
            line1: side.line1.clone(),
            line2: side.line2.clone(),
            state: side.state,
            ratio_pct: side.ratio_pct,
        }
    }

    #[test]
    fn 新鲜且可解的落盘行直接判过() {
        let sys = playing("晴天", Some("周杰伦"));
        let s = side("晴天", Some("周杰伦"), "playing", Some(25));
        assert!(media_log_verdict(&line_of(&s, 1_000), 1_100, &sys).is_pass());
    }

    #[test]
    fn 行龄正好等于上限仍算新鲜() {
        let sys = playing("晴天", None);
        let s = side("晴天", None, "playing", Some(25));
        let text = line_of(&s, 0);
        assert!(media_log_verdict(&text, MEDIA_MAX_AGE_MS, &sys).is_pass());
        match media_log_verdict(&text, MEDIA_MAX_AGE_MS + 1, &sys) {
            Verdict::Unverified { why } => assert!(why.contains("3500 ms")),
            other => panic!("超 1 ms 应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 岛退回电量时不写空行_旧行过期即未核实() {
        // 岛在 3 s 前画过一次媒体，之后退回电量：文件里那一行还在，但不是此刻的屏。
        let sys = playing("晴天", None);
        let s = side("晴天", None, "playing", Some(25));
        match media_log_verdict(&line_of(&s, 0), 9_000, &sys) {
            Verdict::Unverified { why } => assert!(why.contains("不是媒体两行")),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 空文件判未核实而不是失败() {
        for text in ["", "\n", "# 被人手写的注释\n"] {
            match media_log_verdict(text, 0, &playing("晴天", None)) {
                Verdict::Unverified { why } => assert!(why.contains("没有一条完整行")),
                other => panic!("应判未核实，实得 {other:?}"),
            }
        }
    }

    #[test]
    fn 状态词大写整条作废即未核实() {
        // 大写 / 别名不是产品写的词，parse_line 整条作废 —— 判定不许把它当 paused 之类猜出来。
        let text = "t=100\tstate=PLAYING\tratio=25\tline1=晴天\tline2=—\n";
        match media_log_verdict(text, 200, &playing("晴天", None)) {
            Verdict::Unverified { why } => assert!(why.contains("没有一条完整行")),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 落盘行原样搬不二次清洗() {
        let s = side("晴天", None, "paused", None);
        let back = side_of_line(&logline(&s));
        assert_eq!(back.line1, "晴天");
        assert_eq!(back.line2, None);
        assert_eq!(back.state, Playback::Paused);
        assert_eq!(back.ratio_pct, None);
    }

    #[test]
    fn 取最后一条完整行_坏尾行不影响() {
        let sys = playing("晴天", None);
        let s = side("晴天", None, "playing", Some(25));
        let mut text = line_of(&s, 0);
        text.push_str("t=900\tstate=playing\tratio=999\tline1=晴天\tline2=—\n");
        assert!(media_log_verdict(&text, 100, &sys).is_pass());
    }

    #[test]
    fn 直播流落盘写横线_系统侧没时长才对上() {
        let sys = SystemMedia {
            track: track("电台", None, None),
            playback: Playback::Playing,
            position_s: 12.0,
            duration_s: 0.0,
        };
        let s = side("电台", None, "playing", None);
        assert!(media_log_verdict(&line_of(&s, 0), 10, &sys).is_pass());
    }

    #[test]
    fn 快照之后写下的行不参与比对() {
        // 快照在 t=1000 拍的：屏上是「晴天」。之后换歌，媒体日志在 t=1500 写了「七里香」。
        let sys = playing("晴天", Some("周杰伦"));
        let before = line_of(&side("晴天", Some("周杰伦"), "playing", Some(25)), 900);
        let after = line_of(&side("七里香", Some("周杰伦"), "playing", Some(30)), 1_500);
        let text = format!("{before}{after}");
        assert!(media_log_verdict(&text, 1_000, &sys).is_pass());
        // 反过来：只拿「后写的那一行」看，就是拿更晚的屏比更早的系统值 —— 必须点名而不是误判失败
        let only_after = line_of(&side("七里香", Some("周杰伦"), "playing", Some(30)), 1_500);
        match media_log_verdict(&only_after, 1_000, &sys) {
            Verdict::Unverified { why } => assert!(why.contains("同一时刻"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 快照行转成系统侧读数() {
        let snap = system_media::Snapshot::new(
            1_000,
            Playback::Paused,
            track("晴天", Some("周杰伦"), Some("叶惠美")),
            42.5,
            200.0,
        );
        let sys = system_of_snapshot(&snap);
        assert_eq!(sys.playback, Playback::Paused);
        assert_eq!(sys.track.title, "晴天");
        assert_eq!(sys.track.artist.as_deref(), Some("周杰伦"));
        assert_eq!(sys.track.album.as_deref(), Some("叶惠美"));
        assert_eq!(sys.position_s, 42.5);
        assert_eq!(sys.duration_s, 200.0);
    }

    /// 一行落盘记录（`line1` / `line2` 两个位置按真的写法填）。
    fn log_line(
        at: u64,
        first: &str,
        second: Option<&str>,
        state: Playback,
        pct: Option<u8>,
    ) -> String {
        media_log::line(
            at,
            &media_log::Line::new(first.to_string(), second.map(str::to_string), state, pct),
        )
    }

    #[test]
    fn 覆盖面对数三种形状各行() {
        let text = [
            log_line(1_000, "晴天", Some("周杰伦"), Playback::Playing, Some(25)),
            log_line(2_000, "晴天", Some("周杰伦"), Playback::Paused, Some(25)),
            log_line(3_000, "七里香", Some("周杰伦"), Playback::Playing, Some(10)),
            log_line(4_000, "电台直播", None, Playback::Playing, None),
            log_line(5_000, PLACEHOLDER_IDLE, None, Playback::Closed, None),
        ]
        .concat();
        let cov = coverage_of(&text);
        assert_eq!(cov.total, 5);
        assert_eq!(cov.idle, 1);
        assert_eq!(cov.real, 4);
        assert_eq!(cov.paused, 1);
        assert_eq!(cov.without_bar, 1);
        assert_eq!(cov.tracks.len(), 3, "{:?}", cov.tracks);
        assert!(coverage_verdict(&cov).is_pass());
    }

    #[test]
    fn 覆盖面向同曲目暂停不重复计数() {
        let text = [
            log_line(1_000, "晴天", Some("周杰伦"), Playback::Playing, Some(25)),
            log_line(2_000, "晴天", Some("周杰伦"), Playback::Paused, Some(26)),
            log_line(3_000, "晴天", Some("周杰伦"), Playback::Paused, Some(27)),
        ]
        .concat();
        let cov = coverage_of(&text);
        assert_eq!(cov.paused, 2);
        assert_eq!(cov.tracks.len(), 1);
    }

    #[test]
    fn 覆盖面对占位两词都不算曲目() {
        let text = [
            log_line(1_000, PLACEHOLDER_IDLE, None, Playback::Closed, None),
            log_line(
                2_000,
                PLACEHOLDER_TITLE,
                Some("周杰伦"),
                Playback::Playing,
                Some(25),
            ),
        ]
        .concat();
        let cov = coverage_of(&text);
        assert_eq!(cov.idle, 2);
        assert_eq!(cov.real, 0);
        assert!(cov.tracks.is_empty());
        match coverage_verdict(&cov) {
            Verdict::Unverified { why } => assert!(why.contains("一次都没测到"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 覆盖面对缺项点名且不判fail() {
        // 一首歌循环播放：单拍对得上，但暂停 / 切歌 / 直播都没测过
        let text = log_line(1_000, "晴天", Some("周杰伦"), Playback::Playing, Some(25));
        let cov = coverage_of(&text);
        match coverage_verdict(&cov) {
            Verdict::Unverified { why } => {
                assert!(why.contains("暂停"), "{why}");
                assert!(why.contains("切歌"), "{why}");
                assert!(why.contains("直播流"), "{why}");
                assert!(why.contains("1 行带曲目"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
        // 补上暂停与切歌，只差直播流 → 只点名那一项
        let text = [
            log_line(1_000, "晴天", Some("周杰伦"), Playback::Playing, Some(25)),
            log_line(2_000, "晴天", Some("周杰伦"), Playback::Paused, Some(25)),
            log_line(3_000, "七里香", Some("周杰伦"), Playback::Playing, Some(10)),
        ]
        .concat();
        match coverage_verdict(&coverage_of(&text)) {
            Verdict::Unverified { why } => {
                // 只断言「缺哪几样」那半句：后面「已见到」那段本来就会复述计数
                let missing = why.split('。').next().unwrap_or(&why);
                assert!(missing.contains("直播流"), "{why}");
                assert!(!missing.contains("切歌"), "{why}");
                assert!(!missing.contains("暂停"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }
}
