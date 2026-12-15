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
        }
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
        let intent = self.hover_since.is_some() && now - self.hover_since.unwrap() >= HOVER_DELAY_S;
        let want_open = self.open || intent;

        if want_open {
            self.leave_since = None;
            if !self.open {
                // 刚达成悬停意图：切入展开弹簧（上游 `src/app.rs:4384`  tune_opening）。
                self.open = true;
                self.width.tune(OPEN_W.0, OPEN_W.1);
                self.height.tune(OPEN_H.0, OPEN_H.1);
            } else {
                self.width.tune(OPEN_W.0, OPEN_W.1);
                self.height.tune(OPEN_H.0, OPEN_H.1);
            }
            self.width.settle(self.metrics.expanded_w_dip);
            self.height.settle(self.metrics.height_dip);
        } else {
            self.hover_since = None;
            let close_now =
                self.leave_since.is_none() || now - self.leave_since.unwrap() >= LEAVE_DELAY_S;
            if self.open && close_now {
                // 临界阻尼收回（上游 `src/app.rs:4395` tune_closing）。
                self.open = false;
                self.width.tune(CLOSE.0, CLOSE.1);
                self.height.tune(CLOSE.0, CLOSE.1);
            }
            if !self.open {
                self.width.settle(self.metrics.collapsed_w_dip);
                self.height.settle(self.metrics.height_dip);
            }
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
        // 越过 HOVER_DELAY_S：展开。
        s.update(0.25, 1.0 / 60.0);
        assert_eq!(s.phase(), Phase::Expanded);
        assert!((s.layout().width_dip - 320.0).abs() < 1.0);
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
    fn QA_冻结直接落位不动画() {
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
}
