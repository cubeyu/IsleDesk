//! 逐像素画布（BGRA 预乘），给分层窗口表面用。
//!
//! 为什么放在 core：`UpdateLayeredWindow` 要的是一张 **BGRA 预乘** 位图，
//! Dock 与岛都在做同一件事；而 GDI 在 32 位 DIB 上只写 BGR、不写 alpha，
//! 所以"画形状"必须自己按覆盖率算 alpha，不能指望 `FillRect`/`RoundRect`。
//!
//! 这里全部是纯数学 + `&mut [u32]`，不碰任何 Win32 API，因此在 Linux 上也能单测。
//! 抗锯齿统一走有符号距离场（SDF）：`cov = clamp(0.5 - d, 0, 1)`，
//! 边缘一像素过渡，缩放 / 高 DPI 下都不会出现硬锯齿。

use crate::dock::Rect;

/// 直通（非预乘）颜色，`a` 为 0..1。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    pub fn white(a: f32) -> Self {
        Self {
            r: 255.0,
            g: 255.0,
            b: 255.0,
            a,
        }
    }

    pub fn black(a: f32) -> Self {
        Self {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a,
        }
    }

    /// 从设计 token 的色板取值（`tokens::color::*` 或材质里的颜色）。
    pub fn from_token(c: crate::tokens::Color) -> Self {
        Self {
            r: f32::from(c.r),
            g: f32::from(c.g),
            b: f32::from(c.b),
            a: c.a,
        }
    }

    /// 只改透明度（高亮 / 淡出）。
    pub fn fade(self, k: f32) -> Self {
        Self {
            a: self.a * k,
            ..self
        }
    }

    /// 把透明度抬到不低于 `a`。
    ///
    /// 分层窗口用 `UpdateLayeredWindow` 提交，合成器不会替我们模糊底板后面
    /// 的桌面，所以 token 里那点玻璃透明度会让下面的页面文字直接透上来、
    /// 和岛内文字打架。材质照旧取 token 的色相与渐变，只把遮蔽力拉到下限。
    pub fn at_least(self, a: f32) -> Self {
        Self {
            a: self.a.max(a),
            ..self
        }
    }

    /// 预乘后的分量为 `rgb * a`。
    fn premultiplied(self) -> (f32, f32, f32) {
        (self.r * self.a, self.g * self.a, self.b * self.a)
    }
}

fn to_u8(v: f32) -> u32 {
    v.clamp(0.0, 255.0) as u32
}

/// 圆角矩形的有符号距离：内部为负、边界为 0、外部为正。
pub fn sdf_round_rect(x: f32, y: f32, rect: Rect, radius: f32) -> f32 {
    let r = radius
        .max(0.0)
        .min(rect.w as f32 / 2.0)
        .min(rect.h as f32 / 2.0);
    let cx = rect.x as f32 + rect.w as f32 / 2.0;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let qx = (x - cx).abs() - (rect.w as f32 / 2.0 - r);
    let qy = (y - cy).abs() - (rect.h as f32 / 2.0 - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// 32 位 BGRA 预乘画布。
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

impl<'a> Canvas<'a> {
    /// 全透明（`UpdateLayeredWindow` 前每帧必须清，否则上一帧残影留在外面）。
    pub fn clear(&mut self) {
        for p in self.px.iter_mut() {
            *p = 0;
        }
    }

    /// 源覆盖式混合（source-over），落盘格式 BGRA + 预乘 alpha。
    pub fn blend(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || c.a <= 0.0 {
            return;
        }
        let idx = (y * self.w + x) as usize;
        let dst = self.px[idx];
        let a = c.a.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        let (sr, sg, sb) = c.premultiplied();
        let db = (dst & 0xFF) as f32;
        let dg = ((dst >> 8) & 0xFF) as f32;
        let dr = ((dst >> 16) & 0xFF) as f32;
        let da = ((dst >> 24) & 0xFF) as f32;
        self.px[idx] = to_u8(sb + db * inv)
            | (to_u8(sg + dg * inv) << 8)
            | (to_u8(sr + dr * inv) << 16)
            | (to_u8(255.0 * a + da * inv) << 24);
    }

    /// 纯色圆角矩形。
    pub fn round_rect(&mut self, rect: Rect, radius: i32, c: Rgba) {
        self.round_rect_band(rect, radius, c, c);
    }

    /// 圆角矩形，按行由 `top` 渐变到 `bottom`（玻璃底色就靠这一层）。
    pub fn round_rect_band(&mut self, rect: Rect, radius: i32, top: Rgba, bottom: Rgba) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let y0 = rect.y.max(0);
        let y1 = rect.bottom().min(self.h);
        let x0 = rect.x.max(0);
        let x1 = rect.right().min(self.w);
        for y in y0..y1 {
            let t = ((y - rect.y) as f32 / rect.h as f32).clamp(0.0, 1.0);
            let row = Rgba {
                r: top.r + (bottom.r - top.r) * t,
                g: top.g + (bottom.g - top.g) * t,
                b: top.b + (bottom.b - top.b) * t,
                a: top.a + (bottom.a - top.a) * t,
            };
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius as f32);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, row.fade(cov));
                }
            }
        }
    }

    /// 1 px 描边（玻璃的边线）。
    pub fn stroke_round_rect(&mut self, rect: Rect, radius: i32, width: i32, c: Rgba) {
        let half = width.max(1) as f32 / 2.0;
        let x0 = (rect.x - 1).max(0);
        let x1 = (rect.right() + 1).min(self.w);
        let y0 = (rect.y - 1).max(0);
        let y1 = (rect.bottom() + 1).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius as f32);
                let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, c.fade(cov));
                }
            }
        }
    }

    /// 外阴影：面板外侧按二次衰减铺一层，面板内部一个像素都不动。
    pub fn soft_shadow(&mut self, rect: Rect, radius: i32, blur: i32, c: Rgba) {
        let blur = blur.max(1) as f32;
        let x0 = (rect.x - blur as i32).max(0);
        let x1 = (rect.right() + blur as i32).min(self.w);
        let y0 = (rect.y - blur as i32).max(0);
        let y1 = (rect.bottom() + blur as i32).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius as f32);
                if d <= 0.0 {
                    continue;
                }
                let t = (d / blur).clamp(0.0, 1.0);
                let cov = (1.0 - t) * (1.0 - t);
                if cov > 0.001 {
                    self.blend(x, y, c.fade(cov));
                }
            }
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        let reach = radius + 1.0;
        let x0 = (cx - reach).floor().max(0.0) as i32;
        let x1 = (cx + reach).ceil().min(self.w as f32) as i32;
        let y0 = (cy - reach).floor().max(0.0) as i32;
        let y1 = (cy + reach).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let a = (radius + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.002 {
                    self.blend(x, y, c.fade(a));
                }
            }
        }
    }

    /// 圆环（按钮外圈）。
    pub fn circle_stroke(&mut self, cx: f32, cy: f32, radius: f32, width: f32, c: Rgba) {
        let reach = radius + width + 1.0;
        let x0 = (cx - reach).floor().max(0.0) as i32;
        let x1 = (cx + reach).ceil().min(self.w as f32) as i32;
        let y0 = (cy - reach).floor().max(0.0) as i32;
        let y1 = (cy + reach).ceil().min(self.h as f32) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let a = (width / 2.0 + 0.5 - (d - radius).abs()).clamp(0.0, 1.0);
                if a > 0.002 {
                    self.blend(x, y, c.fade(a));
                }
            }
        }
    }

    /// 线段（点到线段距离做轮换抗锯齿），画叉 / 箭头都用它。
    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
        let half = width.max(0.5) / 2.0;
        let minx = x0.min(x1) - half - 1.0;
        let maxx = x0.max(x1) + half + 1.0;
        let miny = y0.min(y1) - half - 1.0;
        let maxy = y0.max(y1) + half + 1.0;
        let (vx, vy) = (x1 - x0, y1 - y0);
        let len2 = (vx * vx + vy * vy).max(0.0001);
        let px0 = minx.floor().max(0.0) as i32;
        let px1 = maxx.ceil().min(self.w as f32) as i32;
        let py0 = miny.floor().max(0.0) as i32;
        let py1 = maxy.ceil().min(self.h as f32) as i32;
        for y in py0..py1 {
            for x in px0..px1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0);
                let dx = px - (x0 + vx * t);
                let dy = py - (y0 + vy * t);
                let d = (dx * dx + dy * dy).sqrt();
                let a = (half + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.002 {
                    self.blend(x, y, c.fade(a));
                }
            }
        }
    }

    /// 实心三角形（播放 / 上一首 / 下一首）。三个顶点按 (x, y) 传入。
    pub fn triangle(&mut self, a: (f32, f32), b: (f32, f32), corner: (f32, f32), c: Rgba) {
        let (ax, ay) = a;
        let (bx, by) = b;
        let (cx, cy) = corner;
        let minx = ax.min(bx).min(cx).floor().max(0.0) as i32;
        let maxx = ax.max(bx).max(cx).ceil().min(self.w as f32) as i32;
        let miny = ay.min(by).min(cy).floor().max(0.0) as i32;
        let maxy = ay.max(by).max(cy).ceil().min(self.h as f32) as i32;
        let area = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay);
        if area.abs() < 0.001 {
            return;
        }
        for y in miny..maxy {
            for x in minx..maxx {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let w0 = ((bx - px) * (cy - py) - (cx - px) * (by - py)) / area;
                let w1 = ((cx - px) * (ay - py) - (ax - px) * (cy - py)) / area;
                let w2 = 1.0 - w0 - w1;
                let cov = (w0.min(w1).min(w2) * 3.0).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend(x, y, c.fade(cov));
                }
            }
        }
    }

    /// 进度条：整条轨道 + 已播放段。
    pub fn progress_bar(&mut self, rect: Rect, value: f32, track: Rgba, fill: Rgba) {
        let radius = rect.h / 2;
        self.round_rect(rect, radius, track);
        let w = ((rect.w as f32) * value.clamp(0.0, 1.0)).round() as i32;
        if w > 1 {
            self.round_rect(Rect::new(rect.x, rect.y, w, rect.h), radius, fill);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas_of(w: i32, h: i32) -> Vec<u32> {
        vec![0u32; (w * h) as usize]
    }

    fn alpha(p: u32) -> u32 {
        (p >> 24) & 0xFF
    }

    #[test]
    fn at_least_only_raises_alpha() {
        let c = Rgba::white(0.2).at_least(0.95);
        assert!((c.a - 0.95).abs() < 1e-6, "低于下限时抬到下限");
        let d = Rgba::white(0.99).at_least(0.95);
        assert!((d.a - 0.99).abs() < 1e-6, "已经够不透明就不要改动");
    }

    #[test]
    fn blend_composites_premultiplied_alpha() {
        let mut px = canvas_of(4, 4);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 4,
                h: 4,
            };
            c.blend(1, 1, Rgba::white(0.5));
        }
        let p = px[5];
        assert_eq!(alpha(p), 127, "alpha 应为 0.5×255 向下取整");
        assert_eq!((p >> 16) & 0xFF, 127, "预乘色应为 0.5×255 向下取整");
    }

    #[test]
    fn blend_is_source_over() {
        let mut px = canvas_of(2, 2);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 2,
                h: 2,
            };
            c.blend(0, 0, Rgba::black(1.0));
            c.blend(0, 0, Rgba::white(0.5));
        }
        let p = px[0];
        assert_eq!(alpha(p), 255, "盖过不透明底后仍是不透明");
        assert_eq!((p >> 16) & 0xFF, 127, "白色以 50% 叠在黑上应为中灰");
    }

    #[test]
    fn blend_skips_out_of_bounds() {
        let mut px = canvas_of(2, 2);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 2,
                h: 2,
            };
            c.blend(-1, 0, Rgba::white(1.0));
            c.blend(0, -1, Rgba::white(1.0));
            c.blend(2, 0, Rgba::white(1.0));
            c.blend(0, 2, Rgba::white(1.0));
        }
        assert!(px.iter().all(|p| *p == 0), "越界像素不能被写");
    }

    #[test]
    fn round_rect_fills_centre_and_clears_corner() {
        let mut px = canvas_of(20, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 20,
                h: 20,
            };
            c.round_rect(Rect::new(2, 2, 16, 16), 6, Rgba::white(1.0));
        }
        assert_eq!(alpha(px[(10 * 20 + 10) as usize]), 255);
        assert_eq!(px[0], 0, "圆角外应保持透明");
    }

    #[test]
    fn gradation_between_top_and_bottom() {
        let mut px = canvas_of(10, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 10,
                h: 20,
            };
            c.round_rect_band(
                Rect::new(0, 0, 10, 20),
                0,
                Rgba::white(1.0),
                Rgba::black(1.0),
            );
        }
        let top = (px[2] >> 16) & 0xFF;
        let bottom = (px[(19 * 10 + 2) as usize] >> 16) & 0xFF;
        assert!(top > bottom, "顶行应比底行亮：{top} vs {bottom}");
    }

    #[test]
    fn stroke_only_paints_the_edge() {
        let mut px = canvas_of(20, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 20,
                h: 20,
            };
            c.stroke_round_rect(Rect::new(2, 2, 16, 16), 0, 1, Rgba::white(1.0));
        }
        assert_ne!(px[(2 * 20 + 10) as usize], 0, "上边应有描边");
        assert_eq!(px[(10 * 20 + 10) as usize], 0, "内部不应被描边");
    }

    #[test]
    fn shadow_never_paints_inside_plate() {
        let mut px = canvas_of(30, 30);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 30,
                h: 30,
            };
            c.soft_shadow(Rect::new(8, 8, 14, 14), 6, 6, Rgba::black(0.6));
        }
        assert_eq!(px[(15 * 30 + 15) as usize], 0, "面板内部不铺阴影");
        assert_ne!(px[(7 * 30 + 15) as usize], 0, "面板外侧应有阴影");
    }

    #[test]
    fn circle_covers_centre_not_corner() {
        let mut px = canvas_of(20, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 20,
                h: 20,
            };
            c.circle(10.0, 10.0, 5.0, Rgba::white(1.0));
        }
        assert_eq!(alpha(px[(10 * 20 + 10) as usize]), 255);
        assert_eq!(px[0], 0);
    }

    #[test]
    fn triangle_points_right() {
        let mut px = canvas_of(20, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 20,
                h: 20,
            };
            c.triangle((4.0, 4.0), (4.0, 16.0), (16.0, 10.0), Rgba::white(1.0));
        }
        assert_ne!(px[(10 * 20 + 6) as usize], 0, "三角形内部应被填充");
        assert_eq!(px[(10 * 20 + 18) as usize], 0, "尖端外侧应保持透明");
    }

    #[test]
    fn progress_bar_fills_proportionally() {
        let mut px = canvas_of(40, 10);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 40,
                h: 10,
            };
            c.progress_bar(
                Rect::new(0, 4, 40, 2),
                0.5,
                Rgba::white(0.2),
                Rgba::white(1.0),
            );
        }
        let left = alpha(px[(4 * 40 + 5) as usize]);
        let right = alpha(px[(4 * 40 + 35) as usize]);
        assert!(left > right, "已播放段应比轨道更实：{left} vs {right}");
    }

    #[test]
    fn line_has_width_and_stays_inside_triangle() {
        let mut px = canvas_of(20, 20);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 20,
                h: 20,
            };
            c.line(4.0, 4.0, 16.0, 16.0, 2.0, Rgba::white(1.0));
        }
        assert_ne!(px[(10 * 20 + 10) as usize], 0, "对角线中点应被画到");
        assert_eq!(px[(4 * 20 + 16) as usize], 0, "对侧角落应为空");
    }

    #[test]
    fn clear_resets_everything() {
        let mut px = canvas_of(6, 6);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 6,
                h: 6,
            };
            c.round_rect(Rect::new(0, 0, 6, 6), 0, Rgba::white(1.0));
            c.clear();
        }
        assert!(px.iter().all(|p| *p == 0));
    }
}
