//! A–D ③ 的判定层：岛「展开到位 / 收回到位 / 快速划过不展开 / 短暂划出不收起」——**纯函数**。
//!
//! 为什么单独一层：`check c` 在真窗口上只采得到「展开」那半段（`WM_MOUSELEAVE` 由系统按真实
//! 光标位置合成，`SendMessageW` 造不出来），于是 ③ 长期只有「<= 500 ms 到 480 px」一条在跑，
//! 另外三条判据既没判定、也没执行 —— 判据写在 `docs/进度.md` 里，代码里一行都没有。
//!
//! 这一层只吃一份采样文本：
//!
//! ```text
//! seg=expand     ← 段名（expand / collapse / sweep / blip）
//! t=0<tab>w=192  ← 一拍宽度（两列之间用制表符分隔）
//! t=25<tab>w=241
//! seg=sweep
//! t=0<tab>e=enter ← 岛看见指针进来（见证）
//! t=0<tab>w=192
//! ```
//!
//! `seg=<expand|collapse|sweep|blip>` 起一段，段内 `t=<ms>\tw=<px>` 是一拍宽度，
//! `t=<ms>\te=<enter|leave>` 是**岛自己看见指针进出**的见证。
//!
//! **见证为什么单列**：「快速划过没展开」的通过证据是「宽度没变」，而「指针压根没送进窗口」
//! 给出的也是「宽度没变」。没有见证，这两种情形在采样里长得一模一样 —— 判据要防的假绿正在
//! 这里（② 那边对应的是「日志里没有 accepted 就判未核实」）。
//!
//! 三个门槛全部取 `isle_core::tokens::motion` 与 [`crate::judge`] 的现值，本模块**不写第二份
//! 数字**：悬停门槛 200 ms、离开门槛 120 ms 来自 tokens；展开预算 500 ms、收回预算 400 ms
//! 来自 `judge::HOVER_EXPAND_BUDGET_MS` / `HOVER_COLLAPSE_BUDGET_MS`。

use crate::judge::{self, Verdict};
use isle_core::island_hover::{self, Event};
use isle_core::tokens::motion;

/// 岛收起（静息）宽度，与 `run.rs` 同源，144 dpi 下 128 DIP。
pub const ISLAND_REST_W: u32 = 192;
/// 岛展开宽度，144 dpi 下 320 DIP。
pub const ISLAND_EXPAND_W: u32 = 480;
/// 抖动容差 = 整条行程的 1/20（288 px → 14 px）。
///
/// 为什么是 1/20：25 ms 拍一拍，340 ms 行程按 ease-out 头段最快，一拍能走约 7% 行程（≈ 21 px）。
/// 容差取 14 px **比一拍小**，所以「真的开始动了」一定越线；而窗口被 DPI 取整、边框吸附等
/// 造成的 1–2 px 抖动不会误判。
pub const DRIFT_DIVISOR: u32 = 20;

/// 容差像素。
pub fn drift_px(rest: u32, expand: u32) -> u32 {
    expand.saturating_sub(rest) / DRIFT_DIVISOR
}

/// 采样段。四段对应 ③ 的四条判据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seg {
    /// 悬停后展开：多久到 480 px。
    Expand,
    /// 离开后收：多久回 192 px。
    Collapse,
    /// 快速划过（进入后不足悬停门槛就离开）：宽度不许动。
    Sweep,
    /// 短暂划出（展开后离开不足离开门槛又回来）：宽度不许掉。
    Blip,
}

impl Seg {
    /// 文本里的段名。
    pub fn name(&self) -> &'static str {
        match self {
            Self::Expand => "expand",
            Self::Collapse => "collapse",
            Self::Sweep => "sweep",
            Self::Blip => "blip",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "expand" => Some(Self::Expand),
            "collapse" => Some(Self::Collapse),
            "sweep" => Some(Self::Sweep),
            "blip" => Some(Self::Blip),
            _ => None,
        }
    }

    /// 打印用的中文名。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Expand => "展开",
            Self::Collapse => "收回",
            Self::Sweep => "划过",
            Self::Blip => "划出",
        }
    }
}

/// 岛看见的一次指针进出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Enter(u32),
    Leave(u32),
}

impl Seen {
    pub fn at(&self) -> u32 {
        match self {
            Self::Enter(ms) | Self::Leave(ms) => *ms,
        }
    }

    pub fn is_enter(&self) -> bool {
        matches!(self, Self::Enter(_))
    }
}

/// 一段采样：段名 + 宽度拍 + 指针见证。
#[derive(Clone, Debug, Default)]
pub struct Track {
    pub kind: Option<Seg>,
    /// `(相对时刻 ms, 窗口宽度 px)`
    pub samples: Vec<(u32, u32)>,
    /// 岛看见的 `enter` / `leave`，按行序。
    pub seen: Vec<Seen>,
}

impl Track {
    pub fn seg(&self) -> Option<Seg> {
        self.kind
    }

    /// 第一拍 / 最后一拍的时刻。
    pub fn span(&self) -> Option<(u32, u32)> {
        match (self.samples.first(), self.samples.last()) {
            (Some((a, _)), Some((b, _))) => Some((*a, *b)),
            _ => None,
        }
    }

    /// 最宽 / 最窄的一拍。
    pub fn widest(&self) -> Option<(u32, u32)> {
        self.samples.iter().copied().max_by_key(|(_, w)| *w)
    }

    pub fn narrowest(&self) -> Option<(u32, u32)> {
        self.samples.iter().copied().min_by_key(|(_, w)| *w)
    }
}

/// 解一份采样文本。空行与 `#` 开头的注释行跳过；其余每行必须是
/// `seg=<名>` / `t=<ms>\tw=<px>` / `t=<ms>\te=<enter|leave>` 之一。
///
/// 严格到「多一个键就报错」：这份文件是判定的唯一输入，容错等于让拼错的行静默变成
/// 「这一段没采到」，而 `未核实` 与 `笔误` 在报表上看起来一样。
pub fn tracks(text: &str) -> Result<Vec<Track>, String> {
    let mut out: Vec<Track> = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = idx + 1;
        let mut kv: Vec<(&str, &str)> = Vec::new();
        for tok in line.split('\t') {
            let (k, v) = tok
                .split_once('=')
                .ok_or_else(|| format!("第 {n} 行 `{tok}` 不是 键=值"))?;
            kv.push((k.trim(), v.trim()));
        }
        match kv.as_slice() {
            [("seg", name)] => {
                let seg =
                    Seg::from_name(name).ok_or_else(|| format!("第 {n} 行段名 `{name}` 不认识"))?;
                out.push(Track {
                    kind: Some(seg),
                    ..Track::default()
                });
            }
            [("t", t), ("w", w)] => {
                let t: u32 = t
                    .parse()
                    .map_err(|_| format!("第 {n} 行时刻 `{t}` 不是非负整数"))?;
                let w: u32 = w
                    .parse()
                    .map_err(|_| format!("第 {n} 行宽度 `{w}` 不是非负整数"))?;
                let cur = out
                    .last_mut()
                    .ok_or_else(|| format!("第 {n} 行采样落在任何 `seg=` 之前"))?;
                cur.samples.push((t, w));
            }
            [("t", t), ("e", kind)] => {
                let t: u32 = t
                    .parse()
                    .map_err(|_| format!("第 {n} 行时刻 `{t}` 不是非负整数"))?;
                let seen = match *kind {
                    "enter" => Seen::Enter(t),
                    "leave" => Seen::Leave(t),
                    other => return Err(format!("第 {n} 行见证 `{other}` 只认 enter / leave")),
                };
                let cur = out
                    .last_mut()
                    .ok_or_else(|| format!("第 {n} 行见证落在任何 `seg=` 之前"))?;
                cur.seen.push(seen);
            }
            _ => return Err(format!("第 {n} 行 `{line}` 不是认识的形态")),
        }
    }
    Ok(out)
}

/// 现场采宽为什么收手。
///
/// 「采不到宽」有三种原因，产品侧只有一种是真结论（岛没展开/没收）：另两种是**采集这一侧**
/// 断了 —— 窗口中途没了、窗口被最小化到宽高非正。三种分开说，别让断流冒充结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// `GetWindowRect` 失败：句柄失效、窗口已销毁。
    WindowGone,
    /// 矩形取到了，但宽或高非正（最小化、还没布局）。
    NotSized,
}

impl Stop {
    /// 证据行用的说法。
    pub fn note(&self) -> &'static str {
        match self {
            Self::WindowGone => "窗口没了（`GetWindowRect` 失败：句柄失效或窗口已销毁）",
            Self::NotSized => "窗口矩形宽或高非正（最小化了，或还没布局）",
        }
    }
}

/// 一次现场采宽的完整交代：要几拍、采到几拍、为什么停。
///
/// 采集器（`evidence::sample_widths`）只能交事实；**能不能下结论由 [`run_guard`] 判**，
/// 这样「断流」与「产品没动」在 Linux 上就能单测分开。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidthRun {
    /// 采到的每拍 `(段内毫秒, 窗口宽 px)`。
    pub samples: Vec<(u32, u32)>,
    /// 本来要采几拍。
    pub asked: u32,
    /// 中途收手的原因；`None` = 采满 `asked` 拍。
    pub stop: Option<Stop>,
}

impl WidthRun {
    pub fn new(samples: Vec<(u32, u32)>, asked: u32, stop: Option<Stop>) -> Self {
        Self {
            samples,
            asked,
            stop,
        }
    }

    /// 采满了、且不是断流收手。
    pub fn complete(&self) -> bool {
        self.stop.is_none() && self.samples.len() as u32 >= self.asked
    }

    /// 断在第几拍（1 起算）= 已经采到几拍 + 1。
    pub fn stopped_at(&self) -> u32 {
        self.samples.len() as u32 + 1
    }
}

/// 采不满时的闸：返回 `Some(未核实)` = **这条不能下结论**；`None` = 采满了，交给判定。
///
/// 为什么单列一层：`check c` 原来把断流的短序列直接喂 `expand_track_verdict`，于是「窗口在
/// 采样中途没了」会被判成「展开超预算」—— 缺数被说成产品没做到，是 133 / 134 同一族。
pub fn run_guard(run: &WidthRun) -> Option<Verdict> {
    if let Some(stop) = run.stop {
        let left = run.asked.saturating_sub(run.samples.len() as u32);
        return Some(Verdict::unverified(format!(
            "采集在第 {} 拍断流：{}；后面 {left} 拍没有数 —— 这不是「岛没展开」",
            run.stopped_at(),
            stop.note()
        )));
    }
    if run.samples.is_empty() {
        return Some(Verdict::unverified(
            "一拍都没采到（要采 0 拍，或采集器没启动）—— 没有序列可判",
        ));
    }
    if (run.samples.len() as u32) < run.asked {
        return Some(Verdict::unverified(format!(
            "只采到 {} / {} 拍，没采满就收手了 —— 序列不完整，不能当展开时序",
            run.samples.len(),
            run.asked
        )));
    }
    None
}

/// ③-1 展开：预算内到满宽。
///
/// 预算按**实际采样间隔**算，不是只看默认余量：`--period` 允许 5…1000 ms，采到 200 ms
/// 一拍时「到宽时刻」只能精确到 ±200 ms，固定 60 ms 的余量盖不住 —— 那时报「产品慢了」
/// 是拿采样分辨率当产品缺陷。灰区判未核实，点名重采。
pub fn expand_track_verdict(track: &Track) -> Verdict {
    let cadence = cadence_ms(&track.samples);
    match judge::first_at_least(&track.samples, ISLAND_EXPAND_W) {
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次到宽 {}（窗口没展开 / 采样停了）",
            track.samples.len(),
            ISLAND_EXPAND_W
        )),
        Some(ms) => match judge::reach_outcome(ms, judge::HOVER_EXPAND_SPEC_MS, cadence) {
            (judge::Reach::WithinSpec, _) => Verdict::Pass,
            (judge::Reach::Grey, slack) => Verdict::unverified(format!(
                "{ms} ms 才到宽 {ISLAND_EXPAND_W}：这一趟采样间隔 {cadence} ms（=误差上限），\
                 规格 {} ms + 默认余量 {} ms 到 {} ms 这一格里分不清是产品慢还是拍得粗 —— \
                 把 `--period` 降到 ≤ {slack} ms 重采",
                judge::HOVER_EXPAND_SPEC_MS,
                judge::HOVER_SAMPLE_SLACK_MS,
                judge::HOVER_EXPAND_SPEC_MS + slack,
                cadence = cadence.unwrap_or(0)
            )),
            (judge::Reach::BeyondResolution, slack) => Verdict::Fail {
                expected: format!(
                    "<= {} ms 到宽 {ISLAND_EXPAND_W}（规格 {} + 采样间隔 {slack}）",
                    judge::HOVER_EXPAND_SPEC_MS + slack,
                    judge::HOVER_EXPAND_SPEC_MS
                ),
                actual: format!("{ms} ms 才到"),
            },
        },
    }
}

/// ③-2 收回：预算内回静息宽。余量口径与展开同一条（见 [`expand_track_verdict`]）。
pub fn collapse_track_verdict(track: &Track) -> Verdict {
    let cadence = cadence_ms(&track.samples);
    match judge::first_at_most(&track.samples, ISLAND_REST_W) {
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次收到宽 {}",
            track.samples.len(),
            ISLAND_REST_W
        )),
        Some(ms) => match judge::reach_outcome(ms, judge::HOVER_COLLAPSE_SPEC_MS, cadence) {
            (judge::Reach::WithinSpec, _) => Verdict::Pass,
            (judge::Reach::Grey, slack) => Verdict::unverified(format!(
                "{ms} ms 才收回宽 {ISLAND_REST_W}：这一趟采样间隔 {cadence} ms（=误差上限），\
                 规格 {} ms + 默认余量 {} ms 到 {} ms 这一格里分不清是产品慢还是拍得粗 —— \
                 把 `--period` 降到 ≤ {slack} ms 重采",
                judge::HOVER_COLLAPSE_SPEC_MS,
                judge::HOVER_SAMPLE_SLACK_MS,
                judge::HOVER_COLLAPSE_SPEC_MS + slack,
                cadence = cadence.unwrap_or(0)
            )),
            (judge::Reach::BeyondResolution, slack) => Verdict::Fail {
                expected: format!(
                    "<= {} ms 收回宽 {ISLAND_REST_W}（规格 {} + 采样间隔 {slack}）",
                    judge::HOVER_COLLAPSE_SPEC_MS + slack,
                    judge::HOVER_COLLAPSE_SPEC_MS
                ),
                actual: format!("{ms} ms 才收"),
            },
        },
    }
}

/// 这一串拍的采样间隔（毫秒）：相邻两拍差值的中位数，少于两拍 → `None`。
///
/// 用中位数而不是均值或最大值：合成时窗口外的拍会被丢掉，段首段尾偶尔有一条长缺口，
/// 均值与最大值都会被它带跑，而判据要的是「典型的拍距」。
pub fn cadence_ms(samples: &[(u32, u32)]) -> Option<u32> {
    if samples.len() < 2 {
        return None;
    }
    let mut gaps: Vec<u32> = samples
        .windows(2)
        .map(|w| w[1].0.saturating_sub(w[0].0))
        .collect();
    gaps.sort_unstable();
    let mid = gaps.len() / 2;
    Some(if gaps.len() % 2 == 0 {
        (gaps[mid - 1] + gaps[mid]) / 2
    } else {
        gaps[mid]
    })
}

/// 证据行里那句「这一趟拍得多粗」。粗到超过默认余量时必须点名，否则报表上看不出
/// 那个「到宽时刻」只有 ±一拍的分辨率。
pub fn cadence_note(cadence: Option<u32>) -> String {
    match cadence {
        None => "拍距：不足两拍，量不出间隔".to_string(),
        Some(c) if c <= judge::HOVER_SAMPLE_SLACK_MS => format!(
            "拍距中位 {c} ms（默认余量 {} ms 够用，到宽时刻精确到 ±{c} ms）",
            judge::HOVER_SAMPLE_SLACK_MS
        ),
        Some(c) => format!(
            "拍距中位 {c} ms，比默认余量 {} ms 粗：到宽 / 收回时刻只能精确到 ±{c} ms",
            judge::HOVER_SAMPLE_SLACK_MS
        ),
    }
}

/// ③-3 快速划过：进来到离开不足悬停门槛时，宽度一次都不许越过静息宽 + 容差。
///
/// 三种情形判**未核实**而不是通过：
/// - 没有 `enter` / `leave` 见证（指针可能压根没送进窗口，宽度「没变」是假绿）；
/// - 停留时间已经到门槛（本来就该展开，这条判据不适用）；
/// - 采样不足两拍（一拍「没变」说明不了什么）。
pub fn sweep_verdict(track: &Track, rest: u32, expand: u32) -> Verdict {
    let enter = track.seen.iter().find(|s| s.is_enter()).map(Seen::at);
    let leave = track
        .seen
        .iter()
        .find(|s| !s.is_enter() && enter.is_some_and(|e| s.at() >= e))
        .map(Seen::at);
    let (Some(enter_ms), Some(leave_ms)) = (enter, leave) else {
        return Verdict::unverified(
            "取样段里没有「先进后出」这一对见证：指针可能压根没送进窗口，宽度没变不能算数",
        );
    };
    let dwell = leave_ms.saturating_sub(enter_ms);
    let gate = motion::ISLAND_HOVER_DELAY_MS as u32;
    if dwell >= gate {
        return Verdict::unverified(format!(
            "这段停留 {dwell} ms 已到悬停门槛 {gate} ms，本来就该展开，这条判据不适用"
        ));
    }
    if track.samples.len() < 2 {
        return Verdict::unverified(format!("采样只有 {} 拍", track.samples.len()));
    }
    let tol = drift_px(rest, expand);
    match track.widest() {
        Some((ms, w)) if w > rest + tol => Verdict::Fail {
            expected: format!(
                "停留 {dwell} ms（< {gate} ms）划过，宽度一次都不许超过 {} px",
                rest + tol
            ),
            actual: format!("t={ms} 已经到 {w} px"),
        },
        _ => Verdict::Pass,
    }
}

/// ③-4 短暂划出：展开后离开不足离开门槛又回来，宽度一次都不许掉到展开宽 − 容差以下。
///
/// 判**未核实**的情形：没有「离开 → 再进入」这一对见证、那对间隔已到门槛（本来就该收）、
/// 采样不足两拍。
pub fn blip_verdict(track: &Track, rest: u32, expand: u32) -> Verdict {
    let gate = motion::ISLAND_LEAVE_DELAY_MS as u32;
    let mut pair: Option<(u32, u32)> = None;
    let mut last_leave: Option<u32> = None;
    for s in &track.seen {
        match s {
            Seen::Leave(ms) => last_leave = Some(*ms),
            Seen::Enter(ms) => {
                if let Some(l) = last_leave {
                    pair = Some((l, *ms));
                    break;
                }
            }
        }
    }
    let Some((leave_ms, back_ms)) = pair else {
        return Verdict::unverified(
            "取样段里没有「先离开、后进入」这一对见证：算不出离开多久回来的",
        );
    };
    let away = back_ms.saturating_sub(leave_ms);
    if away >= gate {
        return Verdict::unverified(format!(
            "离开 {away} ms 才回来，已到离开门槛 {gate} ms，本来就该收，这条判据不适用"
        ));
    }
    if track.samples.len() < 2 {
        return Verdict::unverified(format!("采样只有 {} 拍", track.samples.len()));
    }
    let tol = drift_px(rest, expand);
    match track.narrowest() {
        Some((ms, w)) if w + tol < expand => Verdict::Fail {
            expected: format!(
                "离开 {away} ms 就回来（< {gate} ms），宽度一次都不许低于 {} px",
                expand - tol
            ),
            actual: format!("t={ms} 掉到 {w} px（静息 {rest}）"),
        },
        _ => Verdict::Pass,
    }
}

/// 整份采样文件的结论 + 证据行。四段缺一不可：缺的那段判未核实并指名。
pub fn timing_verdict(text: &str) -> (Verdict, Vec<String>) {
    let parsed = match tracks(text) {
        Ok(t) => t,
        Err(e) => {
            return (
                Verdict::unverified(format!("采样文件解不开：{e}")),
                vec![format!("解析失败：{e}")],
            )
        }
    };
    let mut evidence = Vec::new();
    let mut items: Vec<(&'static str, Verdict)> = Vec::new();
    for kind in [Seg::Expand, Seg::Collapse, Seg::Sweep, Seg::Blip] {
        match parsed.iter().find(|t| t.seg() == Some(kind)) {
            None => {
                evidence.push(format!("{} 段：没有这一段", kind.label()));
                items.push((
                    kind.label(),
                    Verdict::unverified(format!("采样文件里没有 {} 段", kind.name())),
                ));
            }
            Some(track) => {
                let span = match track.span() {
                    Some((a, b)) => format!("t={a}…{b}"),
                    None => "没有一拍".to_string(),
                };
                let seen: Vec<String> = track
                    .seen
                    .iter()
                    .map(|s| {
                        format!(
                            "{}@{}",
                            if s.is_enter() { "enter" } else { "leave" },
                            s.at()
                        )
                    })
                    .collect();
                evidence.push(format!(
                    "{} 段：{} 拍（{span}），{}，见证 [{}]",
                    kind.label(),
                    track.samples.len(),
                    cadence_note(cadence_ms(&track.samples)),
                    seen.join(" ")
                ));
                let v = match kind {
                    Seg::Expand => expand_track_verdict(track),
                    Seg::Collapse => collapse_track_verdict(track),
                    Seg::Sweep => sweep_verdict(track, ISLAND_REST_W, ISLAND_EXPAND_W),
                    Seg::Blip => blip_verdict(track, ISLAND_REST_W, ISLAND_EXPAND_W),
                };
                evidence.push(format!(
                    "{}：{} {}",
                    kind.label(),
                    v.label(),
                    judge::detail(&v)
                ));
                items.push((kind.label(), v));
            }
        }
    }
    (judge::all_of(&items), evidence)
}

/// 按 25 ms 步长把一串事件投给**产品自己的**状态机，宽度取
/// [`isle_core::island_hover::width_px`]。
///
/// 只给 golden 与示例用（`examples/timing_fixture.rs`）：真窗口由 `WM_MOUSEMOVE` /
/// `WM_MOUSELEAVE` / 帧定时器驱动，不走这条。它的价值是把「产品的时序算法」与「判定」接起来 ——
/// 状态机一改，golden 会跟着变，判定是否还认得出正常形态立刻可见。
///
/// 定时器语义照窗口侧：`Action::Wake(when)` 排出唤醒，到点喂一次 `Tick`。
pub fn simulate(script: &[(i64, Event)], total_ms: i64, step_ms: i64) -> Vec<(u32, u32)> {
    let mut hover = island_hover::IslandHover::new();
    let mut pending: Vec<(i64, Event)> = script.to_vec();
    pending.sort_by_key(|(t, _)| *t);
    let mut next = 0;
    let mut out = Vec::new();
    let mut t = 0;
    while t <= total_ms {
        while next < pending.len() && pending[next].0 <= t {
            let (at, ev) = pending[next];
            hover.on_event(at, ev);
            next += 1;
        }
        while let Some(when) = hover.wake_at() {
            if when > t {
                break;
            }
            hover.on_event(when, Event::Tick);
        }
        let w = island_hover::width_px(
            hover.progress(t),
            ISLAND_REST_W as i32,
            ISLAND_EXPAND_W as i32,
        );
        out.push((t as u32, w as u32));
        t += step_ms;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: i64 = 25;

    /// 产品落盘的见证（`isle_core::hover_log`）能不能被采样文件吃进来。
    ///
    /// 两端的约定：产品写**绝对**毫秒（`GetTickCount64`，u64），采样文件里的 `t=` 是**段内
    /// 相对**毫秒（u32）。换算那一步属于采集器 —— 这里就按那条约定做一次，证明写了、读回来、
    /// 进了判官之后 sweep 能判通过（而不是一路「没有见证」判未核实）。
    #[test]
    fn 产品写的见证能被采样文件吃进来() {
        use isle_core::hover_log;

        let base = 1_234_567u64;
        let raw = format!(
            "{}{}",
            hover_log::line(hover_log::Line::new(base + 10, hover_log::Witness::Enter)),
            hover_log::line(hover_log::Line::new(base + 120, hover_log::Witness::Leave)),
        );
        assert_eq!(hover_log::entries(&raw).len(), 2, "产品侧自己读回来是两行");

        let mut text = String::from("seg=sweep\n");
        for line in hover_log::entries(&raw) {
            let at = line.at_ms - base;
            text.push_str(&format!("t={at}\te={}\n", line.what.word()));
        }
        text.push_str("t=0\tw=192\nt=25\tw=192\nt=50\tw=197\n");

        let parsed = tracks(&text).expect("采样文件要能解析");
        assert_eq!(parsed.len(), 1);
        let v = sweep_verdict(&parsed[0], ISLAND_REST_W, ISLAND_EXPAND_W);
        assert!(v.is_pass(), "{v:?}");
    }

    fn text_of(seg: Seg, samples: &[(u32, u32)], seen: &[Seen]) -> String {
        let mut s = format!("seg={}\n", seg.name());
        for w in seen {
            s.push_str(&format!(
                "t={}\te={}\n",
                w.at(),
                if w.is_enter() { "enter" } else { "leave" }
            ));
        }
        for (t, w) in samples {
            s.push_str(&format!("t={t}\tw={w}\n"));
        }
        s
    }

    /// 一段采样的形状。四段凑一起返回，省得每处都重复写这个长类型。
    type Samples = Vec<(u32, u32)>;

    /// 产品状态机跑出来的四段（golden 的底座）。
    fn golden_segments() -> (Samples, Samples, Samples, Samples) {
        // 展开：0 进，停到 600 ms
        let expand = simulate(&[(0, Event::Enter)], 600, STEP);
        // 收回：先展开到位（400 ms），再离开
        let collapse = simulate(&[(0, Event::Enter), (600, Event::Leave)], 1_300, STEP);
        let collapse = collapse
            .into_iter()
            .filter(|(t, _)| *t >= 600)
            .map(|(t, w)| (t - 600, w))
            .collect();
        // 快速划过：0 进、80 出
        let sweep = simulate(&[(0, Event::Enter), (80, Event::Leave)], 600, STEP);
        // 短暂划出：0 进停到 600（已展开），600 离开，660 回来
        let blip = simulate(
            &[(0, Event::Enter), (600, Event::Leave), (660, Event::Enter)],
            1_200,
            STEP,
        );
        let blip = blip
            .into_iter()
            .filter(|(t, _)| *t >= 600)
            .map(|(t, w)| (t - 600, w))
            .collect();
        (expand, collapse, sweep, blip)
    }

    fn golden_text() -> String {
        let (expand, collapse, sweep, blip) = golden_segments();
        let mut s = String::new();
        s.push_str(&text_of(Seg::Expand, &expand, &[]));
        s.push_str(&text_of(Seg::Collapse, &collapse, &[]));
        s.push_str(&text_of(
            Seg::Sweep,
            &sweep,
            &[Seen::Enter(0), Seen::Leave(80)],
        ));
        s.push_str(&text_of(
            Seg::Blip,
            &blip,
            &[Seen::Leave(0), Seen::Enter(60)],
        ));
        s
    }

    #[test]
    fn golden四段全过() {
        let (v, ev) = timing_verdict(&golden_text());
        assert!(v.is_pass(), "{v:?}\n{}", ev.join("\n"));
    }

    #[test]
    fn 展开一路静息就判未核实() {
        let (expand, collapse, sweep, blip) = golden_segments();
        // 展开段换成一路静息（窗口没展开 / 采样对象不对）
        let flat: Vec<(u32, u32)> = expand.iter().map(|(t, _)| (*t, ISLAND_REST_W)).collect();
        let mut s = text_of(Seg::Expand, &flat, &[]);
        s.push_str(&text_of(Seg::Collapse, &collapse, &[]));
        s.push_str(&text_of(
            Seg::Sweep,
            &sweep,
            &[Seen::Enter(0), Seen::Leave(80)],
        ));
        s.push_str(&text_of(
            Seg::Blip,
            &blip,
            &[Seen::Leave(0), Seen::Enter(60)],
        ));
        let (v, _) = timing_verdict(&s);
        assert!(matches!(v, Verdict::Unverified { .. }), "{v:?}");
    }

    #[test]
    fn 快速划过把岛撑开了判fail() {
        let (expand, collapse, sweep, blip) = golden_segments();
        let mut broken = sweep.clone();
        broken[3].1 = 260; // 一拍被撑到 260 px
        let mut s = text_of(Seg::Expand, &expand, &[]);
        s.push_str(&text_of(Seg::Collapse, &collapse, &[]));
        s.push_str(&text_of(
            Seg::Sweep,
            &broken,
            &[Seen::Enter(0), Seen::Leave(80)],
        ));
        s.push_str(&text_of(
            Seg::Blip,
            &blip,
            &[Seen::Leave(0), Seen::Enter(60)],
        ));
        let (v, _) = timing_verdict(&s);
        assert!(matches!(v, Verdict::Fail { .. }), "{v:?}");
    }

    #[test]
    fn 短暂划出把岛收下去了判fail() {
        let (expand, collapse, sweep, blip) = golden_segments();
        let mut broken = blip.clone();
        let idx = broken.len() / 2;
        broken[idx].1 = 400;
        let mut s = text_of(Seg::Expand, &expand, &[]);
        s.push_str(&text_of(Seg::Collapse, &collapse, &[]));
        s.push_str(&text_of(
            Seg::Sweep,
            &sweep,
            &[Seen::Enter(0), Seen::Leave(80)],
        ));
        s.push_str(&text_of(
            Seg::Blip,
            &broken,
            &[Seen::Leave(0), Seen::Enter(60)],
        ));
        let (v, _) = timing_verdict(&s);
        assert!(matches!(v, Verdict::Fail { .. }), "{v:?}");
    }

    #[test]
    fn 缺段指名未核实() {
        let (expand, collapse, sweep, _) = golden_segments();
        let mut s = text_of(Seg::Expand, &expand, &[]);
        s.push_str(&text_of(Seg::Collapse, &collapse, &[]));
        s.push_str(&text_of(
            Seg::Sweep,
            &sweep,
            &[Seen::Enter(0), Seen::Leave(80)],
        ));
        let (v, ev) = timing_verdict(&s);
        match v {
            Verdict::Unverified { why } => assert!(why.contains("blip"), "{why}"),
            other => panic!("缺段只能判未核实，得到 {other:?}"),
        }
        assert!(ev.iter().any(|l| l.contains("划出 段：没有")), "{ev:?}");
    }

    #[test]
    fn 划过没有见证判未核实() {
        let (_, _, sweep, _) = golden_segments();
        let v = sweep_verdict(
            &Track {
                kind: Some(Seg::Sweep),
                samples: sweep,
                seen: Vec::new(),
            },
            ISLAND_REST_W,
            ISLAND_EXPAND_W,
        );
        assert!(matches!(v, Verdict::Unverified { .. }), "{v:?}");
    }

    #[test]
    fn 划过停留过头判未核实() {
        let (_, _, sweep, _) = golden_segments();
        let v = sweep_verdict(
            &Track {
                kind: Some(Seg::Sweep),
                samples: sweep,
                seen: vec![Seen::Enter(0), Seen::Leave(300)],
            },
            ISLAND_REST_W,
            ISLAND_EXPAND_W,
        );
        match v {
            Verdict::Unverified { why } => assert!(why.contains("悬停门槛"), "{why}"),
            other => panic!("停留过头不该判 {other:?}"),
        }
    }

    #[test]
    fn 划出没有回来那段判未核实() {
        let (_, _, _, blip) = golden_segments();
        let v = blip_verdict(
            &Track {
                kind: Some(Seg::Blip),
                samples: blip,
                seen: vec![Seen::Leave(0)],
            },
            ISLAND_REST_W,
            ISLAND_EXPAND_W,
        );
        assert!(matches!(v, Verdict::Unverified { .. }), "{v:?}");
    }

    #[test]
    fn 划出离开过久判未核实() {
        let (_, _, _, blip) = golden_segments();
        let v = blip_verdict(
            &Track {
                kind: Some(Seg::Blip),
                samples: blip,
                seen: vec![Seen::Leave(0), Seen::Enter(300)],
            },
            ISLAND_REST_W,
            ISLAND_EXPAND_W,
        );
        match v {
            Verdict::Unverified { why } => assert!(why.contains("离开门槛"), "{why}"),
            other => panic!("离开过久不该判 {other:?}"),
        }
    }

    #[test]
    fn 展开超预算判fail() {
        // 手写一条 900 ms 才到满宽的序列
        let samples: Vec<(u32, u32)> = (0..=36)
            .map(|i| (i * 25, if i * 25 >= 900 { 480 } else { 192 }))
            .collect();
        let v = expand_track_verdict(&Track {
            kind: Some(Seg::Expand),
            samples,
            seen: Vec::new(),
        });
        assert!(matches!(v, Verdict::Fail { .. }), "{v:?}");
    }

    #[test]
    fn 拍距取相邻间隔的中位数() {
        // 均匀 25 ms：中位就是 25
        let even: Vec<(u32, u32)> = (0..=4).map(|i| (i * 25, 192)).collect();
        assert_eq!(cadence_ms(&even), Some(25));
        // 段尾一条长缺口不该把拍距带跑：25 / 25 / 250 → 25
        let gap: Vec<(u32, u32)> = vec![(0, 192), (25, 192), (50, 192), (300, 192)];
        assert_eq!(cadence_ms(&gap), Some(25));
        // 一拍量不出间隔
        assert_eq!(cadence_ms(&[(0, 192)]), None);
        assert_eq!(cadence_ms(&[]), None);
    }

    #[test]
    fn 采样比余量粗时灰区判未核实而不是产品慢() {
        // 200 ms 一拍：到宽时刻 660 ms。按固定 60 ms 余量（预算 600）旧口径判红，
        // 可这条曲线的分辨率只有 ±200 ms —— 660 这个数分不清产品慢与拍得粗。
        let samples: Vec<(u32, u32)> = vec![(0, 192), (200, 300), (400, 400), (660, 480)];
        let v = expand_track_verdict(&Track {
            kind: Some(Seg::Expand),
            samples,
            seen: Vec::new(),
        });
        match v {
            Verdict::Unverified { .. } => {}
            other => panic!("应为未核实，实得 {other:?}"),
        }
        let why = judge::detail(&v);
        assert!(why.contains("200"), "要点名拍距：{why}");
        assert!(why.contains("--period"), "要给出重采办法：{why}");
    }

    #[test]
    fn 采样粗到误差上限都兜不住仍判红() {
        // 200 ms 一拍、800 ms 才到宽：规格 540 + 拍距 200 = 740，连误差上限都超了
        let samples: Vec<(u32, u32)> = vec![(0, 192), (200, 300), (400, 420), (800, 480)];
        let v = expand_track_verdict(&Track {
            kind: Some(Seg::Expand),
            samples,
            seen: Vec::new(),
        });
        match v {
            Verdict::Fail { expected, actual } => {
                assert!(
                    expected.contains("740"),
                    "期望要写出实际用的上限：{expected}"
                );
                assert!(actual.contains("800"), "{actual}");
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 收回同样按拍距定分辨率() {
        // 200 ms 一拍、660 ms 才收回：规格 460 + 默认余量 60 = 520 超了，
        // 但规范 460 + 拍距 200 = 660 以内 → 灰区判未核实
        let samples: Vec<(u32, u32)> = vec![(0, 480), (200, 400), (400, 260), (660, 192)];
        let v = collapse_track_verdict(&Track {
            kind: Some(Seg::Collapse),
            samples,
            seen: Vec::new(),
        });
        assert!(matches!(v, Verdict::Unverified { .. }), "{v:?}");
    }

    #[test]
    fn 拍距那句在细采样时说够用粗采样时点名() {
        assert!(cadence_note(Some(25)).contains("够用"));
        let coarse = cadence_note(Some(200));
        assert!(coarse.contains("200") && coarse.contains("粗"), "{coarse}");
        assert!(cadence_note(None).contains("不足两拍"));
    }

    #[test]
    fn 收回超预算判fail() {
        let samples: Vec<(u32, u32)> = (0..=24)
            .map(|i| (i * 25, if i * 25 >= 600 { 192 } else { 480 }))
            .collect();
        let v = collapse_track_verdict(&Track {
            kind: Some(Seg::Collapse),
            samples,
            seen: Vec::new(),
        });
        assert!(matches!(v, Verdict::Fail { .. }), "{v:?}");
    }

    #[test]
    fn 一拍的段判未核实() {
        let v = sweep_verdict(
            &Track {
                kind: Some(Seg::Sweep),
                samples: vec![(0, ISLAND_REST_W)],
                seen: vec![Seen::Enter(0), Seen::Leave(50)],
            },
            ISLAND_REST_W,
            ISLAND_EXPAND_W,
        );
        match v {
            Verdict::Unverified { why } => assert!(why.contains("1 拍"), "{why}"),
            other => panic!("一拍不该判 {other:?}"),
        }
    }

    #[test]
    fn 解析严格到多一个键就报错() {
        assert!(tracks("seg=expand\nt=0\tw=192\tx=1\n").is_err());
        assert!(tracks("seg=dance\n").is_err());
        assert!(tracks("t=0\tw=192\n").is_err(), "采样落在 seg 之前要报错");
        assert!(tracks("seg=blip\nt=0\te=hover\n").is_err());
        assert!(tracks("seg=blip\nt=零\tw=192\n").is_err());
        assert!(tracks("seg=blip\n乱写\n").is_err());
    }

    #[test]
    fn 解析认注释与空行() {
        let t = tracks("# 头\n\nseg=expand\n\n# 中\nt=0\tw=192\nt=25\tw=480\n").unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].seg(), Some(Seg::Expand));
        assert_eq!(t[0].samples, vec![(0, 192), (25, 480)]);
        assert_eq!(t[0].span(), Some((0, 25)));
    }

    #[test]
    fn 容差取整不除零() {
        assert_eq!(drift_px(192, 480), 14);
        assert_eq!(drift_px(480, 480), 0);
        assert_eq!(drift_px(480, 192), 0);
    }

    #[test]
    fn 采样断流不说成岛没展开() {
        // 窗口在采样中途没了：3 拍之后收手。已采的 3 拍宽度都还是静息宽，
        // 若直接喂 expand_track_verdict 会被判「没到 480」—— 缺数被说成产品没做到。
        let run = WidthRun::new(
            vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W), (50, ISLAND_REST_W)],
            24,
            Some(Stop::WindowGone),
        );
        match run_guard(&run).expect("断流必须拦下") {
            Verdict::Unverified { why } => {
                assert!(why.contains("断流"), "{why}");
                assert!(why.contains("第 4 拍"), "{why}");
                assert!(why.contains("这不是「岛没展开」"), "{why}");
                assert!(!why.contains("超预算"), "{why}");
            }
            other => panic!("断流不该判 {other:?}"),
        }
        assert_eq!(run.stopped_at(), 4);
        assert!(!run.complete());
    }

    #[test]
    fn 矩形非正与窗口没了分开说() {
        let run = WidthRun::new(vec![(0, 480)], 24, Some(Stop::NotSized));
        match run_guard(&run).expect("非正也要拦") {
            Verdict::Unverified { why } => assert!(why.contains("宽或高非正"), "{why}"),
            other => panic!("不该判 {other:?}"),
        }
        let gone = WidthRun::new(vec![(0, 480)], 24, Some(Stop::WindowGone));
        match run_guard(&gone).expect("窗口没了也要拦") {
            Verdict::Unverified { why } => assert!(why.contains("窗口没了"), "{why}"),
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 一拍没采到单说() {
        let run = WidthRun::new(Vec::new(), 24, None);
        match run_guard(&run).expect("空序列要拦") {
            Verdict::Unverified { why } => assert!(why.contains("一拍都没采到"), "{why}"),
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 采满才交给展开判定() {
        // 采满 24 拍、全程停在静息宽：这才是产品侧的结论，交给 expand_verdict。
        // 它那一句是「X 次采样里没有一次到宽 480（窗口没展开 / 采样停了）」—— 两种可能并列，
        // 所以断流这一侧必须先由 run_guard 认掉，别让这句话替采集器兜着。
        let samples: Vec<(u32, u32)> = (0..24).map(|i| (i * 25, ISLAND_REST_W)).collect();
        let run = WidthRun::new(samples, 24, None);
        assert!(run.complete());
        assert!(run_guard(&run).is_none(), "采满了就不该拦");
        let v = expand_track_verdict(&Track {
            kind: Some(Seg::Expand),
            samples: run.samples.clone(),
            seen: Vec::new(),
        });
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("没有一次到宽 480"), "{why}");
                assert!(why.contains("24 次采样"), "{why}");
            }
            other => panic!("采满但没动不该判 {other:?}"),
        }
    }

    #[test]
    fn 采满且按时到位判过() {
        // 采满、500 ms 内到 480：断流闸不拦，判定该过。
        let mut samples: Vec<(u32, u32)> = (0..12).map(|i| (i * 25, ISLAND_REST_W)).collect();
        samples.push((325, ISLAND_EXPAND_W));
        samples.extend((13..24).map(|i| (i * 25, ISLAND_EXPAND_W)));
        let run = WidthRun::new(samples, 24, None);
        assert!(run_guard(&run).is_none());
        let v = expand_track_verdict(&Track {
            kind: Some(Seg::Expand),
            samples: run.samples.clone(),
            seen: Vec::new(),
        });
        assert!(matches!(v, Verdict::Pass), "{v:?}");
    }

    #[test]
    fn 没采满也不许下结论() {
        let run = WidthRun::new(vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W)], 24, None);
        match run_guard(&run).expect("没采满要拦") {
            Verdict::Unverified { why } => {
                assert!(why.contains("只采到 2 / 24 拍"), "{why}")
            }
            other => panic!("不该判 {other:?}"),
        }
    }
}
