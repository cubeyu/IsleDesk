//! A–D ② 的判定层：**岛上三枚传输按钮按下去，播放器到底动没动**。
//!
//! 判据原文是「只有日志没有播放器反应 = 未控制住」。这句话要能判，前提是两份证据分开看：
//!
//! - `ISLED_TRANSPORT_LOG`（第六十六批）：哪一手、什么时候发的、会话怎么答的；
//! - `ISLED_MEDIA_LOG`（第六十四批）：岛那一刻画在屏上的状态词与曲目两行。
//!
//! 本文件只做一件事：把**最后一次被会话接受**的指令，与它前后的媒体读数按时间对起来。
//! 写「accepted」不算证据 —— 那只是产品自己说自己送到了；② 要的是播放器那一侧动了。
//!
//! 五条口径：
//!
//! 1. **只认 `accepted`**。`rejected` / `failed` / `pending` / `nosession` 都不是「送到了」，
//!    它们说明这一手没进播放器，判未核实并指名最后一行答的是什么 —— 不把「没点到」记成
//!    「点到了没反应」。
//! 2. **进度自己往前走不算反应**。播着歌的进度条本来就在走，拿它当证据等于 ② 永远绿。
//!    有资格算反应的只有三样：状态词变了、曲目两行变了、进度**退回去**了（上一首常把同一首
//!    从头放，曲名一个字不变，只有进度条跳回开头）。
//! 3. **基线要新鲜**。点前那一刻岛上必须真在画媒体两行：点前最后一行超过
//!    [`MEDIA_MAX_AGE_MS`] 就没资格当「点前读数」，判未核实。
//! 4. **观察窗走完才敢判没反应**。点后只写到 +800 ms 的日志说明不了「两秒内没变」。
//!    反过来说，**观察窗之外**的变化也不算这一手点出来的（第八十三批修）：两分钟后播放器
//!    自己换了一首，旧代码会把它当成「按下去有反应」，② 于是永远绿。
//! 5. **只判有没有反应，不判反应快慢**。迟滞归 C 时序项（悬停展开 / 收起的预算），② 问的
//!    是「控制住没有」。
//!
//! 已知边界（写在这里，免得以后当成绿）：只按时间先后对账，排除不了「播放器自己在那一刻
//! 换了歌」；一次真机取证要人看着屏幕点，这一点证据齐了也换不掉。
//!
//! 覆盖面（第八十三批）：[`reaction_verdict`] 只看**最后一次**被接受的指令，只按播放暂停时
//! 上一首 / 下一首一次没测也照样绿。判据原文问的是「**三枚**传输按钮」，所以另配
//! [`coverage_of`] / [`coverage_verdict`]：逐手各记一本账，某手被接受、窗口走完、一个字没动
//! 判失败；三手都有过反应才判通过；缺哪手点名判未核实。

use isle_core::media_log;
use isle_core::transport_log;
use isle_core::transport_log::Cmd;

use crate::judge::Verdict;
use crate::media::MEDIA_MAX_AGE_MS;

/// 点下去之后给播放器的观察窗（毫秒）。
///
/// 岛的媒体侧按 `MEDIA_POLL_MS = 400 ms` 轮询 GSMTC，内容一变就立刻落一行（`HEARTBEAT_MS`
/// 只管「没变也每 2 s 说一声」），所以真反应通常 0.4 s 内就出现在文件里。取 2 s = 一拍心跳：
/// 比一轮轮询宽得多，又不至于把「歌手卡了两秒才停」判成没反应。
pub const REACTION_MS: u64 = 2_000;

/// 进度「退回去」的门槛（百分点）。跳回开头是几十个点，正常播放两秒只走一两个点。
pub const RATIO_REWIND_PP: u8 = 5;

/// 日志里最后一次被会话接受的指令。判定与取证共用这一份「哪一手算数」。
pub fn last_accepted(text: &str) -> Option<(u64, transport_log::Line)> {
    transport_log::entries(text)
        .into_iter()
        .rev()
        .find(|(_, l)| l.outcome.is_accepted())
}

/// 两行读数之间「播放器动过」的证据 —— 返回证据类别，`None` 是没有证据。
///
/// 进度**往前走**刻意不算：那只是时间在过。
pub fn reaction_of(base: &media_log::Line, line: &media_log::Line) -> Option<&'static str> {
    if base.state != line.state {
        return Some("状态词");
    }
    if base.line1 != line.line1 || base.line2 != line.line2 {
        return Some("曲目");
    }
    if let (Some(before), Some(after)) = (base.ratio_pct, line.ratio_pct) {
        if before >= after.saturating_add(RATIO_REWIND_PP) {
            return Some("进度回退");
        }
    }
    None
}

fn hr_text(hr: Option<i32>) -> String {
    match hr {
        Some(code) => isle_core::media::hresult_hex(code),
        None => transport_log::BLANK.to_string(),
    }
}

/// ② 的整条判定：传输日志 × 媒体读数。
///
/// 两种「未核实」是刻意的，它们说明的是**没测到**而不是**做错了**：没有一手被接受、点前
/// 没有可比读数、点后没走到观察窗末尾。只有「一手真被接受 + 点前有点后也够长 + 一个字没变」
/// 才判失败。
pub fn reaction_verdict(transport_text: &str, media_text: &str) -> Verdict {
    let Some((cmd_t, cmd)) = last_accepted(transport_text) else {
        let all = transport_log::entries(transport_text);
        return match all.last() {
            None => Verdict::unverified(
                "传输日志里没有一条完整行（没点过 / 被别的进程写过）—— 三枚按钮一次没被按过",
            ),
            Some((_, last)) => Verdict::unverified(format!(
                "传输日志 {} 行里没有一行是 accepted；最后一行 result={} hr={} —— 这一手没进播放器，② 还判不了",
                all.len(),
                last.outcome.word(),
                hr_text(last.hr)
            )),
        };
    };

    let lines = media_log::entries(media_text);
    let Some((base_t, base)) = lines.iter().rev().find(|(t, _)| *t <= cmd_t).cloned() else {
        return Verdict::unverified(format!(
            "媒体读数里没有一条 t <= {cmd_t} 的行 —— 点（t={cmd_t}）那一刻岛上没画媒体两行"
        ));
    };
    let gap = cmd_t - base_t;
    if gap > MEDIA_MAX_AGE_MS {
        return Verdict::unverified(format!(
            "点前最后一行是 {gap} ms 前的（上限 {MEDIA_MAX_AGE_MS} ms）—— 点前那一刻屏上没有可比读数"
        ));
    }

    let after: Vec<(u64, media_log::Line)> =
        lines.iter().filter(|(t, _)| *t > cmd_t).cloned().collect();

    // 只认观察窗（`REACTION_MS`）之内的变化：两分钟后播放器自己换了一首，不能算这一手点出来的。
    let window_end = cmd_t + REACTION_MS;
    if after
        .iter()
        .any(|(t, l)| *t <= window_end && reaction_of(&base, l).is_some())
    {
        return Verdict::Pass;
    }

    match after.last() {
        Some((last_t, _)) if *last_t >= cmd_t + REACTION_MS => Verdict::Fail {
            expected: format!(
                "{}（t={cmd_t}，accepted）之后 {REACTION_MS} ms 内，状态词 / 曲目两行至少一项变化，或进度退回",
                cmd.cmd.word()
            ),
            actual: format!(
                "点后 {} 行读数一个字没变（t={base_t} → {last_t}）：state={} line1={}",
                after.len(),
                base.state.word(),
                base.line1
            ),
        },
        Some((last_t, _)) => Verdict::unverified(format!(
            "观察窗还没走完：点后只记到 +{} ms（要 {REACTION_MS} ms）—— 再等一拍重跑",
            last_t - cmd_t
        )),
        None => Verdict::unverified(format!(
            "点（t={cmd_t}）之后媒体读数一行都没再写 —— 岛没在媒体态或写盘没开，没反应与没测到分不开"
        )),
    }
}

/// 一枚按钮的账：按过几手、其中几手被接受、几手真让播放器动了。
///
/// 分组理由与 [`crate::media::Coverage`] 同一条：判定只看「有没有反应」时，只按其中的一枚
/// 就能判绿，另两枚一次没测也跟着绿。② 的问句是「**三枚**传输按钮是否真控制住」，所以每枚
/// 各记一本账。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdTally {
    pub cmd: Cmd,
    /// 日志里这一手的行数（不管会话答什么）
    pub attempts: usize,
    /// 其中 `accepted` 的手数
    pub accepted: usize,
    /// 其中真有反应的手数
    pub reacted: usize,
    /// 被接受、观察窗走完、一个字没动
    pub silent: usize,
    /// 被接受，但观察窗没走完
    pub short: usize,
    /// 被接受，但点前那一刻没有可比读数
    pub no_base: usize,
    /// 第一手反应是什么类别（`状态词` / `曲目` / `进度回退`），只作证据
    pub first_kind: Option<&'static str>,
}

impl CmdTally {
    fn new(cmd: Cmd) -> Self {
        Self {
            cmd,
            attempts: 0,
            accepted: 0,
            reacted: 0,
            silent: 0,
            short: 0,
            no_base: 0,
            first_kind: None,
        }
    }

    /// 这一手算不算「测到了控制力」：有一手被接受并且播放器真动了。
    pub fn covered(&self) -> bool {
        self.reacted > 0
    }

    /// 这一手被接受过、观察窗也走完了，但一次反应都没有 —— 硬证据，判失败。
    pub fn silent_hand(&self) -> bool {
        self.reacted == 0 && self.silent > 0
    }
}

/// 三枚按钮各一本账。顺序固定 `toggle` / `prev` / `next`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub tallies: [CmdTally; 3],
}

impl Coverage {
    /// 取某一手的账。
    pub fn of(&self, cmd: Cmd) -> &CmdTally {
        let idx = match cmd {
            Cmd::Toggle => 0,
            Cmd::Previous => 1,
            Cmd::Next => 2,
        };
        &self.tallies[idx]
    }

    /// 证据那一行：三手各自的按过 / 接受 / 有反应。
    pub fn line(&self) -> String {
        let parts: Vec<String> = self
            .tallies
            .iter()
            .map(|t| {
                format!(
                    "{} 按 {} 手（接受 {} / 有反应 {}）",
                    t.cmd.word(),
                    t.attempts,
                    t.accepted,
                    t.reacted
                )
            })
            .collect();
        format!("② 覆盖：{}", parts.join(" / "))
    }

    /// 三手合计：按过 / 被接受 / 有反应。
    fn totals(&self) -> (usize, usize, usize) {
        self.tallies.iter().fold((0, 0, 0), |(a, c, r), t| {
            (a + t.attempts, c + t.accepted, r + t.reacted)
        })
    }
}

/// 逐手对账：每一条被接受的指令，都拿它自己那一刻前的读数当基线，看观察窗里动没动。
///
/// 与 [`reaction_verdict`] 用的是同一套 [`reaction_of`] 与同一道基线新鲜度闸，区别只在
/// 「哪几条指令算数」：那边只看最后一条，这边三手一条不漏。
pub fn coverage_of(transport_text: &str, media_text: &str) -> Coverage {
    let lines = media_log::entries(media_text);
    let mut cov = Coverage {
        tallies: [
            CmdTally::new(Cmd::Toggle),
            CmdTally::new(Cmd::Previous),
            CmdTally::new(Cmd::Next),
        ],
    };

    for (t, line) in transport_log::entries(transport_text) {
        let idx = match line.cmd {
            Cmd::Toggle => 0,
            Cmd::Previous => 1,
            Cmd::Next => 2,
        };
        let tally = &mut cov.tallies[idx];
        tally.attempts += 1;
        if !line.outcome.is_accepted() {
            continue;
        }
        tally.accepted += 1;

        let Some((base_t, base)) = lines.iter().rev().find(|(mt, _)| *mt <= t).cloned() else {
            tally.no_base += 1;
            continue;
        };
        if t - base_t > MEDIA_MAX_AGE_MS {
            tally.no_base += 1;
            continue;
        }

        let after: Vec<(u64, media_log::Line)> =
            lines.iter().filter(|(mt, _)| *mt > t).cloned().collect();
        let window_end = t + REACTION_MS;
        if let Some(kind) = after.iter().find_map(|(mt, l)| {
            if *mt <= window_end {
                reaction_of(&base, l)
            } else {
                None
            }
        }) {
            tally.reacted += 1;
            if tally.first_kind.is_none() {
                tally.first_kind = Some(kind);
            }
            continue;
        }
        match after.last() {
            Some((last_t, _)) if *last_t >= t + REACTION_MS => tally.silent += 1,
            _ => tally.short += 1,
        }
    }

    cov
}

/// 这一点为什么不算测到 —— 写进「缺哪一手」的括号里。
fn why_missing(t: &CmdTally) -> String {
    if t.attempts == 0 {
        "一次没按过".to_string()
    } else if t.accepted == 0 {
        format!("按了 {} 手，一手都没被会话接受", t.attempts)
    } else if t.no_base == t.accepted {
        "被接受的手点前都没有可比读数".to_string()
    } else {
        "被接受的手观察窗没走完".to_string()
    }
}

/// ② 的覆盖面判定。
///
/// 三条语义，与 ① 的 [`crate::media::coverage_verdict`] 对齐：
///
/// 1. 某手被接受、观察窗走完、一个字没动 → **失败**（这是硬证据：按到了播放器没搭理）。
/// 2. 三手都有反应 → **通过**（有一手反应过一次就算这手测到了，重复几手不重复要求）。
/// 3. 其余 → **未核实**，点名缺哪几手、为什么缺。缺的是「没测到」，不是「做错了」。
pub fn coverage_verdict(cov: &Coverage) -> Verdict {
    if let Some(t) = cov.tallies.iter().find(|t| t.silent_hand()) {
        return Verdict::Fail {
            expected: format!(
                "{} 被接受后 {REACTION_MS} ms 内，状态词 / 曲目两行至少一项变化，或进度退回",
                t.cmd.word()
            ),
            actual: format!(
                "{} 被接受 {} 手，观察窗走完的一次没动（另 {} 手窗口没走完 / {} 手点前没读数）",
                t.cmd.word(),
                t.silent,
                t.short,
                t.no_base
            ),
        };
    }

    let missing: Vec<&CmdTally> = cov.tallies.iter().filter(|t| !t.covered()).collect();
    if missing.is_empty() {
        return Verdict::Pass;
    }
    let list: Vec<String> = missing
        .iter()
        .map(|t| format!("{}（{}）", t.cmd.word(), why_missing(t)))
        .collect();
    let (attempts, accepted, reacted) = cov.totals();
    Verdict::unverified(format!(
        "② 的覆盖面没跑全：缺 {}。已见到 {reacted} 手有反应（共 {attempts} 手按过 / {accepted} 手被接受）",
        list.join("、")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::media::Playback;
    use isle_core::transport_log::{Cmd, Line, Outcome};

    fn one_line(at: u64, l: &Line) -> String {
        transport_log::line(at, l)
    }

    fn cmd_at(at: u64, cmd: Cmd, outcome: Outcome) -> String {
        one_line(at, &Line::new(cmd, outcome, None))
    }

    fn media_at(at: u64, state: Playback, title: &str, pct: Option<u8>) -> String {
        media_log::line(
            at,
            &media_log::Line::new(title.to_string(), None, state, pct),
        )
    }

    /// 「点之前就在放，点完之后还是原样」的一份日志对。
    fn steady_after(extra: &str) -> (String, String) {
        let cmds = cmd_at(1_000, Cmd::Toggle, Outcome::Accepted);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(extra);
        (cmds, media)
    }

    #[test]
    fn 没点过判未核实() {
        for text in ["", "\n", "# 手写的注释\n"] {
            match reaction_verdict(text, "") {
                Verdict::Unverified { why } => assert!(why.contains("一次没被按过"), "{why}"),
                other => panic!("应判未核实，实得 {other:?}"),
            }
        }
    }

    #[test]
    fn 没有会话判未核实并指名答的什么() {
        let cmds = cmd_at(1_000, Cmd::Toggle, Outcome::NoSession);
        let media = media_at(900, Playback::Playing, "晴天", Some(25));
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => {
                assert!(why.contains("nosession"), "{why}");
                assert!(why.contains("没有一行是 accepted"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 会话拒绝也不算送到了() {
        let cmds = cmd_at(1_000, Cmd::Next, Outcome::Rejected);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_400, Playback::Playing, "七里香", Some(25)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => assert!(why.contains("rejected"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 失败时把原始hresult写进理由() {
        let cmds = one_line(
            1_000,
            &Line::new(Cmd::Toggle, Outcome::Failed, Some(0x8007_0005_u32 as i32)),
        );
        match reaction_verdict(&cmds, "") {
            Verdict::Unverified { why } => {
                assert!(why.contains("failed"), "{why}");
                assert!(why.contains("0x80070005"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 状态词变了算控制住() {
        let (cmds, mut media) = steady_after("");
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        assert!(reaction_verdict(&cmds, &media).is_pass());
    }

    #[test]
    fn 切歌算反应() {
        let cmds = cmd_at(1_000, Cmd::Next, Outcome::Accepted);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_300, Playback::Playing, "七里香", Some(0)));
        assert!(reaction_verdict(&cmds, &media).is_pass());
    }

    #[test]
    fn 进度往前走不算反应() {
        let (cmds, mut media) = steady_after("");
        // 播着歌两秒走两个点，曲名状态一个字没变 —— 这是时间在过，不是按钮动了
        media.push_str(&media_at(2_000, Playback::Playing, "晴天", Some(26)));
        media.push_str(&media_at(3_100, Playback::Playing, "晴天", Some(27)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("toggle"), "{expected}");
                assert!(actual.contains("一个字没变"), "{actual}");
            }
            other => panic!("应判失败，实得 {other:?}"),
        }
    }

    #[test]
    fn 上一首把同一首从头放算反应() {
        let cmds = cmd_at(1_000, Cmd::Previous, Outcome::Accepted);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(60));
        media.push_str(&media_at(1_300, Playback::Playing, "晴天", Some(1)));
        assert!(reaction_verdict(&cmds, &media).is_pass());
    }

    #[test]
    fn 少退两个点不算反应() {
        let cmds = cmd_at(1_000, Cmd::Previous, Outcome::Accepted);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(60));
        // 退 3 个点在门槛以内：更像抖动 / 暂停后再开，不认成「控制住了」
        media.push_str(&media_at(2_400, Playback::Playing, "晴天", Some(57)));
        assert!(!reaction_verdict(&cmds, &media).is_pass());
    }

    #[test]
    fn 观察窗没走完判未核实() {
        let (cmds, mut media) = steady_after("");
        media.push_str(&media_at(1_800, Playback::Playing, "晴天", Some(25)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => assert!(why.contains("观察窗"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 点后一行没写判未核实() {
        let (cmds, media) = steady_after("");
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => assert!(why.contains("没在媒体态"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 点前没有读数判未核实() {
        let cmds = cmd_at(1_000, Cmd::Toggle, Outcome::Accepted);
        let mut media = media_at(1_200, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(3_200, Playback::Playing, "晴天", Some(26)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => assert!(why.contains("t <= 1000"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 点前读数过期判未核实() {
        let cmds = cmd_at(4_000, Cmd::Toggle, Outcome::Accepted);
        let mut media = media_at(0, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(5_000, Playback::Playing, "晴天", Some(25)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Unverified { why } => assert!(why.contains("3500 ms"), "{why}"),
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 只看最后一次被接受的那一手() {
        // 先一手被接受但没反应，后面又有一手被拒绝：要判的是前面那一手
        let cmds = format!(
            "{}{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Accepted),
            cmd_at(4_000, Cmd::Toggle, Outcome::Rejected)
        );
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(3_100, Playback::Playing, "晴天", Some(26)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Fail { .. } => {}
            other => panic!("应判失败，实得 {other:?}"),
        }
    }

    #[test]
    fn 坏行不算行() {
        let cmds = format!(
            "t=500\tcmd=toggle\tresult=ok\thr=—\n{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Accepted)
        );
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        assert!(reaction_verdict(&cmds, &media).is_pass());
    }

    #[test]
    fn 反应类别分三种() {
        let base = media_log::Line::new("晴天".to_string(), None, Playback::Playing, Some(50));
        let paused = media_log::Line::new("晴天".to_string(), None, Playback::Paused, Some(50));
        let other = media_log::Line::new("七里香".to_string(), None, Playback::Playing, Some(0));
        let ahead = media_log::Line::new("晴天".to_string(), None, Playback::Playing, Some(52));
        assert_eq!(reaction_of(&base, &paused), Some("状态词"));
        assert_eq!(reaction_of(&base, &other), Some("曲目"));
        assert_eq!(reaction_of(&base, &ahead), None);
        assert_eq!(
            reaction_of(
                &base,
                &media_log::Line::new("晴天".to_string(), None, Playback::Playing, Some(1))
            ),
            Some("进度回退")
        );
    }

    /// 三手各按一回、每回播放器都动过的一份日志对。
    fn all_three() -> (String, String) {
        let cmds = format!(
            "{}{}{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Accepted),
            cmd_at(2_000, Cmd::Next, Outcome::Accepted),
            cmd_at(3_000, Cmd::Previous, Outcome::Accepted)
        );
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        media.push_str(&media_at(2_400, Playback::Playing, "七里香", Some(0)));
        media.push_str(&media_at(3_400, Playback::Playing, "晴天", Some(1)));
        (cmds, media)
    }

    #[test]
    fn 三手都有反应才算覆盖全() {
        let (cmds, media) = all_three();
        let cov = coverage_of(&cmds, &media);
        assert_eq!(cov.of(Cmd::Toggle).first_kind, Some("状态词"));
        // 从 paused 换到 playing 并换曲：状态词先变，记「状态词」也算反应
        assert_eq!(cov.of(Cmd::Next).first_kind, Some("状态词"));
        assert_eq!(cov.of(Cmd::Previous).first_kind, Some("曲目"));
        assert!(
            coverage_verdict(&cov).is_pass(),
            "{:?}",
            coverage_verdict(&cov)
        );
    }

    #[test]
    fn 观察窗之外的换歌不算反应() {
        // 点下去 8 s 之后播放器自己换了歌（歌单跑完 / 用户手点）—— 那不是这一手点出来的
        let cmds = cmd_at(1_000, Cmd::Toggle, Outcome::Accepted);
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(2_000, Playback::Playing, "晴天", Some(26)));
        media.push_str(&media_at(9_000, Playback::Playing, "七里香", Some(0)));
        match reaction_verdict(&cmds, &media) {
            Verdict::Fail { .. } => {}
            other => panic!("观察窗外换歌不该算反应，实得 {other:?}"),
        }
        assert_eq!(coverage_of(&cmds, &media).of(Cmd::Toggle).silent, 1);
    }

    #[test]
    fn 只按过播放暂停判未核实并点名另两枚() {
        let (cmds, media) = steady_after("");
        let mut media = media;
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        let cov = coverage_of(&cmds, &media);
        match coverage_verdict(&cov) {
            Verdict::Unverified { why } => {
                assert!(why.contains("缺 prev"), "{why}");
                assert!(why.contains("next（一次没按过）"), "{why}");
                assert!(why.contains("一次没按过"), "{why}");
                // 已见到的那手要报出来，不然看不出「绿的是哪一手」
                assert!(why.contains("已见到 1 手有反应"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 按了但会话没接受仍算缺测() {
        let cmds = format!(
            "{}{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Accepted),
            cmd_at(2_000, Cmd::Previous, Outcome::NoSession)
        );
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        media.push_str(&media_at(2_400, Playback::Paused, "晴天", Some(25)));
        let cov = coverage_of(&cmds, &media);
        assert_eq!(cov.of(Cmd::Previous).attempts, 1);
        assert_eq!(cov.of(Cmd::Previous).accepted, 0);
        match coverage_verdict(&cov) {
            Verdict::Unverified { why } => {
                assert!(why.contains("缺 prev"), "{why}");
                assert!(why.contains("一手都没被会话接受"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }

    #[test]
    fn 某手被接受却没反应覆盖判定判失败() {
        let cmds = format!(
            "{}{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Accepted),
            cmd_at(2_000, Cmd::Next, Outcome::Accepted)
        );
        // 播放暂停那手真停了；下一首那手点完 2 s 里曲名一个字没变
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(1_400, Playback::Paused, "晴天", Some(25)));
        media.push_str(&media_at(3_000, Playback::Paused, "晴天", Some(25)));
        media.push_str(&media_at(4_100, Playback::Paused, "晴天", Some(25)));
        let cov = coverage_of(&cmds, &media);
        match coverage_verdict(&cov) {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("next"), "{expected}");
                assert!(actual.contains("一次没动"), "{actual}");
            }
            other => panic!("应判失败，实得 {other:?}"),
        }
    }

    #[test]
    fn 覆盖对每手各用自己的基线() {
        // 同一枚按钮按两回：第一回没动（窗口走完），第二回动了 —— 它确实控制得住
        let cmds = format!(
            "{}{}",
            cmd_at(1_000, Cmd::Next, Outcome::Accepted),
            cmd_at(4_000, Cmd::Next, Outcome::Accepted)
        );
        let mut media = media_at(900, Playback::Playing, "晴天", Some(25));
        media.push_str(&media_at(3_100, Playback::Playing, "晴天", Some(26)));
        media.push_str(&media_at(4_500, Playback::Playing, "七里香", Some(0)));
        let cov = coverage_of(&cmds, &media);
        let next = cov.of(Cmd::Next);
        assert_eq!(next.accepted, 2);
        assert_eq!(next.silent, 1);
        assert_eq!(next.reacted, 1);
        assert!(next.covered());
        assert!(!next.silent_hand());
    }

    #[test]
    fn 覆盖只认被接受的行() {
        let cmds = format!(
            "{}{}{}",
            cmd_at(1_000, Cmd::Toggle, Outcome::Failed),
            cmd_at(2_000, Cmd::Previous, Outcome::Pending),
            cmd_at(3_000, Cmd::Next, Outcome::Rejected)
        );
        let media = media_at(900, Playback::Playing, "晴天", Some(25));
        let cov = coverage_of(&cmds, &media);
        for t in cov.tallies.iter() {
            assert_eq!(t.attempts, 1);
            assert_eq!(t.accepted, 0);
            assert_eq!(t.reacted, 0);
        }
        match coverage_verdict(&cov) {
            Verdict::Unverified { why } => {
                assert!(why.contains("一手都没被会话接受"), "{why}");
            }
            other => panic!("应判未核实，实得 {other:?}"),
        }
    }
}
