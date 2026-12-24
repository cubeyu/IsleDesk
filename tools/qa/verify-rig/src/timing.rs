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

use crate::collect;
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

/// 宽口径的基准 dpi：上面两个宽度常数**只在 144 dpi 下成立**。
///
/// 产品是按 DPI 缩放算窗口宽的（`isle_core::island::Metrics::for_dpi`），128 / 320 DIP 在 96 dpi
/// 的机器上是 128 / 320 px，不是 192 / 480。真机若是 100%（96 dpi），拿 480 去量永远量不上 ——
/// 那是**尺子不对**，不是「岛没展开」。
pub const WIDTH_BASE_DPI: u32 = 144;

/// 岛静息 / 展开的 DIP 宽（与 `isle_core::tokens::size::ISLAND_W` / `ISLAND_W_EXPANDED` 同值）。
pub const ISLAND_REST_DIP: u32 = 128;
/// 见 [`ISLAND_REST_DIP`]。
pub const ISLAND_EXPAND_DIP: u32 = 320;

/// `dpi` 下岛的两个宽度：`(静息, 展开)`。
///
/// 换算直接走 `isle_core::input::dip_to_px`（产品自己那一份，含 dpi 下限 96 与四舍五入），
/// 不在这里写第二套规则。144 dpi 时逐值等于 [`ISLAND_REST_W`] / [`ISLAND_EXPAND_W`]（有单测钉住）；
/// 别的 dpi 按比例给，好让「尺子不对」时能把**应然值**读出来，而不是只说一句「量不上」。
pub fn island_widths(dpi: u32) -> (u32, u32) {
    let px = |dip: u32| isle_core::input::dip_to_px(dip as f32, dpi) as u32;
    (px(ISLAND_REST_DIP), px(ISLAND_EXPAND_DIP))
}

/// 判一整套时序要用的两个宽度：静息 / 展开（物理像素）。
///
/// 判定层的每条判据都以这两个数为尺子，尺子必须跟着**采样的那一台**走：采集文件里带
/// `# dpi=<n>` 头，判官按那个 dpi 换算，于是「采集在 Windows 上、判定在 Linux 上」也能对上口径。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widths {
    /// 静息宽（px）。
    pub rest: u32,
    /// 展开宽（px）。
    pub expand: u32,
}

impl Widths {
    /// 144 dpi 基准那一档，逐值等于 [`ISLAND_REST_W`] / [`ISLAND_EXPAND_W`]。
    pub const fn base() -> Self {
        Self {
            rest: ISLAND_REST_W,
            expand: ISLAND_EXPAND_W,
        }
    }

    /// 某个 dpi 下的两个宽度，换算走 [`island_widths`]。
    pub fn for_dpi(dpi: u32) -> Self {
        let (rest, expand) = island_widths(dpi);
        Self { rest, expand }
    }

    /// `Some(dpi)` 按 dpi 换算，`None` 退回基准档（调用方负责把那句「没读到 dpi，按基准判」说出去）。
    pub fn of(dpi: Option<u32>) -> Self {
        dpi.map(Self::for_dpi).unwrap_or_else(Self::base)
    }
}

/// 宽口径闸：dpi 不是 [`WIDTH_BASE_DPI`] 就不许拿 192 / 480 判 C 项。
///
/// 与 `enum_guard` / `pid_guard` / `wait_guard` / `run_guard` 同一族：`Some(v)` 表示这一项
/// **判不了**，`v` 是要原样交出去的结论（一律 `Unverified`，不是 `Fail`）。
///
/// `None`（读不到 dpi）也拦：读不到就不知道这一台上 192 / 480 还成不成立，那同样是尺子不明。
pub fn dpi_guard(dpi: Option<u32>) -> Option<Verdict> {
    match dpi {
        Some(WIDTH_BASE_DPI) => None,
        Some(d) => {
            let (rest, expand) = island_widths(d);
            Some(Verdict::unverified(format!(
                "系统 dpi = {d}，不是 {WIDTH_BASE_DPI}：这一台岛的宽应是 {rest} / {expand} px，\
                 {ISLAND_REST_W} / {ISLAND_EXPAND_W} 这两个数在这台上不成立，本条不按宽判"
            )))
        }
        None => Some(Verdict::unverified(format!(
            "读不到系统 dpi：不知道这一台的岛宽是不是 {ISLAND_REST_W} / {ISLAND_EXPAND_W} px，本条不按宽判"
        ))),
    }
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
///
/// 段内 `t=` 必须**不递减**（`seg=` 开新段才重新计时），拍与见证各算各的一路。判官按行序
/// 读：`first_at_least` 取的是行序上第一拍到宽，`cadence_ms` 用相邻两拍相减量拍距 ——
/// 时刻倒退时前者取错那一拍、后者被 `saturating_sub` 抹成 0，于是「拍距 0 ms」这种尺子
/// 在报表上看着跟真的一样。`drill` 对拍文件已经按同一理由拒收（`readback`），采样文件
/// 这边不能松。为什么按类分开算：`e=` 与 `w=` 两块谁写在前面都不影响判定（各走各的迭代器），
/// 手写的采样文件常把见证攒在一处，按行序硬管会误伤合法文件。
///
/// 同刻并列合法：`compose` 在相同时刻先写见证、再写那一拍的宽度。
pub fn tracks(text: &str) -> Result<Vec<Track>, String> {
    let mut out: Vec<Track> = Vec::new();
    // 段内「最后一拍 / 最后一行见证」：`(时刻, 行号)`，遇 `seg=` 清空。
    let mut last_beat: Option<(u32, usize)> = None;
    let mut last_seen: Option<(u32, usize)> = None;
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
                last_beat = None;
                last_seen = None;
            }
            [("t", t), ("w", w)] => {
                let t: u32 = t
                    .parse()
                    .map_err(|_| format!("第 {n} 行时刻 `{t}` 不是非负整数"))?;
                let w: u32 = w
                    .parse()
                    .map_err(|_| format!("第 {n} 行宽度 `{w}` 不是非负整数"))?;
                mono_check(last_beat, n, t, "拍")?;
                last_beat = Some((t, n));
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
                mono_check(last_seen, n, t, "见证")?;
                last_seen = Some((t, n));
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

/// 段内时刻倒退就退回一句能对着文件改的报错。
///
/// 只认「同类行里这一行比上一行早」：同刻并列是合法的（`compose` 在相同时刻先写见证再写
/// 那一拍），跨段的 `t=0` 也合法（`seg=` 处把两个游标都清空了），`e=` 与 `w=` 两块谁写在
/// 前面同样合法（各走各的迭代器），所以这里唯一的判据就是**同类行内部按行序不递减**。
fn mono_check(last: Option<(u32, usize)>, n: usize, t: u32, what: &str) -> Result<(), String> {
    let Some((prev, prev_line)) = last else {
        return Ok(());
    };
    if t >= prev {
        return Ok(());
    }
    Err(format!(
        "第 {n} 行{what}的时刻 {t} 早于第 {prev_line} 行的 {prev}：同一段里{what}的 `t=` 必须不递减。\
         判官按行序读这份文件 —— 到宽 / 收回取的是「行序上第一拍」，拍距用相邻两拍相减量，\
         时刻倒退会让这两样都取错那一拍，报出来的数字看着跟真的一样。\
         把两段日志拼在一起时先按时刻排好；或者用 `compose` 重新合成。"
    ))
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

/// 展开那一段里，到宽**之前**有没有一拍比满宽窄 —— 也就是看没看见它从窄的那头起来。
///
/// 计时是从第一拍起算的。第一拍就已经满宽时，这段里根本没有「窄 → 宽」的过程，
/// 那个「0 ms 到宽」不是量出来的，不能当通过：采样起手晚了（或指针本来就在窗口里）。
pub fn expand_start_seen(samples: &[(u32, u32)], expand: u32) -> bool {
    match judge::first_at_least(samples, expand) {
        None => false,
        Some(at) => samples.iter().any(|(ms, w)| *ms < at && *w < expand),
    }
}

/// 收回那一段里，收到静息宽**之前**有没有一拍比静息宽 —— 同上，看没看见它从宽的那头掉下来。
pub fn collapse_start_seen(samples: &[(u32, u32)], rest: u32) -> bool {
    match judge::first_at_most(samples, rest) {
        None => false,
        Some(at) => samples.iter().any(|(ms, w)| *ms < at && *w > rest),
    }
}

/// 「重采时怎么调」那句话：点名 `drill`，因为 `--period` / `--lead` 只在它那儿。
///
/// 这些判据多半是 `check h` / `check c` 读一份已经采好的日志时给出的。日志读不了采样，
/// 只叫人「调 `--period`」会让读日志的人去找一条自己没有的开关。
pub fn redo_hint(what: &str) -> String {
    format!("重采时用 `drill {what}`（`check` 没有这个开关）")
}

/// ③-1 展开：预算内到满宽。
///
/// 预算按**实际采样间隔**算，不是只看默认余量：`--period` 允许 5…1000 ms，采到 200 ms
/// 一拍时「到宽时刻」只能精确到 ±200 ms，固定 60 ms 的余量盖不住 —— 那时报「产品慢了」
/// 是拿采样分辨率当产品缺陷。灰区判未核实，点名重采。
///
/// 到宽之前一拍都没有窄过（第一拍就已满宽）时，这段里没有过程可量 —— 判未核实，
/// 不许把「0 ms 到宽」当通过（见 [`expand_start_seen`]）。
pub fn expand_track_verdict(track: &Track, widths: Widths) -> Verdict {
    let expand = widths.expand;
    let cadence = cadence_ms(&track.samples);
    match judge::first_at_least(&track.samples, expand) {
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次到宽 {}（窗口没展开 / 采样停了）",
            track.samples.len(),
            expand
        )),
        Some(ms) if !expand_start_seen(&track.samples, expand) => {
            let (t0, w0) = track.samples.first().copied().unwrap_or((0, 0));
            Verdict::unverified(format!(
                "{ms} ms 到宽 {expand} 之前一拍都没有窄过（第一拍 t={t0} ms 就已经是 {w0} px）：\
                 这一段里没有「窄 → 宽」的过程，这个时刻不是量出来的 —— \
                 采样要在指针进入前起手，别在窗口已经展开之后再采：{}",
                redo_hint("--lead 给够")
            ))
        }
        Some(ms) => match judge::reach_outcome(ms, judge::HOVER_EXPAND_SPEC_MS, cadence) {
            (judge::Reach::WithinSpec, _) => Verdict::Pass,
            (judge::Reach::Grey, slack) => Verdict::unverified(format!(
                "{ms} ms 才到宽 {expand}：这一趟采样间隔 {cadence} ms（=误差上限），\
                 规格 {} ms + 默认余量 {} ms 到 {} ms 这一格里分不清是产品慢还是拍得粗 —— \
                 采样间隔要压到 ≤ {slack} ms：{}",
                judge::HOVER_EXPAND_SPEC_MS,
                judge::HOVER_SAMPLE_SLACK_MS,
                judge::HOVER_EXPAND_SPEC_MS + slack,
                redo_hint(&format!("--period {slack}")),
                cadence = cadence.unwrap_or(0)
            )),
            (judge::Reach::BeyondResolution, slack) => Verdict::Fail {
                expected: format!(
                    "<= {} ms 到宽 {expand}（规格 {} + 采样间隔 {slack}）",
                    judge::HOVER_EXPAND_SPEC_MS + slack,
                    judge::HOVER_EXPAND_SPEC_MS
                ),
                actual: format!("{ms} ms 才到"),
            },
        },
    }
}

/// ③-2 收回：预算内回静息宽。余量口径与展开同一条（见 [`expand_track_verdict`]）。
///
/// 收到静息宽之前一拍都没有宽过（第一拍就已静息）时同样判未核实：
/// 那一段里没有「宽 → 窄」的过程（见 [`collapse_start_seen`]）。
pub fn collapse_track_verdict(track: &Track, widths: Widths) -> Verdict {
    let rest = widths.rest;
    let cadence = cadence_ms(&track.samples);
    match judge::first_at_most(&track.samples, rest) {
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次收到宽 {}",
            track.samples.len(),
            rest
        )),
        Some(ms) if !collapse_start_seen(&track.samples, rest) => {
            let (t0, w0) = track.samples.first().copied().unwrap_or((0, 0));
            Verdict::unverified(format!(
                "{ms} ms 收回宽 {rest} 之前一拍都没有宽过（第一拍 t={t0} ms 就已经是 {w0} px）：\
                 这一段里没有「宽 → 窄」的过程，这个时刻不是量出来的 —— \
                 采样要在指针离开前起手，别在窗口已经收回之后再采：{}",
                redo_hint("--lead 给够")
            ))
        }
        Some(ms) => match judge::reach_outcome(ms, judge::HOVER_COLLAPSE_SPEC_MS, cadence) {
            (judge::Reach::WithinSpec, _) => Verdict::Pass,
            (judge::Reach::Grey, slack) => Verdict::unverified(format!(
                "{ms} ms 才收回宽 {rest}：这一趟采样间隔 {cadence} ms（=误差上限），\
                 规格 {} ms + 默认余量 {} ms 到 {} ms 这一格里分不清是产品慢还是拍得粗 —— \
                 采样间隔要压到 ≤ {slack} ms：{}",
                judge::HOVER_COLLAPSE_SPEC_MS,
                judge::HOVER_SAMPLE_SLACK_MS,
                judge::HOVER_COLLAPSE_SPEC_MS + slack,
                redo_hint(&format!("--period {slack}")),
                cadence = cadence.unwrap_or(0)
            )),
            (judge::Reach::BeyondResolution, slack) => Verdict::Fail {
                expected: format!(
                    "<= {} ms 收回宽 {rest}（规格 {} + 采样间隔 {slack}）",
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

/// ③-3 那段「停留窗」：这一路里第一对「先进后出」的两个时刻。
///
/// 快速划过与短暂划出两条判据都是「窗里宽度没变」= 通过，窗算错了整条判据就错在根上，
/// 所以窗单独成函数，判定与证据行都从它取。
pub fn sweep_window(track: &Track) -> Option<(u32, u32)> {
    let enter = track.seen.iter().find(|s| s.is_enter())?;
    let leave = track
        .seen
        .iter()
        .find(|s| !s.is_enter() && s.at() >= enter.at())?;
    Some((enter.at(), leave.at()))
}

/// ③-4 那段「离开窗」：第一对「先离开、后进入」的两个时刻。
pub fn blip_window(track: &Track) -> Option<(u32, u32)> {
    let mut last_leave: Option<u32> = None;
    for s in &track.seen {
        match s {
            Seen::Leave(ms) => last_leave = Some(*ms),
            Seen::Enter(ms) => {
                if let Some(l) = last_leave {
                    return Some((l, *ms));
                }
            }
        }
    }
    None
}

/// 判红那一拍落在窗里还是窗外。
///
/// 「先认违规」取的是整段极值，所以判红的样本完全可能在窗外——指针早就回来了、
/// 或者还没走。证据行不写这一句，读的人会以为「划出那几毫秒里就掉下去了」。
fn where_in_window(ms: u32, from: u32, to: u32) -> &'static str {
    if ms > from && ms < to {
        "，落在窗内"
    } else {
        "，落在窗外（整段取极值，不在窗口那几毫秒里）"
    }
}

/// 窗里（不含两端）采到几拍。两端那两拍是见证本身的时刻，宽度还没变 / 已经变了，不算窗内。
pub fn window_hits(samples: &[(u32, u32)], from: u32, to: u32) -> usize {
    samples
        .iter()
        .filter(|(ms, _)| *ms > from && *ms < to)
        .count()
}

/// 窗里一拍都没采到时，究竟是哪一种「没采到」。
///
/// 四种来路的下一步完全不是一件事：起手晚了要加 `--lead`，采样提前收了要加时长，
/// 空档要回去看重采 / 合成，只有「周期比窗还粗」才该调 `--period`。
/// 共用一句「把 `--period` 调细」会把三种别的毛病指到同一个错的地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroWhy {
    /// 这一路一行采样都没有。
    Empty,
    /// 只有一拍，拍距量不出。
    Single(u32),
    /// 窗整段在第一拍之前：起手晚于指针进入。
    BeforeFirst(u32),
    /// 窗整段在最后一拍之后：采样在窗开始之前就收了。
    AfterLast(u32),
    /// 窗整个落在相邻两拍之间的一段长空档里（≥ 3 倍典型拍距）。
    InGap { prev: u32, next: u32 },
    /// 窗不比典型拍距粗：整段可以正好落在两拍之间。
    Coarse,
}

/// 窗里 0 拍是哪种「没采到」—— 只看数据本身能分出来的那几种。
///
/// 空档的门槛取「典型拍距的 3 倍」：一倍两倍还在周期本身的抖动范围里，
/// 那种情况说实话就是「周期比窗粗」，不该说成采集断流。
pub fn zero_why(samples: &[(u32, u32)], from: u32, to: u32) -> ZeroWhy {
    let Some(&(first, _)) = samples.first() else {
        return ZeroWhy::Empty;
    };
    if samples.len() < 2 {
        return ZeroWhy::Single(first);
    }
    let last = samples[samples.len() - 1].0;
    if to < first {
        return ZeroWhy::BeforeFirst(first);
    }
    if from > last {
        return ZeroWhy::AfterLast(last);
    }
    let cadence = cadence_ms(samples).unwrap_or(0);
    for w in samples.windows(2) {
        let (a, b) = (w[0].0, w[1].0);
        if a <= from && to <= b && b.saturating_sub(a) > cadence.saturating_mul(3) {
            return ZeroWhy::InGap { prev: a, next: b };
        }
    }
    ZeroWhy::Coarse
}

/// 把 [`ZeroWhy`] 说成人话：每一种都点名「下一步该看哪儿」，不是每句都叫人调周期。
pub fn zero_note(why: &ZeroWhy, from: u32, to: u32, cadence: Option<u32>) -> String {
    let span = to.saturating_sub(from);
    match *why {
        ZeroWhy::Empty => "这一路一行采样都没有：先看采样本身跑没跑起来（段里连 t/w 行都没有），\
             调 `--period` 解决不了这件事"
            .to_string(),
        ZeroWhy::Single(t) => {
            format!("这一路只采到一拍（t={t} ms），拍距量不出：至少要两拍才知道窗里漏了哪些时刻")
        }
        ZeroWhy::BeforeFirst(t) => format!(
            "窗整段落在第一拍 t={t} ms 之前：这一路起手比指针进入晚，\
             指针进入 / 离开之前就得开始采（`drill --lead` 给够）—— 调 `--period` 解决不了"
        ),
        ZeroWhy::AfterLast(t) => format!(
            "窗整段落在最后一拍 t={t} ms 之后：采样到 {t} ms 就收了，窗还没开始 —— \
             缺的是采样时长（拍数 × 周期），不是周期太粗"
        ),
        ZeroWhy::InGap { prev, next } => format!(
            "窗整个落在 t={prev}→{next} 这段 {} ms 的空档里（{}）：这一段本来就没有数据；\
             空档是采集中途断了，还是合成时把窗外的拍丢了，在这份文件里同形 —— \
             先把这一段的重采 / 合成核一遍",
            next.saturating_sub(prev),
            match cadence {
                Some(c) => format!("典型拍距 {c} ms"),
                None => "拍距量不出（采样不足两拍）".to_string(),
            }
        ),
        ZeroWhy::Coarse if span == 0 => format!(
            "窗两端是同一时刻 t={from} ms（两支见证落在同一点）：先核见证本身，\
             调 `--period` 解决不了"
        ),
        ZeroWhy::Coarse if span <= collect::MIN_PERIOD_MS => format!(
            "窗只有 {span} ms，不比最小采样周期 {} ms 更宽：`--period` 最小也只能给到 {} ms，\
             一拍未必落得进这个窗 —— 这条判据靠宽度采样判不准，先核见证本身（这窗是不是真这么窄）",
            collect::MIN_PERIOD_MS,
            collect::MIN_PERIOD_MS
        ),
        ZeroWhy::Coarse => format!(
            "窗 {span} ms 比拍距中位 {} 还细：整段划过可以整个落在两拍之间 —— 采样间隔要比窗细：{}",
            match cadence {
                Some(c) => format!("{c} ms"),
                None => "（量不出）".to_string(),
            },
            redo_hint(&format!(
                "--period {}",
                (span / 2).max(collect::MIN_PERIOD_MS)
            ))
        ),
    }
}

/// 「窗比拍距还短」时不许下结论：整段划过可以整整落在两拍之间，那样「宽度没变」只说明没看见。
///
/// 返回 `Some(未核实)` 表示窗里一拍都没采到 —— 判据该停在这里，并点名是哪一种没采到
/// （起手晚 / 收早了 / 空档 / 周期太粗，见 [`ZeroWhy`]）。
pub fn window_guard(samples: &[(u32, u32)], from: u32, to: u32, what: &str) -> Option<Verdict> {
    if window_hits(samples, from, to) > 0 {
        return None;
    }
    let span = to.saturating_sub(from);
    let why = zero_why(samples, from, to);
    Some(Verdict::unverified(format!(
        "{what} {from}…{to} ms 只有 {span} ms，窗里一拍都没采到：\
         宽度没变只说明没看见，说明不了没发生 —— {}",
        zero_note(&why, from, to, cadence_ms(samples))
    )))
}

/// ③-3 快速划过：进来到离开不足悬停门槛时，宽度一次都不许越过静息宽 + 容差。
///
/// 四种情形判**未核实**而不是通过：
/// - 没有 `enter` / `leave` 见证（指针可能压根没送进窗口，宽度「没变」是假绿）；
/// - 停留时间已经到门槛（本来就该展开，这条判据不适用）；
/// - 采样不足两拍（一拍「没变」说明不了什么）；
/// - 停留窗里一拍都没采到（整段划过落在两拍之间，见 [`window_guard`]）。
///
/// 顺序是先认违规、再问看不看得见：整段里已经有一拍超宽，直接判红（那是硬证据）；
/// 没有这种拍，才轮到「窗里有没有采到拍」这一问。
pub fn sweep_verdict(track: &Track, widths: Widths) -> Verdict {
    let (rest, expand) = (widths.rest, widths.expand);
    let Some((enter_ms, leave_ms)) = sweep_window(track) else {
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
    // 先看「已经证明了违规」：整段里任何一拍超宽都算数，哪怕那一拍落在窗外面。
    if let Some((ms, w)) = track.widest() {
        if w > rest + tol {
            return Verdict::Fail {
                expected: format!(
                    "停留 {dwell} ms（< {gate} ms）划过，宽度一次都不许超过 {} px",
                    rest + tol
                ),
                actual: format!(
                    "t={ms} 已经到 {w} px{}",
                    where_in_window(ms, enter_ms, leave_ms)
                ),
            };
        }
    }
    // 没有违规的样子，才轮到「看不看得见」这一问：窗里一拍没采到就别判绿。
    match window_guard(&track.samples, enter_ms, leave_ms, "停留窗") {
        Some(v) => v,
        None => Verdict::Pass,
    }
}

/// ③-4 短暂划出：展开后离开不足离开门槛又回来，宽度一次都不许掉到展开宽 − 容差以下。
///
/// 判**未核实**的情形：没有「离开 → 再进入」这一对见证、那对间隔已到门槛（本来就该收）、
/// 采样不足两拍、离开窗里一拍都没采到（见 [`window_guard`]）。
/// 先认违规再看窗：整段里已经有一拍掉下去了，直接判红。
pub fn blip_verdict(track: &Track, widths: Widths) -> Verdict {
    let (rest, expand) = (widths.rest, widths.expand);
    let gate = motion::ISLAND_LEAVE_DELAY_MS as u32;
    let Some((leave_ms, back_ms)) = blip_window(track) else {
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
    // 同上：先认「已经掉下去了」这条硬证据，再看窗里有没有采到拍。
    if let Some((ms, w)) = track.narrowest() {
        if w + tol < expand {
            return Verdict::Fail {
                expected: format!(
                    "离开 {away} ms 就回来（< {gate} ms），宽度一次都不许低于 {} px",
                    expand - tol
                ),
                actual: format!(
                    "t={ms} 掉到 {w} px（静息 {rest}）{}",
                    where_in_window(ms, leave_ms, back_ms)
                ),
            };
        }
    }
    match window_guard(&track.samples, leave_ms, back_ms, "离开窗") {
        Some(v) => v,
        None => Verdict::Pass,
    }
}

/// 采样文件里的 dpi 头（`# dpi=<正整数>`）—— 判定用的尺子跟着**采集的那一台**走。
///
/// 为什么写在文件里而不是判定时现读：采集在 Windows 真机上、判定常在 Linux 上离线跑，
/// 现读只能读到判定那一台的 dpi（Linux 上读不到）。文件自己声明，跨机判定才对得上口径。
pub fn dpi_head(dpi: u32) -> String {
    format!("# dpi={dpi}\n")
}

/// Windows 真机可能出现的 dpi 下界（100% 缩放）。
pub const DPI_PLAUSIBLE_MIN: u32 = 96;
/// Windows 真机可能出现的 dpi 上界（500% 缩放）。
pub const DPI_PLAUSIBLE_MAX: u32 = 480;

/// 头里那个 dpi 像不像一台真机会有的值。
///
/// 头是人手可改的，所以「能解析成正整数」离「是采集那台的真实 dpi」还很远。
/// 走两个极端都会把结论带偏：太小（`dpi=7`）时 [`isle_core::input::dip_to_px`] 会把 dpi 抬到
/// 96 的下限，于是报表写着「声明 dpi=7 → 128 / 320 px」，看的人以为这两个数
/// 是 7 dpi 换出来的；太大（`dpi=100000`）时尺子被撑到 133333 px，判定转头去怪「窗口没展开」。
pub fn header_dpi_plausible(dpi: u32) -> bool {
    (DPI_PLAUSIBLE_MIN..=DPI_PLAUSIBLE_MAX).contains(&dpi)
}

/// 采样文件里那条 `# dpi=` 头（整行原文，未解析）。没写头 → `None`。
///
/// 抽出来是因为现在有两条来路要看它：把它当尺子（[`widths_from_header`]）、命令行另给了一个
/// dpi 时核对头写的是不是另一个数（[`widths_with_override`]）。
fn header_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| {
        line.strip_prefix('#')
            .map(|rest| rest.trim().starts_with("dpi="))
            .unwrap_or(false)
    })
}

/// 头里那个数解析成 `u32`；头没写、或写的不是正整数 → `None`。
fn header_dpi_value(text: &str) -> Option<u32> {
    header_line(text)?
        .strip_prefix('#')?
        .trim()
        .strip_prefix("dpi=")?
        .trim()
        .parse::<u32>()
        .ok()
}

/// 从采样文本里取尺子：`(Widths, 一句写进证据的说明)`。
///
/// 四种来路都要说清，不许静默按基准判：文件声明了哪个 dpi、声明了但读不懂、声明了但不像真机
/// 会有的值、压根没写。
pub fn widths_from_header(text: &str) -> (Widths, String) {
    let base = Widths::base();
    let Some(line) = header_line(text) else {
        return (
            base,
            format!(
                "尺子：采样文件没写 dpi 头（老文件或手写），按 144 基准 {} / {} px 判",
                base.rest, base.expand
            ),
        );
    };
    let v = line
        .strip_prefix('#')
        .map(str::trim)
        .and_then(|rest| rest.strip_prefix("dpi="))
        .unwrap_or("")
        .trim();
    match v.parse::<u32>() {
        Ok(dpi) if dpi > 0 && header_dpi_plausible(dpi) => {
            let w = Widths::for_dpi(dpi);
            (
                w,
                format!(
                    "尺子：采样文件声明 dpi={dpi} → 静息 {} / 展开 {} px",
                    w.rest, w.expand
                ),
            )
        }
        Ok(dpi) if dpi > 0 => (
            base,
            format!(
                "尺子：采样文件的 dpi 头写着 {dpi}，不在 Windows 可能有的 \
                 {DPI_PLAUSIBLE_MIN}–{DPI_PLAUSIBLE_MAX} 之间（100%–500% 缩放），\
                 这个数不当尺子：按 144 基准 {} / {} px 判 —— 这一台若不是 144 dpi，宽口径就是错的",
                base.rest, base.expand
            ),
        ),
        _ => (
            base,
            format!(
                "尺子：采样文件的 dpi 头 `{line}` 读不懂（要 `# dpi=<正整数>`），\
                 按 144 基准 {} / {} px 判 —— 这一台若不是 144 dpi，宽口径就是错的",
                base.rest, base.expand
            ),
        ),
    }
}

/// 尺子的第三条来路：命令行直接给 dpi（`check h --dpi <n>`），优先于文件头。
///
/// 为什么需要它：`compose` 只在 Windows 上写得进 `# dpi=` 头（`probe_dpi()` 在非 Windows 上
/// 恒 `None`），所以「在 Linux 上把一台 96 dpi 机器采回来的拍合成采样文件」这条路产出的文件
/// 没有头，判定只能退回 144 基准 —— 宽口径直接错，报表却只会说「按 144 基准判」，没有补救
/// 手段。命令行给的数优先于头，并且和头一样过 96–480 的合理性闸：给了个不像真机 dpi 的数，
/// 同样不许静默按它算。
pub fn widths_with_override(text: &str, dpi: Option<u32>) -> (Widths, String) {
    let Some(dpi) = dpi else {
        return widths_from_header(text);
    };
    let base = Widths::base();
    if dpi == 0 || !header_dpi_plausible(dpi) {
        return (
            base,
            format!(
                "尺子：命令行给的 dpi={dpi}，不在 Windows 可能有的 \
                 {DPI_PLAUSIBLE_MIN}–{DPI_PLAUSIBLE_MAX} 之间（100%–500% 缩放），\
                 这个数不当尺子：按 144 基准 {} / {} px 判 —— 这一台若不是 144 dpi，宽口径就是错的",
                base.rest, base.expand
            ),
        );
    }
    let w = Widths::for_dpi(dpi);
    let note = match header_dpi_value(text) {
        Some(h) if h != dpi => format!("（文件头写的是 {h}，按命令行判）"),
        _ => String::new(),
    };
    (
        w,
        format!(
            "尺子：命令行 --dpi={dpi} → 静息 {} / 展开 {} px{note}",
            w.rest, w.expand
        ),
    )
}

/// 采样允许比尺子宽出的一成：窗口矩形与 DIP 换算会带几像素，尺子本身不会差一成。
pub const WIDTH_OVER_DIVISOR: u32 = 10;

/// 采样里最宽的一拍是否已经超过了尺子的展开宽 —— 头和数据**不是同一台**。
///
/// 头是可以手改的（也可以由另一台机器上的 `compose` 写出），所以「头读得懂」不等于「头对」。
/// 能自查的线索只有数据本身：96 dpi 那台的岛展开只有 320 px，采样里出现 480 px 只有一个解释
/// —— 这份采样是 144 dpi 那台采的，头却写着 96（或者反过来）。这时两份宽度口径都不可信，
/// 继续按其中任何一份判都是拿错的尺子量。
///
/// 返回 `(最宽的一拍, 允许的上限)`；没超就 `None`。
pub fn over_wide(tracks: &[Track], widths: Widths) -> Option<(u32, u32)> {
    let limit = widths.expand + widths.expand / WIDTH_OVER_DIVISOR;
    let widest = tracks
        .iter()
        .flat_map(|t| t.samples.iter().map(|(_, w)| *w))
        .max()?;
    if widest > limit {
        Some((widest, limit))
    } else {
        None
    }
}

/// 整份采样文件的结论 + 证据行。四段缺一不可：缺的那段判未核实并指名。
///
/// 宽口径取 `# dpi=` 头换算出的 [`Widths`]（见 [`widths_from_header`]）：同一份采样在 96 dpi
/// 那台上就是 128 / 320 px，拿 192 / 480 判会把「产品正常」判成「没展开」。
pub fn timing_verdict(text: &str) -> (Verdict, Vec<String>) {
    timing_verdict_with(text, None)
}

/// 带尺子来路的版本：`dpi` 是命令行给的覆盖值（`check h --dpi`），优先于文件头。
///
/// 覆盖值也过 96–480 的合理性闸 —— 命令行同样是「人给的一个数」，不因为它是命令行给的就更可信。
pub fn timing_verdict_with(text: &str, dpi: Option<u32>) -> (Verdict, Vec<String>) {
    let parsed = match tracks(text) {
        Ok(t) => t,
        Err(e) => {
            return (
                Verdict::unverified(format!("采样文件解不开：{e}")),
                vec![format!("解析失败：{e}")],
            )
        }
    };
    let (widths, ruler) = widths_with_override(text, dpi);
    let mut evidence = vec![ruler];
    let src_note = if dpi.is_some() {
        "命令行给的 dpi"
    } else {
        "这份文件的 dpi 头"
    };
    // 尺子先自校：头是可控的（手改 / 另一台写的），数据不是。数据比尺子宽一成以上，说明
    // 这份采样的 dpi 头与采样本身对不上，四段按哪一份口径判都是错的，直接停在这里。
    if let Some((seen, limit)) = over_wide(&parsed, widths) {
        evidence.push(format!(
            "宽口径对不上：采样里最宽的一拍 {seen} px，超过 {limit} px（展开宽 {} + 一成）",
            widths.expand
        ));
        return (
            Verdict::unverified(format!(
                "采样里最宽的一拍是 {seen} px，但按{src_note}，岛展开只有 {} px（上限 {limit}）\
                 —— 尺子与采样不是同一台：尺子手改过、或采集与合成不在同一台机器上。\
                 先把头改回采集那一台的真实 dpi，再用 drill 重采一遍",
                widths.expand
            )),
            evidence,
        );
    }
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
                // 划过 / 划出两段的判据只在见证之间的那个窗里成立，窗里有几拍直接写明，
                // 否则「窗内 0 拍」与「窗内 8 拍、宽度没变」在报表上长得一样。
                let window_note = match kind {
                    Seg::Sweep => sweep_window(track),
                    Seg::Blip => blip_window(track),
                    _ => None,
                }
                .map(|(a, b)| {
                    format!(
                        "，窗 {a}…{b} ms 内 {} 拍",
                        window_hits(&track.samples, a, b)
                    )
                })
                .unwrap_or_default();
                evidence.push(format!(
                    "{} 段：{} 拍（{span}），{}，见证 [{}]{}",
                    kind.label(),
                    track.samples.len(),
                    cadence_note(cadence_ms(&track.samples)),
                    seen.join(" "),
                    window_note
                ));
                let v = match kind {
                    Seg::Expand => expand_track_verdict(track, widths),
                    Seg::Collapse => collapse_track_verdict(track, widths),
                    Seg::Sweep => sweep_verdict(track, widths),
                    Seg::Blip => blip_verdict(track, widths),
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
        let v = sweep_verdict(&parsed[0], Widths::base());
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
    fn 短暂划出窗里那一拍掉下去判fail() {
        let (expand, collapse, sweep, blip) = golden_segments();
        // 窗是（离开 0 ms，回来 60 ms）。掉下去的那一拍必须落在窗内，否则判红靠的是
        // 「整段取极值」，与这条判据要证的「划出那么一会儿就掉下去了」不是一回事。
        let mut broken = blip.clone();
        let idx = broken
            .iter()
            .position(|(t, _)| *t > 0 && *t < 60)
            .expect("golden 短暂划出段的窗内得有一拍");
        assert_eq!(broken[idx].0, 25, "25 ms 一拍时窗内第一拍是 t=25");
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
        match v {
            Verdict::Fail { ref actual, .. } => {
                assert!(
                    actual.contains("t=25"),
                    "证据要指向窗里那一拍，得到：{actual}"
                );
                assert!(
                    actual.contains("落在窗内"),
                    "窗里那一拍要说明在窗内，得到：{actual}"
                );
            }
            other => panic!("窗里掉下去必须判红，得到 {other:?}"),
        }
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
            Widths::base(),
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
            Widths::base(),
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
            Widths::base(),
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
            Widths::base(),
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
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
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
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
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
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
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
        let v = collapse_track_verdict(
            &Track {
                kind: Some(Seg::Collapse),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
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
        let v = collapse_track_verdict(
            &Track {
                kind: Some(Seg::Collapse),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        assert!(matches!(v, Verdict::Fail { .. }), "{v:?}");
    }

    #[test]
    fn 第一拍就满宽时展开判未核实而不是零毫秒通过() {
        let samples = vec![
            (0, ISLAND_EXPAND_W),
            (25, ISLAND_EXPAND_W),
            (50, ISLAND_EXPAND_W),
        ];
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("起手"), "要点名采样起手晚了：{why}");
                assert!(why.contains("0 ms"), "要写出观测到的时刻：{why}");
            }
            other => panic!("这一段没有过程，不该判 {other:?}"),
        }
    }

    #[test]
    fn 第一拍就静息时收回判未核实() {
        let samples = vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W), (50, ISLAND_REST_W)];
        let v = collapse_track_verdict(
            &Track {
                kind: Some(Seg::Collapse),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("宽 → 窄"), "要点明没有这个过程：{why}");
                assert!(why.contains("离开前起手"), "要给出重采办法：{why}");
            }
            other => panic!("这一段没有过程，不该判 {other:?}"),
        }
    }

    #[test]
    fn 起点窄的那一拍在就照常判过() {
        let samples = vec![(0, ISLAND_REST_W), (25, 300), (50, ISLAND_EXPAND_W)];
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        assert!(v.is_pass(), "{v:?}");
    }

    #[test]
    fn 起点宽的那一拍在就照常判过() {
        let samples = vec![(0, ISLAND_EXPAND_W), (25, 300), (50, ISLAND_REST_W)];
        let v = collapse_track_verdict(
            &Track {
                kind: Some(Seg::Collapse),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        assert!(v.is_pass(), "{v:?}");
    }

    #[test]
    fn 起点缺失时连超预算也不判红() {
        // 900 ms 到宽看着像超预算，可第一拍就已满宽 —— 那个时刻不是量出来的，不能判红。
        let samples = vec![(0, ISLAND_EXPAND_W), (900, ISLAND_EXPAND_W)];
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples,
                seen: Vec::new(),
            },
            Widths::base(),
        );
        assert!(matches!(v, Verdict::Unverified { .. }), "{v:?}");
    }

    #[test]
    fn 空段与单拍满宽都算没有起点() {
        assert!(!expand_start_seen(&[], ISLAND_EXPAND_W));
        assert!(!collapse_start_seen(&[], ISLAND_REST_W));
        assert!(!expand_start_seen(&[(0, ISLAND_EXPAND_W)], ISLAND_EXPAND_W));
        assert!(!collapse_start_seen(&[(0, ISLAND_REST_W)], ISLAND_REST_W));
        assert!(expand_start_seen(
            &[(0, ISLAND_REST_W), (25, ISLAND_EXPAND_W)],
            ISLAND_EXPAND_W
        ));
        assert!(collapse_start_seen(
            &[(0, ISLAND_EXPAND_W), (25, ISLAND_REST_W)],
            ISLAND_REST_W
        ));
    }

    #[test]
    fn 一拍的段判未核实() {
        let v = sweep_verdict(
            &Track {
                kind: Some(Seg::Sweep),
                samples: vec![(0, ISLAND_REST_W)],
                seen: vec![Seen::Enter(0), Seen::Leave(50)],
            },
            Widths::base(),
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
    fn 段内时刻倒退拒收并点名两行() {
        let e = tracks("seg=expand\nt=0\tw=192\nt=50\tw=241\nt=25\tw=300\n").unwrap_err();
        assert!(e.contains("第 4 行拍的时刻 25"), "{e}");
        assert!(e.contains("第 3 行"), "{e}");
        assert!(e.contains("不递减"), "{e}");
        // 倒退的那一拍不许被静默收下：拒收是整份文件不成立，不是「丢掉这一行」。
        assert!(tracks("seg=expand\nt=50\tw=241\nt=25\tw=300\n").is_err());
    }

    #[test]
    fn 见证自己那一路倒退也拒收() {
        // 拍与见证各走各的行序：见证之间倒退同样会让 `sweep_window` 取错那一对。
        let e = tracks("seg=sweep\nt=180\te=leave\nt=120\te=enter\n").unwrap_err();
        assert!(e.contains("第 3 行见证的时刻 120"), "{e}");
        assert!(e.contains("第 2 行"), "{e}");
    }

    #[test]
    fn 见证写在前拍写在后不算倒退() {
        // 手写的采样文件常把见证攒在段首（单测里的 `text_of` 就是这么写），
        // 两类行各自有序就够：判定侧各走各的迭代器，跨类先后不影响结论。
        let t = tracks("seg=sweep\nt=120\te=enter\nt=180\te=leave\nt=0\tw=192\nt=25\tw=241\n")
            .expect("见证成块写在前面本来就合法");
        assert_eq!(t[0].samples, vec![(0, 192), (25, 241)]);
        assert_eq!(t[0].seen, vec![Seen::Enter(120), Seen::Leave(180)]);
    }

    #[test]
    fn 同刻并列与跨段重新计时都合法() {
        // compose 在相同时刻先写见证再写那一拍的宽度。
        let t = tracks("seg=sweep\nt=100\te=enter\nt=100\tw=192\nt=180\te=leave\n").unwrap();
        assert_eq!(t[0].samples, vec![(100, 192)]);
        assert_eq!(t[0].seen, vec![Seen::Enter(100), Seen::Leave(180)]);
        // `seg=` 开新段，段内从 0 重新计时，不算倒退。
        let t = tracks("seg=expand\nt=0\tw=192\nt=300\tw=480\nseg=collapse\nt=0\tw=480\n").unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].samples, vec![(0, 480)]);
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
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples: run.samples.clone(),
                seen: Vec::new(),
            },
            Widths::base(),
        );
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
        let v = expand_track_verdict(
            &Track {
                kind: Some(Seg::Expand),
                samples: run.samples.clone(),
                seen: Vec::new(),
            },
            Widths::base(),
        );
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

    #[test]
    fn 窗里没采到拍划过判未核实() {
        // 停留 150 ms，采样 200 ms 一拍：整段划过可以落在两拍之间，没看见不等于没发生。
        let track = Track {
            kind: Some(Seg::Sweep),
            samples: vec![(0, ISLAND_REST_W), (200, ISLAND_REST_W)],
            seen: vec![Seen::Enter(0), Seen::Leave(150)],
        };
        match sweep_verdict(&track, Widths::base()) {
            Verdict::Unverified { why } => {
                assert!(why.contains("窗里一拍都没采到"), "{why}");
                assert!(why.contains("拍距中位 200 ms"), "{why}");
                assert!(why.contains("--period"), "{why}");
            }
            other => panic!("窗里没拍不许判绿，得到 {other:?}"),
        }
    }

    #[test]
    fn 窗里没采到拍划出判未核实() {
        // 离开 40 ms 就回来，采样 100 ms 一拍。
        let track = Track {
            kind: Some(Seg::Blip),
            samples: vec![(0, ISLAND_EXPAND_W), (100, ISLAND_EXPAND_W)],
            seen: vec![Seen::Leave(0), Seen::Enter(40)],
        };
        assert!(
            matches!(
                blip_verdict(&track, Widths::base()),
                Verdict::Unverified { .. }
            ),
            "窗里没拍不许判绿"
        );
    }

    #[test]
    fn 窗外那一拍已经超宽仍判红() {
        // 窗里 0 拍，但 t=260 那拍已到 300 px：硬证据在，不许因为看不见就改判未核实。
        let track = Track {
            kind: Some(Seg::Sweep),
            samples: vec![(0, ISLAND_REST_W), (260, 300)],
            seen: vec![Seen::Enter(0), Seen::Leave(150)],
        };
        match sweep_verdict(&track, Widths::base()) {
            Verdict::Fail { actual, .. } => assert!(
                actual.contains("落在窗外"),
                "窗外那一拍要说明不在窗内，得到：{actual}"
            ),
            other => panic!("已经证明超宽就得判红，得到 {other:?}"),
        }
    }

    #[test]
    fn 窗外那一拍已经掉下去仍判红() {
        let track = Track {
            kind: Some(Seg::Blip),
            samples: vec![(0, ISLAND_EXPAND_W), (300, 200)],
            seen: vec![Seen::Leave(0), Seen::Enter(40)],
        };
        match blip_verdict(&track, Widths::base()) {
            Verdict::Fail { actual, .. } => assert!(
                actual.contains("落在窗外"),
                "窗外那一拍要说明不在窗内，得到：{actual}"
            ),
            other => panic!("已经证明掉下去就得判红，得到 {other:?}"),
        }
    }

    #[test]
    fn 窗两端那两拍不算窗内() {
        // window_hits 把两端排除在外，证据行也得跟着：t=0 与 t=60 是见证本身的时刻。
        assert!(where_in_window(0, 0, 60).contains("窗外"));
        assert!(where_in_window(60, 0, 60).contains("窗外"));
        assert!(where_in_window(1, 0, 60).contains("窗内"));
        assert!(where_in_window(59, 0, 60).contains("窗内"));
    }

    #[test]
    fn 窗里采到拍就按宽度判过() {
        let track = Track {
            kind: Some(Seg::Sweep),
            samples: vec![
                (0, ISLAND_REST_W),
                (50, ISLAND_REST_W),
                (100, ISLAND_REST_W),
                (200, ISLAND_REST_W),
            ],
            seen: vec![Seen::Enter(0), Seen::Leave(150)],
        };
        assert!(sweep_verdict(&track, Widths::base()).is_pass());
    }

    #[test]
    fn 采样粗到窗里没拍时点名要调多细() {
        let track = Track {
            kind: Some(Seg::Blip),
            samples: vec![(0, ISLAND_EXPAND_W), (120, ISLAND_EXPAND_W)],
            seen: vec![Seen::Leave(0), Seen::Enter(30)],
        };
        match blip_verdict(&track, Widths::base()) {
            Verdict::Unverified { why } => {
                assert!(
                    why.contains("`drill --period 15`"),
                    "要给出比窗细的具体周期：{why}"
                );
                assert!(
                    why.contains("`check` 没有这个开关"),
                    "要点名这条开关在谁那儿：{why}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 窗在第一拍之前点名起手晚而不是调周期() {
        // 采样从 2000 ms 才起手，窗在 0…150：指针进入时这一路还没开始采。
        let samples = vec![(2000, ISLAND_REST_W), (2025, ISLAND_REST_W)];
        assert_eq!(zero_why(&samples, 0, 150), ZeroWhy::BeforeFirst(2000));
        let v = window_guard(&samples, 0, 150, "停留窗").expect("窗里没拍要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("起手比指针进入晚"), "{why}");
                assert!(why.contains("--lead"), "{why}");
                assert!(!why.contains("调到小于"), "起手晚了不该叫人调周期：{why}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 窗在最后一拍之后点名采样时长不够() {
        // 只采到 25 ms，窗在 900…1000：缺的是采样时长，不是周期太粗。
        let samples = vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W)];
        assert_eq!(zero_why(&samples, 900, 1000), ZeroWhy::AfterLast(25));
        match window_guard(&samples, 900, 1000, "离开窗").expect("窗里没拍要拦") {
            Verdict::Unverified { why } => {
                assert!(why.contains("采样时长"), "{why}");
                assert!(why.contains("t=25 ms"), "{why}");
                assert!(!why.contains("调到小于"), "收早了不该叫人调周期：{why}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 窗落在长空档里点名空档两端() {
        // 正常 25 ms 一拍，中间断了 975 ms；窗 400…600 整个落在断口里。
        let samples = vec![
            (0, ISLAND_REST_W),
            (25, ISLAND_REST_W),
            (1000, ISLAND_REST_W),
            (1025, ISLAND_REST_W),
        ];
        assert_eq!(
            zero_why(&samples, 400, 600),
            ZeroWhy::InGap {
                prev: 25,
                next: 1000
            }
        );
        match window_guard(&samples, 400, 600, "停留窗").expect("窗里没拍要拦") {
            Verdict::Unverified { why } => {
                assert!(why.contains("t=25→1000"), "{why}");
                assert!(why.contains("975 ms"), "{why}");
                assert!(why.contains("同形"), "断流与丢拍要说明分不开：{why}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 空档不比拍距粗就仍按周期太粗说() {
        // 两拍 200 ms 一条间隔，窗 150 ms：这就是「周期比窗粗」，不是断流。
        let samples = vec![(0, ISLAND_REST_W), (200, ISLAND_REST_W)];
        assert_eq!(zero_why(&samples, 0, 150), ZeroWhy::Coarse);
    }

    #[test]
    fn 空段与单拍各有各的话() {
        assert_eq!(zero_why(&[], 0, 150), ZeroWhy::Empty);
        assert!(zero_note(&ZeroWhy::Empty, 0, 150, None).contains("一行采样都没有"));
        assert_eq!(zero_why(&[(700, 192)], 0, 150), ZeroWhy::Single(700));
        assert!(zero_note(&ZeroWhy::Single(700), 0, 150, None).contains("只采到一拍"));
    }

    #[test]
    fn 窗两端同一时刻时不叫人调周期() {
        let samples = vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W)];
        match window_guard(&samples, 10, 10, "停留窗").expect("窗里没拍要拦") {
            Verdict::Unverified { why } => {
                assert!(why.contains("同一时刻"), "{why}");
                assert!(!why.contains("调到小于"), "见证同点不该叫人调周期：{why}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 窗比最小周期还细时不叫人调周期() {
        // 窗 10…13 只有 3 ms，比最小周期 5 ms 还窄：调到最细也未必有一拍落进来。
        let samples = vec![(0, ISLAND_REST_W), (25, ISLAND_REST_W)];
        assert_eq!(zero_why(&samples, 10, 13), ZeroWhy::Coarse);
        match window_guard(&samples, 10, 13, "停留窗").expect("窗里没拍要拦") {
            Verdict::Unverified { why } => {
                assert!(why.contains("最小采样周期 5 ms"), "{why}");
                assert!(why.contains("先核见证本身"), "{why}");
                assert!(
                    !why.contains("drill"),
                    "周期已经到底，再叫人重采是白跑一趟：{why}"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn 叫人重采时点名开关在哪条命令上() {
        let src = include_str!("timing.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        let mut offenders = Vec::new();
        for (i, line) in prod.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            let names_flag = line.contains("--period") || line.contains("--lead");
            let prescribes = line.contains("重采") || line.contains("再采");
            if names_flag && prescribes && !line.contains("drill") && !line.contains("redo_hint") {
                offenders.push(format!("{}: {t}", i + 1));
            }
        }
        assert!(
            offenders.is_empty(),
            "这些行叫人重采，却没说清开关在哪条命令上：\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn 重采提示点名drill命令() {
        let hint = redo_hint("--lead 给够");
        assert!(hint.contains("`drill --lead 给够`"), "{hint}");
        assert!(hint.contains("`check` 没有这个开关"), "{hint}");
    }

    #[test]
    fn 四种没采到的话互不相同() {
        let cadence = Some(25u32);
        let notes = [
            zero_note(&ZeroWhy::Empty, 0, 150, None),
            zero_note(&ZeroWhy::Single(700), 0, 150, None),
            zero_note(&ZeroWhy::BeforeFirst(2000), 0, 150, cadence),
            zero_note(&ZeroWhy::AfterLast(25), 0, 150, cadence),
            zero_note(
                &ZeroWhy::InGap {
                    prev: 25,
                    next: 1000,
                },
                400,
                600,
                cadence,
            ),
            zero_note(&ZeroWhy::Coarse, 0, 150, cadence),
        ];
        for i in 0..notes.len() {
            for j in (i + 1)..notes.len() {
                assert_ne!(notes[i], notes[j], "第 {i} 句与第 {j} 句同形：{}", notes[i]);
            }
        }
    }

    #[test]
    fn 证据行写出窗内几拍() {
        let (v, ev) = timing_verdict(&golden_text());
        assert!(v.is_pass(), "{v:?}");
        assert!(
            ev.iter().any(|l| l.contains("窗 0…80 ms 内 3 拍")),
            "{ev:?}"
        );
    }

    #[test]
    fn 宽口径基准那一档逐值等于两个常数() {
        assert_eq!(
            island_widths(WIDTH_BASE_DPI),
            (ISLAND_REST_W, ISLAND_EXPAND_W),
            "基准档必须与 {ISLAND_REST_W} / {ISLAND_EXPAND_W} 逐值相等，否则闸自己就先错了"
        );
    }

    #[test]
    fn 四档_dpi_的岛宽() {
        // 产品自己那套换算：128/320 DIP × dpi/96。
        assert_eq!(island_widths(96), (128, 320));
        assert_eq!(island_widths(120), (160, 400));
        assert_eq!(island_widths(144), (192, 480));
        assert_eq!(island_widths(192), (256, 640));
        // 非整档：110 dpi 下 128×110/96 = 146.67 → 147。
        assert_eq!(island_widths(110), (147, 367));
    }

    #[test]
    fn 岛宽与产品那一份逐档相等() {
        // 尺子不能自己有一套：直接对产品 `Metrics::for_dpi` 的胶囊宽 / 展开宽校。
        for dpi in [96u32, 120, 144, 168, 192] {
            let m = isle_core::island::Metrics::for_dpi(dpi);
            assert_eq!(
                island_widths(dpi),
                (m.w_capsule as u32, m.w_expanded as u32),
                "dpi={dpi} 与产品算出来的宽不一致"
            );
        }
    }

    #[test]
    fn 基准_dpi_不拦() {
        assert!(dpi_guard(Some(WIDTH_BASE_DPI)).is_none());
    }

    #[test]
    fn 别的_dpi_拦下来并给出应然宽() {
        let v = dpi_guard(Some(96)).expect("96 dpi 必须拦");
        assert!(!v.is_pass(), "尺子不对不许判绿");
        let why = v.why();
        assert!(why.contains("96"), "{why}");
        assert!(why.contains("128 / 320"), "{why}");
        assert!(!why.contains("岛没展开"), "别把尺子问题说成产品问题：{why}");
    }

    #[test]
    fn 读不到_dpi_也拦() {
        let v = dpi_guard(None).expect("读不到也要拦");
        assert!(!v.is_pass());
        assert!(v.why().contains("读不到系统 dpi"), "{v:?}");
    }

    // ---------------- 宽口径跟着采样那一台走（第一百五十四批） ----------------

    #[test]
    fn 宽口径按_dpi_换算_144_就是基准档() {
        let w = Widths::for_dpi(WIDTH_BASE_DPI);
        assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
    }

    #[test]
    fn 宽口径_96_dpi_是_128_与_320() {
        let w = Widths::for_dpi(96);
        assert_eq!(
            (w.rest, w.expand),
            (128, 320),
            "96 dpi 上岛按 DIP 走，不是 192 / 480"
        );
    }

    #[test]
    fn 没读到_dpi_退回基准档() {
        let w = Widths::of(None);
        assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
    }

    #[test]
    fn dpi_head_是判定侧认的那一行() {
        assert_eq!(dpi_head(96), "# dpi=96\n");
        let (w, note) = widths_from_header(&dpi_head(96));
        assert_eq!((w.rest, w.expand), (128, 320));
        assert!(note.contains("dpi=96"), "{note}");
    }

    #[test]
    fn 没写_dpi_头按基准判并说明() {
        let (w, note) =
            widths_from_header("# 由 verify-rig compose 合成\nseg=expand\nt=0\tw=192\n");
        assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
        assert!(note.contains("没写 dpi"), "{note}");
    }

    #[test]
    fn dpi_头读不懂不许静默按基准判() {
        for bad in ["# dpi=abc", "# dpi=0", "# dpi="] {
            let (w, note) = widths_from_header(bad);
            assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
            assert!(note.contains("读不懂"), "{bad} → {note}");
        }
    }

    #[test]
    fn dpi_头写着_7_不许冒充_7_dpi_的宽() {
        // 以前这条会打印「声明 dpi=7 → 静息 128 / 展开 320 px」：128 / 320 其实是 96 dpi 的数
        // （dip_to_px 把 dpi 抬到 96 下限），报表却让人以为是 7 dpi 换出来的。
        let (w, note) = widths_from_header(&dpi_head(7));
        assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
        assert!(note.contains("7"), "{note}");
        assert!(note.contains("96–480"), "要说清合理区间：{note}");
        assert!(note.contains("不当尺子"), "要说清这个数没用上：{note}");
        assert!(
            !note.contains("→ 静息"),
            "不许再说这两个数是它换出来的：{note}"
        );
    }

    #[test]
    fn dpi_头大得离谱也不当尺子() {
        // 以前 dpi=100000 会算出 133333 / 333333 px 的尺子，随后判「窗口没展开」——把尺子的问题
        // 说成产品的问题。
        let (w, note) = widths_from_header(&dpi_head(100_000));
        assert_eq!((w.rest, w.expand), (ISLAND_REST_W, ISLAND_EXPAND_W));
        assert!(note.contains("100000"), "{note}");
        assert!(note.contains("不当尺子"), "{note}");
    }

    #[test]
    fn dpi_合理区间两端都受理() {
        for dpi in [DPI_PLAUSIBLE_MIN, DPI_PLAUSIBLE_MAX] {
            assert!(header_dpi_plausible(dpi), "{dpi} 该受理");
            let (w, note) = widths_from_header(&dpi_head(dpi));
            let want = Widths::for_dpi(dpi);
            assert_eq!((w.rest, w.expand), (want.rest, want.expand), "{dpi}");
            assert!(note.contains("声明"), "{note}");
        }
        for dpi in [DPI_PLAUSIBLE_MIN - 1, DPI_PLAUSIBLE_MAX + 1] {
            assert!(!header_dpi_plausible(dpi), "{dpi} 不该受理");
        }
    }

    #[test]
    fn 命令行的_dpi_压过文件头() {
        let text = format!("{}seg=expand\nt=0\tw=128\n", dpi_head(144));
        let (w, note) = widths_with_override(&text, Some(96));
        assert_eq!(
            (w.rest, w.expand),
            (128, 320),
            "命令行给 96 就该按 128 / 320 判"
        );
        assert!(note.contains("--dpi=96"), "{note}");
        assert!(
            note.contains("文件头写的是 144"),
            "两份尺子不一样，要说清是哪一份用上了：{note}"
        );
    }

    #[test]
    fn 命令行与头写的一样就不提头() {
        let (w, note) = widths_with_override(&dpi_head(96), Some(96));
        assert_eq!((w.rest, w.expand), (128, 320));
        assert!(!note.contains("文件头写的是"), "{note}");
    }

    #[test]
    fn 命令行给的_dpi_不像真机也不当尺子() {
        for dpi in [0u32, 7, 100_000] {
            let (w, note) = widths_with_override(&dpi_head(144), Some(dpi));
            assert_eq!(
                (w.rest, w.expand),
                (ISLAND_REST_W, ISLAND_EXPAND_W),
                "{dpi}"
            );
            assert!(
                note.contains(&format!("命令行给的 dpi={dpi}")),
                "{dpi} → {note}"
            );
            assert!(note.contains("不当尺子"), "{dpi} → {note}");
            assert!(note.contains("96–480"), "{dpi} → {note}");
        }
    }

    #[test]
    fn 没给覆盖值时尺子照旧读头() {
        let (w, note) = widths_with_override(&dpi_head(96), None);
        let (w2, note2) = widths_from_header(&dpi_head(96));
        assert_eq!((w.rest, w.expand), (w2.rest, w2.expand));
        assert_eq!(note, note2);
    }

    #[test]
    fn 覆盖值让没写头的_96_dpi_采样不再按_480_判() {
        // 这份采样是 96 dpi 那台采的（岛展开到 320），但文件没写头 —— `compose` 在非 Windows
        // 上 `probe_dpi()` 恒 `None`，写不出头。默认按 144 基准会把「正常展开」判成「没展开」，
        // 命令行给 96 才是这一台的尺子。
        let text = "seg=expand\nt=0\tw=128\nt=25\tw=200\nt=50\tw=320\nt=75\tw=320\n";
        let (plain, ev) = timing_verdict(text);
        assert!(!plain.is_pass(), "按 144 基准判这份采样不该过：{ev:?}");
        assert!(
            ev.iter().any(|l| l.contains("没写 dpi 头")),
            "要说清尺子是哪来的：{ev:?}"
        );
        let (_, ev2) = timing_verdict_with(text, Some(96));
        assert!(
            ev2.iter().any(|l| l.contains("命令行 --dpi=96")),
            "证据里要写明尺子来自命令行：{ev2:?}"
        );
        // 四段里只给了 expand，其余三段仍判未核实 —— 所以整份不是 Pass，但展开那一段必须过。
        assert!(
            ev2.iter().any(|l| l.starts_with("展开：PASS")),
            "展开段该按 320 判过：{ev2:?}"
        );
    }

    #[test]
    fn 同一串采样_96_dpi_下按_320_判就是展开到位() {
        // 96 dpi 那台上岛从 128 走到 320，一拍不多不少；拿 480 去判会判成「没展开」。
        let samples = vec![(0, 128), (25, 200), (50, 320), (75, 320)];
        let track = Track {
            kind: Some(Seg::Expand),
            samples,
            seen: Vec::new(),
        };
        assert!(expand_track_verdict(&track, Widths::for_dpi(96)).is_pass());
        match expand_track_verdict(&track, Widths::base()) {
            Verdict::Unverified { why } => assert!(why.contains("480"), "{why}"),
            other => panic!("拿 192/480 判 96 dpi 的采样不该有别的结论：{other:?}"),
        }
    }

    #[test]
    fn 划过的容差也跟着_dpi_走() {
        // 96 dpi 行程 192 px，容差 192/20 = 9 px；拿 288/20 = 14 px 去判会把「已经动了 12 px」放过。
        let w96 = Widths::for_dpi(96);
        assert_eq!(drift_px(w96.rest, w96.expand), 9);
        assert_eq!(drift_px(ISLAND_REST_W, ISLAND_EXPAND_W), 14);
    }

    /// 一段「展开到 `w`」的采样，够 `timing_verdict` 走完四段的形状。
    fn 一份采样(dpi: Option<u32>, rest: u32, w: u32) -> String {
        let mut s = String::new();
        if let Some(d) = dpi {
            s.push_str(&crate::timing::dpi_head(d));
        }
        s.push_str("seg=expand\n");
        for (i, t) in [0u32, 25, 50, 75].iter().enumerate() {
            let v = rest + (w - rest) * i as u32 / 3;
            s.push_str(&format!("t={t}\tw={v}\n"));
        }
        s.push_str("seg=collapse\n");
        for (i, t) in [0u32, 25, 50, 75].iter().enumerate() {
            let v = w - (w - rest) * i as u32 / 3;
            s.push_str(&format!("t={t}\tw={v}\n"));
        }
        s
    }

    #[test]
    fn 头写着_96_采样却有_480_宽_说明头和数据不是同一台() {
        // 手改头是唯一能造出这种组合的来路：96 dpi 的岛上岛展开只有 320 px。
        let text = 一份采样(Some(96), 128, 480);
        let (v, ev) = timing_verdict(&text);
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("480"), "{why}");
                assert!(why.contains("320"), "{why}");
                assert!(why.contains("不是同一台"), "{why}");
            }
            other => panic!("头与数据对不上还判了别的：{other:?}"),
        }
        assert!(ev.iter().any(|l| l.contains("宽口径对不上")), "{ev:?}");
    }

    #[test]
    fn 头和数据一致时不误报宽口径() {
        for (dpi, rest, w) in [(96u32, 128u32, 320u32), (144, 192, 480)] {
            let (v, ev) = timing_verdict(&一份采样(Some(dpi), rest, w));
            assert!(
                !ev.iter().any(|l| l.contains("宽口径对不上")),
                "dpi={dpi} 不该报宽口径对不上：{ev:?}"
            );
            // 展开/收回两段本身是好的，只可能因为缺划过/划出两段而未核实。
            assert!(
                ev.iter().any(|l| l.contains("展开：PASS")),
                "dpi={dpi} {ev:?}"
            );
            assert_ne!(v.label(), "PASS", "dpi={dpi} 缺两段不该判绿：{ev:?}");
        }
    }

    #[test]
    fn 超过展开宽一成才算对不上_正好一成不报() {
        let w = Widths::for_dpi(96); // expand 320，一成 = 32，上限 352
        let track = |px: u32| Track {
            kind: Some(Seg::Expand),
            samples: vec![(0, 128), (25, px)],
            seen: Vec::new(),
        };
        assert!(over_wide(&[track(352)], w).is_none(), "正好到上限不算超");
        assert_eq!(over_wide(&[track(353)], w), Some((353, 352)));
    }
}
