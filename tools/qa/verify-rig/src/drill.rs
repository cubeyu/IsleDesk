//! A–D ③ 的**一键演练**：重定基线 → 采集 → 清场 → 回读 → 合成，一条命令跑完，判定仍交 `check h`。
//!
//! 第八十八批的 `collect` 只做到「采完落两个文件」。后面三步（`compose` 合成、读见证、`check h`
//! 判定）都得人工串，而且每个环节失败在产物上长得一模一样：一句「未核实」。真机上分不清是
//! 光标没动、见证没写、窗口写错，还是岛压根没收回去。本模块把五步串成一条，**每一步各留一行**，
//! 失败的那一步当场点名，并说清桌面被留在什么状态。
//!
//! 三件事只有这里有：
//!
//! 1. **重定基线**（[`rebase`]）。脚本里的 `base=` 是绝对刻度（`GetTickCount64`），手写必然过期：
//!    等人把脚本写好、切到隔离桌面、再敲回车，那个数早就过去了，`collect` 一开跑就迟到中止。
//!    `rebase` 把整条时间线平移到「现在 + lead」，段与段之间的间隔一个都不改 —— 脚本从此可以
//!    重复使用，而不是每次重算一遍绝对毫秒。
//! 2. **收尾清场**（[`Stage::Settle`]）。采集结束时指针可能正停在岛里，岛就一直挂着展开态；
//!    采集中止时更糟，指针停在半路。这一步都先把指针挪到岛体下方，等 800 ms 再量一次：
//!    宽度回到静息宽才算收干净。**中止不等于桌面干净**。
//! 3. **回读自检**（[`Stage::Readback`]）。刚落盘的拍与窗口必须能被 `compose` 原样读回去。
//!    读不回去说明采集器自己有 bug —— 这时拿这两个文件去判读，只会把 bug 记到产品账上。
//!
//! 本模块同样不碰 Win32：桌面只经 [`Probe`] 的四个动词进来，所以整条链在 Linux 上就能真跑
//! （假探针）。真机那一手（`SetCursorPos`）仍只在 Windows 上，文档里一律写「待验」。

use crate::collect::{self, Plan, Probe, Summary};
use crate::compose::{self, Window};
use crate::cursor::{Path, Rect};
use crate::timing::{self, ISLAND_REST_W};
use isle_core::hover_log;

/// 重定基线留的提前量：编表、起探针、等窗口都要时间，太短会一开跑就迟到。
pub const DEFAULT_LEAD_MS: u64 = 1_500;

/// 清场等待：离开门槛 120 ms + 收回 425 ms（真机实测）再留余量。
pub const SETTLE_MS: u64 = 800;

/// 清场时把指针停在岛体下方这么远：够远不触发悬停，又不至于飞出屏幕。
pub const PARK_GAP_PX: i32 = 40;

/// 一键演练的七个阶段，按执行顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// 把脚本的绝对基线平移到现在 + lead。
    Rebase,
    /// 编时间表（`collect::plan`）。
    Plan,
    /// 动光标采集（`collect::run`）。
    Collect,
    /// 收尾清场：指针挪到岛外，等沉降，量静息宽。
    Settle,
    /// 回读自检：刚落盘的拍与窗口能不能被 `compose` 读回去。
    Readback,
    /// 见证窗口：产品那边在这个窗口里究竟写了几行进出。
    Witness,
    /// 合成采样文本（`compose::compose`）。
    Compose,
}

impl Stage {
    /// 中文名，报表里用。
    pub fn name(self) -> &'static str {
        match self {
            Stage::Rebase => "重定基线",
            Stage::Plan => "编时间表",
            Stage::Collect => "动光标采集",
            Stage::Settle => "收尾清场",
            Stage::Readback => "回读自检",
            Stage::Witness => "见证窗口",
            Stage::Compose => "合成",
        }
    }

    /// 这一步没过时，桌面与文件被留在什么状态、下一步该看什么。
    ///
    /// 写在这里而不是留给读的人猜：真机上「未核实」三个字能指向六种原因。
    pub fn hint(self) -> &'static str {
        match self {
            Stage::Rebase => {
                "还没动光标，桌面没变：脚本里的 base= 落不到现在的钟上，看报错里点名的那一段"
            }
            Stage::Plan => "还没动光标，桌面没变：脚本写法有问题，改脚本或 --period 后重跑",
            Stage::Collect => {
                "光标动过一部分、一个文件都没写：先看迟到多少，把 --lead 调大或把 --period 放宽再跑"
            }
            Stage::Settle => {
                "指针已挪到岛外但宽度没回静息宽：收回那一半有问题，这是一条真结论，不是环境问题"
            }
            Stage::Readback => "采集器写出来的文本自己读不回去：采集器有 bug，别拿这两个文件去判读",
            Stage::Witness => {
                "产品在这个窗口里没写进出见证：岛那边没接上 ISLED_HOVER_LOG，或时间窗选错"
            }
            Stage::Compose => "拍 / 见证 / 窗口三者对不上：看附注点名的那一段",
        }
    }
}

/// 一个阶段的结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 过。
    Ok,
    /// 这一步没法判（比如没给 `--rect`），不算失败。
    Skip,
    /// 没过。
    Fail,
}

impl State {
    /// 一个词，报表前缀。
    pub fn label(self) -> &'static str {
        match self {
            State::Ok => "过",
            State::Skip => "跳过",
            State::Fail => "不过",
        }
    }
}

/// 一个阶段的一行账。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub stage: Stage,
    pub state: State,
    pub line: String,
}

impl Note {
    /// 打给人看的一行：`过 编时间表：2 段 / 挪光标 26 次 …`。
    pub fn render(&self) -> String {
        format!(
            "{} {}：{}",
            self.state.label(),
            self.stage.name(),
            self.line
        )
    }
}

/// 一次演练的全部产物。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Drill {
    /// 每个阶段一行，按执行顺序。
    pub log: Vec<Note>,
    /// 第一个没过的阶段；全过（含只有跳过）是 `None`。
    pub first_trouble: Option<Stage>,
    /// 第一个跳过的阶段：不算失败，但结论里要点名，否则「未核实」又变成无主之罪。
    pub first_skip: Option<Stage>,
    /// 采集成功时的账。
    pub summary: Option<Summary>,
    /// 拍文件正文（采集成功才有）。
    pub beats: String,
    /// 窗口文件正文。
    pub windows: String,
    /// 合成后的采样文本（`check h` 吃的就是它）。
    pub timing: String,
}

impl Drill {
    fn push(&mut self, stage: Stage, state: State, line: String) {
        match state {
            State::Fail if self.first_trouble.is_none() => self.first_trouble = Some(stage),
            State::Skip if self.first_skip.is_none() => self.first_skip = Some(stage),
            _ => {}
        }
        self.log.push(Note { stage, state, line });
    }

    /// 采集与合成这两步都走完了（两个文件都有正文）。
    pub fn has_files(&self) -> bool {
        !self.beats.is_empty() && !self.windows.is_empty()
    }

    /// 合成出采样文本了，可以交给 `check h`。
    pub fn has_timing(&self) -> bool {
        !self.timing.is_empty()
    }

    /// 整段报表：每阶段一行，末尾一句点明卡在哪、下一步看什么。
    pub fn report(&self) -> String {
        let mut text = String::new();
        for note in &self.log {
            text.push_str(&note.render());
            text.push('\n');
        }
        match (self.first_trouble, self.first_skip) {
            (Some(stage), _) => {
                text.push_str(&format!("卡在「{}」：{}\n", stage.name(), stage.hint()))
            }
            (None, Some(stage)) => text.push_str(&format!(
                "整条链走完了；「{}」跳过：{}\n",
                stage.name(),
                stage.hint()
            )),
            (None, None) => {
                text.push_str("整条链走完了：判定交 `check h`（与单跑 `check h` 同一套口径）\n")
            }
        }
        text
    }
}

/// 一次演练的输入。结构体而不是位置参数：七个参数里有三个是「可选/时长」，位置一错
/// 就是「拿 lead 当 period」。
pub struct Inputs<'a> {
    /// 脚本路径（`seg/base/t/x/y`），基线会被重定。
    pub paths: &'a [Path],
    /// 采样周期，毫秒。
    pub period_ms: u32,
    /// 岛体矩形（屏幕物理像素）；没给就跳过清场核对。
    pub island: Option<Rect>,
    /// 产品落盘的见证行（`ISLED_HOVER_LOG` 解出来的）。
    pub witness: &'a [hover_log::Line],
    /// 重定基线留的提前量。
    pub lead_ms: u64,
}

/// 把整条时间线平移到「`at_ms` + `lead_ms`」。
///
/// 平移量对全脚本只有一个（`min(base)` 落到 `at_ms + lead`），所以段与段之间的间隔、段内各点
/// 的相对时刻一个都不改 —— 改的是「这段从哪一刻开始」。脚本因此可以重复使用，不必每次手算
/// 绝对毫秒。
pub fn rebase(paths: &[Path], at_ms: u64, lead_ms: u64) -> Result<Vec<Path>, String> {
    let Some(min_base) = paths.iter().map(|p| p.base_ms).min() else {
        return Err("脚本里一段都没有：没有基线可重定".to_string());
    };
    // 缺 `base=` 的段在这里就拒，不许「顺手修好」。真跑逮到过：`base=0` 的段被平移成
    // 「从 target 起」，看着像成功，其实把「没写」当成了「零点」—— 多段脚本里那个 0
    // 会把段间隔整体算错几千毫秒，声明的窗口也就跟着错，而错误方向看不出来。
    // `--lead` 只负责平移；段的先后与间隔仍由各段 `base=` 的差值表达。
    if let Some(bad) = paths.iter().find(|p| p.base_ms == 0) {
        return Err(format!(
            "段 `{}` 没写 `base=`：`--lead` 只负责平移，段的先后与间隔仍由各段 `base=` 的差值表达，\
             0 是「没写」不是「零点」",
            bad.seg.name()
        ));
    }
    let target = at_ms.saturating_add(lead_ms);
    // 用 i128 算偏移：脚本的基线可能在未来（offset 为负），直接 u64 相减会回绕出一个天文数字。
    let offset = i128::from(target) - i128::from(min_base);
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        let shifted = i128::from(path.base_ms) + offset;
        if shifted < 1 {
            return Err(format!(
                "段 `{}` 重定后基线是 {shifted}：绝对刻度从 1 起算，落不到 0 及以下",
                path.seg.name()
            ));
        }
        out.push(Path {
            seg: path.seg,
            base_ms: shifted as u64,
            points: path.points.clone(),
        });
    }
    Ok(out)
}

/// 跑一遍：重定基线 → 编表 → 采集 → 清场 → 回读 → 见证 → 合成。
///
/// 任何一步不过就停在那一步（清场除外：采集失败也必须清场，桌面不能留在指针停在岛里的状态）。
/// 判定不在这里做 —— 合成出的采样文本交给 `check h`，口径只有一份。
pub fn run(inputs: Inputs<'_>, probe: &mut impl Probe) -> Drill {
    let mut drill = Drill::default();
    let now = probe.now_ms();
    let min_base = inputs.paths.iter().map(|p| p.base_ms).min().unwrap_or(0);

    let shifted = match rebase(inputs.paths, now, inputs.lead_ms) {
        Ok(p) => {
            let first = p.iter().map(|x| x.base_ms).min().unwrap_or(0);
            drill.push(
                Stage::Rebase,
                State::Ok,
                format!(
                    "原基线 {min_base} → 现在 {first}（此刻 {now} + lead {} ms，整体平移 {} ms）",
                    inputs.lead_ms,
                    i128::from(first) - i128::from(min_base)
                ),
            );
            p
        }
        Err(e) => {
            drill.push(Stage::Rebase, State::Fail, e);
            return drill;
        }
    };

    let plan = match collect::plan(&shifted, inputs.period_ms) {
        Ok(p) => {
            drill.push(Stage::Plan, State::Ok, p.summary());
            p
        }
        Err(e) => {
            drill.push(Stage::Plan, State::Fail, e);
            return drill;
        }
    };

    let collected = match collect::run(&plan, probe) {
        Ok(c) => c,
        Err(e) => {
            drill.push(Stage::Collect, State::Fail, e);
            // 中止不等于桌面干净：指针可能停在岛里。
            settle(&mut drill, probe, inputs.island, "采集中止后");
            return drill;
        }
    };
    drill.push(
        Stage::Collect,
        State::Ok,
        format!(
            "{}；拍 {} B / 窗口 {} B",
            collected.summary.line(),
            collected.beats.len(),
            collected.windows.len()
        ),
    );
    drill.summary = Some(collected.summary.clone());
    drill.beats = collected.beats.clone();
    drill.windows = collected.windows.clone();

    settle(&mut drill, probe, inputs.island, "采集结束后");

    let (beats, windows) = match readback(&collected.beats, &collected.windows, &plan) {
        Ok(pair) => pair,
        Err(e) => {
            drill.push(Stage::Readback, State::Fail, e);
            return drill;
        }
    };
    drill.push(
        Stage::Readback,
        State::Ok,
        format!(
            "{} 拍、{} 段窗口都能被 `compose` 原样读回",
            beats.len(),
            windows.len()
        ),
    );

    let inside: Vec<hover_log::Line> = inputs
        .witness
        .iter()
        .filter(|l| l.at_ms >= plan.from_ms && l.at_ms < plan.to_ms)
        .cloned()
        .collect();
    let enters = inside
        .iter()
        .filter(|l| l.what == hover_log::Witness::Enter)
        .count();
    let leaves = inside.len() - enters;
    if inside.is_empty() {
        drill.push(
            Stage::Witness,
            State::Skip,
            format!(
                "{}…{} 窗口里一行见证都没有（全文件 {} 行）：判官会判未核实",
                plan.from_ms,
                plan.to_ms,
                inputs.witness.len()
            ),
        );
    } else {
        drill.push(
            Stage::Witness,
            State::Ok,
            format!(
                "窗口里 enter {enters} / leave {leaves}（全文件 {} 行）",
                inputs.witness.len()
            ),
        );
    }

    match compose::compose(&beats, &inside, &windows) {
        Ok(composed) => {
            let notes = if composed.notes.is_empty() {
                String::new()
            } else {
                format!("；附注 {}", composed.notes.join("；"))
            };
            drill.push(
                Stage::Compose,
                State::Ok,
                format!("采样文本 {} B{notes}", composed.text.len()),
            );
            drill.timing = composed.text;
        }
        Err(e) => drill.push(Stage::Compose, State::Fail, e),
    }
    drill
}

/// 清场：把指针挪到岛体下方，等沉降，量一次静息宽。
///
/// 没给 `--rect` 就只报「跳过」：不知道岛在哪，乱挪可能挪进岛里，比不挪更糟。
fn settle(drill: &mut Drill, probe: &mut impl Probe, island: Option<Rect>, when: &str) {
    let Some(rect) = island else {
        drill.push(
            Stage::Settle,
            State::Skip,
            format!("{when}没给 `--rect`：不知道岛体在哪，指针不动；岛若还挂着展开请手动移开"),
        );
        return;
    };
    let (px, py) = (rect.x + rect.w / 2, rect.y + rect.h + PARK_GAP_PX);
    if let Err(e) = probe.place(px, py) {
        drill.push(
            Stage::Settle,
            State::Fail,
            format!("{when}把指针挪到岛外 ({px}, {py}) 失败：{e}"),
        );
        return;
    }
    let target = probe.now_ms() + SETTLE_MS;
    probe.sleep_until(target);
    match probe.width() {
        Ok(w) if w == ISLAND_REST_W => drill.push(
            Stage::Settle,
            State::Ok,
            format!("{when}指针已停在岛外 ({px}, {py})，{SETTLE_MS} ms 后量到静息宽 {w}"),
        ),
        Ok(w) => drill.push(
            Stage::Settle,
            State::Fail,
            format!(
                "{when}指针已停在岛外 ({px}, {py})，{SETTLE_MS} ms 后宽仍是 {w}（静息宽 {ISLAND_REST_W}）：\
                 收回那一半没回来"
            ),
        ),
        Err(e) => drill.push(Stage::Settle, State::Fail, format!("{when}量宽失败：{e}")),
    }
}

/// 回读自检：刚落盘的两份文本能不能被 `compose` 原样读回去，且与时间表对得上。
///
/// 三条都查，因为三种错都会把 bug 记到产品账上：拍数对不上（丢了拍）、时刻不单调
/// （判官按行序读，乱序就是假曲线）、窗口与编表时不一致（段窗口被改写，判的是别的段）。
fn readback(
    beats_text: &str,
    windows_text: &str,
    plan: &Plan,
) -> Result<(Vec<compose::Beat>, Vec<Window>), String> {
    let beats = compose::parse_beats(beats_text).map_err(|e| format!("拍文件读不回去：{e}"))?;
    let windows =
        compose::parse_windows(windows_text).map_err(|e| format!("窗口文件读不回去：{e}"))?;
    if beats.len() != plan.samples() {
        return Err(format!(
            "拍文件只有 {} 拍，时间表要采 {} 拍：采集中途丢了拍",
            beats.len(),
            plan.samples()
        ));
    }
    // `is_sorted` 是 1.82 才稳的 API，MSRV 是 1.80：手写一遍，别让门禁在 MSRV 上飘。
    if beats.windows(2).any(|w| w[0].at_ms > w[1].at_ms) {
        return Err("拍文件的时刻不是单调递增：判官按行序读，乱序就是一条假曲线".to_string());
    }
    if windows != plan.windows {
        return Err(format!(
            "窗口文件（{} 段）与编表时（{} 段）不一致：段窗口被改写",
            windows.len(),
            plan.windows.len()
        ));
    }
    Ok((beats, windows))
}

/// 采样文本里出现过的段名 —— 报表里点一下「这一趟合成出了哪几段」。
pub fn seg_names(text: &str) -> Vec<&'static str> {
    timing::tracks(text)
        .map(|tracks| {
            tracks
                .iter()
                .filter_map(|t| t.seg())
                .map(|s| s.name())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::LATE_ABORT_MS;
    use crate::cursor::Point;
    use crate::timing::{Seg, ISLAND_EXPAND_W};
    use isle_core::hover_log::{Line, Witness};

    fn rect() -> Rect {
        Rect::new(864, 0, 192, 36).expect("矩形")
    }

    fn path(seg: Seg, base_ms: u64, pts: &[(u64, i32, i32)]) -> Path {
        Path {
            seg,
            base_ms,
            points: pts
                .iter()
                .map(|&(at_ms, x, y)| Point { at_ms, x, y })
                .collect(),
        }
    }

    /// 展开脚本：指针从岛右外侧挪进来停 520 ms（基线随意，由 `rebase` 定）。
    fn expand_script() -> Vec<Path> {
        vec![path(
            Seg::Expand,
            1_000,
            &[(0, 1900, 10), (40, 960, 10), (520, 960, 18)],
        )]
    }

    /// 假岛：进岛 200 ms 后才开始涨、200 ms 涨满；离开后 225 ms 回静息宽。
    /// `stuck` 为真时永不回落 —— 用来验「收回没回来」能被清场那一步逮到。
    struct Fake {
        now: u64,
        lag: u64,
        rect: Rect,
        entered: Option<u64>,
        left_at: Option<u64>,
        stuck: bool,
        expanded_last: u32,
        /// 最后一次 `place` 落到的点：清场有没有真把指针挪走，看它。
        last: Option<(i32, i32)>,
    }

    impl Fake {
        fn new(lag: u64) -> Self {
            Self {
                now: 500,
                lag,
                rect: rect(),
                entered: None,
                left_at: None,
                stuck: false,
                expanded_last: ISLAND_REST_W,
                last: None,
            }
        }

        fn stuck() -> Self {
            Self {
                stuck: true,
                ..Self::new(0)
            }
        }

        fn width_at(&self, now: u64) -> u32 {
            if let Some(t) = self.entered {
                let d = now.saturating_sub(t);
                if d < 200 {
                    return ISLAND_REST_W;
                }
                let ramp = (d - 200).min(200) as u32;
                return ISLAND_REST_W + ramp * (ISLAND_EXPAND_W - ISLAND_REST_W) / 200;
            }
            match self.left_at {
                None => ISLAND_REST_W,
                Some(_) if self.stuck => self.expanded_last,
                Some(t) if now.saturating_sub(t) >= 225 => ISLAND_REST_W,
                Some(_) => self.expanded_last,
            }
        }
    }

    impl Probe for Fake {
        fn place(&mut self, x: i32, y: i32) -> Result<(), String> {
            self.last = Some((x, y));
            let inside = self.rect.contains(x, y);
            match (inside, self.entered) {
                (true, None) => {
                    self.entered = Some(self.now);
                    self.left_at = None;
                }
                (false, Some(_)) => {
                    self.expanded_last = self.width_at(self.now);
                    self.entered = None;
                    self.left_at = Some(self.now);
                }
                _ => {}
            }
            Ok(())
        }

        fn width(&mut self) -> Result<u32, String> {
            Ok(self.width_at(self.now))
        }

        fn now_ms(&mut self) -> u64 {
            self.now
        }

        fn sleep_until(&mut self, at_ms: u64) {
            if at_ms > self.now {
                self.now = at_ms + self.lag;
            }
        }
    }

    fn inputs<'a>(paths: &'a [Path], witness: &'a [Line], island: Option<Rect>) -> Inputs<'a> {
        Inputs {
            paths,
            period_ms: collect::DEFAULT_PERIOD_MS,
            island,
            witness,
            lead_ms: DEFAULT_LEAD_MS,
        }
    }

    #[test]
    fn 重定基线只平移不改间隔() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (520, 960, 10)]);
        let b = path(Seg::Sweep, 5_000, &[(0, 1900, 10), (50, 960, 10)]);
        let got = rebase(&[a, b], 7_000, 1_500).expect("重定");
        assert_eq!(got[0].base_ms, 8_500, "最早那段落在 现在+lead 上");
        assert_eq!(got[1].base_ms, 12_500, "两段之间 4000 ms 的间隔不许变");
        assert_eq!(
            got[0].points,
            vec![
                Point {
                    at_ms: 0,
                    x: 1900,
                    y: 10
                },
                Point {
                    at_ms: 520,
                    x: 960,
                    y: 10
                }
            ]
        );
    }

    #[test]
    fn 基线在未来时也能往回收() {
        let a = path(Seg::Expand, 90_000, &[(0, 1900, 10), (100, 960, 10)]);
        let got = rebase(&[a], 7_000, 0).expect("重定");
        assert_eq!(got[0].base_ms, 7_000);
    }

    #[test]
    fn 缺基线的段在重定前就被拒() {
        let a = path(Seg::Expand, 0, &[(0, 1900, 10), (520, 960, 10)]);
        let mut probe = Fake::new(0);
        let drill = run(inputs(&[a], &[], Some(rect())), &mut probe);
        assert_eq!(drill.first_trouble, Some(Stage::Rebase));
        let note = drill.log.first().expect("重定那一步");
        assert!(note.line.contains("base="), "{}", note.line);
        assert!(note.line.contains("没写"), "{}", note.line);
        assert!(probe.last.is_none(), "被拒时一次都不许动光标");
    }

    #[test]
    fn 空脚本重定要报错() {
        let err = rebase(&[], 7_000, 1_500).expect_err("该拒");
        assert!(err.contains("一段都没有"), "{err}");
    }

    #[test]
    fn 整条链走完能出采样文本() {
        let paths = expand_script();
        // 平移后窗口从 2000 起（假钟 500 + lead 1500），见证要落在这个窗口里
        let witness = [Line::new(2_040, Witness::Enter)];
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &witness, Some(rect())), &mut probe);
        assert!(drill.first_trouble.is_none(), "{}", drill.report());
        assert!(drill.first_skip.is_none(), "{}", drill.report());
        assert!(
            drill.has_files() && drill.has_timing(),
            "{}",
            drill.report()
        );
        assert!(drill.report().contains("整条链走完了"));
        let tracks = timing::tracks(&drill.timing).expect("采样文本能解");
        let ex = tracks
            .iter()
            .find(|t| t.seg() == Some(Seg::Expand))
            .expect("展开段");
        assert!(
            timing::expand_track_verdict(ex).is_pass(),
            "{}",
            drill.timing
        );
    }

    #[test]
    fn 采集中止也要清场() {
        let paths = expand_script();
        let mut probe = Fake::new(LATE_ABORT_MS + 1);
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        assert_eq!(drill.first_trouble, Some(Stage::Collect));
        assert!(!drill.has_files(), "中止时一个文件都不许有正文");
        let settle = drill
            .log
            .iter()
            .find(|n| n.stage == Stage::Settle)
            .expect("中止后仍要清场");
        assert_eq!(settle.state, State::Ok, "{}", settle.render());
        assert!(settle.line.contains("采集中止后"), "{}", settle.line);
        assert_eq!(
            probe.last,
            Some((rect().x + rect().w / 2, rect().y + rect().h + PARK_GAP_PX)),
            "指针必须被挪到岛体下方：中止不等于桌面干净"
        );
        assert!(!probe
            .rect
            .contains(probe.last.unwrap().0, probe.last.unwrap().1));
    }

    #[test]
    fn 岛没收回能被清场逮到() {
        let paths = expand_script();
        let mut probe = Fake::stuck();
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        let settle = drill
            .log
            .iter()
            .find(|n| n.stage == Stage::Settle)
            .expect("清场那一步");
        assert_eq!(settle.state, State::Fail, "{}", settle.render());
        assert!(settle.line.contains("收回"), "{}", settle.line);
        assert_eq!(drill.first_trouble, Some(Stage::Settle));
    }

    #[test]
    fn 没给矩形只跳过清场不判失败() {
        let paths = expand_script();
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], None), &mut probe);
        let settle = drill
            .log
            .iter()
            .find(|n| n.stage == Stage::Settle)
            .expect("清场那一步");
        assert_eq!(settle.state, State::Skip);
        assert_eq!(
            drill.first_skip,
            Some(Stage::Settle),
            "跳过要点名，不能静默"
        );
        assert!(drill.first_trouble.is_none(), "跳过不是失败");
        assert!(drill.has_timing(), "跳过清场不影响后面合成");
        assert!(
            drill.report().contains("「收尾清场」跳过"),
            "{}",
            drill.report()
        );
    }

    #[test]
    fn 没有见证时点名窗口区间而不是静默() {
        let paths = expand_script();
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        let witness = drill
            .log
            .iter()
            .find(|n| n.stage == Stage::Witness)
            .expect("见证那一步");
        assert_eq!(witness.state, State::Skip);
        assert!(witness.line.contains("判官会判未核实"), "{}", witness.line);
    }

    #[test]
    fn 回读能认出拍数对不上() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let plan = collect::plan(&[a], 25).expect("编表");
        let text = "t=1000\tw=192\nt=1025\tw=200\n";
        let err = readback(text, &collect::render_windows(&plan.windows), &plan).expect_err("该拒");
        assert!(err.contains("丢"), "{err}");
    }

    #[test]
    fn 回读能认出乱序() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let plan = collect::plan(&[a], 25).expect("编表");
        let text = "t=1050\tw=192\nt=1025\tw=200\nt=1000\tw=192\nt=1075\tw=192\n";
        let err = readback(text, &collect::render_windows(&plan.windows), &plan).expect_err("该拒");
        assert!(err.contains("单调"), "{err}");
    }

    #[test]
    fn 回读能认出窗口被改写() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let plan = collect::plan(&[a], 25).expect("编表");
        let beats = "t=1000\tw=192\nt=1025\tw=192\nt=1050\tw=192\nt=1075\tw=192\n";
        let err = readback(beats, "seg=expand\tfrom=1000\tto=1200\n", &plan).expect_err("该拒");
        assert!(err.contains("不一致"), "{err}");
    }

    #[test]
    fn 段名汇总取自采样文本() {
        let paths = expand_script();
        let witness = [Line::new(2_040, Witness::Enter)];
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &witness, Some(rect())), &mut probe);
        assert_eq!(seg_names(&drill.timing), vec!["expand"]);
    }
}
