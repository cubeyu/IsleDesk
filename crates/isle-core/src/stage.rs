//! 台前调度（Stage Manager）侧栏布局。
//!
//! 算法重写自 e1roy/stage-manager-for-windows（MIT，对照 commit
//! `a014272a7ee529362fd882c2cadb51cbe4c21595`），重点参考其 Go 实现
//! `stage_mgr_go/internal/app/layout.go` 的 `layoutStrip`：
//! - 卡片共享同一条左边，整组在侧栏内垂直居中；
//! - 卡片间距固定，内容放不下时整组按比例收缩（参考 `minCardScale` 思路）；
//! - 当前舞台卡片加高亮描边并略提亮。
//!
//! Go 代码不编译、不进本仓库；这里只借布局几何，用 Rust 重写。纯逻辑，Linux 可单测。

use crate::dock::Rect;

/// 一张舞台卡片的静态描述。
#[derive(Clone, Copy, Debug)]
pub struct StageCard {
    /// 应用名（占位文案，缩略图允许用渐变 + 名字占位）。
    pub app: &'static str,
    /// 卡片矩形（物理像素由调用方乘 DPI 缩放）。
    pub rect: Rect,
    /// 是否为当前舞台（高亮描边 + 略提亮）。
    pub active: bool,
}

/// 布局规格（DIP，绘制前由调用方乘 DPI 缩放）。
#[derive(Clone, Copy, Debug)]
pub struct StageSpec {
    pub card_w: i32,
    pub card_h: i32,
    pub gap: i32,
    /// 当前舞台卡片索引；`None` 表示无高亮。
    pub active: Option<usize>,
}

impl StageSpec {
    /// 本 spike 的默认口径：卡片 140×84、圆角 14、间距 12（任务规格）。
    pub fn default_macos(active: Option<usize>) -> Self {
        Self {
            card_w: 140,
            card_h: 84,
            gap: 12,
            active,
        }
    }
}

/// 把 `apps` 排进侧栏矩形 `(x, y, strip_w, strip_h)`，返回自上而下的卡片列表。
///
/// 参考 `layout.go` `layoutStrip`：整组高度 = `n·card_h + (n-1)·gap`，
/// 垂直居中；卡片在侧栏内水平居中。若整组高度超过侧栏可用高度，按比例收缩卡片尺寸
/// （下限 0.46，对齐上游 `minCardScale`）。
pub fn layout(
    x: i32,
    y: i32,
    strip_w: i32,
    strip_h: i32,
    apps: &[&'static str],
    spec: &StageSpec,
) -> Vec<StageCard> {
    let n = apps.len();
    if n == 0 || strip_w <= 0 || strip_h <= 0 {
        return Vec::new();
    }
    let min_scale = 0.46_f32; // 源自 stage-manager-for-windows layout.go `minCardScale`
    let mut card_w = spec.card_w as f32;
    let mut card_h = spec.card_h as f32;
    let mut gap = spec.gap as f32;

    let raw_total = n as f32 * card_h + (n - 1) as f32 * gap;
    let avail = strip_h as f32;
    let scale = if raw_total > avail {
        (avail / raw_total).max(min_scale)
    } else {
        1.0
    };
    card_w *= scale;
    card_h *= scale;
    gap *= scale;

    let total = n as f32 * card_h + (n - 1) as f32 * gap;
    // 整组放不下时按 minCardScale 收缩；收缩后仍超高则顶对齐，不允许卡片越出侧栏上沿。
    let y0 = y + ((strip_h as f32 - total) / 2.0).max(0.0).round() as i32;
    let card_x = x + ((strip_w as f32 - card_w) / 2.0).round() as i32;

    apps.iter()
        .enumerate()
        .map(|(i, &app)| {
            let cy = y0 + (i as f32 * (card_h + gap)).round() as i32;
            StageCard {
                app,
                rect: Rect::new(card_x, cy, card_w.round() as i32, card_h.round() as i32),
                active: spec.active == Some(i),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_are_ordered_and_gapped() {
        let apps = ["访达", "终端", "浏览器", "设置"];
        let spec = StageSpec::default_macos(Some(0));
        let cards = layout(12, 0, 168, 960, &apps, &spec);
        assert_eq!(cards.len(), 4);
        for w in &cards {
            assert_eq!(w.rect.w, 140);
            assert_eq!(w.rect.h, 84);
        }
        for pair in cards.windows(2) {
            let gap = pair[1].rect.y - pair[0].rect.bottom();
            assert_eq!(gap, 12, "卡片间距应为 12 DIP");
        }
        // 整组垂直居中：首卡顶 + 末卡底相对侧栏上下留白相等。
        let top = cards[0].rect.y;
        let bottom = cards[3].rect.bottom();
        assert_eq!(top, (960 - (4 * 84 + 3 * 12)) / 2);
        assert_eq!(960 - bottom, top);
    }

    #[test]
    fn active_flag_matches_spec() {
        let apps = ["访达", "终端"];
        let spec = StageSpec::default_macos(Some(1));
        let cards = layout(0, 0, 168, 400, &apps, &spec);
        assert!(!cards[0].active);
        assert!(cards[1].active);
    }

    #[test]
    fn narrow_strip_shrinks_cards_but_keeps_min_scale() {
        let apps = ["访达", "终端", "浏览器", "设置"];
        let spec = StageSpec::default_macos(None);
        let cards = layout(0, 0, 168, 200, &apps, &spec);
        assert_eq!(cards.len(), 4);
        let h = cards[0].rect.h as f32;
        assert!(h >= 84.0 * 0.46 - 1.0, "收缩不应低于 minCardScale 口径");
        // 全部落在侧栏内。
        for c in &cards {
            assert!(c.rect.y >= 0);
            assert!(c.rect.bottom() <= 200);
        }
    }

    #[test]
    fn empty_apps_yields_no_cards() {
        let spec = StageSpec::default_macos(None);
        assert!(layout(0, 0, 168, 960, &[], &spec).is_empty());
    }
}
