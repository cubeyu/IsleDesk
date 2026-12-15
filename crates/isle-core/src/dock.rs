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

/// 停靠边。v0.0.2 只实现 `Bottom`，`Left`/`Right` 在配置校验时回退。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    #[default]
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub fn as_str(self) -> &'static str {
        match self {
            DockEdge::Bottom => "bottom",
            DockEdge::Left => "left",
            DockEdge::Right => "right",
        }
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

/// 100% DPI（96 DPI）下的设计常量，单位 DIP。设计与文档的唯一数字来源。
pub mod dip {
    /// 面板厚度（底边吸附时为高度）。
    pub const THICKNESS: f64 = 64.0;
    /// 图标基础尺寸。
    pub const ICON: f64 = 40.0;
    /// 图标悬停尺寸（max 放大倍率 1.5×）。
    pub const ICON_HOVER: f64 = 60.0;
    /// 图标间距。
    pub const GAP: f64 = 10.0;
    /// 面板内边距。
    pub const PAD: f64 = 8.0;
    /// 面板与屏幕工作区边缘的距离。
    pub const EDGE_MARGIN: f64 = 16.0;
    /// 运行指示点直径。
    pub const INDICATOR: f64 = 8.0;
    /// 指示点与图标底边的间隙。
    pub const DOT_GAP: f64 = 3.0;
    /// 亚克力圆角。
    pub const RADIUS_ACRYLIC: f64 = 16.0;
    /// 液态玻璃圆角。
    pub const RADIUS_LIQUID: f64 = 18.0;
    /// 轻拟物圆角。
    pub const RADIUS_NEUMORPH: f64 = 20.0;
    /// 图层外扩给阴影/放大的余量。
    pub const SHADOW: f64 = 14.0;
    /// 悬停放大动画时长（毫秒）。
    pub const MAGNIFY_MS: i64 = 180;
    /// 自动隐藏离开去抖（毫秒）。文档未规定，取 320 ms。
    pub const AUTO_HIDE_DELAY_MS: i64 = 320;
    /// 自动隐藏触发区高度（像素）。文档未规定，取 4 DIP。
    pub const HOT_ZONE: f64 = 4.0;
    /// 自动隐藏轮询周期（毫秒）。
    pub const AUTO_HIDE_POLL_MS: u32 = 120;
}

/// DIP → 物理像素，四舍五入。
pub fn px(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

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
        let thickness = (px(dip::THICKNESS * scale, dpi)).max(icon + 2 * pad);
        // 图标底边之上的可用高度（扣掉下内边距、指示点与间隙）。
        let usable = thickness - pad - indicator - dot_gap;
        let overflow = (icon_hover - usable).max(0);

        Self {
            dpi,
            thickness,
            icon,
            icon_hover,
            gap: px(dip::GAP * scale, dpi).max(2),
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

/// 单个图标所受的放大权重：悬停格取满、左右各一格取 15%、其余为 0。
pub fn magnify_weight(index: usize, target: usize, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let distance = index.abs_diff(target);
    match distance {
        0 => t,
        1 => 0.15 * t,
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
        DockEdge::Bottom => {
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
        // 15% 权重：40 * (1 + 0.5*0.15) = 43（左右各一格）
        assert_eq!(l.tiles[0].w, 43);
        assert_eq!(l.tiles[2].w, 43);
    }

    #[test]
    fn far_tiles_are_untouched() {
        let m = m100();
        let l = Layout::compute(5, &m, Some(Hover::new(2, 1.0)));
        assert_eq!(l.tiles[0].w, m.icon, "隔两格不放大");
        assert_eq!(l.tiles[4].w, m.icon);
        assert_eq!(l.tiles[1].w, 43);
        assert_eq!(l.tiles[3].w, 43);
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
}
