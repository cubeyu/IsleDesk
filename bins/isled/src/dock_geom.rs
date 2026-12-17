//! v0.0.3 单体应用（`isled.exe`）那块紧凑 Dock 的纯几何：40 DIP 图标、内容派生面板宽、
//! 指示点、四边停靠、鱼眼权重。
//!
//! **这不是 Dock 表面（`crates/isle-dock`）的几何。** 表面那套按「实际屏幕 + DPI」算，
//! 唯一入口是 [`isle_core::dock::Shell::for_screen`]；本模块的坐标模型不同（面板宽随图标数
//! 变化、没有屏幕尺寸概念），只服务 `bins/isled` 这个窗口。
//! 放在 bin 里是刻意的：`bins/*` 不会被任何 crate 依赖，共享 crate 的读者因此拿不到第二套
//! Dock 尺寸 —— 这是编译器给的边界，不是注释约定。
//!
//! 逻辑与搬走前逐行相同（只把 `crate::tokens` 改成 `isle_core::tokens`、`crate::tokens::…`
//! 改成 `isle_core::tokens::…`），单测一并搬来。

use isle_core::dock::{elastic, px, DockEdge, DockMaterial, Hover, Rect};

/// 100% DPI（96 DPI）下的设计常量，单位 DIP。
///
/// **这里不再有字面量**：全部转发自 `tokens`（唯一真源 `design/tokens.json`）。
/// 改数值只改 json 再 `python tools/gen_tokens.py`，本模块跟着变。
pub mod dip {
    use isle_core::tokens;

    /// 面板厚度（底边吸附时为高度）。
    pub const THICKNESS: f64 = tokens::size::DOCK_THICKNESS as f64;
    /// 图标基础尺寸。
    pub const ICON: f64 = tokens::size::DOCK_ICON as f64;
    /// 闭式解鱼眼的峰值放大倍率（token 里 `DOCK_ICON_HOVER` 与它同源，别另造一套）。
    pub const MAGNIFY_MAX_SCALE: f64 = tokens::size::DOCK_MAGNIFY_MAX_SCALE;
    /// 闭式解鱼眼的影响半径（DIP）：指针与图标的距离超过它就不再放大。
    pub const MAGNIFY_RANGE: f64 = tokens::size::DOCK_MAGNIFY_RANGE as f64;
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
    /// 各材质圆角由 token 的 `material.<kind>.radius` 决定，见 [`radius_dip`]。
    pub const RADIUS_ACRYLIC: f64 = tokens::MaterialKind::Acrylic.material(false).radius as f64;
    /// 液态玻璃圆角。
    pub const RADIUS_LIQUID: f64 = tokens::MaterialKind::LiquidGlass.material(false).radius as f64;
    /// 轻拟物圆角。
    pub const RADIUS_NEUMORPH: f64 = tokens::MaterialKind::Neumorph.material(false).radius as f64;
    /// 图层外扩给阴影/放大的余量。
    pub const SHADOW: f64 = tokens::size::DOCK_SHADOW_MARGIN as f64;
    /// 自动隐藏离开去抖（毫秒）。
    pub const AUTO_HIDE_DELAY_MS: i64 = tokens::motion::AUTO_HIDE_DELAY_MS;
    /// 自动隐藏触发区高度（DIP）。
    pub const HOT_ZONE: f64 = tokens::size::DOCK_HOT_ZONE as f64;
}

/// 相邻格的带动权重：放大满格时左右各带 15%（token: `motion.neighbor_weight`）。
/// 间距要按这个值留余量（见 `Metrics::for_dpi`），否则放大图标会压到邻居上。
pub const NEIGHBOR_WEIGHT: f64 = isle_core::tokens::motion::NEIGHBOR_WEIGHT;

/// 材质圆角（DIP）：pixel 恒为 0。
fn radius_dip(material: DockMaterial) -> f64 {
    match material {
        DockMaterial::LiquidGlass => dip::RADIUS_LIQUID,
        DockMaterial::Acrylic => dip::RADIUS_ACRYLIC,
        DockMaterial::Neumorph => dip::RADIUS_NEUMORPH,
        DockMaterial::Pixel => 0.0,
    }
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
        let icon_hover = ((f64::from(icon) * dip::MAGNIFY_MAX_SCALE).round() as i32).max(icon + 2);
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
            radius: px(radius_dip(material) * scale, dpi).max(0),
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

    /// 鱼眼影响半径（窗口坐标）。
    ///
    /// 按"多少个图标宽"折算，而不是存一个死像素数：这样 96/120/144/192 DPI
    /// 和用户缩放（0.6–1.6）都不必各自配一份半径。
    pub fn magnify_range(&self) -> f64 {
        f64::from(self.icon.max(1)) * (dip::MAGNIFY_RANGE / dip::ICON)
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

        let mut tiles = Vec::with_capacity(count);
        let mut dots = Vec::with_capacity(count);
        let ratio = m.max_scale();
        let slot = m.icon + m.gap;

        // 弹性带：行坐标从面板内边距起算，指针（或悬停格中心）是拉伸中心。
        let slot_f = f64::from(slot);
        let row_w = (n as f64 * slot_f - f64::from(m.gap)).max(1.0);
        let t = hover.map_or(0.0, |h| f64::from(h.t));
        let anchor = hover.and_then(|h| h.pointer).unwrap_or_else(|| {
            hover.map_or(0.0, |h| (h.index as f64) * slot_f + f64::from(m.icon) * 0.5)
        });
        // 指针压住的那一格的基准区间：要求它正好长到 max_scale
        let focus = hover.map(|h| {
            let i = h.index.min(count.saturating_sub(1)) as f64;
            let l = i * slot_f;
            (l, l + f64::from(m.icon))
        });
        let band = elastic::Band::with_focus(
            row_w,
            anchor,
            1.0 + (ratio - 1.0) * t,
            m.magnify_range(),
            if t > 0.0 { focus } else { None },
        );

        // 行被拉长（而不是把邻居压小去付费）——底板跟着长，居中，像 macOS 那样整体变宽。
        let span = (band.map(row_w) - band.map(0.0)).max(1.0);
        let panel_w = (2 * m.pad + span.round() as i32).max(2 * m.pad + m.icon);
        let panel = Rect::new(m.shadow, m.shadow + m.overflow, panel_w, m.thickness);
        // 图标底边：面板底边向上依次扣除内边距、指示点、间隙。
        let baseline = panel.bottom() - m.pad - m.indicator - m.dot_gap;

        // 从左到右记账，保证"上一格右边界 ≤ 这一格左边界"，重叠不可能出现。
        // 行在底板里居中：底板变宽是对称的，图标只往远离指针的方向走。
        let ox = panel.x as f64 + f64::from(m.pad) - (band.map(0.0) + band.map(row_w)) * 0.5
            + span * 0.5;
        let mut prev_right = i32::MIN;
        for i in 0..count {
            // 基准左右边 → 位移后的左右边：一次闭式，不累加、不猜邻居权重。
            let base_l = i as f64 * slot_f;
            let base_r = base_l + f64::from(m.icon);
            // 相邻格共用同一条"整数边"：左格右边界就是右格左边界，
            // 这样四舍五入不会把两格挤成重叠 1px，也不会因为各自取整而抖。
            let edge_l = (ox + band.map(base_l)).round() as i32;
            let edge_r = (ox + band.map(base_r)).round() as i32;
            // 尺寸夹在 [icon, icon_hover]：橡皮带外段不缩、内段不长过头。
            let width = (edge_r - edge_l).clamp(m.icon, m.icon_hover);
            let size = width;
            let mut x = edge_l + (edge_r - edge_l) / 2 - size / 2;
            if x < prev_right {
                x = prev_right; // 兜底：取整也不许把两格叠起来
            }
            let center = x + size / 2;
            tiles.push(Rect::new(x, baseline - size, size, size));
            prev_right = x + size;
            dots.push(Rect::new(
                center - m.indicator / 2,
                baseline + m.dot_gap,
                m.indicator,
                m.indicator,
            ));
        }

        Self { panel, tiles, dots }
    }

    /// 旧算法（`NEIGHBOR_WEIGHT^距离` + 静止中心锚点）——**只给 A/B 取证用**，
    /// 生产路径走 [`Layout::compute`]。`ISLEDESK_DOCK_MAGNIFY=legacy` 时 bin 会调它。
    pub fn compute_legacy(count: usize, m: &Metrics, hover: Option<Hover>) -> Self {
        let count = count.min(32);
        let n = count as i32;
        let gap_total = (n - 1).max(0) * m.gap;
        let panel_w = (2 * m.pad + n * m.icon + gap_total).max(2 * m.pad + m.icon);
        let panel = Rect::new(m.shadow, m.shadow + m.overflow, panel_w, m.thickness);
        let baseline = panel.bottom() - m.pad - m.indicator - m.dot_gap;

        let mut tiles = Vec::with_capacity(count);
        let mut dots = Vec::with_capacity(count);
        let ratio = m.max_scale();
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
        // 弹性带：邻居跟着指针被拉开，比原尺寸大、但比悬停格小
        assert!(
            l.tiles[0].w > m.icon && l.tiles[0].w < m.icon_hover,
            "左邻居应部分放大，实测 {}",
            l.tiles[0].w
        );
        assert!(
            l.tiles[2].w > m.icon && l.tiles[2].w < m.icon_hover,
            "右邻居应部分放大，实测 {}",
            l.tiles[2].w
        );
        assert!(
            l.tiles[0].w.abs_diff(l.tiles[2].w) <= 1,
            "左右对称（指针在格心）"
        );
    }

    #[test]
    fn second_ring_follows_softly() {
        let m = m100();
        let l = Layout::compute(5, &m, Some(Hover::new(2, 1.0)));
        // 第二圈比第一圈小、比原尺寸不小（回落是连续的，不是权重表断崖）
        assert!(l.tiles[1].w >= m.icon && l.tiles[1].w < l.tiles[2].w);
        assert!(l.tiles[3].w >= m.icon && l.tiles[3].w < l.tiles[2].w);
        assert!(l.tiles[0].w <= l.tiles[1].w, "越远越小");
        assert!(l.tiles[4].w <= l.tiles[3].w);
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
        // 半径（90 px，约两格）以外不再被拉伸，尺寸回到原值（不缩不涨）
        assert_eq!(l.tiles[0].w, m.icon, "隔三格不放大");
        assert_eq!(l.tiles[6].w, m.icon);
        assert!(l.tiles[2].w > m.icon, "半径内应被拉起");
        assert!(l.tiles[4].w > m.icon);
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
        assert!(grown.tiles[0].x >= 0, "整格不许跑到窗口外");
        assert!(grown.tiles[0].right() <= grown.panel.w + 2 * m.shadow);
        assert!(grown.panel.w > still.panel.w, "底板跟着变宽");
    }

    #[test]
    fn neighbour_slots_are_pushed_by_the_band() {
        // 这条正是用户点名要的行为：悬停时邻居**跟着走位**，不是原地长大。
        // 坐标系：窗口会把底板居中到屏幕，所以比较要相对"底板中心"，不是相对窗口原点。
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        let grown = Layout::compute(count, &m, Some(Hover::new(2, 1.0)));
        let center = |l: &Layout, i: usize| -> i32 {
            let c = l.panel.x + l.panel.w / 2;
            l.tiles[i].x + l.tiles[i].w / 2 - c
        };
        assert!(
            center(&grown, 3) > center(&still, 3) + 1,
            "右侧邻居应被推开，still {} → grown {}",
            center(&still, 3),
            center(&grown, 3)
        );
        assert!(
            center(&grown, 1) < center(&still, 1) - 1,
            "左侧邻居应被推开，still {} → grown {}",
            center(&still, 1),
            center(&grown, 1)
        );
        // 位移是"从指针往外推"，两侧同向距增：左侧越来越左、右侧越来越右，
        // 到半径外饱和成平台（整段刚性平移），不会突然停住（那正是旧权重表的断崖）。
        let push = |i: usize| center(&grown, i) - center(&still, i);
        assert!(
            push(1) <= -1 && push(0) <= push(1),
            "左侧 {} / {}",
            push(0),
            push(1)
        );
        assert!(
            push(3) >= 1 && push(4) >= push(3),
            "右侧 {} / {}",
            push(3),
            push(4)
        );
        assert_eq!(push(4), push(5), "半径外应进平台（等量平移）");
        assert!(push(0).abs() <= m.icon, "平台位移不该超过一格：{}", push(0));
        assert!(push(2).abs() <= 3, "指针压住的那格几乎不动：{}", push(2));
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
            // 底板随悬停变宽（弹性带把行拉长，底板跟着长），但每格都得留在窗口里
            assert!(
                grown.panel.w >= still.panel.w,
                "底板只许长不许缩：{} vs {}",
                grown.panel.w,
                still.panel.w
            );
            assert!(
                grown.panel.w <= still.panel.w + 2 * m.icon,
                "底板增长应在一格量级内，实测 +{}",
                grown.panel.w - still.panel.w
            );
            for (i, t) in grown.tiles.iter().enumerate() {
                assert!(t.x >= 0, "第 {i} 格超出左窗");
                assert!(
                    t.right() <= grown.panel.w + 2 * m.shadow,
                    "第 {i} 格超出右窗"
                );
            }
        }
    }

    #[test]
    fn dots_follow_their_own_tile_centers() {
        // 指示点跟图标走（不再钉在静止槽位上），否则放大/被推开时会错位。
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        let grown = Layout::compute(count, &m, Some(Hover::new(2, 1.0)));
        for i in 0..count {
            let c = grown.tiles[i].x + grown.tiles[i].w / 2;
            assert_eq!(grown.dots[i].x, c - m.indicator / 2, "第 {i} 格指示点错位");
        }
        assert!(
            grown.dots[4].x > still.dots[4].x,
            "被推开那一格的指示点也跟着走"
        );
        // 远端格尺寸不变
        assert_eq!(grown.tiles[5].w, still.tiles[5].w);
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

    /// 原 `isle_selftest` 的「Dock 命中区与槽位换算」（`--selftest` 里的一项）搬到这里：
    /// 这套几何现在只存在于 bin 里，selftest 是 lib、不能依赖 bin，判据不能跟着丢。
    #[test]
    fn hit_slots_hold_at_96_120_144_192_dpi() {
        for dpi in [96u32, 120, 144, 192] {
            let m = Metrics::for_dpi(dpi, DockMaterial::LiquidGlass, 1.0);
            let count = 6usize;
            let layout = Layout::compute(count, &m, None);
            let slot = m.icon + m.gap;

            for (i, tile) in layout.tiles.iter().enumerate() {
                let (ccx, ccy) = (tile.x + tile.w / 2, tile.y + tile.h / 2);
                assert_eq!(
                    layout.hit(ccx, ccy),
                    Some(i),
                    "DPI {dpi}：第 {i} 格中心不命中本格"
                );
                // 格内左右各留 2px：仍在格内，必须命中本格
                let inside = tile.w / 2 - 2;
                for dx in [-inside, inside] {
                    assert_eq!(
                        layout.hit(ccx + dx, ccy),
                        Some(i),
                        "DPI {dpi}：第 {i} 格内偏移 {dx} 处不命中本格"
                    );
                }
                // 越过本格边界 1px：不许再算作本格（图标之间的间隙是"无主"的）
                for x in [tile.x - 1, tile.x + tile.w] {
                    assert_ne!(
                        layout.hit(x, ccy),
                        Some(i),
                        "DPI {dpi}：第 {i} 格边界外 x={x} 仍命中本格"
                    );
                }
                // 槽位中心间距必须是 icon+gap，钉住"格位不随悬停位移"
                if i > 0 {
                    let prev = &layout.tiles[i - 1];
                    let step = (tile.x + tile.w / 2) - (prev.x + prev.w / 2);
                    assert!(
                        (step - slot).abs() <= 1,
                        "DPI {dpi}：第 {i} 格与前一格中心距 {step} != {slot}"
                    );
                }
            }

            // 放大态：悬停第 1 格到满格，放大格与其左右邻格的中心仍要各归各位
            let zoomed = Layout::compute(count, &m, Some(Hover::new(1, 1.0)));
            for i in 0..count {
                let t = &zoomed.tiles[i];
                let (ccx, ccy) = (t.x + t.w / 2, t.y + t.h / 2);
                assert_eq!(
                    zoomed.hit(ccx, ccy),
                    Some(i),
                    "DPI {dpi} 放大态：第 {i} 格中心命中错位"
                );
            }
            // 放大后该格必须真的变大，否则"命中区跟着变大"就无从谈起
            assert!(
                zoomed.tiles[1].w > layout.tiles[1].w,
                "DPI {dpi}：放大态第 1 格没变宽"
            );
            // 放大态允许相邻格压一点（鱼眼本来就是"挤在一起"的），阈值按格宽比例给；
            // 真正的判据是"中心严格递增"——命中测试靠中心，不靠矩形不重叠。
            let overlap = zoomed.tiles[0].x + zoomed.tiles[0].w - zoomed.tiles[1].x;
            let allowed = 2.max(m.icon / 4);
            assert!(
                zoomed
                    .tiles
                    .windows(2)
                    .all(|w| w[1].x + w[1].w / 2 > w[0].x + w[0].w / 2),
                "DPI {dpi}：放大态格中心没有严格递增，命中会串格"
            );
            assert!(
                overlap <= allowed,
                "DPI {dpi}：放大态第 0/1 格重叠 {overlap}px > {allowed}px"
            );
        }
    }
}

#[cfg(test)]
mod elastic_tests {
    use super::*;

    fn metrics(dpi: u32) -> Metrics {
        Metrics::for_dpi(dpi, DockMaterial::LiquidGlass, 1.0)
    }

    /// 旧算法 vs 弹性带的几何对照表（`cargo test -p isle-core print_ab_geometry
    /// -- --ignored --nocapture`）。不参与常规测试，纯粹给像素 A/B 提供数字底。
    #[test]
    #[ignore = "取证用：打印 A/B 布局表"]
    fn print_ab_geometry() {
        for dpi in [96, 144] {
            let m = metrics(dpi);
            let count = 6;
            let hover = Some(Hover::new(2, 1.0));
            let old = Layout::compute_legacy(count, &m, hover);
            let new = Layout::compute(count, &m, hover);
            println!(
                "---- dpi={dpi} icon={} hover={} range={} count={count} 悬停第 2 格 ----",
                m.icon,
                m.icon_hover,
                m.magnify_range()
            );
            for (tag, l) in [("legacy", &old), ("elastic", &new)] {
                let ns: Vec<String> = l
                    .tiles
                    .iter()
                    .map(|t| format!("{}x{}@{}", t.w, t.h, t.x))
                    .collect();
                println!("{tag:7} panel_w={:4} tiles: {}", l.panel.w, ns.join("  "));
            }
            let center = |l: &Layout, i: usize| l.tiles[i].x + l.tiles[i].w / 2;
            let d: Vec<String> = (1..count)
                .map(|i| format!("{}", center(&new, i) - center(&old, i)))
                .collect();
            println!("        中心位移(新-旧) 逐格: {}\n", d.join(", "));
        }
    }

    #[test]
    fn falloff_hits_its_endpoints_with_zero_slope() {
        assert!((elastic::falloff(0.0) - 1.0).abs() < 1e-12);
        assert!(elastic::falloff(1.0).abs() < 1e-12);
        assert_eq!(elastic::falloff(1.2), 0.0, "超出半径必须精确归零");
        let h = 1e-6;
        assert!(
            (elastic::falloff(h) - elastic::falloff(0.0)).abs() / h < 1e-4,
            "d=0 处斜率应为 0"
        );
        assert!(
            (elastic::falloff(1.0 - h) - elastic::falloff(1.0)).abs() / h < 1e-4,
            "d=1 处斜率应为 0"
        );
        // 原函数端点：F(0)=0、F(1)=0.5，且 F 单调递增
        assert!(elastic::falloff_integral(0.0).abs() < 1e-12);
        assert!((elastic::falloff_integral(1.0) - 0.5).abs() < 1e-12);
        let mut prev = -1.0;
        for k in 0..=100 {
            let v = elastic::falloff_integral(k as f64 / 100.0);
            assert!(v > prev, "F 必须严格递增");
            prev = v;
        }
    }

    #[test]
    fn band_is_identity_without_stretch() {
        let band = elastic::Band::new(400.0, 123.0, 1.0, 90.0);
        for k in 0..=40 {
            let x = k as f64 * 10.0;
            assert!((band.map(x) - x).abs() < 1e-9, "没有拉伸时必须恒等映射");
        }
    }

    #[test]
    fn band_peak_reaches_max_scale() {
        let m = metrics(96);
        let ratio = m.max_scale();
        let band = elastic::Band::new(400.0, 200.0, ratio, m.magnify_range());
        assert!(
            (band.peak_scale() - ratio).abs() < 1e-3,
            "指针处应正好长到 max_scale：{} vs {ratio}",
            band.peak_scale()
        );
    }

    #[test]
    fn band_map_is_strictly_monotone_and_continuous() {
        let m = metrics(96);
        for anchor in [0.0, 37.0, 200.0, 383.0, 420.0, -30.0] {
            let band = elastic::Band::new(400.0, anchor, m.max_scale(), m.magnify_range());
            let mut prev = band.map(0.0);
            let mut max_jump: f64 = 0.0;
            for k in 1..=4000 {
                let x = k as f64 * 0.1;
                let cur = band.map(x);
                assert!(cur > prev, "anchor={anchor} x={x} 处映射不再单调（会重叠）");
                max_jump = max_jump.max(cur - prev);
                prev = cur;
            }
            // 0.1 px 的步长放大后不该跳变：上界给到 2×max_scale 已经足够宽
            assert!(
                max_jump < 0.1 * 2.0 * m.max_scale(),
                "anchor={anchor} 处位移不连续"
            );
            assert!((band.map(0.0)).abs() < 1e-9, "行左端不许漂");
            // 行只会被拉长（底板吸收），不会被压缩；倍率随 t=0 时严格等于原宽
            let span = band.map(400.0) - band.map(0.0);
            assert!(
                (span - 400.0).abs() < m.magnify_range(),
                "anchor={anchor} 行宽增长失控：{span}"
            );
        }
        // 同一指针位置、t=0 时行宽必须原样
        let m2 = metrics(96);
        let idle = elastic::Band::new(400.0, 220.0, 1.0, m2.magnify_range());
        assert!(
            (idle.map(400.0) - idle.map(0.0) - 400.0).abs() < 1e-6,
            "无悬停时必须零位移"
        );
    }

    #[test]
    fn tiles_never_overlap_for_any_pointer_position() {
        for dpi in [96, 120, 144, 192] {
            let m = metrics(dpi);
            let count = 6;
            let panel_w = Layout::compute(count, &m, None).panel.w;
            let row_w = f64::from(panel_w - 2 * m.pad);
            // 从行左端一路扫到行右端（含两侧越界 2 个图标宽），逐像素
            let mut x = -2.0 * f64::from(m.icon);
            while x <= row_w + 2.0 * f64::from(m.icon) {
                let abs_anchor = m.shadow as f64 + m.pad as f64 + x;
                let hover = Hover::at(0, 1.0, abs_anchor);
                let layout = Layout::compute(count, &m, Some(hover));
                let mut last_right = i32::MIN;
                for (i, tile) in layout.tiles.iter().enumerate() {
                    assert!(
                        tile.x >= last_right,
                        "dpi={dpi} pointer={abs_anchor:.1} 第 {i} 格与前一格重叠：{} < {}",
                        tile.x,
                        last_right
                    );
                    assert_eq!(tile.w, tile.h, "图标格必须是正方形");
                    last_right = tile.x + tile.w;
                }
                x += 1.0;
            }
        }
    }

    #[test]
    fn elastic_pulls_neighbours_where_weight_chain_did_not() {
        // 旧算法：邻居只是"各自长大"，中心不动；新算法：邻居被橡皮带推开。
        let m = metrics(96);
        let hover = Hover::at(
            2,
            1.0,
            m.shadow as f64 + m.pad as f64 + 2.5 * f64::from(m.icon + m.gap),
        );
        let old = Layout::compute_legacy(6, &m, Some(hover));
        let new = Layout::compute(6, &m, Some(hover));
        assert_ne!(old.tiles[3].x, new.tiles[3].x, "右侧邻居必须被推开");
        assert_ne!(old.tiles[1].x, new.tiles[1].x, "左侧邻居必须被推开");
        // 悬停格本身两种算法都应到顶
        assert!(
            new.tiles[2].w >= m.icon_hover - 1,
            "悬停格要长到 icon_hover：{}",
            new.tiles[2].w
        );
    }

    #[test]
    fn idle_layout_matches_legacy_exactly() {
        // 没有悬停时，新算法必须与 v0.0.4 的旧布局逐格一致（不引入回归）
        for dpi in [96, 120, 144, 192] {
            let m = metrics(dpi);
            let old = Layout::compute_legacy(6, &m, None);
            let new = Layout::compute(6, &m, None);
            assert_eq!(old.panel, new.panel);
            assert_eq!(old.tiles, new.tiles, "dpi={dpi} 静止态布局必须与旧算法一致");
            assert_eq!(old.dots, new.dots);
            // 且 t=0 的显式悬停也等价
            let still = Layout::compute(6, &m, Some(Hover::new(3, 0.0)));
            assert_eq!(still.tiles, old.tiles);
        }
    }

    #[test]
    fn range_scales_with_icon_size() {
        // 半径按图标宽折算 ⇒ 4 档 DPI 下"影响半径/图标宽"不变
        let base = metrics(96);
        let wide = metrics(192);
        assert!(
            (wide.magnify_range() / base.magnify_range() - (wide.icon as f64 / base.icon as f64))
                .abs()
                < 1e-9
        );
        assert!(
            (base.magnify_range() / base.icon as f64 - dip::MAGNIFY_RANGE / dip::ICON).abs()
                < 1e-12
        );
    }
}
