//! 移植自 Renly1994/xiaotang-daozai (MIT) — `src/app.rs`、`src/anim.rs`、`src/model.rs`
//!
//! 灵动岛的**纯状态机 + 布局**：收 / 放两态、收放进度 0..1、内容槽（媒体 / 音量 / 通知）、
//! 尺寸插值。本模块不含任何 Win32 调用，可在 Linux 上编译跑单测；窗口承载与鼠标交互在
//! `bins/isled/src/island.rs`。
//!
//! 收放动画曲线与时长照抄上游：每条常量都在注释里写明上游文件、行号与原值。

use crate::tokens;

// ---------------------------------------------------------------------------
// 上游常量（移植清单）
// ---------------------------------------------------------------------------

/// 上游 `src/app.rs:107` —— 指针离开后等待多久才开始收起（秒），原值 `0.12`。
pub const LEAVE_DELAY_S: f64 = 0.12;
/// 上游 `src/app.rs:109` —— 悬停微胀系数 `(宽, 高)`，原值 `(1.075, 1.13)`。
pub const SWELL: (f32, f32) = (1.075, 1.13);
/// 上游 `src/app.rs:111` —— 展开宽度弹簧 `(刚度 k, 阻尼比 ζ)`，原值 `(330.0, 0.70)`。
pub const OPEN_W: (f32, f32) = (330.0, 0.70);
/// 上游 `src/app.rs:112` —— 展开高度弹簧 `(刚度, 阻尼比)`，原值 `(290.0, 0.74)`。
pub const OPEN_H: (f32, f32) = (290.0, 0.74);
/// 上游 `src/app.rs:114` —— 收起弹簧 `(刚度, 阻尼比)`，原值 `(620.0, 1.0)`（临界阻尼）。
pub const CLOSE: (f32, f32) = (620.0, 1.0);
/// 上游 `src/app.rs:115` —— 悬停微胀弹簧 `(刚度, 阻尼比)`，原值 `(420.0, 0.8)`。
pub const SWELL_K: (f32, f32) = (420.0, 0.8);
/// 上游 `src/model.rs:891` —— `ExpandSpeed::Standard` / 非极简的悬停意图延迟（秒），原值 `0.20`。
pub const HOVER_DELAY_S: f64 = 0.20;
/// 上游 `src/model.rs:901` —— `ExpandSpeed::Standard` 动效倍率，原值 `1.0`。
pub const MOTION_RATE: f32 = 1.0;
/// 上游 `src/app.rs:117` —— 内容翻页时长（秒），原值 `0.34`。
pub const PAGE_TURN_DURATION_S: f32 = 0.34;

/// 上游 `src/anim.rs:37` —— 单步 dt 上限（秒），原值 `0.1`。
const SPRING_DT_MAX: f32 = 0.1;
/// 上游 `src/anim.rs:38` —— 子步频率（Hz），原值 `480.0`。
const SPRING_SUBSTEP_HZ: f32 = 480.0;
/// 上游 `src/anim.rs:49` —— 静止判定位置容差（相对 scale），原值 `0.002`。
const REST_POS_EPS: f32 = 0.002;
/// 上游 `src/anim.rs:49` —— 静止判定速度容差（相对 scale），原值 `0.02`。
const REST_VEL_EPS: f32 = 0.02;

// ---------------------------------------------------------------------------
// 弹簧（移植自上游 `src/anim.rs:6-51`）
// ---------------------------------------------------------------------------

/// 二阶阻尼弹簧 `x'' = -k(x - target) - c·x'`，半隐式欧拉 + 子步长积分。
///
/// 上游 `Spring`（`src/anim.rs:8`）；这里只把字段名换成 `x`/`v`，积分与静止判定原样照搬。
#[derive(Clone, Copy, Debug)]
pub struct IslandSpring {
    pub x: f32,
    pub v: f32,
    pub target: f32,
    k: f32,
    c: f32,
}

impl IslandSpring {
    /// `stiffness` = k，`zeta` = 阻尼比（<1 有过冲，=1 临界阻尼）。
    /// 上游 `src/anim.rs:18` `Spring::new`。
    pub fn new(value: f32, stiffness: f32, zeta: f32) -> Self {
        let mut s = Self {
            x: value,
            v: 0.0,
            target: value,
            k: 0.0,
            c: 0.0,
        };
        s.tune(stiffness, zeta);
        s
    }

    /// 改刚度 / 阻尼比（阻尼比 → 阻尼系数 `c = 2ζ√k`）。上游 `src/anim.rs:24` `tune`。
    pub fn tune(&mut self, stiffness: f32, zeta: f32) {
        self.k = stiffness;
        self.c = 2.0 * zeta * stiffness.sqrt();
    }

    /// 直接落到某值（ reduced motion / QA 冻结时用）。上游 `src/anim.rs:29` `snap`。
    pub fn snap(&mut self, value: f32) {
        self.x = value;
        self.target = value;
        self.v = 0.0;
    }

    /// 只改目标，保留当前位置与速度。
    pub fn settle(&mut self, target: f32) {
        self.target = target;
    }

    /// 推进一帧。上游 `src/anim.rs:35` `step`：dt 限幅 0..0.1，子步 ≤ 1/480 s。
    pub fn step(&mut self, dt_s: f32) {
        let dt = if dt_s.is_finite() {
            dt_s.clamp(0.0, SPRING_DT_MAX)
        } else {
            0.0
        };
        if dt <= 0.0 || !self.target.is_finite() {
            return;
        }
        let n = (dt * SPRING_SUBSTEP_HZ).ceil().max(1.0) as usize;
        let h = dt / n as f32;
        for _ in 0..n {
            let a = -self.k * (self.x - self.target) - self.c * self.v;
            self.v += a * h;
            self.x += self.v * h;
        }
        if !self.x.is_finite() || !self.v.is_finite() {
            self.x = self.target;
            self.v = 0.0;
        }
    }

    /// 相对 `scale` 足够接近目标且几乎静止。上游 `src/anim.rs:48` `settled`。
    pub fn settled(&self, scale: f32) -> bool {
        let s = scale.max(0.001);
        (self.x - self.target).abs() < REST_POS_EPS * s && self.v.abs() < REST_VEL_EPS * s
    }
}

// ---------------------------------------------------------------------------
// 内容槽
// ---------------------------------------------------------------------------

/// 当前展示的内容页：点击循环 媒体 → 音量 → 通知 → 媒体。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Media,
    Volume,
    Notice,
}

impl Slot {
    pub const ALL: [Slot; 3] = [Slot::Media, Slot::Volume, Slot::Notice];

    /// 上游 `src/app.rs:2089` `expand_page` 的循环语义：下一页。
    pub fn next(self) -> Self {
        match self {
            Slot::Media => Slot::Volume,
            Slot::Volume => Slot::Notice,
            Slot::Notice => Slot::Media,
        }
    }

    /// 收起态胶囊里显示的短标签（中文，跟随 token 色板，不另造配色）。
    pub fn label(self) -> &'static str {
        match self {
            Slot::Media => "音乐",
            Slot::Volume => "音量",
            Slot::Notice => "通知",
        }
    }
}

/// 岛内容快照：媒体标题 / 副标题 / 进度、音量（拿不到为 `None`）、通知文本。
#[derive(Clone, Debug, Default)]
pub struct IslandContent {
    pub media_title: String,
    pub media_subtitle: String,
    /// 媒体进度 0..1；拿不到就置 0，绘制时进度条留空。
    pub media_progress: f32,
    /// 主音量百分比 0..100；`None` 表示音频接口不可用（显示"音量不可用"）。
    pub volume_percent: Option<u32>,
    pub muted: bool,
    pub notice: String,
}

impl IslandContent {
    /// 取当前页的主 / 副标题。**任何槽位都不许返回空文案**：缺数据时给占位句。
    pub fn active_lines(&self, slot: Slot) -> (String, String) {
        match slot {
            Slot::Media => {
                let title = if self.media_title.trim().is_empty() {
                    "无播放中的媒体".to_string()
                } else {
                    self.media_title.trim().to_string()
                };
                let subtitle = if self.media_subtitle.trim().is_empty() {
                    "前台窗口未识别".to_string()
                } else {
                    self.media_subtitle.trim().to_string()
                };
                (title, subtitle)
            }
            Slot::Volume => match self.volume_percent {
                Some(v) => (
                    format!("音量 {v}%"),
                    if self.muted {
                        "已静音"
                    } else {
                        "系统输出"
                    }
                    .to_string(),
                ),
                None => ("音量不可用".to_string(), "音频接口未取到".to_string()),
            },
            Slot::Notice => {
                let title = if self.notice.trim().is_empty() {
                    "暂无通知".to_string()
                } else {
                    self.notice.trim().to_string()
                };
                (title, "通知占位".to_string())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 布局度量（走 tokens 口径）
// ---------------------------------------------------------------------------

/// 岛的 DIP 度量：高 48、收起宽 128、展开宽 320、上限 360、内边距 10、圆角 24。
///
/// 数值来自 `tokens::size::ISLAND_*`（设计稿 `design/tokens.md` §6.3.2：胶囊 128×48、
/// 圆角 24；展开 320 / 多任务 360；内边距 10，展开 16）。
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub height_dip: f32,
    pub collapsed_w_dip: f32,
    pub expanded_w_dip: f32,
    pub max_w_dip: f32,
    pub pad_dip: f32,
    pub radius_dip: f32,
}

impl Metrics {
    pub fn tokens() -> Self {
        Self {
            height_dip: tokens::size::ISLAND_H as f32,
            collapsed_w_dip: tokens::size::ISLAND_W as f32,
            expanded_w_dip: tokens::size::ISLAND_W_EXPANDED as f32,
            max_w_dip: tokens::size::ISLAND_W_MULTI as f32,
            pad_dip: tokens::size::ISLAND_PAD as f32,
            radius_dip: tokens::size::ISLAND_RADIUS as f32,
        }
    }
}

/// 一帧的布局结果（DIP）。
#[derive(Clone, Copy, Debug)]
pub struct IslandLayout {
    pub width_dip: f32,
    pub height_dip: f32,
    /// 收放进度 0..1（0 = 收起，1 = 展开）。
    pub progress: f32,
    pub expanded: bool,
}

// ---------------------------------------------------------------------------
// 状态机
// ---------------------------------------------------------------------------

/// 收 / 放两态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Collapsed,
    Expanded,
}

/// 灵动岛状态机。时钟由调用方喂入（秒），不依赖任何平台时间源。
pub struct IslandState {
    metrics: Metrics,
    /// 是否处于展开过程 / 展开态（上游 `App.open`，`src/app.rs:2683`）。
    open: bool,
    /// 指针进入的时刻（`None` = 不在岛上）；悬停意图延迟见 [`HOVER_DELAY_S`]。
    hover_since: Option<f64>,
    /// 指针离开的时刻（`None` = 未离开）；收起延迟见 [`LEAVE_DELAY_S`]。
    leave_since: Option<f64>,
    width: IslandSpring,
    height: IslandSpring,
    slot: Slot,
    content: IslandContent,
    reduced_motion: bool,
    /// 悬停意图延迟（秒）。来自 [`EngineParams::hover_delay_s`]，**不在这里写死**。
    hover_delay_s: f64,
    /// 指针离开后的收起延迟（秒）。来自 [`EngineParams::leave_delay_s`]。
    leave_delay_s: f64,
}

impl IslandState {
    pub fn new(metrics: Metrics, reduced_motion: bool) -> Self {
        let collapsed = metrics.collapsed_w_dip;
        Self {
            metrics,
            open: false,
            hover_since: None,
            leave_since: None,
            width: IslandSpring::new(collapsed, CLOSE.0, CLOSE.1),
            height: IslandSpring::new(metrics.height_dip, CLOSE.0, CLOSE.1),
            slot: Slot::Media,
            content: IslandContent::default(),
            reduced_motion,
            hover_delay_s: HOVER_DELAY_S,
            leave_delay_s: LEAVE_DELAY_S,
        }
    }

    /// 换掉悬停 / 离开延迟（引擎把 [`EngineParams`] 灌进来时用）。
    pub fn set_delays(&mut self, hover_s: f64, leave_s: f64) {
        if hover_s.is_finite() && hover_s >= 0.0 {
            self.hover_delay_s = hover_s;
        }
        if leave_s.is_finite() && leave_s >= 0.0 {
            self.leave_delay_s = leave_s;
        }
    }

    /// 当前悬停意图延迟（秒）。
    pub fn hover_delay_s(&self) -> f64 {
        self.hover_delay_s
    }

    /// 当前收起延迟（秒）。
    pub fn leave_delay_s(&self) -> f64 {
        self.leave_delay_s
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    pub fn slot(&self) -> Slot {
        self.slot
    }

    pub fn content(&self) -> &IslandContent {
        &self.content
    }

    pub fn set_content(&mut self, content: IslandContent) {
        self.content = content;
    }

    /// 指针移入。上游 `src/app.rs:4383` 悬停意图登记。
    pub fn enter_hover(&mut self, now: f64) {
        if self.hover_since.is_none() {
            self.hover_since = Some(now);
        }
        self.leave_since = None;
    }

    /// 指针移出。上游 `src/app.rs:4392` 离开登记；收起延迟由 [`LEAVE_DELAY_S`] 控制。
    pub fn leave_hover(&mut self, now: f64) {
        if self.hover_since.is_some() {
            self.hover_since = None;
            self.leave_since = Some(now);
        }
    }

    /// 点击：切一屏内容（媒体 → 音量 → 通知 循环）。上游 `src/app.rs:2089`。
    pub fn cycle_slot(&mut self) {
        self.slot = self.slot.next();
    }

    /// QA 冻结态：`ISLEDESK_ISLAND_FORCE=expanded|collapsed`。直接落到目标尺寸，不动画。
    pub fn force(&mut self, phase: Phase) {
        match phase {
            Phase::Expanded => {
                self.open = true;
                self.hover_since = None;
                self.leave_since = None;
                self.width.tune(OPEN_W.0, OPEN_W.1);
                self.height.tune(OPEN_H.0, OPEN_H.1);
                self.width.settle(self.metrics.expanded_w_dip);
                self.height.settle(self.metrics.height_dip);
                self.width.snap(self.width.target);
                self.height.snap(self.height.target);
            }
            Phase::Collapsed => {
                self.open = false;
                self.hover_since = None;
                self.leave_since = None;
                self.width.tune(CLOSE.0, CLOSE.1);
                self.height.tune(CLOSE.0, CLOSE.1);
                self.width.settle(self.metrics.collapsed_w_dip);
                self.height.settle(self.metrics.height_dip);
                self.width.snap(self.width.target);
                self.height.snap(self.height.target);
            }
        }
    }

    /// 推进一帧。`now` 为单调时钟秒，`dt_s` 为距上一帧的秒数。
    ///
    /// 收放判定移植上游 `App.morph`（`src/app.rs:4362`）：
    /// · 悬停意图达成 → 展开弹簧（欠阻尼，末段约 5% 过冲）；
    /// · 移出 → 临界阻尼收回；离开后 [`LEAVE_DELAY_S`] 内回来不收。
    pub fn update(&mut self, now: f64, dt_s: f32) {
        let intent =
            self.hover_since.is_some() && now - self.hover_since.unwrap() >= self.hover_delay_s;

        if intent {
            self.leave_since = None;
            if !self.open {
                // 刚达成悬停意图：切入展开弹簧（上游 `src/app.rs:4384`  tune_opening）。
                self.open = true;
                self.width.tune(OPEN_W.0, OPEN_W.1);
                self.height.tune(OPEN_H.0, OPEN_H.1);
            }
            self.width.settle(self.metrics.expanded_w_dip);
            self.height.settle(self.metrics.height_dip);
        } else if self.open {
            // 已展开但悬停意图还没达成（刚回来 / 还没停够）：指针在岛上就不收。
            let hovering = self.hover_since.is_some();
            let leave_elapsed = self.leave_since.map(|t| now - t);
            let close_now = !hovering
                && leave_elapsed
                    .map(|d| d >= self.leave_delay_s)
                    .unwrap_or(true);
            if close_now {
                // 临界阻尼收回（上游 `src/app.rs:4395` tune_closing）。
                self.open = false;
                self.width.tune(CLOSE.0, CLOSE.1);
                self.height.tune(CLOSE.0, CLOSE.1);
            }
            let target_w = if self.open {
                self.metrics.expanded_w_dip
            } else {
                self.metrics.collapsed_w_dip
            };
            self.width.settle(target_w);
            self.height.settle(self.metrics.height_dip);
        } else {
            self.width.settle(self.metrics.collapsed_w_dip);
            self.height.settle(self.metrics.height_dip);
        }

        let dt = if self.reduced_motion { 0.0 } else { dt_s };
        self.width.step(dt);
        self.height.step(dt);
        if self.reduced_motion {
            self.width.snap(self.width.target);
            self.height.snap(self.height.target);
        }
    }

    /// 当前布局（DIP）。宽度夹在收起宽与多任务上限之间。
    pub fn layout(&self) -> IslandLayout {
        let collapsed = self.metrics.collapsed_w_dip;
        let expanded = self.metrics.expanded_w_dip;
        let progress = if (expanded - collapsed).abs() < 1e-6 {
            0.0
        } else {
            ((self.width.x - collapsed) / (expanded - collapsed)).clamp(0.0, 1.0)
        };
        let width = self
            .width
            .x
            .clamp(collapsed.min(expanded), self.metrics.max_w_dip);
        IslandLayout {
            width_dip: width,
            height_dip: self.height.x,
            progress,
            expanded: self.open,
        }
    }

    pub fn phase(&self) -> Phase {
        if self.open {
            Phase::Expanded
        } else {
            Phase::Collapsed
        }
    }
}

// ---------------------------------------------------------------------------
// 可切换引擎（ADR-011：默认岛仔引擎，Muelle 引擎留位、不进 MVP）
// ---------------------------------------------------------------------------

/// 一帧的形态结果，比 [`IslandLayout`] 少一层字段名转换，语义等价。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IslandPose {
    /// 当前宽度（DIP）
    pub width_dip: f32,
    /// 当前高度（DIP）
    pub height_dip: f32,
    /// 收放进度 0..1（0 = 收起，1 = 展开）
    pub progress: f32,
    /// 逻辑上是否处于展开态（动画途中也是 `true`）
    pub open: bool,
}

impl IslandPose {
    /// 收起态的静止形态（给定参数）。
    pub fn collapsed(params: &EngineParams) -> Self {
        Self {
            width_dip: params.width_closed_dip,
            height_dip: params.height_dip,
            progress: 0.0,
            open: false,
        }
    }
}

impl From<IslandLayout> for IslandPose {
    fn from(l: IslandLayout) -> Self {
        Self {
            width_dip: l.width_dip,
            height_dip: l.height_dip,
            progress: l.progress,
            open: l.expanded,
        }
    }
}

/// 引擎参数：**全部来自 tokens / 配置**，引擎内部不写死任何数字。
///
/// 几何（宽/高/内边距/圆角）取自 `tokens::size::ISLAND_*`；时间与弹簧常数取自
/// 本模块顶部的移植清单（都写了上游文件与行号）。上层可以把 `components.toml` /
/// 配置里的值盖进来再交给引擎，引擎自己不读配置文件、也不问“我该不该存在”。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineParams {
    /// 展开时长（毫秒）。固定时长引擎（Muelle）与无动画回退用；岛仔引擎走弹簧，不看它。
    pub expand_ms: f32,
    /// 悬停意图延迟（秒）：指针停够这么久才展开。
    pub hover_delay_s: f64,
    /// 离开延迟（秒）：指针离开后这么久内回来就不收起。
    pub leave_delay_s: f64,
    /// 展开宽度（DIP）
    pub width_open_dip: f32,
    /// 收起宽度（DIP）
    pub width_closed_dip: f32,
    /// 高度（DIP）
    pub height_dip: f32,
    /// 宽度上限（DIP，多任务态）
    pub width_max_dip: f32,
    /// 内边距（DIP）
    pub pad_dip: f32,
    /// 圆角（DIP）
    pub radius_dip: f32,
    /// 展开宽度弹簧 `(刚度 k, 阻尼比 ζ)`
    pub open_w: (f32, f32),
    /// 展开高度弹簧
    pub open_h: (f32, f32),
    /// 收起弹簧（临界阻尼）
    pub close: (f32, f32),
    /// 动效倍率（上游 `ExpandSpeed::Standard` = 1.0）
    pub motion_rate: f32,
}

impl EngineParams {
    /// 从 tokens 几何 + 移植清单取一套默认值。
    pub fn tokens() -> Self {
        Self {
            expand_ms: DEFAULT_EXPAND_MS,
            hover_delay_s: HOVER_DELAY_S,
            leave_delay_s: LEAVE_DELAY_S,
            width_open_dip: tokens::size::ISLAND_W_EXPANDED as f32,
            width_closed_dip: tokens::size::ISLAND_W as f32,
            height_dip: tokens::size::ISLAND_H as f32,
            width_max_dip: tokens::size::ISLAND_W_MULTI as f32,
            pad_dip: tokens::size::ISLAND_PAD as f32,
            radius_dip: tokens::size::ISLAND_RADIUS as f32,
            open_w: OPEN_W,
            open_h: OPEN_H,
            close: CLOSE,
            motion_rate: MOTION_RATE,
        }
    }

    /// 覆盖展开时长（毫秒）。
    pub fn with_expand_ms(mut self, ms: f32) -> Self {
        if ms.is_finite() && ms > 0.0 {
            self.expand_ms = ms;
        }
        self
    }

    /// 覆盖悬停 / 离开延迟（秒）。
    pub fn with_delays(mut self, hover_s: f64, leave_s: f64) -> Self {
        if hover_s.is_finite() && hover_s >= 0.0 {
            self.hover_delay_s = hover_s;
        }
        if leave_s.is_finite() && leave_s >= 0.0 {
            self.leave_delay_s = leave_s;
        }
        self
    }

    /// 覆盖展开 / 收起宽度（DIP）。
    pub fn with_widths(mut self, closed_dip: f32, open_dip: f32) -> Self {
        if closed_dip.is_finite() && closed_dip > 0.0 {
            self.width_closed_dip = closed_dip;
        }
        if open_dip.is_finite() && open_dip > 0.0 {
            self.width_open_dip = open_dip;
        }
        self
    }

    /// 这套参数对应的 [`Metrics`]。
    pub fn metrics(&self) -> Metrics {
        Metrics {
            height_dip: self.height_dip,
            collapsed_w_dip: self.width_closed_dip,
            expanded_w_dip: self.width_open_dip,
            max_w_dip: self.width_max_dip.max(self.width_open_dip),
            pad_dip: self.pad_dip,
            radius_dip: self.radius_dip,
        }
    }
}

impl Default for EngineParams {
    fn default() -> Self {
        Self::tokens()
    }
}

/// 默认展开时长（毫秒）。Muelle 引擎 / 无动画回退用；岛仔引擎不读。
pub const DEFAULT_EXPAND_MS: f32 = 340.0;

/// 收放引擎接口：**极薄**，只有三件事——推一帧、开、关。
///
/// 引擎只管“形态怎么变”，不管窗口、不读配置、不知道自己该不该存在
/// （那是总装方按 `[components.island] enabled` 决定建不建窗的事）。
pub trait IslandEngine {
    /// 推一帧（`dt` 秒），返回这一帧的形态。
    fn step(&mut self, dt: f32) -> IslandPose;
    /// 请求展开（悬停意图；延迟由引擎按参数自己算）。
    fn open(&mut self);
    /// 请求收起（离开；延迟由引擎按参数自己算）。
    fn close(&mut self);
}

/// 引擎选型。默认 [`EngineKind::Daozai`]（ADR-011：岛仔弹簧引擎，Muelle 那版不采用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineKind {
    /// 岛仔：二阶阻尼弹簧 + 480 Hz 子步，收放有惯性与末段过冲。
    #[default]
    Daozai,
    /// Muelle：固定时长缓动，无过冲。**不进 MVP**，只有占位。
    Muelle,
}

impl EngineKind {
    /// 默认引擎（`components.toml` 没写就是它）。
    pub const DEFAULT: EngineKind = EngineKind::Daozai;

    /// 按选型造一个引擎。
    pub fn build(self, params: EngineParams) -> Box<dyn IslandEngine> {
        match self {
            EngineKind::Daozai => Box::new(DaozaiEngine::new(params)),
            EngineKind::Muelle => Box::new(MuelleEngine::new(params)),
        }
    }

    /// 配置里写的名字 → 选型；认不出来回落到默认。
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "muelle" => EngineKind::Muelle,
            _ => EngineKind::Daozai,
        }
    }

    /// 给自己用的一行名字。
    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Daozai => "daozai",
            EngineKind::Muelle => "muelle",
        }
    }
}

/// 岛仔引擎：把 [`IslandState`] 包一层，时钟由 `step(dt)` 自己累计。
///
/// 物理照抄上游 `src/anim.rs`：`x'' = -k(x-target) - c·x'`，半隐式欧拉、子步 ≤ 1/480 s，
/// 展开欠阻尼（ζ 0.70 / 0.74，末段约 5% 过冲），收起临界阻尼（ζ 1.0，不回弹）。
pub struct DaozaiEngine {
    params: EngineParams,
    state: IslandState,
    clock_s: f64,
}

impl DaozaiEngine {
    pub fn new(params: EngineParams) -> Self {
        let mut state = IslandState::new(params.metrics(), false);
        state.set_delays(params.hover_delay_s, params.leave_delay_s);
        Self {
            params,
            state,
            clock_s: 0.0,
        }
    }

    /// 用上层的 `reduced_motion` 偏好建引擎（系统关了动效就直落目标）。
    pub fn with_reduced_motion(params: EngineParams, reduced_motion: bool) -> Self {
        let mut state = IslandState::new(params.metrics(), reduced_motion);
        state.set_delays(params.hover_delay_s, params.leave_delay_s);
        Self {
            params,
            state,
            clock_s: 0.0,
        }
    }

    pub fn params(&self) -> EngineParams {
        self.params
    }

    /// 引擎内部时钟（秒，自 `step` 累计）。
    pub fn clock_s(&self) -> f64 {
        self.clock_s
    }

    pub fn state(&self) -> &IslandState {
        &self.state
    }

    /// 直接改状态机（切内容槽、喂内容、QA 冻结都走这里）。
    pub fn state_mut(&mut self) -> &mut IslandState {
        &mut self.state
    }

    /// 不进一帧，只读当前形态。
    pub fn pose(&self) -> IslandPose {
        self.state.layout().into()
    }
}

impl IslandEngine for DaozaiEngine {
    fn step(&mut self, dt: f32) -> IslandPose {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.clock_s += f64::from(dt);
        self.state.update(self.clock_s, dt);
        self.state.layout().into()
    }

    fn open(&mut self) {
        self.state.enter_hover(self.clock_s);
    }

    fn close(&mut self) {
        self.state.leave_hover(self.clock_s);
    }
}

/// Muelle 引擎占位：固定时长缓动，**不进 MVP**（ADR-011）。
///
/// 只留结构，三个方法都 `unimplemented!()`——谁真去调，panic 信息会直接指出
/// “不进 MVP”，而不是悄悄用一套没接线的动画糊过去。
pub struct MuelleEngine {
    params: EngineParams,
}

impl MuelleEngine {
    pub fn new(params: EngineParams) -> Self {
        Self { params }
    }

    pub fn params(&self) -> EngineParams {
        self.params
    }

    /// 这套引擎会用到的展开时长（毫秒）；仅为把参数亮出来，不做动画。
    pub fn expand_ms(&self) -> f32 {
        self.params.expand_ms
    }
}

impl IslandEngine for MuelleEngine {
    fn step(&mut self, _dt: f32) -> IslandPose {
        unimplemented!("MuelleEngine 不进 MVP（ADR-011：岛仔引擎更优），默认走 DaozaiEngine")
    }

    fn open(&mut self) {
        unimplemented!("MuelleEngine 不进 MVP（ADR-011：岛仔引擎更优），默认走 DaozaiEngine")
    }

    fn close(&mut self) {
        unimplemented!("MuelleEngine 不进 MVP（ADR-011：岛仔引擎更优），默认走 DaozaiEngine")
    }
}

// ---------------------------------------------------------------------------
// 单测（Linux 可跑）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> IslandState {
        IslandState::new(Metrics::tokens(), false)
    }

    #[test]
    fn metrics_follow_tokens() {
        let m = Metrics::tokens();
        assert_eq!(m.height_dip, 48.0);
        assert_eq!(m.collapsed_w_dip, 128.0);
        assert_eq!(m.expanded_w_dip, 320.0);
        assert_eq!(m.max_w_dip, 360.0);
        assert_eq!(m.pad_dip, 10.0);
        assert_eq!(m.radius_dip, 24.0);
    }

    #[test]
    fn 悬停延迟后才展开() {
        let mut s = state();
        s.enter_hover(0.0);
        // 延迟窗口内：仍是收起态，宽度目标未切到展开宽。
        s.update(0.10, 1.0 / 60.0);
        assert_eq!(s.phase(), Phase::Collapsed);
        assert!((s.layout().width_dip - 128.0).abs() < 1.0);
        // 越过 HOVER_DELAY_S：切到展开（弹簧要跑一会儿才到 320，不能只看一帧）。
        s.update(0.25, 1.0 / 60.0);
        assert_eq!(s.phase(), Phase::Expanded);
        let mut now = 0.25;
        for _ in 0..90 {
            now += 1.0 / 60.0;
            s.update(now, 1.0 / 60.0);
        }
        assert!(
            (s.layout().width_dip - 320.0).abs() < 1.0,
            "settled {}",
            s.layout().width_dip
        );
    }

    #[test]
    fn 离开延迟内回来不收起() {
        let mut s = state();
        s.enter_hover(0.0);
        s.update(0.25, 1.0 / 60.0);
        assert_eq!(s.phase(), Phase::Expanded);
        s.leave_hover(1.0);
        s.update(1.05, 1.0 / 60.0); // 离开 0.05 s < LEAVE_DELAY 0.12
        assert_eq!(s.phase(), Phase::Expanded);
        s.enter_hover(1.05);
        s.update(1.10, 1.0 / 60.0);
        assert_eq!(s.phase(), Phase::Expanded);
    }

    #[test]
    fn 离开超时后收回() {
        let mut s = state();
        s.enter_hover(0.0);
        s.update(0.25, 1.0 / 60.0);
        s.leave_hover(1.0);
        s.update(1.30, 1.0 / 60.0); // 离开 0.30 s ≥ LEAVE_DELAY 0.12
        assert_eq!(s.phase(), Phase::Collapsed);
    }

    #[test]
    fn 点击循环三个内容槽() {
        let mut s = state();
        assert_eq!(s.slot(), Slot::Media);
        s.cycle_slot();
        assert_eq!(s.slot(), Slot::Volume);
        s.cycle_slot();
        assert_eq!(s.slot(), Slot::Notice);
        s.cycle_slot();
        assert_eq!(s.slot(), Slot::Media);
    }

    #[test]
    fn 缺数据时占位文案不为空() {
        let c = IslandContent::default();
        for slot in Slot::ALL {
            let (t, sub) = c.active_lines(slot);
            assert!(!t.is_empty(), "{slot:?} 主文案为空");
            assert!(!sub.is_empty(), "{slot:?} 副标题为空");
        }
    }

    #[test]
    fn 布局宽度在上下限之间() {
        let mut s = state();
        s.update(0.0, 1.0 / 60.0);
        let l = s.layout();
        assert!(l.width_dip >= 128.0 - 1.0);
        assert!(l.width_dip <= 360.0 + 1.0);
        assert!((l.height_dip - 48.0).abs() < 1.0);
    }

    #[test]
    fn 展开弹簧欠阻尼过冲后静止() {
        // 对齐上游 `src/anim.rs:116` 的用例：k=330, ζ=0.70，过冲落在 2%..8%。
        let mut spring = IslandSpring::new(0.0, OPEN_W.0, OPEN_W.1);
        spring.settle(1.0);
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            spring.step(1.0 / 60.0);
            peak = peak.max(spring.x);
        }
        assert!(peak > 1.02 && peak < 1.10, "peak {peak}");
        assert!(spring.settled(1.0));
    }

    #[test]
    fn 收起弹簧临界阻尼不回弹() {
        let mut spring = IslandSpring::new(1.0, CLOSE.0, CLOSE.1);
        spring.settle(0.0);
        for _ in 0..60 {
            spring.step(1.0 / 60.0);
            assert!(spring.x > -1e-4);
        }
        assert!(spring.settled(1.0));
    }

    #[test]
    fn qa_冻结直接落位不动画() {
        let mut s = state();
        s.force(Phase::Expanded);
        assert_eq!(s.phase(), Phase::Expanded);
        assert!((s.layout().width_dip - 320.0).abs() < 1e-3);
        s.force(Phase::Collapsed);
        assert_eq!(s.phase(), Phase::Collapsed);
        assert!((s.layout().width_dip - 128.0).abs() < 1e-3);
    }

    #[test]
    fn reduced_motion_直接落目标() {
        let mut s = IslandState::new(Metrics::tokens(), true);
        s.enter_hover(0.0);
        s.update(0.25, 1.0 / 60.0);
        let l = s.layout();
        assert!((l.width_dip - 320.0).abs() < 1e-3);
        assert!((l.progress - 1.0).abs() < 1e-3);
    }

    // --- 引擎层 -------------------------------------------------------------

    fn drive(e: &mut dyn IslandEngine, frames: usize) -> IslandPose {
        let mut pose = e.step(0.0);
        for _ in 0..frames {
            pose = e.step(1.0 / 60.0);
        }
        pose
    }

    #[test]
    fn 默认引擎是岛仔() {
        assert_eq!(EngineKind::DEFAULT, EngineKind::Daozai);
        assert_eq!(EngineKind::from_name("daozai"), EngineKind::Daozai);
        assert_eq!(EngineKind::from_name(" Muelle "), EngineKind::Muelle);
        assert_eq!(EngineKind::from_name("乱写"), EngineKind::Daozai);
        assert_eq!(EngineKind::DEFAULT.name(), "daozai");
    }

    #[test]
    fn 引擎参数全部来自tokens和配置() {
        let p = EngineParams::default();
        assert_eq!(p.width_closed_dip, 128.0);
        assert_eq!(p.width_open_dip, 320.0);
        assert_eq!(p.height_dip, 48.0);
        assert_eq!(p.expand_ms, 340.0);
        assert!((p.hover_delay_s - 0.20).abs() < 1e-9);
        assert!((p.leave_delay_s - 0.12).abs() < 1e-9);
        // 覆盖链：配置盖进来以后引擎跟着走。
        let q = p
            .with_expand_ms(500.0)
            .with_widths(100.0, 400.0)
            .with_delays(0.05, 0.0);
        assert_eq!(q.expand_ms, 500.0);
        assert_eq!(q.width_closed_dip, 100.0);
        assert_eq!(q.width_open_dip, 400.0);
        assert!((q.hover_delay_s - 0.05).abs() < 1e-9);
        assert!((q.leave_delay_s - 0.0).abs() < 1e-9);
        assert_eq!(q.metrics().expanded_w_dip, 400.0);
    }

    #[test]
    fn 岛仔引擎_悬停延迟后展开且有过冲() {
        let mut e = DaozaiEngine::new(EngineParams::default());
        assert!((e.pose().width_dip - 128.0).abs() < 1e-3);
        e.open();
        // 延迟窗口内不动（0.20 s = 12 帧）。
        let early = drive(&mut e, 8);
        assert!(!early.open, "0.13 s 就展开了，悬停延迟没生效");
        assert!((early.width_dip - 128.0).abs() < 1.0);
        // 越过延迟后跑到静止，峰值应有 2%–10% 过冲（弹簧惯性）。
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            peak = peak.max(e.step(1.0 / 60.0).width_dip);
        }
        let pose = e.pose();
        assert!(pose.open);
        assert!(
            (pose.width_dip - 320.0).abs() < 1.0,
            "settled {}",
            pose.width_dip
        );
        assert!(peak > 320.0 * 1.01 && peak < 320.0 * 1.12, "peak {peak}");
        assert!((pose.progress - 1.0).abs() < 0.02);
    }

    #[test]
    fn 岛仔引擎_离开0_12s内回来不收起_超时才收() {
        let mut e = DaozaiEngine::new(EngineParams::default());
        e.open();
        drive(&mut e, 60);
        assert!(e.pose().open);
        e.close();
        // 0.08 s < 0.12 s：还在展开态。
        let p = drive(&mut e, 5);
        assert!(p.open, "离开 0.08 s 就收了，离开延迟没生效");
        e.open(); // 回到岛上
        drive(&mut e, 10);
        assert!(e.pose().open);
        // 再离开并等够 0.12 s：收起，宽度回到 128。
        e.close();
        let p = drive(&mut e, 90);
        assert!(!p.open);
        assert!(
            (p.width_dip - 128.0).abs() < 1.0,
            "collapsed {}",
            p.width_dip
        );
    }

    #[test]
    fn 岛仔引擎_宽度跟参数走() {
        let params = EngineParams::default().with_widths(100.0, 400.0);
        let mut e = DaozaiEngine::new(params);
        e.open();
        let p = drive(&mut e, 140);
        assert!((p.width_dip - 400.0).abs() < 1.0, "{}", p.width_dip);
        assert_eq!(p.height_dip, 48.0);
    }

    #[test]
    fn 引擎不关心自己该不该存在() {
        // 建引擎不需要窗口/开关；`[components.island] enabled=false` 由总装方决定不建。
        let mut e = EngineKind::DEFAULT.build(EngineParams::default());
        let p = e.step(1.0 / 60.0);
        assert!(!p.open);
        assert_eq!(p.width_dip, 128.0);
    }

    #[test]
    #[should_panic(expected = "不进 MVP")]
    fn muelle_引擎是显式占位() {
        let mut e = EngineKind::Muelle.build(EngineParams::default());
        e.open();
    }

    #[test]
    fn pose_与layout一致() {
        let mut e = DaozaiEngine::new(EngineParams::default());
        e.open();
        drive(&mut e, 30);
        let layout = e.state().layout();
        let pose = e.pose();
        assert_eq!(pose.width_dip, layout.width_dip);
        assert_eq!(pose.progress, layout.progress);
        assert_eq!(pose.open, layout.expanded);
    }
}
