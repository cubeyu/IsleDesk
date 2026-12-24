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
//! 4. **脚本不必手写**（[`resolve`]）。没给 `--script` 就按岛矩形与段名现场生成一份，
//!    坐标与 `base=` 全由算术推出来；生成的那份正文随演练一起留下，真机出了问题能拿回来对。
//! 5. **分段对账**（[`reconcile`]）。`check h` 只回答「这一趟过不过」，回答不了「差在哪一段」：
//!    四段里有一段没对上，判据给的是同一个「未核实」。这里把每段的几何往来与落在这一段窗口里
//!    的见证配起来，差的那一段当场点名，精确到哪个 `enter@` / `leave@` 缺了。
//! 6. **证据目录**（[`write_evidence`]）。一趟演练四五个产物，各写一个路径，真机跑完拷回来就得
//!    靠人记哪份是哪份；少一份也看不出来。给一个目录就按固定名字全部摆好，另加一份清单点名缺件。
//!
//! 本模块同样不碰 Win32：桌面只经 [`Probe`] 的四个动词进来，所以整条链在 Linux 上就能真跑
//! （假探针）。真机那一手（`SetCursorPos`）仍只在 Windows 上，文档里一律写「待验」。

use crate::collect::{self, Plan, Probe, Summary};
use crate::compose::{self, Window};
use crate::cursor::{self, Path, Rect};
use crate::script;
use crate::timing;
use isle_core::hover_log;

/// 重定基线留的提前量：编表、起探针、等窗口都要时间，太短会一开跑就迟到。
pub const DEFAULT_LEAD_MS: u64 = 1_500;

/// `--lead` 的下界里的固定余量：驱动摆光标、库里排第一拍，除了一个采样周期之外还得有这点空。
pub const MIN_LEAD_MS: u64 = 100;

/// `--lead` 的上界。提前量只管「开跑前还要等多一会儿」；真要卡某个时刻再跑是另一件事，
/// 塞进提前量只会把整条时间线推到真钟远处（`GetTickCount64` 上几万天），采不到又看不出是参数错。
pub const MAX_LEAD_MS: u64 = 60_000;

/// `--lead` 的下界随采样周期走：比一个周期还短，第一拍在驱动摆好光标之前就到期了。
pub fn min_lead_ms(period_ms: u32) -> u64 {
    u64::from(period_ms) + MIN_LEAD_MS
}

/// `--lead` 落在允许区间里（含两端）。
pub fn lead_in_range(lead_ms: u64, period_ms: u32) -> bool {
    (min_lead_ms(period_ms)..=MAX_LEAD_MS).contains(&lead_ms)
}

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
    /// 分段对账：差在哪一段。采集与回读都过了才有行。
    pub recon: Recon,
    /// 坐标框架这一趟是怎么定的：现场生成给没给屏幕、停车点校验到哪一步。人手写脚本时也有
    /// 一行（「视作自带坐标」），否则报表里看不出「这条结论是在哪个坐标框架下得出的」。
    pub frame: Option<String>,
    /// 采集这一台的系统 dpi。`None` = 没读到（非 Windows，或读数失败）；报表与采样文件头都
    /// 按它走，读不到就明说「按 144 基准」。
    pub dpi: Option<u32>,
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

    /// 整段报表：每阶段一行，再一张分段对账表，末尾一句点明卡在哪、下一步看什么。
    pub fn report(&self) -> String {
        let mut text = String::new();
        for note in &self.log {
            text.push_str(&note.render());
            text.push('\n');
        }
        if let Some(frame) = &self.frame {
            text.push_str(&format!("坐标框架：{frame}\n"));
        }
        text.push_str(&format!("宽口径：{}\n", width_line(self.dpi)));
        text.push_str(&self.recon.report());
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

/// 报表里「宽口径」那一句怎么写：读到了 dpi 就按它换算，读不到就明说按基准档判。
///
/// 这一行不是装饰：岛宽按 DIP 走（`Metrics::for_dpi`），96 dpi 机器上展开宽只有 320 px，
/// 拿 480 去判会把「正常」判成「没展开」。报表与采样文件头因此都写同一档尺子。
pub fn width_line(dpi: Option<u32>) -> String {
    let w = timing::Widths::of(dpi);
    match dpi {
        Some(dpi) => format!(
            "系统 dpi={dpi} → 静息 {} / 展开 {} px（采样文件头写 `# dpi={dpi}`，`check h` 按它判）",
            w.rest, w.expand
        ),
        None => format!(
            "没读到系统 dpi → 按 {} dpi 基准档判：静息 {} / 展开 {} px（这一台若不是 144 dpi，宽口径就是错的）",
            timing::WIDTH_BASE_DPI, w.rest, w.expand
        ),
    }
}

/// 报表里那句「坐标框架」怎么写 —— 这一趟的坐标校验到了哪一步。
///
/// 四种情况必须分得开，因为「这条结论是在什么前提下得出的」只由这一行交代：人手写的坐标没人
/// 校验过；显式给了屏的是人自己担的责任；自动取到屏的是「缺省也校验了」，但得说清按哪个矩形；
/// 自动也取不到的，就是**没有**这道校验 —— 不能与「校验过且通过」共用一个说法。
pub enum FrameSrc<'a> {
    /// 人手写的脚本（`--script`）：坐标是人给的，不校验。
    Handwritten,
    /// 现场生成，命令行显式给了 `--screen`。
    Given { screen: Rect },
    /// 现场生成，没给 `--screen`，自动取到了屏；`source` 写清按哪个矩形。
    Auto { screen: Rect, source: &'a str },
    /// 现场生成，没给 `--screen`，自动也取不到；`why` 写清为什么。
    Missing { why: &'a str },
}

/// 把 [`FrameSrc`] 写成报表里那一行（不含「坐标框架：」前缀）。
pub fn frame_line(src: FrameSrc<'_>) -> String {
    match src {
        FrameSrc::Handwritten => "人手写脚本：视作自带坐标，未做屏内校验".to_string(),
        FrameSrc::Given { screen } => format!(
            "现场生成，已给屏幕 {},{},{},{}：停车点按屏校验过（在屏外就报错，不夹取坐标）",
            screen.x, screen.y, screen.w, screen.h
        ),
        FrameSrc::Auto { screen, source } => format!(
            "现场生成，没给 `--screen`，自动取屏 {},{},{},{}（{}）：停车点按屏校验过\
             （在屏外就报错，不夹取坐标）",
            screen.x, screen.y, screen.w, screen.h, source
        ),
        FrameSrc::Missing { why } => format!(
            "现场生成，没给 `--screen`，自动取屏也取不到（{why}）：停车点只按非负校验\
             （贴屏右缘的岛，右停车点可能整块出屏，那时「划出去」在真机上不会发生；\
             给 `--screen` 才能拦住）"
        ),
    }
}

/// 演练要的脚本从哪来。
///
/// 两条路只许走一条：要么给一份人手写的脚本，要么给岛矩形与段名现场生成。都给了就说不清
/// 「真跑的是哪一份」，静默挑一方会把证据记到另一份脚本上；所以在 [`resolve`] 里当场拒。
pub enum Origin<'a> {
    /// 人手写的脚本正文（`--script`）。
    Text(&'a str),
    /// 岛矩形 + 段名，现场生成（`--rect` + `--segs` + 可选 `--screen`）。
    Rect {
        rect: Rect,
        base_ms: u64,
        segs: &'a [timing::Seg],
        park: Option<script::Park>,
        /// 屏幕矩形。给了才校验停车点落在屏内；`None` 时只按非负校验，贴屏右缘的岛右停车点
        /// 可能整块出屏 —— 那时 Windows 把光标夹回最后一列、而那一列还压在岛上，「划出去」
        /// 在真机上根本没发生。
        screen: Option<Rect>,
    },
}

/// 解出来的脚本：路径表，外加「若是现场生成的那份正文」。
///
/// 正文要留着进证据：真机上出了问题，人得能拿回当初跑的那份脚本，而不是凭命令行长什么样
/// 反推坐标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub paths: Vec<Path>,
    pub generated: Option<script::Script>,
}

/// 按 [`Origin`] 拿到路径表。
///
/// 现场生成那一路不做任何补写：`script::generate` 自己会验 `base≠0`、验段不空、拿
/// `parse_paths` + `plan` 自检，错就原样退回错误 —— 演练这一步只负责别把两种来源混在一起。
pub fn resolve(origin: Origin<'_>) -> Result<Resolved, String> {
    match origin {
        Origin::Text(text) => Ok(Resolved {
            paths: cursor::parse_paths(text).map_err(|e| format!("路径文件有问题：{e}"))?,
            generated: None,
        }),
        Origin::Rect {
            rect,
            base_ms,
            segs,
            park,
            screen,
        } => {
            let generated = script::generate_within(rect, base_ms, segs, park, screen)
                .map_err(|e| format!("现场生成脚本失败：{e}"))?;
            Ok(Resolved {
                paths: generated.paths.clone(),
                generated: Some(generated),
            })
        }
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
    /// 上面那批行是怎么读出来的。`witness` 空着时，报表靠它分清「文件读不了」与「读到了一份
    /// 空文件」—— 只说「0 行」就等于把前者说成后者。
    pub witness_src: WitnessSrc,
    /// 重定基线留的提前量。
    pub lead_ms: u64,
    /// 分段对账的容差（毫秒）。默认 [`RECON_TOL_MS`]；`--tol` 能改，因为默认值只有 Linux
    /// 假探针的数据撑着，真机上该多宽没人知道。
    pub tol_ms: u64,
    /// 坐标框架这一句（写进报表）。现场生成时由 CLI 按「给没给屏幕」造，人手写脚本时是
    /// 「视作自带坐标」—— 报表因此永远能回答「这套坐标校验到什么程度」。
    pub frame: Option<&'a str>,
    /// 采集这一台的系统 dpi（Windows 上在 `dpi_aware()` 之后读）。非 Windows 恒 `None`：
    /// 那时报表与采样文件头都按 144 基准档写，并明说这一档可能不对。
    pub dpi: Option<u32>,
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
    let target = at_ms.checked_add(lead_ms).ok_or_else(|| {
        format!("重定基线时 `--lead {lead_ms}` 加在当前刻度 {at_ms} 上溢出了 64 位：这个提前量排不进真钟")
    })?;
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
        // `i128 as u64` 越界是静默截断：平移后的绝对时刻装不下就必须报，不许绕回一个看着
        // 像模像样的刻度（`--lead` 顶到 64 位上沿时正是从这里漏过去的）。
        let base_ms = u64::try_from(shifted).map_err(|_| {
            format!(
                "段 `{}` 重定后基线超出 64 位刻度：提前量太大，时间线装不下",
                path.seg.name()
            )
        })?;
        out.push(Path {
            seg: path.seg,
            base_ms,
            points: path.points.clone(),
        });
    }
    Ok(out)
}

/// 分段对账的容差：与 `cursor --product-hover` 同一个默认值（两拍 50 ms）。
///
/// 只影响配对，不改任何一行的时刻。真机上产品那一侧的写入由消息驱动，比采样网格晚半拍到
/// 一拍是常态；容差给小了，表上天天「差」，人就不看了。
pub const RECON_TOL_MS: u64 = cursor::DEFAULT_SKEW_MS;

/// `--tol` 的下界。0 等于「要求两拍落在同一毫秒上」，真机上不可能，给了只会让整张表天天全差。
pub const RECON_TOL_MIN_MS: u64 = 1;
/// `--tol` 的上界。容差一路放大到段间沉降（1500 ms）那个量级，配出来的「对齐」就不再说明什么了。
pub const RECON_TOL_MAX_MS: u64 = 1_000;

/// `--tol` 落在允许区间里（含两端）。
pub fn tol_in_range(tol: u64) -> bool {
    (RECON_TOL_MIN_MS..=RECON_TOL_MAX_MS).contains(&tol)
}

/// 见证文件这一侧的读取结果。
///
/// 「窗口里 0 行见证」有两条来路：文件读到了、产品这一趟真没写；文件压根没读到（路径写错、
/// 没权限、不是文本）。报表都写成「全文件 0 行」的话，后者会被读成前者 —— 又是「拿不到证据
/// 被说成没做」。所以这一侧的结果必须跟着 [`Inputs`] 一起进来，由 [`WitnessSrc::zero_line`]
/// 与 [`WitnessSrc::recon_note`] 分开说。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WitnessSrc {
    /// 读到了：文件里一共 N 行（可以是 0 行 —— 读到一份空文件与读不到不是一件事）。
    Read(usize),
    /// 读不了。存一句能照着查的话（`report::read_note` 的原话，已经点了名、带了原因）。
    Unreadable(String),
}

impl WitnessSrc {
    /// 文件里一共几行。读不了时是 `None`。
    pub fn total(&self) -> Option<usize> {
        match self {
            WitnessSrc::Read(n) => Some(*n),
            WitnessSrc::Unreadable(_) => None,
        }
    }

    /// 窗口里一行见证都没有时怎么说。三种「一行都没有」各说各的：
    /// 读不了 / 文件本身 0 行 / 文件有行但一行都不在这个窗口里。
    pub fn zero_line(&self, from_ms: u64, to_ms: u64) -> (State, String) {
        match self {
            WitnessSrc::Unreadable(why) => (
                State::Skip,
                format!("{why}：当作没有见证往下走，判定会判未核实"),
            ),
            WitnessSrc::Read(0) => (
                State::Skip,
                format!(
                    "{from_ms}…{to_ms} 窗口里一行见证都没有（全文件 0 行，文件读到了但是空的）：\
                     判官会判未核实"
                ),
            ),
            WitnessSrc::Read(n) => (
                State::Skip,
                format!(
                    "{from_ms}…{to_ms} 窗口里一行见证都没有（全文件 {n} 行，一行都不在这个窗口里）：\
                     判官会判未核实"
                ),
            ),
        }
    }

    /// 对账表头那句附注：见证这一侧拿不到东西时，四段全「差」是这个原因，不是产品没动。
    ///
    /// 窗口里真有见证时返回 `None` —— 那时「差」就是真差，不该附一句免责。
    pub fn recon_note(&self, in_window: usize) -> Option<String> {
        if in_window > 0 {
            return None;
        }
        let tail = "下面各段的「差」都出自见证这一侧，不是产品没动";
        match self {
            WitnessSrc::Unreadable(why) => Some(format!("{why}：{tail}")),
            WitnessSrc::Read(0) => Some(format!("见证文件读到了但一行都没有：{tail}")),
            WitnessSrc::Read(n) => Some(format!("见证文件 {n} 行、落在窗口里的 0 行：{tail}")),
        }
    }
}

/// 一段的对账：几何该看见什么、见证在这一段窗口里看见什么、差在哪。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegRecon {
    pub seg: timing::Seg,
    /// 段窗口（绝对毫秒，右开：`to_ms` 那一行算下一段）。
    pub from_ms: u64,
    pub to_ms: u64,
    /// 几何按段序推出来的进出（绝对毫秒）。
    pub expected: Vec<hover_log::Line>,
    /// 见证里落在这一段窗口的行（绝对毫秒）。
    pub seen: Vec<hover_log::Line>,
    /// 两边配对的结果。
    pub check: cursor::CrossCheck,
}

impl SegRecon {
    /// 这一段对上了（配齐、也没有多出来的行）。
    pub fn aligned(&self) -> bool {
        self.check.clean()
    }

    /// 一段一行：对齐的报对数与最大偏差，没对上的照 `CrossCheck` 的原话点名缺哪一条。
    pub fn render(&self) -> String {
        if self.aligned() {
            format!(
                "对齐 {}（{}…{}）：{} 条全对上，最大偏差 {} ms",
                self.seg.name(),
                self.from_ms,
                self.to_ms,
                self.check.agreed,
                self.check.max_skew_ms
            )
        } else {
            format!(
                "差   {}（{}…{}）：几何 {} 条 [{}]、见证 {} 条 [{}]；{}",
                self.seg.name(),
                self.from_ms,
                self.to_ms,
                self.expected.len(),
                words(&self.expected),
                self.seen.len(),
                words(&self.seen),
                self.check.summary()
            )
        }
    }
}

fn words(lines: &[hover_log::Line]) -> String {
    if lines.is_empty() {
        return "无".to_string();
    }
    lines
        .iter()
        .map(|l| format!("{}@{}", l.what.word(), l.at_ms))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 分段对账的产物：要么一段一行，要么一句为什么没有表。
///
/// 「没有表」也要有个说法：`--script` 那一路不给 `--rect` 时几何推不出进出，静默留空会让人
/// 以为四段都对上了。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recon {
    pub rows: Vec<SegRecon>,
    pub skipped: Option<String>,
    /// 这一趟配对用的容差（毫秒）。表头把它写出来：同一份见证换个容差能换出一张不同的表，
    /// 不写下来就没人知道这张表是按哪把尺量的。
    pub tol_ms: u64,
    /// 见证这一侧的附注：四段全「差」时先看这一句，分清是产品没动还是见证没读到。
    /// 窗口里真有见证时是 `None`（那时「差」就是真差）。
    pub note: Option<String>,
}

impl Default for Recon {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            skipped: None,
            tol_ms: RECON_TOL_MS,
            note: None,
        }
    }
}

impl Recon {
    /// 对齐了几段。
    pub fn aligned(&self) -> usize {
        self.rows.iter().filter(|r| r.aligned()).count()
    }

    /// 差了几段。
    pub fn differs(&self) -> usize {
        self.rows.len() - self.aligned()
    }

    /// 对齐的那几段里最大的偏差（毫秒）。一段都没对上时是 `None`。
    ///
    /// 这是「容差该定多少」手上唯一能拿到的实测值。容差只管配对、不改任何时刻，所以真机上
    /// 把它跟 [`RECON_TOL_MS`] 摆一起看一眼，就知道默认值给小了还是够用。
    pub fn widest(&self) -> Option<u64> {
        self.rows
            .iter()
            .filter(|r| r.aligned())
            .map(|r| r.check.max_skew_ms)
            .max()
    }

    /// 整张表（含表头那句口径）。没有行、也没有跳过理由时返回空串。
    pub fn report(&self) -> String {
        if self.rows.is_empty() {
            return match &self.skipped {
                Some(why) => format!("分段对账：跳过（{why}）\n"),
                None => String::new(),
            };
        }
        let mut text = format!(
            "分段对账（几何按段序推、段间指针状态带过去；第一段按「开跑前指针不在岛上」起算；\
             容差 {} ms）：\n",
            self.tol_ms
        );
        // 附注紧跟在表头后面：四段全「差」时先看这一句，别把「见证没读到」读成「产品没动」。
        if let Some(note) = &self.note {
            text.push_str(&format!("  附注：{note}\n"));
        }
        for row in &self.rows {
            text.push_str("  ");
            text.push_str(&row.render());
            text.push('\n');
        }
        text.push_str(&format!(
            "  {} 段里 {} 对齐 / {} 差（容差 {} ms 只影响配对、不改时刻；判据仍以 `check h` 为准，\
             这张表只回答差在哪一段）\n",
            self.rows.len(),
            self.aligned(),
            self.differs(),
            self.tol_ms
        ));
        if let Some(widest) = self.widest() {
            text.push_str(&format!(
                "  本趟见证最大偏差 {widest} ms：真机上拿它跟容差摆一起，就知道 `--tol` 该不该动\n"
            ));
        }
        text
    }
}

/// 按段序把几何与见证配起来。
///
/// 段与段之间**带着指针状态**（[`cursor::end_inside`] → [`cursor::crossings_from`]）：上一段
/// 把指针留在岛心时，这一段的段首不该凭空多出一条 `enter`。第一段的状态无从得知，按「开跑前
/// 指针不在岛上」起算，表头把这条假设写出来 —— 猜错的表现是第一段多出一条「几何该看见、
/// 产品没写」，而后面几段照常，人一眼能认出来。
///
/// 见证按 [`Window`] 右开切（与 `compose` 同一套边界），所以同一行不会被两段各算一次。
///
/// `tol_ms` 只交给 [`cursor::cross_check`] 定配对，几何与见证两边的时刻一个都不动。
pub fn reconcile(
    plan: &Plan,
    paths: &[Path],
    rect: Rect,
    witness: &[hover_log::Line],
    tol_ms: u64,
) -> Recon {
    if paths.len() != plan.windows.len() {
        return Recon {
            rows: Vec::new(),
            skipped: Some(format!(
                "段数 {} 与时间表的窗口数 {} 对不上，配不出表",
                paths.len(),
                plan.windows.len()
            )),
            tol_ms,
            note: None,
        };
    }
    let mut inside = false;
    let mut rows = Vec::with_capacity(paths.len());
    for (path, window) in paths.iter().zip(plan.windows.iter()) {
        let expected: Vec<hover_log::Line> = cursor::crossings_from(path, rect, inside)
            .into_iter()
            .map(|l| hover_log::Line::new(path.base_ms.saturating_add(l.at_ms), l.what))
            .collect();
        let seen: Vec<hover_log::Line> = witness
            .iter()
            .filter(|l| l.at_ms >= window.from_ms && l.at_ms < window.to_ms)
            .copied()
            .collect();
        let check = cursor::cross_check(&expected, &seen, tol_ms);
        inside = cursor::end_inside(path, rect);
        rows.push(SegRecon {
            seg: path.seg,
            from_ms: window.from_ms,
            to_ms: window.to_ms,
            expected,
            seen,
            check,
        });
    }
    Recon {
        rows,
        skipped: None,
        tol_ms,
        note: None,
    }
}

/// 跑一遍：重定基线 → 编表 → 采集 → 清场 → 回读 → 见证 → 合成。
///
/// 任何一步不过就停在那一步（清场除外：采集失败也必须清场，桌面不能留在指针停在岛里的状态）。
/// 判定不在这里做 —— 合成出的采样文本交给 `check h`，口径只有一份。
pub fn run(inputs: Inputs<'_>, probe: &mut impl Probe) -> Drill {
    let mut drill = Drill {
        frame: inputs.frame.map(str::to_string),
        dpi: inputs.dpi,
        ..Drill::default()
    };
    // 尺子一次算好：清场判「静息宽回来没有」、合成时写文件头，都用这一档。
    let widths = timing::Widths::of(inputs.dpi);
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
            settle(&mut drill, probe, inputs.island, widths, "采集中止后");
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

    settle(&mut drill, probe, inputs.island, widths, "采集结束后");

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

    // 见证先切一遍窗口：它同时喂给分段对账的附注（下面那句 note）与见证那一步的账，两处口径
    // 只有一份 —— 一处说「窗口里 0 行」另一处说「有 3 行」是这类工具最难查的毛病。
    let inside: Vec<hover_log::Line> = inputs
        .witness
        .iter()
        .filter(|l| l.at_ms >= plan.from_ms && l.at_ms < plan.to_ms)
        .cloned()
        .collect();

    // 分段对账放在回读之后：两份文件先证明自己没毛病，再拿见证去配几何，否则配出来的差异
    // 分不清是采集器写坏了还是岛没看见。
    drill.recon = match inputs.island {
        Some(rect) => {
            let mut recon = reconcile(&plan, &shifted, rect, inputs.witness, inputs.tol_ms);
            recon.note = inputs.witness_src.recon_note(inside.len());
            recon
        }
        None => Recon {
            rows: Vec::new(),
            skipped: Some("没给 `--rect`，不知道岛体在哪，几何推不出进出".to_string()),
            tol_ms: inputs.tol_ms,
            note: None,
        },
    };

    if inside.is_empty() {
        let (state, line) = inputs.witness_src.zero_line(plan.from_ms, plan.to_ms);
        drill.push(Stage::Witness, state, line);
    } else {
        let enters = inside
            .iter()
            .filter(|l| l.what == hover_log::Witness::Enter)
            .count();
        let leaves = inside.len() - enters;
        drill.push(
            Stage::Witness,
            State::Ok,
            format!(
                "窗口里 enter {enters} / leave {leaves}（全文件 {} 行）",
                inputs.witness_src.total().unwrap_or(inputs.witness.len())
            ),
        );
    }

    match compose::compose(&beats, &inside, &windows, inputs.dpi) {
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
fn settle(
    drill: &mut Drill,
    probe: &mut impl Probe,
    island: Option<Rect>,
    widths: timing::Widths,
    when: &str,
) {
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
    let rest = widths.rest;
    let target = probe.now_ms() + SETTLE_MS;
    probe.sleep_until(target);
    match probe.width() {
        Ok(w) if w == rest => drill.push(
            Stage::Settle,
            State::Ok,
            format!("{when}指针已停在岛外 ({px}, {py})，{SETTLE_MS} ms 后量到静息宽 {w}"),
        ),
        Ok(w) => drill.push(
            Stage::Settle,
            State::Fail,
            format!(
                "{when}指针已停在岛外 ({px}, {py})，{SETTLE_MS} ms 后宽仍是 {w}（静息宽应是 {rest}）：\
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

/// 一个证据目录里的固定文件名 —— 真机跑完整个目录拷回来，不必再猜哪份是哪份。
pub const EVID_SCRIPT: &str = "script.txt";
pub const EVID_BEATS: &str = "beats.txt";
pub const EVID_WINDOWS: &str = "windows.txt";
pub const EVID_TIMING: &str = "timing.txt";
pub const EVID_REPORT: &str = "report.txt";
pub const EVID_INDEX: &str = "index.txt";

/// 证据目录里的一件：固定文件名、一句人话说明、正文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvFile {
    pub name: &'static str,
    pub what: String,
    pub text: String,
}

/// 这一趟的证据：有正文的那几件，外加「该有而没有」的那几件。
///
/// 缺件要单独记，不许静默少写一个文件：真机上少一份拍文件，看目录的人只会以为「本来就不产这个」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub files: Vec<EvFile>,
    /// 文件名 + 为什么没有。
    pub missing: Vec<(&'static str, String)>,
}

impl Evidence {
    /// 有正文的几件加起来的字节数（不算清单自己）。
    pub fn bytes(&self) -> usize {
        self.files.iter().map(|f| f.text.len()).sum()
    }

    /// 清单正文：件数、各自字节与说明、缺件原因。判定结论在 `report.txt` 里，这里不重复。
    pub fn index(&self) -> String {
        let mut text = format!(
            "drill 证据：{} 件 / 共 {} B\n",
            self.files.len(),
            self.bytes()
        );
        for f in &self.files {
            text.push_str(&format!(
                "  {:<12}{:>8} B  {}\n",
                f.name,
                f.text.len(),
                f.what
            ));
        }
        if self.missing.is_empty() {
            text.push_str("  缺件：无\n");
        } else {
            let why: Vec<String> = self
                .missing
                .iter()
                .map(|(name, reason)| format!("{name}（{reason}）"))
                .collect();
            text.push_str(&format!(
                "  缺件 {}：{}\n",
                self.missing.len(),
                why.join("、")
            ));
        }
        text
    }
}

/// 把这一趟的产物收成一份证据。
///
/// 脚本正文永远有（人手写的那份，或现场生成的那份都行）—— 真机上出了问题，人得能拿回当初跑的
/// 是哪个脚本，而不是凭命令行长什么样反推坐标。报表也永远有：它就是 [`Drill::report`] 的全文，
/// 含分段对账，缺了它目录里只剩三份没有结论的中间文件。
pub fn evidence(script_text: &str, drill: &Drill) -> Evidence {
    let mut files = vec![EvFile {
        name: EVID_SCRIPT,
        what: "脚本正文（这一趟真跑的那份）".to_string(),
        text: script_text.to_string(),
    }];
    let mut missing = Vec::new();

    if drill.beats.is_empty() {
        missing.push((EVID_BEATS, "采集没产拍文件".to_string()));
    } else {
        files.push(EvFile {
            name: EVID_BEATS,
            what: drill
                .summary
                .as_ref()
                .map(|s| s.line())
                .unwrap_or_else(|| "拍文件".to_string()),
            text: drill.beats.clone(),
        });
    }
    if drill.windows.is_empty() {
        missing.push((EVID_WINDOWS, "采集没产窗口文件".to_string()));
    } else {
        files.push(EvFile {
            name: EVID_WINDOWS,
            what: "段窗口（`compose` 按这个切片）".to_string(),
            text: drill.windows.clone(),
        });
    }
    if drill.timing.is_empty() {
        missing.push((
            EVID_TIMING,
            "没合成出采样文本（卡在前面某一步）".to_string(),
        ));
    } else {
        files.push(EvFile {
            name: EVID_TIMING,
            what: "采样文本（`check h` 吃这份）".to_string(),
            text: drill.timing.clone(),
        });
    }
    files.push(EvFile {
        name: EVID_REPORT,
        what: "报表全文（含分段对账与结论句）".to_string(),
        text: drill.report(),
    });
    Evidence { files, missing }
}

/// 把证据写进一个目录：先建目录，再按固定名字逐件落盘，清单最后写。
///
/// 清单最后写是有意的：中途失败（盘满、目录没权限）时目录里不会留一份「说全都有」的清单，
/// 看目录的人只会看到少文件，而不是看到一份骗人的清单。
pub fn write_evidence(
    dir: &std::path::Path,
    script_text: &str,
    drill: &Drill,
) -> Result<Vec<(String, u64)>, String> {
    let ev = evidence(script_text, drill);
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("证据目录写不了：建不了 `{}`（{e}）", dir.display()))?;
    let mut wrote = Vec::new();
    for f in &ev.files {
        let path = dir.join(f.name);
        std::fs::write(&path, &f.text)
            .map_err(|e| format!("证据目录写不了：`{}`（{e}）", path.display()))?;
        wrote.push((f.name.to_string(), f.text.len() as u64));
    }
    let index = ev.index();
    let path = dir.join(EVID_INDEX);
    std::fs::write(&path, &index)
        .map_err(|e| format!("证据目录写不了：`{}`（{e}）", path.display()))?;
    wrote.push((EVID_INDEX.to_string(), index.len() as u64));
    Ok(wrote)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::LATE_ABORT_MS;
    use crate::cursor::Point;
    use crate::timing::{Seg, ISLAND_EXPAND_W, ISLAND_REST_W};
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
            witness_src: WitnessSrc::Read(witness.len()),
            lead_ms: DEFAULT_LEAD_MS,
            tol_ms: RECON_TOL_MS,
            frame: None,
            // 默认按 144 基准档：需要别的 dpi 的用例自己改这一栏。
            dpi: None,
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
    fn 提前量顶到上沿时重定报错不许绕回() {
        // 以前是 `saturating_add` 顶到 u64::MAX，再把 i128 强转 u64（越界静默截断），
        // 绕回一个看着正常的刻度，最后在编表时 panic（rc 101）。
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (520, 960, 18)]);
        // 平移自己就溢出的那一路（当前刻度 + 提前量装不下）：在重定这里报，不许绕回。
        let err = rebase(std::slice::from_ref(&a), u64::MAX - 10, 1_500).expect_err("该拒");
        assert!(err.contains("溢出了 64 位"), "{err}");
        // 平移装得下、但编表时 `base + span` 装不下：重定照过，编表报错，仍然不许 panic。
        let shifted = rebase(&[a], 0, u64::MAX).expect("平移本身装得下");
        assert_eq!(shifted[0].base_ms, u64::MAX);
        let err = collect::plan(&shifted, 25).expect_err("该拒");
        assert!(err.contains("超出 64 位刻度"), "{err}");
    }

    #[test]
    fn 提前量区间随周期走() {
        assert_eq!(min_lead_ms(25), 125);
        assert_eq!(min_lead_ms(1_000), 1_100);
        assert!(lead_in_range(DEFAULT_LEAD_MS, 25), "默认 1500 得在区间里");
        assert!(lead_in_range(125, 25) && !lead_in_range(124, 25));
        assert!(lead_in_range(MAX_LEAD_MS, 25) && !lead_in_range(MAX_LEAD_MS + 1, 25));
        assert!(!lead_in_range(0, 25));
    }

    #[test]
    fn 宽口径那一行按_dpi_换算() {
        let line = width_line(Some(96));
        assert!(
            line.contains("dpi=96") && line.contains("静息 128") && line.contains("展开 320"),
            "{line}"
        );
        assert!(
            line.contains("# dpi=96"),
            "采样文件头写的就是这个数：{line}"
        );
        let none = width_line(None);
        assert!(
            none.contains("没读到系统 dpi")
                && none.contains("静息 192")
                && none.contains("展开 480"),
            "{none}"
        );
    }

    #[test]
    fn 九十六dpi的清场按128判而不是192() {
        // 假探针一直按 144 基准回 192：dpi 说 96 时它就该被判「收回那一半没回来」——
        // 这正是以前把 96 dpi 机器上正常的岛说成没收回去的那条路。
        let paths = expand_script();
        let witness = [Line::new(2_040, Witness::Enter)];
        let mut probe = Fake::new(0);
        let mut i96 = inputs(&paths, &witness, Some(rect()));
        i96.dpi = Some(96);
        let drill = run(i96, &mut probe);
        assert_eq!(
            drill.first_trouble,
            Some(Stage::Settle),
            "{}",
            drill.report()
        );
        assert!(
            drill.report().contains("静息宽应是 128"),
            "{}",
            drill.report()
        );
        assert_eq!(drill.dpi, Some(96), "报表要能自证这一趟拿的什么尺子");
        // 同一个探针、同一段脚本，不写 dpi 就按 144 基准判，清场过。
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &witness, Some(rect())), &mut probe);
        assert!(drill.first_trouble.is_none(), "{}", drill.report());
        assert!(
            drill.report().contains("量到静息宽 192"),
            "{}",
            drill.report()
        );
        assert!(
            drill.report().contains("没读到系统 dpi"),
            "{}",
            drill.report()
        );
    }

    #[test]
    fn 采样文件头带上_dpi_判定就按它换算() {
        let paths = expand_script();
        let witness = [Line::new(2_040, Witness::Enter)];
        let mut probe = Fake::new(0);
        let mut with_dpi = inputs(&paths, &witness, Some(rect()));
        with_dpi.dpi = Some(144);
        let drill = run(with_dpi, &mut probe);
        assert!(drill.timing.contains("# dpi=144"), "{}", drill.timing);
        let (_, ev) = timing::timing_verdict(&drill.timing);
        assert!(
            ev.iter()
                .any(|l| l.contains("dpi=144") && l.contains("静息 192")),
            "判定侧要把尺子写进证据：{ev:?}"
        );
        // 不写 dpi 的采样文件：判定侧明说按 144 基准，不许静默。
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &witness, Some(rect())), &mut probe);
        assert!(!drill.timing.contains("# dpi="), "{}", drill.timing);
        let (_, ev) = timing::timing_verdict(&drill.timing);
        assert!(ev.iter().any(|l| l.contains("没写 dpi")), "{ev:?}");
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
            timing::expand_track_verdict(ex, timing::Widths::base()).is_pass(),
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

    #[test]
    fn 现场生成能吃矩形与段名() {
        let segs = [Seg::Expand, Seg::Collapse];
        let got = resolve(Origin::Rect {
            rect: rect(),
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: None,
        })
        .expect("现场生成");
        assert_eq!(got.paths.len(), 2, "段序与段数原样保留");
        assert_eq!(got.paths[0].seg, Seg::Expand);
        assert_eq!(got.paths[1].seg, Seg::Collapse);
        let generated = got.generated.expect("生成的那份正文要留下");
        assert!(
            generated.text.contains("seg=collapse"),
            "{}",
            generated.text
        );
        // 跨段间隔只由生成器给：上一段跨度 + 沉降。
        assert_eq!(
            got.paths[1].base_ms - got.paths[0].base_ms,
            got.paths[0].span_ms() + script::SEG_GAP_MS
        );
    }

    #[test]
    fn 现场生成的段序按人给的来() {
        let segs = [Seg::Blip, Seg::Expand];
        let got = resolve(Origin::Rect {
            rect: rect(),
            base_ms: 5_000,
            segs: &segs,
            park: Some(script::Park::Right),
            screen: None,
        })
        .expect("现场生成");
        assert_eq!(
            got.paths.iter().map(|p| p.seg).collect::<Vec<_>>(),
            vec![Seg::Blip, Seg::Expand],
            "生成器不许替人排序"
        );
        assert_eq!(got.paths[0].base_ms, 5_000, "第一段落在给的 base 上");
    }

    #[test]
    fn 现场生成一段都不给就报错() {
        let err = resolve(Origin::Rect {
            rect: rect(),
            base_ms: script::LEAD_MS,
            segs: &[],
            park: None,
            screen: None,
        })
        .expect_err("该拒");
        assert!(err.contains("现场生成脚本失败"), "{err}");
    }

    #[test]
    fn 现场生成不补写坏的基点() {
        let segs = [Seg::Expand];
        let err = resolve(Origin::Rect {
            rect: rect(),
            base_ms: 0,
            segs: &segs,
            park: None,
            screen: None,
        })
        .expect_err("该拒");
        assert!(err.contains("base"), "{err}");
    }

    #[test]
    fn 现场生成贴右缘时右停车点出屏被拒() {
        // 2560 宽的屏、岛 x=2368：右停车点 2800 整块在屏外。不给屏时这条过得去，给了屏就得拦。
        let segs = [Seg::Expand];
        let edge = Rect::new(2_368, 0, 192, 36).expect("矩形");
        let err = resolve(Origin::Rect {
            rect: edge,
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: Some(script::Park::Right),
            screen: Some(Rect::new(0, 0, 2_560, 1_440).expect("屏")),
        })
        .expect_err("该拒");
        assert!(err.contains("现场生成脚本失败"), "{err}");
        assert!(err.contains("右边停车点 x=2800"), "{err}");
        assert!(err.contains("屏幕外"), "{err}");
    }

    #[test]
    fn 不给屏时贴右缘照样放行但摘要写明没校验() {
        let segs = [Seg::Expand];
        let edge = Rect::new(2_368, 0, 192, 36).expect("矩形");
        let got = resolve(Origin::Rect {
            rect: edge,
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: Some(script::Park::Right),
            screen: None,
        })
        .expect("老口径放行");
        let generated = got.generated.expect("正文");
        assert_eq!(generated.screen, None, "没给屏就不留屏");
        assert!(generated.text.contains("x=2800"), "{}", generated.text);
        assert!(
            generated.summary().contains("未给屏幕，停车点只按非负校验"),
            "{}",
            generated.summary()
        );
    }

    #[test]
    fn 给了屏就自动换到屏内那一侧并留下屏幕范围() {
        // 岛贴左缘（x=10）：左边 -230 出屏，换右边 442，仍在 600 宽的屏内。
        let segs = [Seg::Expand];
        let edge = Rect::new(10, 0, 192, 36).expect("矩形");
        let screen = Rect::new(0, 0, 600, 200).expect("屏");
        let got = resolve(Origin::Rect {
            rect: edge,
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: Some(screen),
        })
        .expect("该成");
        let generated = got.generated.expect("正文");
        assert_eq!(generated.geo.park, script::Park::Right);
        assert_eq!(generated.geo.out_x, 442);
        assert_eq!(generated.screen, Some(screen));
        assert!(
            generated.summary().contains("已在屏 0,0,600,200 内校验"),
            "{}",
            generated.summary()
        );
        assert!(
            generated.text.contains("# 屏幕 0,0,600,200"),
            "{}",
            generated.text
        );
    }

    #[test]
    fn 屏太窄时两侧都出屏要把两端都点出来() {
        let segs = [Seg::Expand];
        let edge = Rect::new(10, 0, 192, 36).expect("矩形");
        let err = resolve(Origin::Rect {
            rect: edge,
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: Some(Rect::new(0, 0, 400, 200).expect("屏")),
        })
        .expect_err("该拒");
        assert!(err.contains("两侧停车点都出屏"), "{err}");
        assert!(err.contains("right=442"), "{err}");
    }

    #[test]
    fn 岛矩形自己出屏就报坐标不对() {
        // 岛 864+192 超出 800 宽的屏：这不是停车点的问题，是坐标本身给错了，得先说这一句。
        let segs = [Seg::Expand];
        let err = resolve(Origin::Rect {
            rect: rect(),
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: Some(Rect::new(0, 0, 800, 600).expect("屏")),
        })
        .expect_err("该拒");
        assert!(err.contains("不在屏幕"), "{err}");
        assert!(err.contains("右边超出 256 px"), "{err}");
        assert!(err.contains("--rect"), "{err}");
    }

    #[test]
    fn 报表写明坐标框架校验到哪一步() {
        let segs = [Seg::Expand];
        let got = resolve(Origin::Rect {
            rect: rect(),
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: Some(Rect::new(0, 0, 2_560, 1_440).expect("屏")),
        })
        .expect("现场生成");
        let mut probe = Fake::new(0);
        let mut i = inputs(&got.paths, &[], Some(rect()));
        i.frame = Some("现场生成，已给屏幕 0,0,2560,1440：停车点按屏校验过");
        let drill = run(i, &mut probe);
        let report = drill.report();
        assert!(
            report.contains("坐标框架：现场生成，已给屏幕 0,0,2560,1440：停车点按屏校验过"),
            "{report}"
        );
        assert!(
            !Drill::default().report().contains("坐标框架"),
            "没给框架就不写这一行（别凭空断言校验过）"
        );
    }

    #[test]
    fn 手写脚本解不开要点名来源() {
        let err = resolve(Origin::Text("seg=expand\n")).expect_err("该拒");
        assert!(err.contains("路径文件有问题"), "{err}");
    }

    #[test]
    fn 现场生成的展开段在假岛上真能走完整条链() {
        // 生成器算出来的进出点是几何值，这里换成假岛再走一遍：坐标真进得去、清场真能收回。
        let segs = [Seg::Expand];
        let got = resolve(Origin::Rect {
            rect: rect(),
            base_ms: script::LEAD_MS,
            segs: &segs,
            park: None,
            screen: None,
        })
        .expect("现场生成");
        let mut probe = Fake::new(0);
        let drill = run(inputs(&got.paths, &[], Some(rect())), &mut probe);
        assert_eq!(drill.first_trouble, None, "{}", drill.report());
        let tracks = timing::tracks(&drill.timing).expect("采样文本能解");
        let ex = tracks
            .iter()
            .find(|t| t.seg() == Some(Seg::Expand))
            .expect("展开段");
        assert!(
            timing::expand_track_verdict(ex, timing::Widths::base()).is_pass(),
            "{}",
            drill.report()
        );
        assert_eq!(
            probe.last,
            Some((rect().x + rect().w / 2, rect().y + rect().h + PARK_GAP_PX))
        );
    }

    /// 生成一段链（名义 base 1000）并编好时间表：对账测试按它算绝对毫秒。
    fn chain(segs: &[Seg]) -> (Vec<Path>, Plan) {
        let got = script::generate(rect(), script::LEAD_MS, segs, None).expect("生成");
        let plan = collect::plan(&got.paths, collect::DEFAULT_PERIOD_MS).expect("编表");
        (got.paths, plan)
    }

    #[test]
    fn 分段对账把上一段留在岛上的状态带过去() {
        let (paths, plan) = chain(&[Seg::Expand, Seg::Collapse]);
        let recon = reconcile(&plan, &paths, rect(), &[], RECON_TOL_MS);
        // 展开：从岛左外侧进来，进来之后一直停着 —— 只有一条 enter（x 从 624 挪到 864 要 72 ms）。
        assert_eq!(
            recon.rows[0].expected,
            vec![Line::new(1_072, Witness::Enter)]
        );
        // 收回：段首指针就在岛心（上一段留的），产品那边没有发生转换，几何也不许凭空记一条。
        assert_eq!(recon.rows[1].from_ms, 3_300);
        assert_eq!(
            recon.rows[1].expected,
            vec![Line::new(4_129, Witness::Leave)],
            "段首多出 enter 就是把状态丢了"
        );
        // 孤立口径会给段首加一条 enter —— 两种口径的差别正是这一条，混用就会误报第一段。
        assert_eq!(
            cursor::crossings(&paths[1], rect()),
            vec![Line::new(0, Witness::Enter), Line::new(829, Witness::Leave)]
        );
    }

    #[test]
    fn 分段对账把差的那一段点名() {
        let (paths, plan) = chain(&[Seg::Expand, Seg::Collapse]);
        // 见证只写了展开那一条：收回那一段一条都没写。
        let witness = [Line::new(1_072, Witness::Enter)];
        let recon = reconcile(&plan, &paths, rect(), &witness, RECON_TOL_MS);
        assert_eq!(recon.aligned(), 1);
        assert_eq!(recon.differs(), 1);
        assert!(recon.rows[0].aligned(), "{}", recon.rows[0].render());
        assert!(!recon.rows[1].aligned());
        let line = recon.rows[1].render();
        assert!(line.starts_with("差   collapse"), "{line}");
        assert!(line.contains("leave@4129"), "{line}");
        assert!(line.contains("产品没写"), "{line}");
        // 表里两段都要出现，合计一句点明几段差。
        let text = recon.report();
        assert!(text.contains("2 段里 1 对齐 / 1 差"), "{text}");
    }

    #[test]
    fn 分段对账的窗口是右开的() {
        let (paths, plan) = chain(&[Seg::Expand, Seg::Collapse]);
        // 段尾那一行属于「谁也不属于」（两段之间有 1500 ms 沉降），段首那一行属于这一段。
        let witness = [
            Line::new(1_800, Witness::Enter),
            Line::new(3_300, Witness::Leave),
        ];
        let recon = reconcile(&plan, &paths, rect(), &witness, RECON_TOL_MS);
        assert!(recon.rows[0].seen.is_empty(), "段尾那一行不许算进本段");
        assert_eq!(recon.rows[1].seen, vec![Line::new(3_300, Witness::Leave)]);
    }

    #[test]
    fn 容差只管配对不改时刻() {
        let (paths, plan) = chain(&[Seg::Expand, Seg::Collapse]);
        // 见证晚 60 ms 才写：几何说 1 072，产品写 1 132。
        let witness = [
            Line::new(1_132, Witness::Enter),
            Line::new(4_189, Witness::Leave),
        ];
        let tight = reconcile(&plan, &paths, rect(), &witness, 50);
        assert_eq!(
            tight.aligned(),
            0,
            "60 ms 的偏差在 50 ms 容差下不该算对上：{}",
            tight.report()
        );
        let loose = reconcile(&plan, &paths, rect(), &witness, 80);
        assert_eq!(loose.aligned(), 2, "{}", loose.report());
        // 容差只进配对：两侧的时刻、段窗口一条都不许跟着动。
        assert_eq!(loose.rows[0].expected, tight.rows[0].expected);
        assert_eq!(loose.rows[0].seen, tight.rows[0].seen);
        assert_eq!(loose.rows[0].from_ms, tight.rows[0].from_ms);
        assert_eq!(loose.rows[1].to_ms, tight.rows[1].to_ms);
    }

    #[test]
    fn 对账表把头一句的容差和本趟最大偏差都写出来() {
        let (paths, plan) = chain(&[Seg::Expand, Seg::Collapse]);
        let witness = [
            Line::new(1_112, Witness::Enter),
            Line::new(4_189, Witness::Leave),
        ];
        let recon = reconcile(&plan, &paths, rect(), &witness, 80);
        assert_eq!(recon.tol_ms, 80);
        assert_eq!(recon.widest(), Some(60), "两段偏差 40 / 60，取大的那个");
        let text = recon.report();
        assert!(text.contains("容差 80 ms"), "{text}");
        assert!(text.contains("最大偏差 60 ms"), "{text}");
        // 默认容差下同一个 widest 不变：它量的是见证，不是尺子。
        let tight = reconcile(&plan, &paths, rect(), &witness, 25);
        assert_eq!(tight.widest(), None, "一段都没对上时没有实测值可报");
        assert!(
            !tight.report().contains("本趟见证最大偏差"),
            "{}",
            tight.report()
        );
    }

    #[test]
    fn 容差区间把两端都算进来() {
        assert!(!tol_in_range(0), "0 等于要求同一毫秒");
        assert!(tol_in_range(RECON_TOL_MIN_MS));
        assert!(tol_in_range(RECON_TOL_MS), "默认值必须在区间里");
        assert!(tol_in_range(RECON_TOL_MAX_MS));
        assert!(!tol_in_range(RECON_TOL_MAX_MS + 1));
    }

    #[test]
    fn 没给矩形的对账说明为什么没有表() {
        let paths = expand_script();
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], None), &mut probe);
        assert!(drill.recon.rows.is_empty());
        assert!(
            drill
                .recon
                .skipped
                .as_deref()
                .unwrap_or("")
                .contains("--rect"),
            "{:?}",
            drill.recon.skipped
        );
        assert!(
            drill.report().contains("分段对账：跳过"),
            "{}",
            drill.report()
        );
    }

    #[test]
    fn 见证读不了与读到空文件三种说法各不相同() {
        // 三条来路：读不了 / 读到一份空文件 / 文件有行但一行都不在窗口里。
        let unreadable = WitnessSrc::Unreadable(
            "见证文件 /tmp/x 不存在（路径写错，或这一路从没写过文件）".to_string(),
        );
        let (state, line) = unreadable.zero_line(2_000, 3_300);
        assert_eq!(state, State::Skip);
        assert!(line.contains("不存在"), "{line}");
        assert!(
            !line.contains("全文件 0 行"),
            "读不了不许说成「全文件 0 行」，那是「读到了空文件」的说法：{line}"
        );

        let (state, empty) = WitnessSrc::Read(0).zero_line(2_000, 3_300);
        assert_eq!(state, State::Skip);
        assert!(empty.contains("全文件 0 行"), "{empty}");
        assert!(empty.contains("空的"), "{empty}");

        let (state, outside) = WitnessSrc::Read(7).zero_line(2_000, 3_300);
        assert_eq!(state, State::Skip);
        assert!(outside.contains("全文件 7 行"), "{outside}");
        assert!(outside.contains("一行都不在这个窗口里"), "{outside}");

        assert_ne!(line, empty);
        assert_ne!(line, outside);
        assert_ne!(empty, outside);
        assert_eq!(WitnessSrc::Read(7).total(), Some(7));
        assert_eq!(unreadable.total(), None, "读不了时没有行数可报");
    }

    #[test]
    fn 对账表附注只在见证这一侧空着时出现() {
        assert!(
            WitnessSrc::Read(3).recon_note(2).is_none(),
            "窗口里真有见证就没有附注：那时「差」是真差，不该附免责"
        );
        let empty = WitnessSrc::Read(0).recon_note(0).expect("空文件也要有附注");
        let unread = WitnessSrc::Unreadable("见证文件 /tmp/x 不存在".to_string())
            .recon_note(0)
            .expect("读不了也要有附注");
        let outside = WitnessSrc::Read(5)
            .recon_note(0)
            .expect("有行但不在窗口里也要有附注");
        for why in [&empty, &unread, &outside] {
            assert!(why.contains("不是产品没动"), "{why}");
        }
        assert!(unread.contains("不存在"), "{unread}");
        assert!(outside.contains("5 行"), "{outside}");

        let (paths, plan) = chain(&script::segments());
        let recon = reconcile(&plan, &paths, rect(), &[], RECON_TOL_MS);
        assert!(
            !recon.report().contains("附注："),
            "有可见证时不许出附注：{}",
            recon.report()
        );
        let mut noted = recon.clone();
        noted.note = Some(empty);
        let text = noted.report();
        assert!(text.contains("附注："), "{text}");
        // 附注紧跟在表头后面，不许排到四段之后。
        let at_note = text.find("附注：").expect("附注");
        let at_first_seg = text
            .find("对齐 ")
            .or_else(|| text.find("差   "))
            .expect("段行");
        assert!(at_note < at_first_seg, "{text}");
    }

    #[test]
    fn 见证文件读不了时报表点名读不了而不是零行() {
        let (paths, _plan) = chain(&script::segments());
        let mut inputs = inputs(&paths, &[], Some(rect()));
        inputs.witness_src = WitnessSrc::Unreadable(
            "见证文件 /tmp/nope 不存在（路径写错，或这一路从没写过文件）".to_string(),
        );
        let drill = run(inputs, &mut Fake::new(0));
        let text = drill.report();
        assert!(text.contains("/tmp/nope 不存在"), "{text}");
        assert!(
            !text.contains("全文件 0 行"),
            "文件没读到，报表不许说成「全文件 0 行」：{text}"
        );
        assert_eq!(drill.first_skip, Some(Stage::Witness), "{text}");
        assert!(text.contains("都出自见证这一侧"), "{text}");
    }

    #[test]
    fn 窗口里有见证时报表不带免责附注() {
        let (paths, _plan) = chain(&script::segments());
        // 平移后第一段从 1500 起（假钟 0 + lead 1500），2040 落在展开段窗口里。
        let witness = [Line::new(2_040, Witness::Enter)];
        let drill = run(inputs(&paths, &witness, Some(rect())), &mut Fake::new(0));
        let text = drill.report();
        assert!(drill.recon.note.is_none(), "{text}");
        assert!(!text.contains("附注："), "{text}");
        assert!(!text.contains("不是产品没动"), "{text}");
    }

    #[test]
    fn 整条链跑完报表里带着四段对账() {
        let (paths, _plan) = chain(&script::segments());
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        assert!(drill.first_trouble.is_none(), "{}", drill.report());
        assert_eq!(drill.recon.rows.len(), 4, "{}", drill.report());
        // 一句见证都没给：四段全差，表里得四行都点名，不许只报一句「未核实」。
        assert_eq!(drill.recon.aligned(), 0);
        assert_eq!(drill.recon.differs(), 4);
        let text = drill.report();
        for seg in ["expand", "collapse", "sweep", "blip"] {
            assert!(text.contains(seg), "{text}");
        }
        assert!(text.contains("4 段里 0 对齐 / 4 差"), "{text}");
        assert!(
            text.contains("第一段按「开跑前指针不在岛上」起算"),
            "{text}"
        );
    }

    /// 测试用临时目录：名字带进程号 + 用例名，避免并行跑时互相踩。
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("vrig-evidence-{}-{tag}", std::process::id()))
    }

    #[test]
    fn 证据目录把这一趟的产物按固定名字摆好() {
        let (paths, _plan) = chain(&script::segments());
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        assert!(drill.has_timing(), "{}", drill.report());
        let ev = evidence("脚本正文", &drill);
        let names: Vec<&str> = ev.files.iter().map(|f| f.name).collect();
        assert_eq!(
            names,
            vec![
                EVID_SCRIPT,
                EVID_BEATS,
                EVID_WINDOWS,
                EVID_TIMING,
                EVID_REPORT
            ],
            "顺序固定，脚本在最前、报表在最后"
        );
        assert!(ev.missing.is_empty(), "{:?}", ev.missing);
        // 报表那份就是 Drill::report 的全文，不是另攒一段摘要。
        let report = ev
            .files
            .iter()
            .find(|f| f.name == EVID_REPORT)
            .map(|f| f.text.clone())
            .expect("报表");
        assert_eq!(report, drill.report());
        assert!(report.contains("分段对账"), "{report}");
        let index = ev.index();
        assert!(index.starts_with("drill 证据：5 件"), "{index}");
        assert!(index.contains("script.txt"), "{index}");
        assert!(index.contains("缺件：无"), "{index}");
        assert_eq!(
            ev.bytes(),
            ev.files.iter().map(|f| f.text.len()).sum::<usize>()
        );
    }

    #[test]
    fn 证据目录点名缺件而不是静默少文件() {
        // 一步没跑：只有脚本可交，其余三份都得作为「缺件」点名，并说清为什么。
        let ev = evidence("脚本正文", &Drill::default());
        let names: Vec<&str> = ev.files.iter().map(|f| f.name).collect();
        assert_eq!(names, vec![EVID_SCRIPT, EVID_REPORT]);
        assert_eq!(ev.missing.len(), 3, "{:?}", ev.missing);
        let index = ev.index();
        assert!(index.starts_with("drill 证据：2 件"), "{index}");
        assert!(index.contains("缺件 3"), "{index}");
        assert!(index.contains("beats.txt（采集没产拍文件）"), "{index}");
        assert!(index.contains("timing.txt（没合成出采样文本"), "{index}");
        // 空正文不算「有」：`has_files` 与这里的口径必须一致。
        assert!(!Drill::default().has_files());
    }

    #[test]
    fn 证据目录真落盘且清单把每件都写上() {
        let (paths, _plan) = chain(&[Seg::Expand]);
        let mut probe = Fake::new(0);
        let drill = run(inputs(&paths, &[], Some(rect())), &mut probe);
        let dir = temp_dir("落盘");
        let _ = std::fs::remove_dir_all(&dir);
        let wrote = write_evidence(&dir, "脚本正文", &drill).expect("写证据");
        assert_eq!(wrote.len(), 6, "五件产物 + 清单");
        assert_eq!(wrote.last().map(|(n, _)| n.as_str()), Some(EVID_INDEX));
        for (name, bytes) in &wrote {
            let got = std::fs::metadata(dir.join(name)).expect(name);
            assert_eq!(got.len(), *bytes, "{name} 落盘的字节与清单不一致");
        }
        let index = std::fs::read_to_string(dir.join(EVID_INDEX)).expect("读清单");
        for (name, _) in &wrote[..5] {
            assert!(index.contains(name.as_str()), "清单里少了 {name}：{index}");
        }
        let script = std::fs::read_to_string(dir.join(EVID_SCRIPT)).expect("读脚本");
        assert_eq!(script, "脚本正文");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 证据目录写不了时点名目录() {
        // 拿一个普通文件当目录用：`create_dir_all` 必然失败，错误里得带路径，不然真机上不知道是哪个目录。
        let blocker = temp_dir("挡路");
        let _ = std::fs::remove_dir_all(&blocker);
        if let Some(parent) = blocker.parent() {
            std::fs::create_dir_all(parent).expect("建父目录");
        }
        std::fs::write(&blocker, b"not a dir").expect("写挡路文件");
        let dir = blocker.join("evidence");
        let err = write_evidence(&dir, "脚本正文", &Drill::default()).expect_err("应该失败");
        assert!(err.starts_with("证据目录写不了："), "{err}");
        assert!(err.contains("evidence"), "{err}");
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn 坐标框架四种来源各写各的() {
        let s = Rect::new(0, 0, 2_560, 1_440).expect("屏");
        let hand = frame_line(FrameSrc::Handwritten);
        assert!(hand.contains("视作自带坐标"), "{hand}");
        assert!(!hand.contains("校验过"), "人手写的坐标没校验过：{hand}");

        let given = frame_line(FrameSrc::Given { screen: s });
        assert!(given.contains("已给屏幕 0,0,2560,1440"), "{given}");
        assert!(given.contains("按屏校验过"), "{given}");
        assert!(given.contains("不夹取坐标"), "{given}");

        let auto = frame_line(FrameSrc::Auto {
            screen: s,
            source: "虚拟桌面外接矩形（GetSystemMetrics）",
        });
        assert!(auto.contains("自动取屏 0,0,2560,1440"), "{auto}");
        assert!(
            auto.contains("虚拟桌面外接矩形"),
            "自动的得说清按哪个矩形：{auto}"
        );
        assert!(auto.contains("按屏校验过"), "{auto}");

        let missing = frame_line(FrameSrc::Missing {
            why: "非 Windows 目标：取不到屏矩形",
        });
        assert!(missing.contains("只按非负校验"), "{missing}");
        assert!(
            missing.contains("非 Windows 目标"),
            "取不到要带原因：{missing}"
        );
        assert!(missing.contains("给 `--screen` 才能拦住"), "{missing}");
        assert!(
            !missing.contains("按屏校验过"),
            "取不到屏不许写成校验过：{missing}"
        );
    }

    #[test]
    fn 自动取到的屏进报表时与显式给的读得出区别() {
        // 同一块屏：显式给的与自动取到的必须不是同一句话，否则出事时追不到「这道校验哪来的」。
        let s = Rect::new(0, 0, 1_920, 1_080).expect("屏");
        let given = frame_line(FrameSrc::Given { screen: s });
        let auto = frame_line(FrameSrc::Auto {
            screen: s,
            source: "测试来源",
        });
        assert_ne!(given, auto);
        assert!(auto.contains("测试来源"));
    }
}
