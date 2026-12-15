//! Dock 图标：渐变圆角方底 + 单色 / 白色符号，几何对照 `spec.svg` 第 1..8 枚。
//!
//! 统一语言：圆角方底（24% 圆角）+ 白色符号；幽灵槽为半透明白底 + 细描边。
//! 不读真实 `.ico`，也不贴外部位图。

use isle_core::dock::Rect;
use isle_core::paint::{Canvas, Rgba};

use crate::layout::{DockSlot, Glyph};

/// 灵动岛封面：粉色渐变 + 三根白色声量条（对照 SVG `i5` 与封面条）。
pub fn draw_island_cover(canvas: &mut Canvas, rect: Rect) {
    let top = Rgba::rgb(255, 150, 173, 1.0);
    let bottom = Rgba::rgb(223, 69, 110, 1.0);
    canvas.round_rect_band(rect, 14, top, bottom);

    let white = Rgba::white(0.85);
    let s = rect.w as f32;
    let bars: [(f32, f32, f32, f32); 3] = [
        (0.32, 0.32, 0.07, 0.21),
        (0.46, 0.21, 0.07, 0.43),
        (0.61, 0.39, 0.07, 0.18),
    ];
    for (dx, dy, bw, bh) in bars {
        canvas.round_rect(
            Rect::new(
                rect.x + (s * dx).round() as i32,
                rect.y + (s * dy).round() as i32,
                (s * bw).round() as i32,
                (s * bh).round() as i32,
            ),
            2,
            white,
        );
    }
}

fn rgba(c: (u8, u8, u8), a: f32) -> Rgba {
    Rgba::rgb(c.0, c.1, c.2, a)
}

/// 画一枚 Dock 图标。
pub fn draw_dock_icon(canvas: &mut Canvas, slot: &DockSlot) {
    let r = (slot.rect.w as f32 * 0.24).round() as i32;

    {
        let top = rgba(slot.top, 1.0);
        let bottom = rgba(slot.bottom, 1.0);
        canvas.round_rect_band(slot.rect, r, top, bottom);
    }

    let cx = slot.rect.x + slot.rect.w / 2;
    let cy = slot.rect.y + slot.rect.h / 2;
    let s = slot.rect.w as f32;
    let white = Rgba::white(0.92);

    match slot.glyph {
        Glyph::Play => {
            // 播放三角。
            canvas.triangle(
                (cx as f32 - s * 0.10, cy as f32 - s * 0.13),
                (cx as f32 + s * 0.14, cy as f32),
                (cx as f32 - s * 0.10, cy as f32 + s * 0.13),
                white,
            );
        }
        Glyph::Square => {
            // 圆角方框描边。
            let inner = Rect::new(
                cx - (s * 0.26).round() as i32,
                cy - (s * 0.24).round() as i32,
                (s * 0.52).round() as i32,
                (s * 0.48).round() as i32,
            );
            canvas.stroke_round_rect(inner, (s * 0.09) as i32, 3, white);
        }
        Glyph::Aperture => {
            canvas.circle_stroke(cx as f32, cy as f32, s * 0.24, s * 0.035, white.fade(0.86));
            canvas.circle(cx as f32, cy as f32, s * 0.10, white.fade(0.86));
        }
        Glyph::Lines => {
            // 白色卡片 + 三条橙色横线（上实 / 中半透 / 下低透）。
            let card = Rect::new(
                cx - (s * 0.29).round() as i32,
                cy - (s * 0.24).round() as i32,
                (s * 0.59).round() as i32,
                (s * 0.49).round() as i32,
            );
            canvas.round_rect(card, (s * 0.09) as i32, white);
            let orange = rgba((239, 122, 57), 1.0);
            let lx = card.x + (s * 0.12).round() as i32;
            canvas.round_rect(
                Rect::new(lx, card.y + (s * 0.14).round() as i32, (s * 0.40).round() as i32, (s * 0.06).round() as i32),
                (s * 0.03) as i32,
                orange,
            );
            canvas.round_rect(
                Rect::new(lx, card.y + (s * 0.30).round() as i32, (s * 0.30).round() as i32, (s * 0.06).round() as i32),
                (s * 0.03) as i32,
                orange.fade(0.6),
            );
            canvas.round_rect(
                Rect::new(lx, card.y + (s * 0.46).round() as i32, (s * 0.36).round() as i32, (s * 0.06).round() as i32),
                (s * 0.03) as i32,
                orange.fade(0.35),
            );
        }
        Glyph::Heart => {
            let w = white.fade(0.88);
            canvas.circle(cx as f32 - s * 0.12, cy as f32 - s * 0.05, s * 0.14, w);
            canvas.circle(cx as f32 + s * 0.12, cy as f32 - s * 0.05, s * 0.14, w);
            canvas.triangle(
                (cx as f32 - s * 0.22, cy as f32 + s * 0.02),
                (cx as f32 + s * 0.22, cy as f32 + s * 0.02),
                (cx as f32, cy as f32 + s * 0.26),
                w,
            );
        }
        Glyph::Window => {
            let inner = Rect::new(
                cx - (s * 0.27).round() as i32,
                cy - (s * 0.19).round() as i32,
                (s * 0.54).round() as i32,
                (s * 0.38).round() as i32,
            );
            canvas.stroke_round_rect(inner, (s * 0.06) as i32, 3, white);
            canvas.line(
                inner.x as f32,
                inner.y as f32 + s * 0.11,
                inner.right() as f32,
                inner.y as f32 + s * 0.11,
                3.0,
                white,
            );
        }
        Glyph::Card => {
            let inner = Rect::new(
                cx - (s * 0.24).round() as i32,
                cy - (s * 0.17).round() as i32,
                (s * 0.49).round() as i32,
                (s * 0.33).round() as i32,
            );
            canvas.stroke_round_rect(inner, (s * 0.05) as i32, 3, white.fade(0.9));
            canvas.circle(cx as f32, cy as f32 + s * 0.05, s * 0.055, white.fade(0.9));
        }
        Glyph::Grid => {
            // 浅色 tile 上的 2×2 深色网格（Finder 一类）。
            let ink = Rgba::rgb(27, 36, 48, 0.82);
            let cell = (s * 0.22).round() as i32;
            let gap = (s * 0.10).round() as i32;
            let x0 = cx - (cell + gap / 2);
            let y0 = cy - (cell + gap / 2);
            canvas.round_rect(Rect::new(x0, y0, cell, cell), (s * 0.06) as i32, ink);
            canvas.round_rect(Rect::new(x0 + cell + gap, y0, cell, cell), (s * 0.06) as i32, ink);
            canvas.round_rect(Rect::new(x0, y0 + cell + gap, cell, cell), (s * 0.06) as i32, ink);
            canvas.round_rect(Rect::new(
                x0 + cell + gap,
                y0 + cell + gap,
                cell,
                cell,
            ), (s * 0.06) as i32, ink);
        }
    }
}
