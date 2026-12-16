//! 岛（Island）状态机与几何：纯逻辑、无 Win32，可在任意平台单测。
//!
//! 分工：本模块只管"岛现在是什么形态、多大、哪块可点、点了之后怎么变"；
//! 分层窗口、像素合成与真实数据采集在 `bins/isled/src/island.rs` 与 `isle-win32`。
//!
//! 形状与尺寸来自开发文档 §6.3.2 与 `design/tokens`：
//! 胶囊 128×48 / 展开 320 / 多任务 360，圆角胶囊 24、展开 20，
//! 内边距 10 / 16，元素间距 8 / 12；展开高度上限 480，多任务 560；
//! 形态切换 220 ms、多任务 260 ms（弹簧参数取 `dock::Spring` 的同一套 `omega/zeta`）。
//!
//! 功能基线是岛仔（ADR-010）：胶囊常驻、展开态、多任务态、通知聚合、媒体控制、
//! 时钟 / 待办卡片、拖拽落位、快捷键唤起；黑名单内容（UAC / 安全警告 / 凭据）
//! 一律不进队列。

use crate::dock::{Rect, Spring};
use crate::tokens::size;

/// 展开态高度上限（DIP）。
pub const EXPANDED_MAX_H: i32 = 480;
/// 多任务态高度上限（DIP）。
pub const MULTI_MAX_H: i32 = 560;
/// 展开态无交互自动回落胶囊的时限（毫秒）。
pub const COLLAPSE_AFTER_MS: i64 = 6_000;
/// 展开态硬上限：超过这个时长无论有没有交互都回落（§6.3.6 失败模式）。
pub const EXPAND_HARD_CAP_MS: i64 = 30_000;
/// 队列条目上限：超出丢最旧的（§6.3.7 内存预算）。
pub const MAX_ITEMS: usize = 20;
/// 岛与工作区上沿的默认距离（DIP）。展开 / 收起同一条基线，形变时不上下跳。
pub const TOP_MARGIN_DIP: i32 = 8;

// 令牌里只有胶囊档（`ISLAND_PAD` / `ISLAND_RADIUS`），展开档按 §6.3.2 的
// "内边距 16 / 圆角 20 / 间距 12"补三条常量，取值与 `design/tokens` 的
// `--r-20`、间距阶梯的 16 / 12 一致。
const PAD_EXPANDED_DIP: i32 = 16;
const RADIUS_EXPANDED_DIP: i32 = 20;
const GAP_CAPSULE_DIP: i32 = 8;
const GAP_EXPANDED_DIP: i32 = 12;
/// 展开态标题行高度（DIP）。
const HEADER_DIP: i32 = 24;
/// 展开太矮不好看：算出来比这个还矮就按这个走。
const MIN_EXPANDED_H_DIP: i32 = 96;
/// 卡片里按钮的边长（DIP）。
const BUTTON_DIP: i32 = 28;

/// 形态切换用的引擎。默认 `Daozai`（岛仔弹簧），见 `tokens::motion::SPRING_*`。
///
/// 为什么要有这个枚举：`reduced_motion` 只是"要不要动画"的布尔，"用哪套弹簧"
/// 是产品可选项（配置里的 `engine`）。两者分开，配置才能写成 `engine = "daozai"`。
/// 这里只做**参数选择**，推进由调用方按 `tokens::motion::ISLAND_STEP_HZ` 定步长做。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineKind {
    /// 岛仔（默认）：`x'' = -k(x - target) - c·x'`，`k = ω²`、`c = 2ζω`。
    #[default]
    Daozai,
    /// 无动画：直接落到目标（无障碍"减少动态"或低配机）。
    Instant,
}

impl EngineKind {
    pub const NAMES: [&'static str; 2] = ["daozai", "instant"];

    pub fn name(self) -> &'static str {
        match self {
            Self::Daozai => "daozai",
            Self::Instant => "instant",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "daozai" => Some(Self::Daozai),
            "instant" => Some(Self::Instant),
            _ => None,
        }
    }

    /// 返回 `(omega, zeta)`；`Instant` 给一组"立刻收敛"的值（调用方仍应直接 settle）。
    pub fn spring_params(self) -> (f32, f32) {
        match self {
            Self::Daozai => (
                crate::tokens::motion::SPRING_OMEGA,
                crate::tokens::motion::SPRING_ZETA,
            ),
            Self::Instant => (0.0, 1.0),
        }
    }
}

/// 岛的三种形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// 常驻胶囊。
    Capsule,
    /// 单个事项的展开态。
    Expanded,
    /// 并行事项 ≥ 2 的多任务态。
    Multi,
}

impl Form {
    pub fn is_expanded(self) -> bool {
        !matches!(self, Self::Capsule)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capsule => "capsule",
            Self::Expanded => "expanded",
            Self::Multi => "multi",
        }
    }
}

/// 白名单内容类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Media,
    Notification,
    Download,
    Todo,
    Power,
    Volume,
}

impl Kind {
    /// 胶囊态展示优先级：数字大的先上（通知 > 媒体 > 下载 > 待办 > 电量 > 音量）。
    pub fn priority(self) -> u8 {
        match self {
            Self::Notification => 60,
            Self::Media => 50,
            Self::Download => 40,
            Self::Todo => 30,
            Self::Power => 20,
            Self::Volume => 10,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Media => "媒体",
            Self::Notification => "通知",
            Self::Download => "下载",
            Self::Todo => "待办",
            Self::Power => "电量",
            Self::Volume => "音量",
        }
    }

    /// 卡片高度（DIP）：内容越密越高，形成"卡片自己带节奏"的纵向律。
    pub fn card_dip(self) -> i32 {
        match self {
            Self::Media => 64,
            Self::Notification => 56,
            Self::Download => 48,
            Self::Todo => 44,
            Self::Power => 40,
            Self::Volume => 40,
        }
    }

    /// 这张卡片上带哪几个按钮（从左到右）。
    pub fn actions(self) -> &'static [Action] {
        match self {
            Self::Media => &[Action::TogglePlay, Action::Next],
            Self::Notification => &[Action::Dismiss],
            Self::Download => &[],
            Self::Todo => &[Action::Dismiss],
            Self::Power => &[],
            Self::Volume => &[],
        }
    }
}

/// 卡片上的按钮。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    TogglePlay,
    Next,
    Previous,
    Dismiss,
}

/// 一条岛内容。
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    /// 0–1 的进度；`None` 表示这条内容没有进度语义。
    pub progress: Option<f32>,
    /// 媒体卡专用：当前是否在播。
    pub playing: bool,
    /// 入队时刻（Unix 毫秒），用于"最旧先丢"。
    pub at_ms: i64,
}

impl Item {
    pub fn new(kind: Kind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            detail: String::new(),
            progress: None,
            playing: false,
            at_ms: 0,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn progress(mut self, p: f32) -> Self {
        self.progress = Some(p.clamp(0.0, 1.0));
        self
    }

    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }

    pub fn at(mut self, ms: i64) -> Self {
        self.at_ms = ms;
        self
    }
}

/// 内容来源的可信度：安全敏感来源（提权进程、凭据请求）一律不进岛。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// 本套件自己产生（时钟 / 电量 / 音量 / 下载）。
    Internal,
    /// 普通应用推送的通知。
    App,
    /// 安全敏感来源：UAC、安全警告、凭据输入。
    Sensitive,
}

/// 已换算到物理像素的岛度量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub dpi: u32,
    /// 胶囊高度
    pub height: i32,
    pub w_capsule: i32,
    pub w_expanded: i32,
    pub w_multi: i32,
    pub radius_capsule: i32,
    pub radius_expanded: i32,
    pub pad_capsule: i32,
    pub pad_expanded: i32,
    pub gap_capsule: i32,
    pub gap_expanded: i32,
    /// 窗口在面板外留的阴影余量
    pub shadow: i32,
    pub header: i32,
    pub button: i32,
    pub top_margin: i32,
}

impl Metrics {
    pub fn for_dpi(dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let px = |dip: i32| ((dip as f64) * f64::from(dpi) / 96.0).round() as i32;
        Self {
            dpi,
            height: px(size::ISLAND_H),
            w_capsule: px(size::ISLAND_W),
            w_expanded: px(size::ISLAND_W_EXPANDED),
            w_multi: px(size::ISLAND_W_MULTI),
            radius_capsule: px(size::ISLAND_RADIUS),
            radius_expanded: px(RADIUS_EXPANDED_DIP),
            pad_capsule: px(size::ISLAND_PAD),
            pad_expanded: px(PAD_EXPANDED_DIP),
            gap_capsule: px(GAP_CAPSULE_DIP),
            gap_expanded: px(GAP_EXPANDED_DIP),
            shadow: px(size::DOCK_SHADOW_MARGIN),
            header: px(HEADER_DIP),
            button: px(BUTTON_DIP),
            top_margin: px(TOP_MARGIN_DIP),
        }
    }

    pub fn width(&self, form: Form) -> i32 {
        match form {
            Form::Capsule => self.w_capsule,
            Form::Expanded => self.w_expanded,
            Form::Multi => self.w_multi,
        }
    }

    pub fn pad(&self, form: Form) -> i32 {
        if form.is_expanded() {
            self.pad_expanded
        } else {
            self.pad_capsule
        }
    }

    pub fn radius(&self, form: Form) -> i32 {
        if form.is_expanded() {
            self.radius_expanded
        } else {
            self.radius_capsule
        }
    }

    /// 展开态内容高度：标题行 + 卡片 + 间距 + 上下内边距，再按形态上限截断。
    pub fn content_height(&self, form: Form, kinds: &[Kind]) -> i32 {
        if !form.is_expanded() {
            return self.height;
        }
        let pad = self.pad_expanded;
        let gap = self.gap_expanded;
        let mut h = pad * 2 + self.header;
        if !kinds.is_empty() {
            h += gap;
            for (i, k) in kinds.iter().enumerate() {
                if i > 0 {
                    h += gap;
                }
                h += (k.card_dip() as f64 * f64::from(self.dpi) / 96.0).round() as i32;
            }
        }
        let cap = match form {
            Form::Multi => MULTI_MAX_H,
            _ => EXPANDED_MAX_H,
        };
        let min = (MIN_EXPANDED_H_DIP as f64 * f64::from(self.dpi) / 96.0).round() as i32;
        h.clamp(
            min,
            (cap as f64 * f64::from(self.dpi) / 96.0).round() as i32,
        )
    }

    /// 圆角插值进度：0 = 胶囊，1 = 展开。
    pub fn mix(&self, w: i32) -> f32 {
        let span = (self.w_expanded - self.w_capsule) as f32;
        if span.abs() < 0.5 {
            return 0.0;
        }
        ((w - self.w_capsule) as f32 / span).clamp(0.0, 1.0)
    }
}

/// 命中结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    None,
    /// 胶囊本体（点一下展开 / 收起）。
    Capsule,
    /// 展开态某张卡片（点一下不做事，只做高亮）。
    Card(usize),
    /// 卡片上的按钮。
    Action(usize, Action),
}

/// 一次布局的结果。坐标都是**面板内**坐标（不含阴影余量），由绘制侧整体平移。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub form: Form,
    pub w: i32,
    pub h: i32,
    pub radius: i32,
    /// 胶囊内容区（等价于整个面板减去内边距）。
    pub capsule: Rect,
    /// 展开态标题行。
    pub header: Rect,
    pub cards: Vec<Rect>,
    /// 与 `cards` 同下标；每条是 (按钮, 矩形)。
    pub actions: Vec<Vec<(Action, Rect)>>,
}

impl Layout {
    pub fn compute(m: &Metrics, form: Form, w: i32, h: i32, kinds: &[Kind]) -> Self {
        let radius = if form.is_expanded() {
            m.radius_expanded
        } else {
            m.radius_capsule
        };
        if !form.is_expanded() {
            let pad = m.pad_capsule;
            return Self {
                form,
                w,
                h,
                radius,
                capsule: Rect::new(pad, pad, (w - pad * 2).max(0), (h - pad * 2).max(0)),
                header: Rect::default(),
                cards: Vec::new(),
                actions: Vec::new(),
            };
        }

        let pad = m.pad_expanded;
        let gap = m.gap_expanded;
        let header = Rect::new(pad, pad, (w - pad * 2).max(0), m.header);
        let mut cards = Vec::with_capacity(kinds.len());
        let mut actions = Vec::with_capacity(kinds.len());
        let mut y = header.bottom() + gap;
        // 底板高度是弹簧值（展开中会比目标小），也可能被形态上限截断。
        // 排不下的卡片一律不排：宁可这一帧少一张，也不能把卡片画到岛外面去。
        let bottom_limit = h - pad;
        for k in kinds {
            let card_h = ((k.card_dip() as f64) * f64::from(m.dpi) / 96.0).round() as i32;
            if y + card_h > bottom_limit {
                break;
            }
            let card = Rect::new(pad, y, (w - pad * 2).max(0), card_h);
            // 按钮从右往左排，右侧留 10 DIP 的内缩。
            let inset = (10.0 * f64::from(m.dpi) / 96.0).round() as i32;
            let mut x = card.right() - inset - m.button;
            let mut list = Vec::new();
            for a in k.actions() {
                let by = card.y + (card.h - m.button) / 2;
                list.push((*a, Rect::new(x, by, m.button, m.button)));
                x -= m.button + (6.0 * f64::from(m.dpi) / 96.0).round() as i32;
            }
            cards.push(card);
            actions.push(list);
            y = card.bottom() + gap;
        }
        Self {
            form,
            w,
            h,
            radius,
            capsule: Rect::new(pad, pad, (w - pad * 2).max(0), (h - pad * 2).max(0)),
            header,
            cards,
            actions,
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Hit {
        if !self.form.is_expanded() {
            return if x >= 0 && y >= 0 && x < self.w && y < self.h {
                Hit::Capsule
            } else {
                Hit::None
            };
        }
        for (i, list) in self.actions.iter().enumerate() {
            for (a, r) in list {
                if r.contains(x, y) {
                    return Hit::Action(i, *a);
                }
            }
        }
        for (i, r) in self.cards.iter().enumerate() {
            if r.contains(x, y) {
                return Hit::Card(i);
            }
        }
        Hit::None
    }

    /// 卡片矩形并集的高度（用于日志与自检）。
    pub fn cards_bottom(&self) -> i32 {
        self.cards
            .last()
            .map(|r| r.bottom())
            .unwrap_or(self.header.bottom())
    }
}

/// 岛的状态机：形态、事项队列、动画弹簧、位置。
#[derive(Debug)]
pub struct Island {
    expanded: bool,
    items: Vec<Item>,
    blocked: u32,
    hover: Option<usize>,
    hover_t: f32,
    pressed: Option<usize>,
    expanded_at: i64,
    last_interact: i64,
    hidden: bool,
    w: Spring,
    h: Spring,
    reduced_motion: bool,
    metrics: Metrics,
}

impl Island {
    pub fn new(reduced_motion: bool) -> Self {
        let metrics = Metrics::for_dpi(96);
        let mut this = Self {
            expanded: false,
            items: Vec::new(),
            blocked: 0,
            hover: None,
            hover_t: 0.0,
            pressed: None,
            expanded_at: 0,
            last_interact: 0,
            hidden: false,
            w: Spring::new(),
            h: Spring::new(),
            reduced_motion,
            metrics,
        };
        this.w.settle(metrics.w_capsule as f32);
        this.h.settle(metrics.height as f32);
        this
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub fn set_dpi(&mut self, dpi: u32, now_ms: i64) -> bool {
        let next = Metrics::for_dpi(dpi);
        if next == self.metrics {
            return false;
        }
        self.metrics = next;
        let (tw, th) = self.target();
        if self.reduced_motion {
            self.w.settle(tw as f32);
            self.h.settle(th as f32);
        }
        let _ = now_ms;
        true
    }

    pub fn form(&self) -> Form {
        if !self.expanded {
            Form::Capsule
        } else if self.items.len() >= 2 {
            Form::Multi
        } else {
            Form::Expanded
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        self.hidden = hidden;
        if hidden {
            self.collapse();
        }
    }

    pub fn toggle_hidden(&mut self) -> bool {
        self.hidden = !self.hidden;
        if self.hidden {
            self.collapse();
        }
        self.hidden
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn kinds(&self) -> Vec<Kind> {
        self.items.iter().map(|i| i.kind).collect()
    }

    pub fn blocked(&self) -> u32 {
        self.blocked
    }

    pub fn hover(&self) -> Option<usize> {
        self.hover
    }

    pub fn hover_t(&self) -> f32 {
        self.hover_t
    }

    pub fn pressed(&self) -> Option<usize> {
        self.pressed
    }

    /// 胶囊态展示的那一条：按优先级取最高的。
    pub fn primary(&self) -> Option<&Item> {
        self.items
            .iter()
            .max_by_key(|i| (i.kind.priority(), i.at_ms))
    }

    /// 推入一条内容。安全敏感来源直接丢弃并记账（§6.3.6 黑名单）。
    ///
    /// 同类内容（除通知外）只保留最新一条：电量不会堆成十条。
    pub fn push(&mut self, item: Item, origin: Origin) -> bool {
        if origin == Origin::Sensitive {
            self.blocked = self.blocked.saturating_add(1);
            return false;
        }
        if item.kind == Kind::Notification {
            self.items.insert(0, item);
        } else if let Some(idx) = self.items.iter().position(|i| i.kind == item.kind) {
            self.items[idx] = item;
        } else {
            self.items.push(item);
        }
        self.items.sort_by(|a, b| {
            b.kind
                .priority()
                .cmp(&a.kind.priority())
                .then(b.at_ms.cmp(&a.at_ms))
        });
        if self.items.len() > MAX_ITEMS {
            // 通知按时间先丢最旧的，其余类别本来就不重复，理论上到不了上限。
            if let Some(pos) = self
                .items
                .iter()
                .rposition(|i| i.kind == Kind::Notification)
            {
                self.items.remove(pos);
            } else {
                self.items.pop();
            }
        }
        true
    }

    /// 整批替换"非通知"内容（时钟 / 电量 / 媒体 / 待办由采集侧每轮重建），
    /// 通知由岛自己留着，不被采集侧覆盖。
    pub fn set_items(&mut self, mut fresh: Vec<Item>) {
        fresh.retain(|i| i.kind != Kind::Notification);
        let mut notifs: Vec<Item> = self
            .items
            .drain(..)
            .filter(|i| i.kind == Kind::Notification)
            .collect();
        fresh.append(&mut notifs);
        fresh.sort_by(|a, b| {
            b.kind
                .priority()
                .cmp(&a.kind.priority())
                .then(b.at_ms.cmp(&a.at_ms))
        });
        if fresh.len() > MAX_ITEMS {
            fresh.truncate(MAX_ITEMS);
        }
        self.items = fresh;
    }

    pub fn remove_kind(&mut self, kind: Kind) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.kind != kind);
        self.items.len() != before
    }

    pub fn remove_index(&mut self, index: usize) -> bool {
        if index < self.items.len() {
            self.items.remove(index);
            self.hover = None;
            true
        } else {
            false
        }
    }

    pub fn expand(&mut self, now_ms: i64) {
        if self.hidden {
            return;
        }
        self.expanded = true;
        self.expanded_at = now_ms;
        self.last_interact = now_ms;
    }

    pub fn collapse(&mut self) {
        self.expanded = false;
        self.pressed = None;
    }

    pub fn toggle(&mut self, now_ms: i64) {
        if self.expanded {
            self.collapse();
        } else {
            self.expand(now_ms);
        }
    }

    /// 用户交互打点：展开态计时器重置。
    pub fn touch(&mut self, now_ms: i64) {
        self.last_interact = now_ms;
        if self.expanded && now_ms - self.expanded_at > EXPAND_HARD_CAP_MS {
            self.expanded_at = now_ms;
        }
    }

    /// 目标尺寸：胶囊固定，展开按内容算。
    pub fn target(&self) -> (i32, i32) {
        let form = self.form();
        let kinds = self.kinds();
        (
            self.metrics.width(form),
            self.metrics.content_height(form, &kinds),
        )
    }

    /// 推进一帧。返回 true 表示这一帧画面有变化（需要重绘）。
    pub fn tick(&mut self, now_ms: i64, dt_s: f32) -> bool {
        let mut dirty = false;
        if self.expanded {
            let idle = now_ms - self.last_interact;
            let hard = now_ms - self.expanded_at;
            if idle >= COLLAPSE_AFTER_MS || hard >= EXPAND_HARD_CAP_MS {
                self.collapse();
                dirty = true;
            }
        }

        let (tw, th) = self.target();
        if self.reduced_motion {
            if (self.w.x - tw as f32).abs() > 0.01 || (self.h.x - th as f32).abs() > 0.01 {
                self.w.settle(tw as f32);
                self.h.settle(th as f32);
                dirty = true;
            }
        } else {
            let bw = self.w.x;
            let bh = self.h.x;
            self.w.step(dt_s, tw as f32);
            self.h.step(dt_s, th as f32);
            if (self.w.x - bw).abs() > 0.01 || (self.h.x - bh).abs() > 0.01 {
                dirty = true;
            }
            if !self.w.at_rest(tw as f32, 0.25) || !self.h.at_rest(th as f32, 0.25) {
                dirty = true;
            }
        }

        // 悬停提亮：8% 那一档（§6.3.3），用一阶跟随，不做弹簧（避免和高亮叠振）。
        let target_t = if self.hover.is_some() { 1.0 } else { 0.0 };
        if (self.hover_t - target_t).abs() > 0.01 {
            let k = (dt_s * 14.0).clamp(0.0, 1.0);
            self.hover_t += (target_t - self.hover_t) * k;
            dirty = true;
        } else if (self.hover_t - target_t).abs() > 0.0 {
            self.hover_t = target_t;
        }
        dirty
    }

    /// 当前动画中的尺寸（用于窗口与布局）。
    pub fn size(&self) -> (i32, i32) {
        (
            self.w.x.round().max(1.0) as i32,
            self.h.x.round().max(1.0) as i32,
        )
    }

    pub fn layout(&self) -> Layout {
        let (w, h) = self.size();
        let kinds = self.kinds();
        Layout::compute(&self.metrics, self.form(), w, h, &kinds)
    }

    /// 指针移动：更新悬停卡片。返回是否需要重绘。
    pub fn hover_at(&mut self, x: i32, y: i32) -> bool {
        let idx = match self.layout().hit(x, y) {
            Hit::Card(i) | Hit::Action(i, _) => Some(i),
            Hit::Capsule => Some(usize::MAX),
            Hit::None => None,
        };
        let idx = idx.filter(|i| *i != usize::MAX);
        if idx != self.hover {
            self.hover = idx;
            return true;
        }
        false
    }

    pub fn clear_hover(&mut self) -> bool {
        if self.hover.is_some() {
            self.hover = None;
            true
        } else {
            false
        }
    }

    pub fn set_pressed(&mut self, idx: Option<usize>) -> bool {
        if self.pressed != idx {
            self.pressed = idx;
            true
        } else {
            false
        }
    }

    /// 圆角插值（0 胶囊 → 1 展开）。
    pub fn mix(&self) -> f32 {
        self.metrics.mix(self.size().0)
    }
}

/// 时钟文本：`09:41`。分钟数按 0..1440 取值，越界自动绕回。
pub fn clock_label(minutes_of_day: u32) -> String {
    let m = minutes_of_day % 1_440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// 日期文本：`12月15日 周一`。`unix_secs` 为 UTC 秒，`offset_minutes` 为本地时区偏移。
pub fn date_label(unix_secs: i64, offset_minutes: i32) -> String {
    let local = unix_secs + i64::from(offset_minutes) * 60;
    let days = local.div_euclid(86_400);
    // 1970-01-01 是周四（0 = 周日时是 4）
    let weekday = (days + 4).rem_euclid(7) as usize;
    let (y, m, d) = civil_from_days(days);
    let names = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    let _ = y;
    format!("{m}月{d}日 {}", names[weekday])
}

/// 天数（相对 1970-01-01）→ (年, 月, 日)。Howard Hinnant 的 civil_from_days。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 进度文本：`42%`。
pub fn percent_label(value: f32) -> String {
    format!("{}%", (value.clamp(0.0, 1.0) * 100.0).round() as i32)
}

/// 落位文件路径（`%APPDATA%\IsleDesk\island-layout.txt`）。
pub fn layout_path() -> std::path::PathBuf {
    crate::paths::app_data_dir().join("island-layout.txt")
}

/// 读回落位（相对工作区左上角的 DIP 偏移）。文件缺失 / 损坏都返回 `None`。
pub fn load_layout(path: &std::path::Path) -> Option<(i32, i32)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut x = None;
    let mut y = None;
    for line in text.lines() {
        let (k, v) = line.split_once('=')?;
        match k.trim() {
            "x" => x = v.trim().parse::<i32>().ok(),
            "y" => y = v.trim().parse::<i32>().ok(),
            _ => {}
        }
    }
    Some((x?, y?))
}

/// 落位写盘（原子性够用：先写临时文件再改名，避免半截文件）。
pub fn save_layout(path: &std::path::Path, x: i32, y: i32) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        crate::paths::ensure_dir(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("x={x}\ny={y}\n"))?;
    std::fs::rename(&tmp, path)
}

/// 落位：默认水平居中贴工作区上沿；有保存位置就按保存位置，越界自动夹回。
pub fn place(work: Rect, w: i32, h: i32, pos: Option<(i32, i32)>, margin: i32) -> (i32, i32) {
    let max_x = (work.right() - w).max(work.x);
    let max_y = (work.bottom() - h).max(work.y);
    let (x, y) = match pos {
        Some((px, py)) => (px, py),
        None => (work.x + (work.w - w) / 2, work.y + margin),
    };
    (x.clamp(work.x, max_x), y.clamp(work.y, max_y))
}

/// 落点与所有显示器的工作区是否有交集；没有则判为"拖出屏幕"（回退上一有效位置）。
pub fn on_screen(work_areas: &[Rect], x: i32, y: i32, w: i32, h: i32) -> bool {
    work_areas.iter().any(|r| {
        let iw = (x + w).min(r.right()) - x.max(r.x);
        let ih = (y + h).min(r.bottom()) - y.max(r.y);
        iw > 16 && ih > 16
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> Metrics {
        Metrics::for_dpi(96)
    }

    fn island() -> Island {
        let mut i = Island::new(false);
        i.set_dpi(96, 0);
        i.w.settle(m().w_capsule as f32);
        i.h.settle(m().height as f32);
        i
    }

    #[test]
    fn capsule_geometry_matches_tokens() {
        let mm = m();
        assert_eq!(mm.w_capsule, 128);
        assert_eq!(mm.height, 48);
        assert_eq!(mm.radius_capsule, 24);
        assert_eq!(mm.pad_capsule, 10);
        assert_eq!(mm.w_expanded, 320);
        assert_eq!(mm.w_multi, 360);
        assert_eq!(mm.radius_expanded, 20);
        assert_eq!(mm.pad_expanded, 16);
        let i = island();
        assert_eq!(i.size(), (128, 48));
        assert_eq!(i.form(), Form::Capsule);
    }

    #[test]
    fn dpi_scales_geometry() {
        let mm = Metrics::for_dpi(144);
        assert_eq!(mm.w_capsule, 192);
        assert_eq!(mm.height, 72);
        assert_eq!(mm.radius_capsule, 36);
    }

    #[test]
    fn expand_goes_to_expanded_width() {
        let mut i = island();
        i.push(Item::new(Kind::Media, "歌"), Origin::Internal);
        i.expand(1_000);
        assert_eq!(i.form(), Form::Expanded);
        assert_eq!(i.target().0, 320);
    }

    #[test]
    fn two_items_flip_to_multi() {
        let mut i = island();
        i.push(Item::new(Kind::Media, "歌"), Origin::Internal);
        i.push(Item::new(Kind::Power, "电池"), Origin::Internal);
        i.expand(0);
        assert_eq!(i.form(), Form::Multi);
        assert_eq!(i.target().0, 360);
    }

    #[test]
    fn height_is_clamped_at_limits() {
        let mm = m();
        let many: Vec<Kind> = std::iter::repeat(Kind::Media).take(40).collect();
        assert!(mm.content_height(Form::Multi, &many) <= MULTI_MAX_H);
        let one = [Kind::Media];
        assert!(mm.content_height(Form::Expanded, &one) >= MIN_EXPANDED_H_DIP);
    }

    #[test]
    fn cards_never_overflow_the_plate() {
        // 5 张卡 + 展开态底板：底板高度由 `content_height` 给，卡片必须全部落在里面。
        let mut i = Island::new(true); // 立刻落位，免去逐帧推进
        for k in [
            Kind::Notification,
            Kind::Notification,
            Kind::Media,
            Kind::Power,
            Kind::Volume,
        ] {
            i.push(Item::new(k, "x"), Origin::Internal);
        }
        i.expand(0);
        i.tick(10, 0.016);
        let (w, h) = i.size();
        let l = i.layout();
        let mm = i.metrics();
        assert!(
            l.cards_bottom() <= h - mm.pad_expanded,
            "bottom={} h={} pad={} cards={} header={}",
            l.cards_bottom(),
            h,
            mm.pad_expanded,
            l.cards.len(),
            mm.header
        );
        assert!(w >= 320);
        // 5 张卡在这个高度里放得下，不该被截掉。
        assert_eq!(l.cards.len(), 5, "{l:?}");
    }

    #[test]
    fn extra_cards_are_dropped_instead_of_drawn_outside() {
        let mut i = Island::new(true);
        for _ in 0..40 {
            i.push(Item::new(Kind::Notification, "x"), Origin::Internal);
        }
        i.expand(0);
        i.tick(10, 0.016);
        let (_, h) = i.size();
        let mm = i.metrics();
        let l = i.layout();
        assert!(l.cards_bottom() <= h - mm.pad_expanded);
        assert!(l.cards.len() < 40, "放不下的卡片要丢掉");
    }

    #[test]
    fn idle_expanded_collapses_after_six_seconds() {
        let mut i = island();
        i.expand(1_000);
        i.tick(1_000 + COLLAPSE_AFTER_MS - 10, 0.016);
        assert!(i.is_expanded());
        i.tick(1_000 + COLLAPSE_AFTER_MS, 0.016);
        assert!(!i.is_expanded());
    }

    #[test]
    fn interaction_keeps_it_open_but_hard_cap_closes() {
        let mut i = island();
        i.expand(0);
        let mut t = 0;
        while t < EXPAND_HARD_CAP_MS + 600 {
            t += 2_000;
            i.touch(t);
            i.tick(t, 0.016);
        }
        assert!(!i.is_expanded(), "硬上限 30 s 必须回落");
    }

    #[test]
    fn sensitive_origin_is_rejected_and_counted() {
        let mut i = island();
        assert!(!i.push(Item::new(Kind::Notification, "UAC"), Origin::Sensitive));
        assert_eq!(i.blocked(), 1);
        assert!(i.items().is_empty());
    }

    #[test]
    fn same_kind_replaces_instead_of_stacking() {
        let mut i = island();
        i.push(Item::new(Kind::Power, "10%"), Origin::Internal);
        i.push(Item::new(Kind::Power, "9%"), Origin::Internal);
        assert_eq!(i.items().len(), 1);
        assert_eq!(i.items()[0].title, "9%");
    }

    #[test]
    fn notifications_queue_and_trim_to_cap() {
        let mut i = island();
        for n in 0..(MAX_ITEMS + 5) {
            i.push(
                Item::new(Kind::Notification, format!("n{n}")).at(n as i64),
                Origin::App,
            );
        }
        assert_eq!(i.items().len(), MAX_ITEMS);
        assert_eq!(i.items()[0].title, format!("n{}", MAX_ITEMS + 4));
    }

    #[test]
    fn set_items_preserves_notifications() {
        let mut i = island();
        i.push(Item::new(Kind::Notification, "叮"), Origin::App);
        i.set_items(vec![Item::new(Kind::Power, "80%")]);
        assert_eq!(i.items().len(), 2);
        assert!(i.items().iter().any(|x| x.kind == Kind::Notification));
        i.set_items(vec![Item::new(Kind::Volume, "40%")]);
        assert_eq!(
            i.items().iter().filter(|x| x.kind == Kind::Volume).count(),
            1
        );
        assert_eq!(i.items().len(), 2);
    }

    #[test]
    fn priority_picks_notification_first() {
        let mut i = island();
        i.push(Item::new(Kind::Volume, "20%").at(3), Origin::Internal);
        i.push(Item::new(Kind::Power, "20%").at(4), Origin::Internal);
        i.push(Item::new(Kind::Notification, "叮").at(5), Origin::App);
        assert_eq!(i.primary().map(|x| x.kind), Some(Kind::Notification));
    }

    #[test]
    fn capsule_hit_is_inside_only() {
        let i = island();
        let l = i.layout();
        assert_eq!(l.hit(10, 10), Hit::Capsule);
        assert_eq!(l.hit(200, 10), Hit::None);
    }

    #[test]
    fn expanded_cards_hit_and_actions() {
        let mut i = island();
        i.push(Item::new(Kind::Media, "歌").at(1), Origin::Internal);
        i.expand(0);
        i.w.settle(320.0);
        i.h.settle(i.target().1 as f32);
        let l = i.layout();
        assert_eq!(l.cards.len(), 1);
        let c = l.cards[0];
        assert_eq!(l.hit(c.x + 4, c.y + 4), Hit::Card(0));
        let (_, b) = l.actions[0][0];
        assert_eq!(l.hit(b.x + 2, b.y + 2), Hit::Action(0, Action::TogglePlay));
    }

    #[test]
    fn cards_are_stacked_without_overlap() {
        let mut i = island();
        i.push(Item::new(Kind::Media, "歌"), Origin::Internal);
        i.push(Item::new(Kind::Power, "80%"), Origin::Internal);
        i.expand(0);
        i.w.settle(360.0);
        i.h.settle(i.target().1 as f32);
        let l = i.layout();
        assert!(l.cards.len() >= 2);
        for w in l.cards.windows(2) {
            assert!(w[0].bottom() <= w[1].y);
        }
        assert!(l.cards_bottom() <= l.h);
    }

    #[test]
    fn spring_reaches_target_within_350ms() {
        let mut i = island();
        i.expand(0);
        let mut t = 0.0;
        while t < 0.35 {
            i.tick(10, 1.0 / 240.0);
            t += 1.0 / 240.0;
        }
        assert!(
            (i.size().0 - 320).abs() <= 2,
            "宽度应收敛到 320: {}",
            i.size().0
        );
    }

    #[test]
    fn reduced_motion_jumps_directly() {
        let mut i = Island::new(true);
        i.expand(0);
        i.tick(0, 1.0 / 240.0);
        assert_eq!(i.size().0, 320);
    }

    #[test]
    fn place_centers_by_default() {
        let work = Rect::new(0, 0, 1920, 1040);
        let (x, y) = place(work, 128, 48, None, 8);
        assert_eq!(x, (1920 - 128) / 2);
        assert_eq!(y, 8);
    }

    #[test]
    fn place_keeps_saved_position_and_clamps() {
        let work = Rect::new(0, 0, 1920, 1040);
        assert_eq!(place(work, 128, 48, Some((400, 30)), 8), (400, 30));
        assert_eq!(place(work, 128, 48, Some((-500, -500)), 8), (0, 0));
        assert_eq!(place(work, 128, 48, Some((9999, 9999)), 8), (1792, 992));
    }

    #[test]
    fn off_screen_drag_is_detected() {
        let works = [Rect::new(0, 0, 1920, 1040)];
        assert!(on_screen(&works, 100, 100, 128, 48));
        assert!(on_screen(&works, 1900, 1000, 128, 48));
        assert!(!on_screen(&works, 2500, 100, 128, 48));
    }

    #[test]
    fn hide_collapses_and_hides() {
        let mut i = island();
        i.expand(0);
        assert!(i.toggle_hidden());
        assert!(!i.is_expanded());
        assert!(i.hidden());
    }

    #[test]
    fn clock_label_is_padded_and_wraps() {
        assert_eq!(clock_label(0), "00:00");
        assert_eq!(clock_label(581), "09:41");
        assert_eq!(clock_label(1_440 + 61), "01:01");
    }

    #[test]
    fn date_label_matches_known_days() {
        // 2026-12-15 是周二
        let secs = 1_797_292_800; // 2026-12-15T00:00:00Z
        assert_eq!(date_label(secs, 0), "12月15日 周二");
        // 走 UTC+8 仍是 15 日
        assert_eq!(date_label(secs, 480), "12月15日 周二");
    }

    #[test]
    fn percent_label_rounds_and_clamps() {
        assert_eq!(percent_label(0.0), "0%");
        assert_eq!(percent_label(1.0), "100%");
        assert_eq!(percent_label(0.426), "43%");
        assert_eq!(percent_label(-1.0), "0%");
    }

    #[test]
    fn layout_roundtrips_through_disk() {
        let dir = std::env::temp_dir().join("isled-island-layout-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("island-layout.txt");
        assert_eq!(save_layout(&path, 420, 12).ok(), Some(()));
        assert_eq!(load_layout(&path), Some((420, 12)));
        let _ = std::fs::remove_file(&path);
        assert_eq!(load_layout(&path), None);
    }

    #[test]
    fn mix_is_zero_in_capsule_and_one_when_expanded() {
        let mut i = island();
        assert!(i.mix() < 0.01);
        i.expand(0);
        i.w.settle(320.0);
        assert!(i.mix() > 0.99);
    }
}
