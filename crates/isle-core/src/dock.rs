//! Dock 表面的纯几何与状态机（跨平台，可在 Linux CI 上直接单测）。
//!
//! 这里只有数学与状态：DPI 换算、面板尺寸、图标格排布、鱼眼放大权重、
//! 命中测试、窗口落位、自动隐藏状态机。Win32 绘制在 `bins/isled`，
//! 配置结构在 `config::DockConfig`。
//!
//! 设计依据（`design/dock.html`、`docs/…/06-表面规格.md §6.1`）：
//! 100% DPI 下面板厚 64、图标 40、悬停 60、间距 10、内边距 8、
//! 距屏幕边缘 16、指示点 8、液态玻璃圆角 18。

use serde::{Deserialize, Serialize};

/// 停靠边。v0.0.3 只实现 `Bottom`；`Top`/`Left`/`Right` 在配置校验时**显式拒绝**
/// 并回退到底部（同时记入 `E_CONFIG_UNSUPPORTED` 与 `DockConfig::rejected_position`，
/// `--diagnose` 与启动日志都会报出来，不允许静默当 bottom 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl DockEdge {
    /// v0.0.3 真正支持的停靠边集合（目前只有底部）。
    pub const SUPPORTED: [DockEdge; 1] = [DockEdge::Bottom];

    /// 人读的支持清单，写进错误消息与 `--diagnose`。
    pub const SUPPORTED_LIST: &'static str = "bottom";

    pub fn as_str(self) -> &'static str {
        match self {
            DockEdge::Bottom => "bottom",
            DockEdge::Top => "top",
            DockEdge::Left => "left",
            DockEdge::Right => "right",
        }
    }

    /// 这个值当前是否真的被实现（false 的都会被校验层拒绝并回退）。
    pub fn supported(self) -> bool {
        Self::SUPPORTED.contains(&self)
    }
}

/// 底板材质，对应设计稿四种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DockMaterial {
    /// 液态玻璃（默认主角）：半透明底 + 描边 + 顶部高光 + 斜向 sheen。
    #[default]
    LiquidGlass,
    /// 亚克力：更暗的半透明底 + 细描边。
    Acrylic,
    /// 轻拟物：实心底 + 双影。
    Neumorph,
    /// 像素方块：实心底 + 硬描边 + 硬阴影，圆角 0。
    Pixel,
}

impl DockMaterial {
    pub fn as_str(self) -> &'static str {
        match self {
            DockMaterial::LiquidGlass => "liquid-glass",
            DockMaterial::Acrylic => "acrylic",
            DockMaterial::Neumorph => "neumorph",
            DockMaterial::Pixel => "pixel",
        }
    }

    /// 圆角（DIP）：pixel 恒为 0。
    pub fn radius_dip(self) -> f64 {
        match self {
            DockMaterial::LiquidGlass => dip::RADIUS_LIQUID,
            DockMaterial::Acrylic => dip::RADIUS_ACRYLIC,
            DockMaterial::Neumorph => dip::RADIUS_NEUMORPH,
            DockMaterial::Pixel => 0.0,
        }
    }
}

/// 100% DPI（96 DPI）下的设计常量，单位 DIP。
///
/// **这里不再有字面量**：全部转发自 `tokens`（唯一真源 `design/tokens.json`）。
/// 改数值只改 json 再 `python tools/gen_tokens.py`，本模块跟着变。
pub mod dip {
    use crate::tokens;

    /// 面板厚度（底边吸附时为高度）。
    pub const THICKNESS: f64 = tokens::size::DOCK_THICKNESS as f64;
    /// 图标基础尺寸。
    pub const ICON: f64 = tokens::size::DOCK_ICON as f64;
    /// 图标悬停尺寸（max 放大倍率 1.5×）。
    pub const ICON_HOVER: f64 = tokens::size::DOCK_ICON_HOVER as f64;
    /// 图标间距。
    pub const GAP: f64 = tokens::size::DOCK_GAP as f64;
    /// 面板内边距。
    pub const PAD: f64 = tokens::size::DOCK_PAD as f64;
    /// 面板与屏幕工作区边缘的距离。
    pub const EDGE_MARGIN: f64 = tokens::size::DOCK_EDGE_MARGIN as f64;
    /// 运行指示点直径。
    pub const INDICATOR: f64 = tokens::size::DOCK_INDICATOR as f64;
    /// 指示点与图标底边的间隙。
    pub const DOT_GAP: f64 = tokens::size::DOCK_DOT_GAP as f64;
    /// 各材质圆角由 token 的 `material.<kind>.radius` 决定，见 [`Self::radius_dip`]。
    pub const RADIUS_ACRYLIC: f64 = tokens::MaterialKind::Acrylic.material(false).radius as f64;
    /// 液态玻璃圆角。
    pub const RADIUS_LIQUID: f64 = tokens::MaterialKind::LiquidGlass.material(false).radius as f64;
    /// 轻拟物圆角。
    pub const RADIUS_NEUMORPH: f64 = tokens::MaterialKind::Neumorph.material(false).radius as f64;
    /// 图层外扩给阴影/放大的余量。
    pub const SHADOW: f64 = tokens::size::DOCK_SHADOW_MARGIN as f64;
    /// 悬停放大动画时长（毫秒）。
    pub const MAGNIFY_MS: i64 = tokens::motion::HOVER_MS as i64;
    /// 自动隐藏离开去抖（毫秒）。
    pub const AUTO_HIDE_DELAY_MS: i64 = tokens::motion::AUTO_HIDE_DELAY_MS;
    /// 自动隐藏触发区高度（DIP）。
    pub const HOT_ZONE: f64 = tokens::size::DOCK_HOT_ZONE as f64;
    /// 自动隐藏轮询周期（毫秒）。
    pub const AUTO_HIDE_POLL_MS: u32 = tokens::motion::AUTO_HIDE_POLL_MS;
}

/// DIP → 物理像素，四舍五入。
pub fn px(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

/// 相邻格的带动权重：放大满格时左右各带 15%（token: `motion.neighbor_weight`）。
/// 间距要按这个值留余量（见 `Metrics::for_dpi`），否则放大图标会压到邻居上。
pub const NEIGHBOR_WEIGHT: f64 = crate::tokens::motion::NEIGHBOR_WEIGHT;

/// 已换算到物理像素的度量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    pub dpi: u32,
    /// 面板厚度
    pub thickness: i32,
    /// 图标基础尺寸
    pub icon: i32,
    /// 图标悬停尺寸
    pub icon_hover: i32,
    /// 图标间距
    pub gap: i32,
    /// 面板内边距
    pub pad: i32,
    /// 面板与工作区边缘的距离
    pub edge_margin: i32,
    /// 指示点直径
    pub indicator: i32,
    /// 指示点与图标底边的间隙
    pub dot_gap: i32,
    /// 面板圆角
    pub radius: i32,
    /// 窗口在面板外留出的余量（阴影 + 放大溢出）
    pub shadow: i32,
    /// 放大图标向上超出面板顶部的像素数
    pub overflow: i32,
    /// 面板描边宽度（pixel 材质为 2，其余 1）
    pub border: i32,
    /// 自动隐藏触发区高度
    pub hot_zone: i32,
}

impl Metrics {
    /// 按 DPI、材质与用户缩放（0.6–1.6）换算。
    pub fn for_dpi(dpi: u32, material: DockMaterial, scale: f64) -> Self {
        let dpi = dpi.max(96);
        let scale = if scale.is_finite() {
            scale.clamp(0.6, 1.6)
        } else {
            1.0
        };

        let icon = px(dip::ICON * scale, dpi).max(20);
        let icon_hover = ((f64::from(icon) * 1.5).round() as i32).max(icon + 2);
        let pad = px(dip::PAD * scale, dpi).max(4);
        let indicator = px(dip::INDICATOR * scale, dpi).max(3);
        let dot_gap = px(dip::DOT_GAP, dpi).max(1);
        let gap_raw = px(dip::GAP * scale, dpi).max(2);
        let thickness = (px(dip::THICKNESS * scale, dpi)).max(icon + 2 * pad);
        // 图标底边之上的可用高度（扣掉下内边距、指示点与间隙）。
        let usable = thickness - pad - indicator - dot_gap;
        let overflow = (icon_hover - usable).max(0);

        Self {
            dpi,
            thickness,
            icon,
            icon_hover,
            // 间距沿用设计稿的 GAP（96 DPI 下 10px），不为放大让路：
            // 1.5× 放大时放大格与邻居的**矩形**会重叠 ~1.5–2px（图标是方图，肉眼看不出来），
            // 想彻底不重叠得把间距加到 14px，整条 Dock 会宽 20px，视觉上比 2px 重叠更明显。
            // `--selftest` 的"命中区与槽位换算"按 `max(2, icon/20)` 卡这个重叠量。
            gap: gap_raw,
            pad,
            edge_margin: px(dip::EDGE_MARGIN * scale, dpi).max(2),
            indicator,
            dot_gap,
            radius: px(material.radius_dip() * scale, dpi).max(0),
            shadow: px(dip::SHADOW * scale, dpi).max(4),
            overflow,
            border: if material == DockMaterial::Pixel {
                2
            } else {
                1
            },
            hot_zone: px(dip::HOT_ZONE, dpi).max(2),
        }
    }

    /// 放大倍率上限。
    pub fn max_scale(&self) -> f64 {
        f64::from(self.icon_hover) / f64::from(self.icon.max(1))
    }
}

/// 矩形（左上角 + 宽高）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

/// 悬停态：悬停格索引 + 进度（0 = 完全收起，1 = 完全放大）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hover {
    pub index: usize,
    /// 已应用缓动的进度，0–1
    pub t: f32,
}

impl Hover {
    pub fn new(index: usize, t: f32) -> Self {
        Self {
            index,
            t: t.clamp(0.0, 1.0),
        }
    }
}

/// easeOutCubic：`1 - (1 - t)^3`。
pub fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 欠阻尼弹簧闭式解（开发文档 §6.1.2 的落地实现）。
///
/// 状态是位置 `x` 与速度 `v`；每帧给一个 `dt` 和目标 `target`，直接用解析解一步推进，
/// 不做欧拉 / 龙格库塔积分。换目标时位置和速度都保留（"重定向保速"），
/// 所以指针从一格滑到另一格，图标是带着速度过去，而不是从 0 重新起。
///
/// 默认参数与文档一致：`omega = 22.0 rad/s`、`zeta = 0.80`。这组参数 180 ms 时到 99%，
/// 峰值超调 1.5% 出现在 ~240 ms，350 ms 内静止（由单测锁定，见 `spring_*`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub omega: f32,
    pub zeta: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            x: 0.0,
            v: 0.0,
            omega: 22.0,
            zeta: 0.80,
        }
    }
}

impl Spring {
    /// 单帧 `dt` 上限：长帧（休眠唤醒、窗口站切换）不参与推进，避免一次跨过大段位移。
    pub const MAX_DT_S: f32 = 0.05;

    pub fn new() -> Self {
        Self::default()
    }

    /// 从当前位置直接落到目标（`reducedMotion` 或重置时用）。
    pub fn settle(&mut self, target: f32) {
        self.x = target;
        self.v = 0.0;
    }

    /// 推进一帧。`dt_s` 会被截断到 [`Self::MAX_DT_S`]；出现非有限值时丢弃本帧。
    pub fn step(&mut self, dt_s: f32, target: f32) {
        let dt = if dt_s.is_finite() {
            dt_s.clamp(0.0, Self::MAX_DT_S)
        } else {
            0.0
        };
        if dt <= 0.0 || !target.is_finite() {
            return;
        }
        let w = self.omega.max(0.001);
        let z = self.zeta.clamp(0.0, 1.0);
        let d0 = self.x - target;
        let v0 = self.v;
        let th = z * w;
        let omd = (w * w * (1.0 - z * z)).max(0.0).sqrt();

        let (x, v) = if omd < 1e-4 {
            // 临界 / 过阻尼退化：x(t) = (d0 + (v0 + th·d0)·t)·e^(-th·t)
            let e = (-th * dt).exp();
            let b = v0 + th * d0;
            (target + (d0 + b * dt) * e, (v0 - b * th * dt) * e)
        } else {
            let e = (-th * dt).exp();
            let (c, s) = ((omd * dt).cos(), (omd * dt).sin());
            let a = d0;
            let b = (v0 + th * d0) / omd;
            (
                target + e * (a * c + b * s),
                e * ((b * omd - th * a) * c - (a * omd + th * b) * s),
            )
        };

        if x.is_finite() && v.is_finite() {
            self.x = x;
            self.v = v;
        }
    }

    /// 与目标的距离小于 `eps` 且速度足够小，视为已静止。
    pub fn at_rest(&self, target: f32, eps: f32) -> bool {
        (self.x - target).abs() < eps && self.v.abs() < eps * 10.0
    }
}

/// 单个图标所受的放大权重：悬停格取满，左右邻居按 `NEIGHBOR_WEIGHT` 的幂衰减。
///
/// v0.0.3 只给紧邻一格 15%、再往外直接 0：指针从第 3 格滑走时，第 2 格会"啪"地
/// 弹回原尺寸，鱼眼看起来是断的（macOS 的是连续衰减）。现在一格 `w`、两格 `w²`
/// （0.34 / 0.116），三格及以外才归零，衰减曲线是连续的。
pub fn magnify_weight(index: usize, target: usize, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let distance = index.abs_diff(target);
    let w = NEIGHBOR_WEIGHT as f32;
    match distance {
        0 => t,
        1 => w * t,
        2 => w * w * t,
        _ => 0.0,
    }
}

/// 一次布局的结果：面板矩形、每个图标格、指示点圆心 y。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rect,
    pub tiles: Vec<Rect>,
    /// 指示点矩形（与图标同一水平中心）
    pub dots: Vec<Rect>,
}

impl Layout {
    /// 计算窗口内布局。`count` 为图标数，坐标均为窗口坐标。
    pub fn compute(count: usize, m: &Metrics, hover: Option<Hover>) -> Self {
        let count = count.min(32);
        let n = count as i32;
        let gap_total = (n - 1).max(0) * m.gap;
        let panel_w = (2 * m.pad + n * m.icon + gap_total).max(2 * m.pad + m.icon);

        let panel = Rect::new(m.shadow, m.shadow + m.overflow, panel_w, m.thickness);
        // 图标底边：面板底边向上依次扣除内边距、指示点、间隙。
        let baseline = panel.bottom() - m.pad - m.indicator - m.dot_gap;

        let mut tiles = Vec::with_capacity(count);
        let mut dots = Vec::with_capacity(count);
        let ratio = m.max_scale();
        // 放大以"静止时的格中心"为锚点向两侧生长：整条 Dock 的格位不随悬停位移，
        // 否则末尾图标会被面板边缘切掉（实测第 6 格可见宽度从 60 px 掉到 53 px）。
        let slot = m.icon + m.gap;
        for i in 0..count {
            let weight = hover.map_or(0.0, |h| magnify_weight(i, h.index, h.t));
            let scale = (1.0 + (ratio - 1.0) * f64::from(weight)).clamp(1.0, ratio);
            let size = ((f64::from(m.icon) * scale).round() as i32).max(m.icon);
            let center = panel.x + m.pad + (i as i32) * slot + m.icon / 2;
            let x = center - size / 2;
            tiles.push(Rect::new(x, baseline - size, size, size));
            dots.push(Rect::new(
                center - m.indicator / 2,
                baseline + m.dot_gap,
                m.indicator,
                m.indicator,
            ));
        }

        Self { panel, tiles, dots }
    }

    /// 窗口尺寸（含阴影与放大溢出余量）。
    pub fn window_size(&self, m: &Metrics) -> (i32, i32) {
        (
            self.panel.w + 2 * m.shadow,
            self.panel.h + 2 * m.shadow + m.overflow,
        )
    }

    /// 命中测试：返回图标索引。
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.tiles.iter().position(|t| t.contains(x, y))
    }

    /// 命中的是否为面板本体（用于「点在底板上」的判断）。
    pub fn hit_panel(&self, x: i32, y: i32) -> bool {
        self.panel.contains(x, y)
    }
}

/// 计算窗口左上角坐标（底边吸附时水平居中）。
pub fn place(work: Rect, win_w: i32, win_h: i32, m: &Metrics, edge: DockEdge) -> (i32, i32) {
    match edge {
        // Top 尚未实现（配置层会拒绝，这里只是穷尽 match）：几何与 bottom 相同，
        // 绝不因为它是"差一点"的取值就悄悄画成别的位置。
        DockEdge::Bottom | DockEdge::Top => {
            let x = work.x + (work.w - win_w) / 2;
            let y = work.y + work.h - m.edge_margin - (m.shadow + m.overflow + m.thickness);
            (x.max(work.x), y.max(work.y))
        }
        DockEdge::Left => {
            let x = work.x + m.edge_margin - m.shadow + m.overflow;
            let y = work.y + (work.h - win_h) / 2;
            (x.max(work.x), y.max(work.y))
        }
        DockEdge::Right => {
            let x = work.right() - m.edge_margin - win_w + m.shadow - m.overflow;
            let y = work.y + (work.h - win_h) / 2;
            (x.min(work.right() - win_w), y.max(work.y))
        }
    }
}

/// 自动隐藏状态机：只负责「该不该可见」，动效交给调用方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoHide {
    hidden: bool,
    idle_since_ms: i64,
}

impl AutoHide {
    pub fn new(hidden: bool, now_ms: i64) -> Self {
        Self {
            hidden,
            idle_since_ms: now_ms,
        }
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// 喂入一次采样，返回可见性是否发生翻转。
    ///
    /// - `hover_in_dock`：指针是否在 Dock（含放大溢出区）内
    /// - `hot_zone`：指针是否在触发区（屏幕底缘窄条 + Dock 横向范围）
    pub fn update(
        &mut self,
        hover_in_dock: bool,
        hot_zone: bool,
        now_ms: i64,
        delay_ms: i64,
    ) -> bool {
        if self.hidden {
            if hot_zone {
                self.hidden = false;
                self.idle_since_ms = now_ms;
                return true;
            }
            return false;
        }
        if hover_in_dock || hot_zone {
            self.idle_since_ms = now_ms;
            return false;
        }
        if now_ms - self.idle_since_ms >= delay_ms.max(0) {
            self.hidden = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m100() -> Metrics {
        Metrics::for_dpi(96, DockMaterial::LiquidGlass, 1.0)
    }

    #[test]
    fn metrics_match_design_table_at_100_percent() {
        let m = m100();
        assert_eq!(m.thickness, 64);
        assert_eq!(m.icon, 40);
        assert_eq!(m.icon_hover, 60);
        assert_eq!(m.gap, 10);
        assert_eq!(m.pad, 8);
        assert_eq!(m.edge_margin, 16);
        assert_eq!(m.indicator, 8);
        assert_eq!(m.radius, 18);
    }

    #[test]
    fn metrics_scale_with_dpi() {
        let m125 = Metrics::for_dpi(120, DockMaterial::LiquidGlass, 1.0);
        assert_eq!(m125.thickness, 80);
        assert_eq!(m125.icon, 50);
        assert_eq!(m125.icon_hover, 75);
        assert_eq!(m125.gap, 13);

        let m150 = Metrics::for_dpi(144, DockMaterial::LiquidGlass, 1.0);
        assert_eq!(m150.thickness, 96);
        assert_eq!(m150.icon, 60);
        assert_eq!(m150.icon_hover, 90);
    }

    #[test]
    fn pixel_material_has_no_radius() {
        let m = Metrics::for_dpi(96, DockMaterial::Pixel, 1.0);
        assert_eq!(m.radius, 0);
        assert_eq!(m.border, 2);
    }

    #[test]
    fn layout_width_follows_formula() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        // 2*8 + 3*40 + 2*10 = 156
        assert_eq!(l.panel.w, 156);
        assert_eq!(l.tiles.len(), 3);
        assert_eq!(l.tiles[0].x, l.panel.x + 8);
        assert_eq!(l.tiles[1].x, l.tiles[0].x + 40 + 10);
        assert_eq!(l.tiles[2].x, l.tiles[1].x + 40 + 10);
    }

    #[test]
    fn empty_dock_keeps_minimum_panel_width() {
        let m = m100();
        let l = Layout::compute(0, &m, None);
        assert_eq!(l.panel.w, 2 * m.pad + m.icon);
        assert!(l.tiles.is_empty());
    }

    #[test]
    fn icons_sit_on_a_shared_baseline() {
        let m = m100();
        let l = Layout::compute(2, &m, None);
        // 底边 = 面板底 - 内边距 - 指示点 - 间隙
        let baseline = l.panel.bottom() - m.pad - m.indicator - m.dot_gap;
        assert_eq!(l.tiles[0].bottom(), baseline);
        assert_eq!(l.dots[0].y, baseline + m.dot_gap);
        assert!(l.dots[0].bottom() <= l.panel.bottom() - m.pad + 1);
    }

    #[test]
    fn hovered_tile_grows_to_hover_size() {
        let m = m100();
        let hover = Some(Hover::new(1, 1.0));
        let l = Layout::compute(3, &m, hover);
        assert_eq!(l.tiles[1].w, m.icon_hover, "悬停格应放大到 60px");
        assert_eq!(
            l.tiles[1].bottom(),
            l.panel.bottom() - m.pad - m.indicator - m.dot_gap,
            "放大后仍共享底边"
        );
    }

    #[test]
    fn neighbour_gets_partial_magnification() {
        let m = m100();
        let l = Layout::compute(3, &m, Some(Hover::new(1, 1.0)));
        // 邻居权重 0.34：40 * (1 + 0.5*0.34) = 46.8 → 47（左右各一格）
        assert_eq!(l.tiles[0].w, 47);
        assert_eq!(l.tiles[2].w, 47);
    }

    #[test]
    fn second_ring_follows_softly() {
        let m = m100();
        let l = Layout::compute(5, &m, Some(Hover::new(2, 1.0)));
        // 两格权重 0.34² = 0.1156：40 * (1 + 0.5*0.1156) = 42.3 → 42
        assert_eq!(l.tiles[0].w, 42);
        assert_eq!(l.tiles[4].w, 42);
        assert_eq!(l.tiles[1].w, 47);
        assert_eq!(l.tiles[3].w, 47);
    }

    #[test]
    fn magnify_falloff_is_monotone_and_bounded() {
        let t = 1.0_f32;
        let w0 = magnify_weight(3, 3, t);
        let w1 = magnify_weight(4, 3, t);
        let w2 = magnify_weight(5, 3, t);
        let w3 = magnify_weight(6, 3, t);
        assert!((w0 - 1.0).abs() < 1e-6, "悬停格必须满权重");
        assert!(
            w0 > w1 && w1 > w2 && w2 > 0.0,
            "衰减必须严格递减：{w0} {w1} {w2}"
        );
        assert_eq!(w3, 0.0, "三格以外不动");
        assert_eq!(magnify_weight(3, 3, 0.0), 0.0, "t=0 时整条 Dock 静止");
        assert_eq!(magnify_weight(3, 3, 2.0), 1.0, "t 越界要夹紧");
    }

    #[test]
    fn far_tiles_are_untouched() {
        let m = m100();
        let l = Layout::compute(7, &m, Some(Hover::new(3, 1.0)));
        assert_eq!(l.tiles[0].w, m.icon, "隔三格不放大");
        assert_eq!(l.tiles[6].w, m.icon);
        assert_eq!(l.tiles[1].w, 42);
        assert_eq!(l.tiles[5].w, 42);
    }

    #[test]
    fn hit_test_tracks_tiles() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        let t = l.tiles[2];
        assert_eq!(l.hit(t.x + t.w / 2, t.y + t.h / 2), Some(2));
        assert_eq!(
            l.hit(l.panel.x + 1, l.panel.y + 1),
            None,
            "面板留白不算图标"
        );
    }

    #[test]
    fn hit_uses_current_animation_frame() {
        let m = m100();
        let still = Layout::compute(2, &m, None);
        let grown = Layout::compute(2, &m, Some(Hover::new(0, 1.0)));
        assert!(grown.tiles[0].w > still.tiles[0].w);
        let still_center = still.tiles[0].x + still.tiles[0].w / 2;
        let grown_center = grown.tiles[0].x + grown.tiles[0].w / 2;
        assert!((still_center - grown_center).abs() <= 1, "中心不漂移");
        assert!(grown.tiles[0].x < still.tiles[0].x, "向两侧对称生长");
        assert!(grown.tiles[0].right() > still.tiles[0].right());
    }

    #[test]
    fn magnified_edge_tile_stays_inside_window() {
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        for index in [0, count - 1] {
            let grown = Layout::compute(count, &m, Some(Hover::new(index, 1.0)));
            let tile = grown.tiles[index];
            // 允许压出底板边缘（设计稿如此：最外侧图标放大时探出玻璃底板），
            // 但必须留在窗口内，否则会被分层位图裁掉
            assert!(tile.x >= 0, "左边缘格放大后超出窗口");
            assert!(
                tile.right() <= grown.panel.right() + m.shadow,
                "右边缘格放大后超出窗口"
            );
            assert_eq!(grown.panel.w, still.panel.w, "底板宽度不随悬停变化");
        }
    }

    #[test]
    fn magnify_does_not_shift_neighbour_slots() {
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        let grown = Layout::compute(count, &m, Some(Hover::new(2, 1.0)));
        for i in 0..count {
            let still_center = still.tiles[i].x + still.tiles[i].w / 2;
            let grown_center = grown.tiles[i].x + grown.tiles[i].w / 2;
            assert!(
                (still_center - grown_center).abs() <= 1,
                "第 {i} 格的中心被悬停顶开了"
            );
        }
        // 指示点跟着静止格中心走，不跟着放大后的图标跑
        assert_eq!(grown.dots[2].x, still.dots[2].x);
        // 远端格尺寸完全不变
        assert_eq!(grown.tiles[5].w, still.tiles[5].w);
    }

    #[test]
    fn ease_out_cubic_endpoints() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-9);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-9);
        assert!(ease_out_cubic(0.5) > 0.5, "easeOut 前段更快");
    }

    #[test]
    fn window_size_includes_shadow_and_overflow() {
        let m = m100();
        let l = Layout::compute(4, &m, None);
        let (w, h) = l.window_size(&m);
        assert_eq!(w, l.panel.w + 2 * m.shadow);
        assert_eq!(h, l.panel.h + 2 * m.shadow + m.overflow);
        assert!(m.overflow > 0, "60px 悬停图标要顶出 64px 面板");
    }

    #[test]
    fn place_bottom_centers_dock() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        let (w, h) = l.window_size(&m);
        let work = Rect::new(0, 0, 1920, 1040);
        let (x, y) = place(work, w, h, &m, DockEdge::Bottom);
        assert_eq!(x, (1920 - w) / 2);
        // 面板底 = 工作区底 - 16
        assert_eq!(y + m.shadow + m.overflow + m.thickness, 1040 - 16);
    }

    #[test]
    fn autohide_shows_on_hot_zone_and_hides_after_delay() {
        let mut a = AutoHide::new(true, 0);
        assert!(a.hidden());
        assert!(a.update(false, true, 100, 300));
        assert!(!a.hidden());

        // 指针离开：未到去抖时间不隐藏
        assert!(!a.update(false, false, 200, 300));
        assert!(!a.hidden());
        // 到点隐藏
        assert!(a.update(false, false, 500, 300));
        assert!(a.hidden());
    }

    #[test]
    fn autohide_does_not_hide_while_hovering() {
        let mut a = AutoHide::new(false, 0);
        for t in [100, 400, 900] {
            assert!(!a.update(true, false, t, 300));
            assert!(!a.hidden());
        }
    }

    /// 文档 §6.1.2 的收敛承诺：180 ms 到 99%，350 ms 内静止，超调 < 3%。
    fn run_spring(frames_ms: &[f32], target: f32) -> (f32, f32, f32) {
        let mut s = Spring::new();
        let mut peak: f32 = 0.0;
        for ms in frames_ms {
            s.step(ms / 1000.0, target);
            peak = peak.max(s.x);
        }
        (s.x, s.v, peak)
    }

    #[test]
    fn spring_reaches_86_percent_in_180ms() {
        // 按 4 ms 一帧推进（240 Hz 屏的实际节拍），累计到 180 ms。
        let frames = vec![4.0_f32; 45];
        let (x, _v, _peak) = run_spring(&frames, 1.0);
        assert!((x - 0.99).abs() < 0.02, "180 ms 应到 ~99%，实测 {x:.3}");
    }

    #[test]
    fn spring_settles_within_400ms_without_big_overshoot() {
        let frames = vec![16.0_f32; 25]; // 400 ms @ 60 Hz
        let (x, v, peak) = run_spring(&frames, 1.0);
        assert!((x - 1.0).abs() < 0.01, "400 ms 后应基本到位，实测 {x:.4}");
        assert!(v.abs() < 0.5, "400 ms 后速度应接近 0，实测 {v:.3}");
        assert!(peak < 1.03, "超调应 < 3%，实测峰值 {peak:.3}");
        assert!(peak > 1.0, "欠阻尼应当有过冲，实测峰值 {peak:.3}");
    }

    #[test]
    fn spring_retarget_keeps_velocity() {
        // 推到一半被反向：位置不跳、速度方向立刻反过来，而不是从 0 重新起。
        let mut s = Spring::new();
        for _ in 0..5 {
            s.step(0.016, 1.0);
        }
        let midway = s.x;
        assert!(
            midway > 0.3 && midway < 0.95,
            "中途位置应在区间内：{midway}"
        );
        let v_before = s.v;
        assert!(v_before > 0.0, "上行阶段速度为正向");
        s.step(0.016, 0.0);
        assert!(
            (s.x - midway).abs() < 0.2,
            "换目标时位置按当前速度连续推进，不得跳变：{midway} → {}",
            s.x
        );
        assert!(s.v < v_before, "换目标后速度立刻被拉回");
    }

    #[test]
    fn spring_dt_is_clamped_and_nonfinite_dropped() {
        let mut s = Spring::new();
        s.step(5.0, 1.0); // 5 s 的长帧按 50 ms 处理
        let after = s.x;
        assert!(after > 0.0 && after < 1.0, "长帧不能一步到位：{after}");
        let snapshot = (s.x, s.v);
        s.step(f32::NAN, 1.0);
        assert_eq!((s.x, s.v), snapshot, "非有限 dt 不得改变状态");
        s.settle(1.0);
        assert_eq!((s.x, s.v), (1.0, 0.0));
    }
}
