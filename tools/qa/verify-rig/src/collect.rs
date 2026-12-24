//! A–D ③ 的**采集器本体**：谁去动光标、按 25 ms 量宽 —— 循环是纯的，桌面那一手可注入。
//!
//! 第八十五批让产品开始写见证，第八十六批把绝对刻度换成段内相对，第八十七批把「按几何该看见
//! 什么」算了出来。三样齐了，缺的一直是同一件事：**没有谁去动真光标**。`check c` 用
//! `SendMessageW(WM_MOUSEMOVE)` 造得出悬停，造不出 `WM_MOUSELEAVE`（那是系统按真实光标位置
//! 合成的），所以真机上 ③ 只有「展开」半段跑得起来。
//!
//! 本模块把采集器拆成两半：
//!
//! - **能单测的那一半**（这里）：脚本路径 + 采样周期 → 一串按绝对刻度排好的动作
//!   （`Move` 挪光标 / `Sample` 量宽），再用一个 [`Probe`] 执行掉，落两个文本：宽度拍
//!   （`t=<绝对毫秒>\tw=<像素>`）与段窗口（`seg=… from=… to=…`）—— 正好是 `compose` 与
//!   `check h` 吃的那两种输入。桌面只通过 [`Probe`] 这三件事进来：挪、量、读钟。
//! - **只能在隔离桌面上跑的那一手**（[`DesktopProbe`]，`#[cfg(windows)]`）：`SetCursorPos`
//!   与 `GetWindowRect`。它只有十几行，`cargo check --target x86_64-pc-windows-msvc` 兜得住
//!   编译；跑不跑得对只有真桌面能回答，文档里一律写「待验」。
//!
//! 四条口径，每条都对着一个会把假绿写进证据的坑：
//!
//! 1. **时刻取真钟，不取计划表**。`t=` 写这一拍真的落在哪一刻。写计划时刻，一旦 `sleep`
//!    晚 8 ms，整条宽度曲线就比真实早 8 ms，「展开用了多久」直接骗人。
//! 2. **迟到超过两拍就中止，一个文件都不写**。迟到的拍会被 `compose` 按窗口丢到段外，曲线
//!    尾巴缺几拍；「少半截的证据」与「这次没跑」在台账里长得一样，不如干脆没有。中止时把
//!    「哪个动作、迟到多少」原样打出来。
//! 3. **动作表按段内相对排、按绝对刻度执行**。段的 `base=` 是绝对原点；少了它就没法把
//!    「第 40 ms 到岛中心」落到真钟上，所以缺 `base=` 的段直接拒绝，不拿 0 冒充。
//! 4. **移动表取脚本拐点 ∪ 采样网格**。只取网格会漏掉折返点（`0→40→80` 在 25 ms 网格上
//!    只剩 25/50，拐点 40 那一下没了，指针可能压根没进岛）；只取拐点又会让指针在两拍之间
//!    瞬移，越线时刻与几何差出整段。两样都取，指针每 ≤ 一个网格落一个折线上的点，几何
//!    （1 ms 步进）与真光标越线的差 ≤ 一格，落在对账容差（50 ms）里。

use std::collections::BTreeSet;

use crate::compose::{Beat, Window};
use crate::cursor::{self, Path};
use crate::timing::Seg;

/// 采样周期默认值：25 ms，与 `timing.rs` 的采样格式、真机实测口径同一套。
pub const DEFAULT_PERIOD_MS: u32 = 25;

/// 周期下限：比这更密，Windows 默认定时器（15.6 ms 一拍）根本排不开，只会整段迟到。
pub const MIN_PERIOD_MS: u32 = 5;

/// 周期上限：比这更疏，展开曲线只剩几拍，「到宽 480 用了多久」就没有分辨率了。
pub const MAX_PERIOD_MS: u32 = 1_000;

/// 采样周期是否落在能排开的区间里（[`MIN_PERIOD_MS`]…[`MAX_PERIOD_MS`]）。
///
/// CLI 层拿它先拦一道（越界退 9，与 `--tol` 同一套口径）；[`plan`] 里也还留着那道，
/// 库层自己得站得住 —— 别的调用点绕过命令行时，不该编出一张排不开的时间表。
pub fn period_in_range(period_ms: u32) -> bool {
    (MIN_PERIOD_MS..=MAX_PERIOD_MS).contains(&period_ms)
}

/// 迟到上限：两拍。超过它，这次采到的曲线已经与脚本声明的窗口错开，宁可中止。
pub const LATE_ABORT_MS: u64 = 50;

/// 一张计划最多排多少步。
///
/// 一步就是一个动作（挪光标或量宽），整张计划先在内存里排完才开跑，所以规模只跟
/// 「段长 ÷ 周期」走：脚本里 `t=` 写多长就排多少，没人挡。第一百二十八批实测（改之前）
/// 1000 万毫秒配 5 ms 周期是 400 万步、2.4 s，2000 万毫秒是 800 万步、4.8 s；照此外推
/// 10 亿毫秒就是 4 亿步 —— 先吃光内存，再谈「采不上」。
///
/// 上限 200 万步的依据是**量出来的**（第一百二十九批，Linux、`--period 5`、读
/// `/proc/<pid>/status` 的 `VmHWM`）：401 步 32 ms / 1,280 kB、499,995 步 276 ms /
/// 24,064 kB、999,995 步 568 ms / 46,848 kB、1,999,995 步 1,142 ms / 92,160 kB。
/// 一步约 0.57 µs、约 47 B（`Step` 本身 32 B，峰值里还有稳定排序那趟的临时缓冲），
/// 所以排满是 1.14 s、峰值 90 MB —— 第一百二十八批注释里写的「约 64 MB」是照 32 B/步
/// 乘出来的，偏小四成，以本段为准。5 ms 周期折合约 5000 s 墙钟，比任何一次真跑需要的
/// 都大得多（`drill --period 5` 现场生成只有 1,756 步），又不至于把内存排爆。
pub const MAX_STEPS: u64 = 2_000_000;

/// 一步在峰值里摊到的字节数。第一百二十九批同一形态单段脚本实测（Linux debug、
/// `--period 5`、读 `VmHWM`）：1,999,995 步涨 92,160 kB − 401 步的 1,280 kB ≈ 47 B/步。
/// 口径是上界：含稳定排序那趟 `len/2` 个 `Step` 的临时块摊销，不是净占用。
pub const BYTES_PER_STEP: u64 = 47;

/// 把步数折成 MB（1 MiB = 1,048,576 B，四舍五入）。只用来把「步」翻成读者有感觉的量级，
/// 不是净占用；`u64::MAX` 也不会溢出（先 saturating 再除）。
pub fn mb_of_steps(steps: u64) -> u64 {
    const MIB: u64 = 1024 * 1024;
    steps.saturating_mul(BYTES_PER_STEP).saturating_add(MIB / 2) / MIB
}

/// 规模超限时的那句话：点名哪一段、它一个人要多少拍、整张计划加起来多少步、折合多少内存。
///
/// 只说步数不够——四百万步对人是没有量感的，读者不知道那是一百多 MB 还是四十 GB。
fn steps_over_note(seg: &str, n_grid: u64, period_ms: u32, span: u64, planned: u64) -> String {
    format!(
        "段 `{seg}` 一个人就要 {n_grid} 拍（{period_ms} ms 一拍、{span} ms 一段），整张计划要排 \
         {planned} 步、按实测约 {BYTES_PER_STEP} B 一步折合约 {} MB，超过上限 {MAX_STEPS} 步\
         （同样折合约 {} MB）：整张计划先在内存里排完才开跑，再多就不是量宽、而是量内存了；\
         把 `--period` 放疏或缩短段长再试",
        mb_of_steps(planned),
        mb_of_steps(MAX_STEPS)
    )
}

/// 一个动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// 把光标挪到屏幕物理像素 `(x, y)`。
    Move { x: i32, y: i32 },
    /// 量一次岛体宽度。
    Sample,
}

/// 时间表里的一步：绝对毫秒 + 属于哪一段 + 做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub at_ms: u64,
    pub seg: Seg,
    pub act: Act,
}

impl Step {
    /// 排序用：同一毫秒先挪光标、再量宽（量的是这一刻挪完之后的样子）。
    fn rank(&self) -> u8 {
        match self.act {
            Act::Move { .. } => 0,
            Act::Sample => 1,
        }
    }
}

/// 编好的时间表。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub windows: Vec<Window>,
    pub from_ms: u64,
    pub to_ms: u64,
}

impl Plan {
    /// 挪几次光标。
    pub fn moves(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| matches!(s.act, Act::Move { .. }))
            .count()
    }

    /// 采几拍。
    pub fn samples(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| matches!(s.act, Act::Sample))
            .count()
    }

    /// 一段话：开跑前打给人看，让他能在动光标之前发现脚本写错了。
    pub fn summary(&self) -> String {
        format!(
            "{} 段 / 挪光标 {} 次 / 采 {} 拍 / {}…{} 绝对毫秒（共 {} ms）",
            self.windows.len(),
            self.moves(),
            self.samples(),
            self.from_ms,
            self.to_ms,
            self.to_ms.saturating_sub(self.from_ms)
        )
    }
}

/// 段内相对毫秒换算成绝对刻度。手写脚本的 `base=` 可以写得很大，加法不许裸加：真跑逮到过
/// `--lead 18446744073709551615` 把整条时间线顶到 64 位上沿，`base + start` 直接 panic（rc 101）。
fn abs_ms(seg: &str, base: u64, rel: u64) -> Result<u64, String> {
    base.checked_add(rel).ok_or_else(|| {
        format!("段 `{seg}` 的 `base=` 加 {rel} ms 超出 64 位刻度：绝对时刻装不下，这一段的时间线不成立")
    })
}

/// 把脚本路径编成时间表。
///
/// 拒绝的四种写法都有具体的坑：周期越界（排不开 / 没分辨率）、缺 `base=`（落不到真钟上）、
/// 段只有一个点（窗口长度为零，`compose` 会按空窗口拒）、两段绝对窗口重叠（各自 `base` 不同，
/// 段内相对不重叠也可能在真钟上撞车 —— 同一拍落进两段，两段判据不同，谁也说不清验的是哪条）。
pub fn plan(paths: &[Path], period_ms: u32) -> Result<Plan, String> {
    if !period_in_range(period_ms) {
        return Err(format!(
            "采样周期 {period_ms} ms 越界：只接受 {MIN_PERIOD_MS}…{MAX_PERIOD_MS} ms"
        ));
    }
    if paths.is_empty() {
        return Err("脚本里一段都没有".to_string());
    }

    let mut windows: Vec<Window> = Vec::new();
    for path in paths {
        if path.base_ms == 0 {
            return Err(format!(
                "段 `{}` 没给 `base=`：驱动真光标要把段内毫秒落到绝对刻度（`GetTickCount64`）上，0 是「没写」不是「零点」",
                path.seg.name()
            ));
        }
        let (start, span) = (path.start_ms(), path.span_ms());
        if span <= start {
            return Err(format!(
                "段 `{}` 只有一个点（{} ms）：窗口长度为零，采不到任何一拍",
                path.seg.name(),
                start
            ));
        }
        windows.push(Window {
            seg: path.seg,
            from_ms: abs_ms(path.seg.name(), path.base_ms, start)?,
            to_ms: abs_ms(path.seg.name(), path.base_ms, span)?,
        });
    }

    let mut sorted = windows.clone();
    sorted.sort_by_key(|w| w.from_ms);
    for pair in sorted.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if b.from_ms < a.to_ms {
            return Err(format!(
                "段 `{}`（{}…{}）与 `{}`（{}…{}）在绝对刻度上重叠：两段的 `base=` 各自不同，段内相对不重叠也可能撞车",
                a.seg.name(),
                a.from_ms,
                a.to_ms,
                b.seg.name(),
                b.from_ms,
                b.to_ms
            ));
        }
    }

    // 规模先算、再铺网格：采样网格一铺开就是「段长 ÷ 周期」拍，脚本里 `t=` 写多长就排
    // 多少。等到排进 `steps` 才发现太大，内存已经吃进去了（4 亿步先 OOM）。
    // 一拍最多带两步（挪光标一次 + 量宽一次），再加上折点，按上限估。
    // 这一趟只算账、不铺网格：前面几段再大也不会先占住内存，超限时一个 `Step` 都没分配。
    // 算出来的总数是上界，顺手拿来一次留够容量，省掉反复扩容。但峰值并不因此下降 ——
    // 第一百二十九批实测 200 万步峰值 92,032 kB，不留容量时是 92,160 kB，两者持平：
    // 大头是下面那趟稳定排序自己的临时缓冲（len/2 个 `Step`，约 30 MB），加上表本身 62 MB。
    let mut planned: u64 = 0;
    for path in paths {
        let (start, span) = (path.start_ms(), path.span_ms());
        let n_grid = (span - start) / u64::from(period_ms) + 1;
        let need = n_grid
            .saturating_mul(2)
            .saturating_add(path.points.len() as u64);
        planned = planned.saturating_add(need);
        if planned > MAX_STEPS {
            return Err(steps_over_note(
                path.seg.name(),
                n_grid,
                period_ms,
                span - start,
                planned,
            ));
        }
    }

    let mut steps: Vec<Step> = Vec::with_capacity(planned as usize);
    for path in paths {
        let (start, span) = (path.start_ms(), path.span_ms());
        let step = u64::from(period_ms);
        let mut when: BTreeSet<u64> = path.points.iter().map(|p| p.at_ms).collect();
        // 采样网格从 `start` 起、按周期走。以前的写法是 `start + k * period`，`span` 一旦
        // 接近 64 位上沿就会溢出（debug 下 panic）；这里改成相对 `start` 的增量，加不动就停。
        let mut off = 0u64;
        while let Some(at) = start.checked_add(off).filter(|t| *t <= span) {
            when.insert(at);
            match off.checked_add(step) {
                Some(next) => off = next,
                None => break,
            }
        }
        for at in when {
            let Some(point) = cursor::point_at(path, at) else {
                return Err(format!(
                    "段 `{}` 的 {} ms 落在折线之外：插值没给位置，不猜",
                    path.seg.name(),
                    at
                ));
            };
            steps.push(Step {
                at_ms: abs_ms(path.seg.name(), path.base_ms, at)?,
                seg: path.seg,
                act: Act::Move {
                    x: point.x,
                    y: point.y,
                },
            });
        }
        let mut off = 0u64;
        while let Some(at) = start.checked_add(off).filter(|t| *t < span) {
            steps.push(Step {
                at_ms: abs_ms(path.seg.name(), path.base_ms, at)?,
                seg: path.seg,
                act: Act::Sample,
            });
            match off.checked_add(step) {
                Some(next) => off = next,
                None => break,
            }
        }
    }
    steps.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then(a.rank().cmp(&b.rank())));

    let from_ms = windows.iter().map(|w| w.from_ms).min().unwrap_or(0);
    let to_ms = windows.iter().map(|w| w.to_ms).max().unwrap_or(0);
    Ok(Plan {
        steps,
        windows,
        from_ms,
        to_ms,
    })
}

/// 桌面那一手：三件事。循环只认这三个动词，所以它在 Linux 上也能整条跑。
pub trait Probe {
    /// 把光标挪到屏幕物理像素 `(x, y)`。
    fn place(&mut self, x: i32, y: i32) -> Result<(), String>;
    /// 量一次岛体宽度（`GetWindowRect` 的右减左）。
    fn width(&mut self) -> Result<u32, String>;
    /// 当前绝对毫秒（`GetTickCount64`，与产品见证同一个计数器）。
    fn now_ms(&mut self) -> u64;
    /// 等到绝对时刻 `at_ms`（已经过了就立刻返回 —— 迟到由调用方判定，不在这里悄悄吞掉）。
    fn sleep_until(&mut self, at_ms: u64);
}

/// 一次采集的账。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub samples: usize,
    pub moves: usize,
    /// 所有动作里最大的迟到。
    pub late_max_ms: u64,
    /// 迟到超过 1 ms 的动作个数 —— 真实定时器分辨率就写在它上面。
    pub late_actions: usize,
}

impl Summary {
    /// 一段话：采完之后打给人看。
    pub fn line(&self) -> String {
        format!(
            "采到 {} 拍 / 挪光标 {} 次 / 最大迟到 {} ms（迟到超过 1 ms 的动作 {} 个）",
            self.samples, self.moves, self.late_max_ms, self.late_actions
        )
    }
}

/// 采集结果：两个文件的正文 + 账。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collected {
    pub beats: String,
    pub windows: String,
    pub summary: Summary,
}

/// 照时间表跑一遍。
///
/// 中止只有一种：某个动作迟到超过 [`LATE_ABORT_MS`]。这时**一个文件都不写**，返回的 `Err`
/// 里点名是第几步、哪一段、迟到多少 —— 部分证据比没有证据更危险，它会被当成一次完整采集。
pub fn run(plan: &Plan, probe: &mut impl Probe) -> Result<Collected, String> {
    if plan.steps.is_empty() {
        return Err("时间表是空的：脚本里没有可执行的动作".to_string());
    }
    let mut beats: Vec<Beat> = Vec::with_capacity(plan.samples());
    let mut summary = Summary::default();
    for (idx, step) in plan.steps.iter().enumerate() {
        probe.sleep_until(step.at_ms);
        let now = probe.now_ms();
        let late = now.saturating_sub(step.at_ms);
        if late > LATE_ABORT_MS {
            return Err(format!(
                "第 {} 步（段 `{}`，计划 {} ms）迟到 {late} ms，超过上限 {LATE_ABORT_MS} ms：\
                 这次采到的曲线已经与脚本声明的窗口错开，一个文件都没写",
                idx + 1,
                step.seg.name(),
                step.at_ms
            ));
        }
        summary.late_max_ms = summary.late_max_ms.max(late);
        if late > 1 {
            summary.late_actions += 1;
        }
        match step.act {
            Act::Move { x, y } => {
                probe
                    .place(x, y)
                    .map_err(|e| format!("第 {} 步挪光标到 ({x}, {y}) 失败：{e}", idx + 1))?;
                summary.moves += 1;
            }
            Act::Sample => {
                let at = probe.now_ms();
                let w = probe
                    .width()
                    .map_err(|e| format!("第 {} 步量宽失败：{e}", idx + 1))?;
                beats.push(Beat { at_ms: at, w });
                summary.samples += 1;
            }
        }
    }
    Ok(Collected {
        beats: render_beats(&beats, plan, &summary),
        windows: render_windows(&plan.windows),
        summary,
    })
}

/// 拍文件正文：`t=<绝对毫秒>\tw=<像素>`，`compose::parse_beats` 直接吃。
pub fn render_beats(beats: &[Beat], plan: &Plan, summary: &Summary) -> String {
    let mut text = format!(
        "# verify-rig collect：{} 段 / 采 {} 拍 / 最大迟到 {} ms；t= 为绝对毫秒（GetTickCount64）\n",
        plan.windows.len(),
        beats.len(),
        summary.late_max_ms
    );
    for beat in beats {
        text.push_str(&format!("t={}\tw={}\n", beat.at_ms, beat.w));
    }
    text
}

/// 窗口文件正文：`seg=<名>\tfrom=<绝对毫秒>\tto=<绝对毫秒>`，`compose::parse_windows` 直接吃。
///
/// 窗口就是脚本声明的段：左闭右开，与采样网格同一套边界（最后一拍落在 `to` 之前一拍上）。
pub fn render_windows(windows: &[Window]) -> String {
    let mut text = String::from("# verify-rig collect：段窗口（左闭右开，绝对毫秒）\n");
    for w in windows {
        text.push_str(&format!(
            "seg={}\tfrom={}\tto={}\n",
            w.seg.name(),
            w.from_ms,
            w.to_ms
        ));
    }
    text
}

/// Windows 上的真探针：`SetCursorPos` + `GetWindowRect` + `GetTickCount64`。
///
/// 三件事都不在这里判对错：挪失败就报错中止，量不到宽度就报错中止，迟到由 [`run`] 判。
/// 这一层不做重试 —— 「挪了三次才挪到」若被悄悄吞掉，几何对账会把采集器的抖动记到产品账上。
#[cfg(windows)]
pub struct DesktopProbe {
    hwnd: windows_sys::Win32::Foundation::HWND,
}

#[cfg(windows)]
impl DesktopProbe {
    /// 绑定到一个已经找到的岛体窗口。
    pub fn new(hwnd: windows_sys::Win32::Foundation::HWND) -> Self {
        Self { hwnd }
    }
}

#[cfg(windows)]
impl Probe for DesktopProbe {
    fn place(&mut self, x: i32, y: i32) -> Result<(), String> {
        use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;
        let ok = unsafe { SetCursorPos(x, y) };
        if ok == 0 {
            return Err(format!("SetCursorPos({x}, {y}) 返回 0"));
        }
        Ok(())
    }

    fn width(&mut self) -> Result<u32, String> {
        match unsafe { crate::evidence::window_width(self.hwnd) } {
            Some(w) if w > 0 => Ok(w as u32),
            Some(w) => Err(format!("GetWindowRect 给出宽度 {w}：窗口被折成了零宽")),
            None => Err("GetWindowRect 失败：窗口可能已经销毁".to_string()),
        }
    }

    fn now_ms(&mut self) -> u64 {
        crate::evidence::now_ms()
    }

    fn sleep_until(&mut self, at_ms: u64) {
        // 1 ms 睡到点：Windows 默认定时器分辨率 15.6 ms，这里必然有几毫秒的过冲，
        // 迟到由 `run` 记在账上（`late_max_ms`），不假装准时。
        while crate::evidence::now_ms() < at_ms {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose;
    use crate::cursor::{Path, Point, Rect};
    use crate::timing::{self, ISLAND_EXPAND_W, ISLAND_REST_W};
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

    fn times_of(plan: &Plan, want: fn(&Act) -> bool) -> Vec<u64> {
        plan.steps
            .iter()
            .filter(|s| want(&s.act))
            .map(|s| s.at_ms)
            .collect()
    }

    /// 假岛：指针进去停留超过悬停门槛才开始涨，`RAMP` 毫秒涨满 288 px；离开立刻回 192
    /// （收回那半段本模块不管，`timing` 自己判）。
    const HOVER_DELAY: u64 = 200;
    const RAMP: u64 = 200;

    struct Fake {
        now: u64,
        lag: u64,
        rect: Rect,
        entered: Option<u64>,
        widths: Vec<u32>,
    }

    impl Fake {
        fn new(lag: u64) -> Self {
            Self {
                now: 900,
                lag,
                rect: rect(),
                entered: None,
                widths: Vec::new(),
            }
        }
    }

    impl Probe for Fake {
        fn place(&mut self, x: i32, y: i32) -> Result<(), String> {
            let inside = self.rect.contains(x, y);
            match (inside, self.entered) {
                (true, None) => self.entered = Some(self.now),
                (false, Some(_)) => self.entered = None,
                _ => {}
            }
            Ok(())
        }

        fn width(&mut self) -> Result<u32, String> {
            let w = match self.entered {
                None => ISLAND_REST_W,
                Some(t) => {
                    let d = self.now.saturating_sub(t);
                    if d < HOVER_DELAY {
                        ISLAND_REST_W
                    } else {
                        let ramp = (d - HOVER_DELAY).min(RAMP) as u32;
                        ISLAND_REST_W + ramp * (ISLAND_EXPAND_W - ISLAND_REST_W) / RAMP as u32
                    }
                }
            };
            self.widths.push(w);
            Ok(w)
        }

        fn now_ms(&mut self) -> u64 {
            self.now
        }

        fn sleep_until(&mut self, at_ms: u64) {
            // 只有真要睡的时候才晚 —— 已经过了的时刻立刻返回，不把上一次的迟到累加进来。
            if at_ms > self.now {
                self.now = at_ms + self.lag;
            }
        }
    }

    #[test]
    fn 周期越界要报错() {
        let p = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        for bad in [0, 4, 1_001] {
            let err = plan(std::slice::from_ref(&p), bad).expect_err("该拒");
            assert!(err.contains("周期"), "{err}");
        }
    }

    #[test]
    fn 基线顶到上沿时编表报错而不崩() {
        // 手写脚本能把 `base=` 写到 64 位上沿；`--lead` 平移也可能把整条时间线推到那里。
        // 以前是裸加，debug 下直接 `attempt to add with overflow`（rc 101）。
        let p = path(
            Seg::Expand,
            u64::MAX - 100,
            &[(0, 1900, 10), (520, 960, 10)],
        );
        let err = plan(&[p], 25).expect_err("该拒");
        assert!(err.contains("超出 64 位刻度"), "{err}");
        assert!(err.contains("expand"), "要点名哪一段：{err}");
    }

    #[test]
    fn 没给基线的段要报错() {
        let p = path(Seg::Expand, 0, &[(0, 1900, 10), (100, 960, 10)]);
        let err = plan(&[p], 25).expect_err("该拒");
        assert!(err.contains("base="), "{err}");
    }

    #[test]
    fn 只有一个点的段要报错() {
        let p = path(Seg::Expand, 1_000, &[(0, 960, 10)]);
        let err = plan(&[p], 25).expect_err("该拒");
        assert!(err.contains("只有一个点"), "{err}");
    }

    #[test]
    fn 绝对刻度上重叠的段要报错() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (500, 960, 10)]);
        let b = path(Seg::Sweep, 1_200, &[(0, 1900, 10), (100, 960, 10)]);
        let err = plan(&[a, b], 25).expect_err("该拒");
        assert!(err.contains("重叠"), "{err}");
    }

    #[test]
    fn 拍按周期排到窗口终点之前() {
        let p = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let got = plan(&[p], 25).expect("编表");
        assert_eq!(
            times_of(&got, |a| matches!(a, Act::Sample)),
            vec![1_000, 1_025, 1_050, 1_075],
            "左闭右开：1100 那一拍落在窗口外，不许采"
        );
        assert_eq!(got.windows.len(), 1);
        assert_eq!(got.windows[0].from_ms, 1_000);
        assert_eq!(got.windows[0].to_ms, 1_100);
    }

    #[test]
    fn 段首不是零就从段首起排() {
        let p = path(Seg::Sweep, 5_000, &[(100, 1900, 10), (200, 960, 10)]);
        let got = plan(&[p], 25).expect("编表");
        assert_eq!(
            times_of(&got, |a| matches!(a, Act::Sample)),
            vec![5_100, 5_125, 5_150, 5_175]
        );
        assert_eq!(got.windows[0].from_ms, 5_100, "窗口从段首起，不从 0 起");
    }

    #[test]
    fn 同一毫秒先挪光标再量宽() {
        let p = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let got = plan(&[p], 25).expect("编表");
        assert!(
            matches!(got.steps[0].act, Act::Move { .. }),
            "{:?}",
            got.steps[0]
        );
        assert!(
            matches!(got.steps[1].act, Act::Sample),
            "{:?}",
            got.steps[1]
        );
        assert_eq!(got.steps[0].at_ms, got.steps[1].at_ms);
    }

    #[test]
    fn 脚本拐点也进移动表() {
        let p = path(
            Seg::Sweep,
            1_000,
            &[(0, 1900, 10), (40, 960, 10), (80, 1900, 10)],
        );
        let got = plan(&[p], 25).expect("编表");
        let moves = times_of(&got, |a| matches!(a, Act::Move { .. }));
        assert_eq!(
            moves,
            vec![1_000, 1_025, 1_040, 1_050, 1_075, 1_080],
            "网格 0/25/50/75 加拐点 40/80：漏掉拐点，指针就没走到折返处"
        );
    }

    #[test]
    fn 时刻取真钟不取计划表() {
        let p = path(Seg::Expand, 1_000, &[(0, 1900, 10), (100, 960, 10)]);
        let pl = plan(&[p], 25).expect("编表");
        let mut probe = Fake::new(6);
        let got = run(&pl, &mut probe).expect("跑完");
        let beats = compose::parse_beats(&got.beats).expect("回读");
        let at: Vec<u64> = beats.iter().map(|b| b.at_ms).collect();
        assert_eq!(
            at,
            vec![1_006, 1_031, 1_056, 1_081],
            "每一拍晚 6 ms 就写晚 6 ms"
        );
        assert_eq!(got.summary.late_max_ms, 6);
        assert_eq!(
            got.summary.late_actions,
            pl.steps.len(),
            "每个动作都迟到 6 ms，一个都不许算准时"
        );
    }

    #[test]
    fn 迟到超过两拍就中止且不产出文件() {
        let p = path(Seg::Expand, 1_000, &[(0, 1900, 10), (500, 960, 10)]);
        let pl = plan(&[p], 25).expect("编表");
        let mut probe = Fake::new(LATE_ABORT_MS + 1);
        let err = run(&pl, &mut probe).expect_err("该中止");
        assert!(err.contains("迟到"), "{err}");
        assert!(err.contains("一个文件都没写"), "{err}");
        assert!(err.contains("expand"), "要点名哪一段：{err}");
    }

    #[test]
    fn 采到的宽度按拍序如实落地() {
        let p = path(
            Seg::Expand,
            1_000,
            &[(0, 1900, 10), (40, 960, 10), (500, 960, 18)],
        );
        let pl = plan(&[p], 25).expect("编表");
        let mut probe = Fake::new(0);
        let got = run(&pl, &mut probe).expect("跑完");
        let beats = compose::parse_beats(&got.beats).expect("回读");
        assert_eq!(beats.len(), got.summary.samples);
        assert_eq!(beats[0].w, ISLAND_REST_W, "还没进岛");
        assert_eq!(
            beats.iter().map(|b| b.w).max(),
            Some(ISLAND_EXPAND_W),
            "停够久该涨满"
        );
        assert!(
            !beats.windows(2).any(|w| w[0].at_ms > w[1].at_ms),
            "时刻必须单调，判官按行序读"
        );
        assert_eq!(probe.widths, beats.iter().map(|b| b.w).collect::<Vec<_>>());
    }

    #[test]
    fn 落盘的两种文本都能被原样回读() {
        let a = path(Seg::Expand, 1_000, &[(0, 1900, 10), (520, 960, 10)]);
        let b = path(
            Seg::Sweep,
            5_000,
            &[(0, 1900, 10), (25, 960, 10), (50, 1900, 10)],
        );
        let pl = plan(&[a, b], 25).expect("编表");
        let mut probe = Fake::new(0);
        let got = run(&pl, &mut probe).expect("跑完");
        let beats = compose::parse_beats(&got.beats).expect("拍能回读");
        assert_eq!(beats.len(), pl.samples());
        let windows = compose::parse_windows(&got.windows).expect("窗口能回读");
        assert_eq!(windows, pl.windows, "回读的窗口要与编表时一模一样");
        assert!(
            got.beats.starts_with('#'),
            "首行是注释，compose 会跳过：{}",
            got.beats
        );
    }

    #[test]
    fn 端到端_脚本采集合成再判定() {
        let expand = path(
            Seg::Expand,
            1_000,
            &[(0, 1900, 10), (40, 960, 10), (500, 960, 18)],
        );
        let sweep = path(
            Seg::Sweep,
            5_000,
            &[(0, 1900, 10), (25, 960, 10), (50, 1900, 10)],
        );
        let pl = plan(&[expand, sweep], 25).expect("编表");
        let mut probe = Fake::new(0);
        let collected = run(&pl, &mut probe).expect("跑完");
        let beats = compose::parse_beats(&collected.beats).expect("拍能回读");
        let witness = vec![
            Line::new(1_040, Witness::Enter),
            Line::new(5_008, Witness::Enter),
            Line::new(5_035, Witness::Leave),
        ];
        let composed = compose::compose(&beats, &witness, &pl.windows, None).expect("合成");
        let tracks = timing::tracks(&composed.text).expect("采样文本能解");
        let ex = tracks
            .iter()
            .find(|t| t.seg() == Some(Seg::Expand))
            .expect("展开段");
        assert!(
            timing::expand_track_verdict(ex, timing::Widths::base()).is_pass(),
            "停够久该在预算内到宽 480：{}",
            composed.text
        );
        let sw = tracks
            .iter()
            .find(|t| t.seg() == Some(Seg::Sweep))
            .expect("划过段");
        assert!(
            timing::sweep_verdict(sw, timing::Widths::base()).is_pass(),
            "停留 27 ms 划过，宽度一次没越过静息宽：{}",
            composed.text
        );
    }

    #[test]
    fn 段长除以周期超过上限就当场拒_不铺网格() {
        // 一段 10,000,000 ms、周期 5 ms：网格 2,000,001 拍、要排 4,000,002 步。
        // 这道闸必须排在铺网格之前，否则拒绝之前先把 400 万步排进内存。
        let long = path(Seg::Expand, 1_000, &[(0, 624, 18), (10_000_000, 864, 18)]);
        let err = plan(&[long], 5).expect_err("超上限该拒");
        assert!(err.contains("超过上限"), "要点名上限：{err}");
        assert!(err.contains("2000000"), "要把上限数写出来：{err}");
        assert!(err.contains("段 `expand`"), "要点名哪一段：{err}");
        assert!(err.contains("2000001 拍"), "要说它一个人要多少拍：{err}");
        assert!(err.contains("`--period` 放疏或缩短段长"), "要给退路：{err}");
    }

    #[test]
    fn 前面几段大但各自在限内_累计超了也当场拒() {
        // 第一段 4,749,985 ms ÷ 5 ms = 949,998 拍、要 1,899,998 步 —— 它一个人没超上限；
        // 第二段再要 200,004 步，累计 2,100,002 步。超的是合计，点名的是把它推过去的那一段。
        // 算账这一趟不铺网格，所以头一段那 190 万步一步都没分配就拒了（第一百二十九批前的
        // 写法是先铺前一段、再在第二段上发现超限，拒绝时手上已经占着 60 MB）。
        let first = path(Seg::Expand, 1_000, &[(0, 624, 18), (4_749_985, 864, 18)]);
        let second = path(Seg::Sweep, 4_751_000, &[(0, 624, 18), (500_000, 864, 18)]);
        let err = plan(&[first, second], 5).expect_err("累计超上限该拒");
        assert!(
            err.contains("段 `sweep`"),
            "要点名把它推过去的那一段：{err}"
        );
        assert!(err.contains("100001 拍"), "要说这一段自己多少拍：{err}");
        assert!(err.contains("2100002 步"), "报的必须是累计步数：{err}");
    }

    #[test]
    fn 规模在限内照常编表() {
        // 100,000 ms ÷ 5 ms = 20,001 拍、约 40,002 步，离上限还远。
        let not_so_long = path(Seg::Expand, 1_000, &[(0, 624, 18), (100_000, 864, 18)]);
        let pl = plan(&[not_so_long], 5).expect("限内该编得出来");
        assert_eq!(pl.windows.len(), 1);
        assert!(pl.steps.len() > 40_000, "步数 {}", pl.steps.len());
        assert!((pl.steps.len() as u64) <= MAX_STEPS);
    }

    #[test]
    fn 内存折算按实测四十七字节一步() {
        // 上限那一档：2,000,000 × 47 B = 94,000,000 B ≈ 89.6 MiB，四舍五入 90 —— 与
        // 第一百二十九批量的 92,160 kB（90 MB）对得上。
        assert_eq!(mb_of_steps(MAX_STEPS), 90);
        assert_eq!(mb_of_steps(4_000_002), 179);
        // 小数目不能瞎凑成一 MB：1,000 步才 47 kB，折算是 0。
        assert_eq!(mb_of_steps(1_000), 0);
        assert_eq!(mb_of_steps(0), 0);
        // 顶到 64 位上沿也不许溢出：先饱和再除。
        assert!(mb_of_steps(u64::MAX) > 0);
    }

    #[test]
    fn 规模超限文案点名段名拍数与上限() {
        let note = steps_over_note("sweep", 2_000_001, 5, 10_000_000, 4_000_002);
        for want in [
            "段 `sweep`",
            "2000001 拍",
            "5 ms 一拍",
            "10000000 ms 一段",
            "4000002 步",
            "2000000 步",
            "47 B",
            "约 179 MB",
            "约 90 MB",
        ] {
            assert!(note.contains(want), "缺 {want}：{note}");
        }
    }
}
