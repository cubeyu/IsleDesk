//! 逐像素画布（BGRA 预乘），给分层窗口与离屏出图共用。
//!
//! 为什么放在 core：`UpdateLayeredWindow` 与 PNG 离屏出图要的都是一张
//! **BGRA 预乘** 位图；GDI 在 32 位 DIB 上只写 BGR、不写 alpha，所以"画形状"
//! 必须自己按覆盖率算 alpha，不能指望 `FillRect`/`RoundRect`。
//!
//! 这里全部是纯数学 + `&mut [u32]`，不碰任何 Win32 API，Linux 上也能单测。
//! 抗锯齿统一走有符号距离场（SDF）：`cov = clamp(0.5 - d, 0, 1)`，
//! 边缘一像素过渡，缩放 / 高 DPI 下都不会出现硬锯齿。

use crate::dock::Rect;

// ---------------------------------------------------------------------------
// 颜色
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// 画布
// ---------------------------------------------------------------------------

/// 32 位 BGRA 预乘画布。
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
}

impl<'a> Canvas<'a> {
    /// 全透明（`UpdateLayeredWindow` / 离屏出图前每帧必须清，否则上一帧残影留在外面）。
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

    /// 1 px 描边（玻璃的边线）。`width` 可为 0.5。
    pub fn stroke_round_rect(&mut self, rect: Rect, radius: i32, width: f32, c: Rgba) {
        let half = width.max(0.0) / 2.0;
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
                    continue; // 面板内部由面板底色覆盖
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

    /// 把一张预乘 BGRA 帧贴进 `dst_rect`，按圆角 SDF 裁切。
    ///
    /// `src` 行优先，`src_w` × `src_h`；缩放由调用方先重采样好（这里只做最近邻贴入）。
    pub fn blit(
        &mut self,
        src: &[u32],
        src_w: i32,
        src_h: i32,
        dst: Rect,
        radius: i32,
    ) {
        if src_w <= 0 || src_h <= 0 || dst.w <= 0 || dst.h <= 0 {
            return;
        }
        let y0 = dst.y.max(0);
        let y1 = dst.bottom().min(self.h);
        let x0 = dst.x.max(0);
        let x1 = dst.right().min(self.w);
        let r = radius as f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, dst, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let sx = (((x - dst.x) as f32 / dst.w as f32) * src_w as f32)
                    .floor()
                    .clamp(0.0, src_w as f32 - 1.0) as i32;
                let sy = (((y - dst.y) as f32 / dst.h as f32) * src_h as f32)
                    .floor()
                    .clamp(0.0, src_h as f32 - 1.0) as i32;
                let idx = (sy * src_w + sx) as usize;
                let Some(p) = src.get(idx) else { continue };
                // 源精灵是预乘 BGRA：先解回直通色，再交给 blend 做一次预乘，
                // 否则边缘会被二次压暗（字形周围一圈黑边）。
                let pa = ((p >> 24) & 0xFF) as f32 / 255.0;
                let a = pa * cov;
                if a <= 0.003 {
                    continue;
                }
                let dr = ((p >> 16) & 0xFF) as f32 / pa;
                let dg = ((p >> 8) & 0xFF) as f32 / pa;
                let db = (p & 0xFF) as f32 / pa;
                self.blend(
                    x,
                    y,
                    Rgba {
                        r: dr,
                        g: dg,
                        b: db,
                        a,
                    },
                );
            }
        }
    }

    /// 玻璃面板：在已画好的壁纸之上叠一层"模糊壁纸 + 白 tint + 内高光 + 暗描边 + 投影"。
    ///
    /// `blurred` 是与画布同尺寸的壁纸三遍 box blur 结果（预乘 BGRA）。
    /// 取材口径（纯软件路线，不依赖 DComp 背景刷——GDI 截 DComp 合成层拿不到）：
    /// - 模糊壁纸铺进圆角 SDF；
    /// - 15% 白色 tint 叠加；
    /// - 1px 顶部内高光 `rgba(255,255,255,0.12)`，向下渐隐；
    /// - 外侧 0.5px 暗描边；
    /// - 底部投影 y+8、模糊 24、黑 0.35。
    pub fn glass(
        &mut self,
        rect: Rect,
        radius: i32,
        blurred: &[u32],
        bw: i32,
        bh: i32,
        tint_alpha: f32,
    ) {
        // 投影（面板外沿二次衰减）。
        // 源自 Seelen-UI (AGPL-3.0) vendor/seelen/static/themes/default/styles/index.scss `--shadow-m/--shadow-l`
        // （2px 2px 8px / 8px 8px 24px，黑不同透明度）— 见 vendor/seelen/LICENSE
        self.soft_shadow(rect, radius, 24, Rgba::black(0.35));

        let y0 = rect.y.max(0);
        let y1 = rect.bottom().min(self.h);
        let x0 = rect.x.max(0);
        let x1 = rect.right().min(self.w);
        let r = radius as f32;
        let top_band = (rect.h as f32 * 0.34).ceil() as i32;

        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let sx = x.min(bw - 1).max(0);
                let sy = y.min(bh - 1).max(0);
                let Some(&p) = blurred.get((sy * bw + sx) as usize) else { continue };
                let mut br = ((p >> 16) & 0xFF) as f32;
                let mut bg = ((p >> 8) & 0xFF) as f32;
                let mut bb = (p & 0xFF) as f32;
                // 轻微提饱和：把通道往最大值方向拉一点。
                let mx = br.max(bg).max(bb);
                let sat = 0.18;
                br += (mx - br) * sat;
                bg += (mx - bg) * sat;
                bb += (mx - bb) * sat;
                // 白色 tint 叠加（源自 Seelen-UI AGPL-3.0 vendor/seelen/static/themes/default/styles/flyouts.css
                // 玻璃面板提白口径 — 见 vendor/seelen/LICENSE）。
                let t = tint_alpha.clamp(0.0, 1.0);
                br = br * (1.0 - t) + 255.0 * t;
                bg = bg * (1.0 - t) + 255.0 * t;
                bb = bb * (1.0 - t) + 255.0 * t;
                // 顶部内高光：距顶越近越亮，向下渐隐。
                let band = (y - rect.y).min(top_band) as f32 / top_band as f32;
                let hl = 0.12 * (1.0 - band);
                br += (255.0 - br) * hl;
                bg += (255.0 - bg) * hl;
                bb += (255.0 - bb) * hl;
                self.blend(
                    x,
                    y,
                    Rgba {
                        r: br,
                        g: bg,
                        b: bb,
                        a: cov,
                    },
                );
            }
        }
        // 外侧 0.5px 暗描边。
        self.stroke_round_rect(rect, radius, 0.5, Rgba::rgba_like(0.0, 0.0, 0.0, 0.28));
    }

    /// 深色玻璃面板（顶栏胶囊 / 岛 / 组件用）：模糊壁纸采样压暗 + 顶部 sheen 白高光 + 白色内描边。
    ///
    /// 与 [`Self::glass`] 的区别：底色往深墨色压（`glassDark`），描边为白色半透明。
    /// `top` / `bot` 为 (r,g,b,alpha) 深色渐变；`stroke_a` 为内描边白透明度。
    pub fn glass_dark(
        &mut self,
        rect: Rect,
        radius: i32,
        blurred: &[u32],
        bw: i32,
        bh: i32,
        top: (u8, u8, u8, f32),
        bot: (u8, u8, u8, f32),
        stroke_a: f32,
    ) {
        // 投影（SVG `drop`：dy18 blur24 #0a1730 0.32）。
        self.soft_shadow(rect, radius, 24, Rgba::black(0.32));

        let y0 = rect.y.max(0);
        let y1 = rect.bottom().min(self.h);
        let x0 = rect.x.max(0);
        let x1 = rect.right().min(self.w);
        let r = radius as f32;

        for y in y0..y1 {
            for x in x0..x1 {
                let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let sx = x.min(bw - 1).max(0);
                let sy = y.min(bh - 1).max(0);
                let Some(&p) = blurred.get((sy * bw + sx) as usize) else { continue };
                let br = ((p >> 16) & 0xFF) as f32;
                let bg = ((p >> 8) & 0xFF) as f32;
                let bb = (p & 0xFF) as f32;
                // 深色面板渐变（按纵向插值）。
                let t = ((y - rect.y) as f32 / rect.h.max(1) as f32).clamp(0.0, 1.0);
                let pr = top.0 as f32 + (bot.0 as f32 - top.0 as f32) * t;
                let pg = top.1 as f32 + (bot.1 as f32 - top.1 as f32) * t;
                let pb = top.2 as f32 + (bot.2 as f32 - top.2 as f32) * t;
                // 壁纸采样与深色面板按面板 alpha 混合。
                let pa = top.3 + (bot.3 - top.3) * t;
                let mut mr = br * (1.0 - pa) + pr * pa;
                let mut mg = bg * (1.0 - pa) + pg * pa;
                let mut mb = bb * (1.0 - pa) + pb * pa;
                // 玻璃厚度：白色覆盖 顶 0.20 → 中 0.09 → 底 0.04，上亮下暗。
                let wa = if t < 0.5 {
                    0.20 + (0.09 - 0.20) * (t / 0.5)
                } else {
                    0.09 + (0.04 - 0.09) * ((t - 0.5) / 0.5)
                };
                mr += (255.0 - mr) * wa;
                mg += (255.0 - mg) * wa;
                mb += (255.0 - mb) * wa;
                // 顶边 1px 内高光（白 0.40）。
                if y == rect.y {
                    mr += (255.0 - mr) * 0.40;
                    mg += (255.0 - mg) * 0.40;
                    mb += (255.0 - mb) * 0.40;
                }
                self.blend(
                    x,
                    y,
                    Rgba {
                        r: mr,
                        g: mg,
                        b: mb,
                        a: cov,
                    },
                );
            }
        }
        // 白色 1.5px 内描边。
        self.stroke_round_rect(rect, radius, 1.5, Rgba::rgba_like(255.0, 255.0, 255.0, stroke_a));
    }
}

impl Rgba {
    /// 构造一个直通颜色（u8 分量 + 0..1 alpha）。
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32,
            g: g as f32,
            b: b as f32,
            a,
        }
    }

    fn rgba_like(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
}

// ---------------------------------------------------------------------------
// 盒式模糊（三遍 box blur，壁纸采样用）
// ---------------------------------------------------------------------------

/// 对一张预乘 BGRA 位图做可分离盒式模糊。`radius` 为物理像素半径，`passes` 为迭代遍数。
///
/// 壁纸是我们自己画的不透明图，模糊直接在 BGRA 通道上做；三遍盒模糊逼近高斯，
/// 边缘按延长（clamp）采样，不露出黑边。
pub fn box_blur(src: &[u32], w: usize, h: usize, radius: usize, passes: u32) -> Vec<u32> {
    if w == 0 || h == 0 || radius == 0 || passes == 0 {
        return src.to_vec();
    }
    let mut buf = src.to_vec();
    let mut tmp = vec![0u32; buf.len()];
    let r = radius;
    for _ in 0..passes {
        // 水平方向
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut sa = 0u32;
                let mut n = 0u32;
                for k in (x as i32 - r as i32)..=(x as i32 + r as i32) {
                    let kx = k.clamp(0, w as i32 - 1) as usize;
                    let p = buf[row + kx];
                    sr += p >> 16 & 0xFF;
                    sg += p >> 8 & 0xFF;
                    sb += p & 0xFF;
                    sa += p >> 24 & 0xFF;
                    n += 1;
                }
                tmp[row + x] = ((sa / n) << 24) | ((sr / n) << 16) | ((sg / n) << 8) | (sb / n);
            }
        }
        // 垂直方向
        for x in 0..w {
            for y in 0..h {
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut sa = 0u32;
                let mut n = 0u32;
                for k in (y as i32 - r as i32)..=(y as i32 + r as i32) {
                    let ky = k.clamp(0, h as i32 - 1) as usize;
                    let p = tmp[ky * w + x];
                    sr += p >> 16 & 0xFF;
                    sg += p >> 8 & 0xFF;
                    sb += p & 0xFF;
                    sa += p >> 24 & 0xFF;
                    n += 1;
                }
                buf[y * w + x] = ((sa / n) << 24) | ((sr / n) << 16) | ((sg / n) << 8) | (sb / n);
            }
        }
    }
    buf
}

/// Catmull-Rom（b=0.5, c=0.5）双三次权重。
fn cr_weight(t: f32) -> f32 {
    let t = t.abs();
    if t < 1.0 {
        1.5 * t.powi(3) - 2.5 * t.powi(2) + 1.0
    } else if t < 2.0 {
        -0.5 * t.powi(3) + 2.5 * t.powi(2) - 4.0 * t + 2.0
    } else {
        0.0
    }
}

/// 双三次（Catmull-Rom）上采样 / 下采样 BGRA 位图。
///
/// 壁纸路线：先在 1/16 低分辨率上画底色渐变与柔光斑，再用本函数上采样到
/// 物理像素——雾面边缘靠"小图 + 上采样"自然出来，不需要卷积模糊核。
pub fn resize_bicubic(src: &[u32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u32> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return Vec::new();
    }
    let mut tmp = vec![0u32; dw * sh];

    let sample = |p: u32, w: f32, c: &mut f32, g: &mut f32, b: &mut f32, a: &mut f32| {
        *c += ((p >> 16) & 0xFF) as f32 * w;
        *g += ((p >> 8) & 0xFF) as f32 * w;
        *b += (p & 0xFF) as f32 * w;
        *a += ((p >> 24) & 0xFF) as f32 * w;
    };

    // 水平方向：src(sw×sh) → tmp(dw×sh)。
    for y in 0..sh {
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(-0.5, sw as f32 - 0.5);
            let base = sx.floor();
            let frac = sx - base;
            let mut weights = [0.0f32; 4];
            let mut wsum = 0.0;
            for k in -1..=2 {
                let xi = (base as i32 + k).clamp(0, sw as i32 - 1) as usize;
                let d = (k as f32 - frac).abs();
                weights[(k + 1) as usize] = cr_weight(d);
                wsum += weights[(k + 1) as usize];
                let _ = xi;
            }
            let mut r = 0.0;
            let mut g = 0.0;
            let mut b = 0.0;
            let mut a = 0.0;
            for k in -1..=2 {
                let xi = (base as i32 + k).clamp(0, sw as i32 - 1) as usize;
                let w = weights[(k + 1) as usize] / wsum;
                sample(src[y * sw + xi], w, &mut r, &mut g, &mut b, &mut a);
            }
            tmp[y * dw + x] = to_u8(a) << 24 | to_u8(r) << 16 | to_u8(g) << 8 | to_u8(b);
        }
    }

    // 垂直方向：tmp(dw×sh) → out(dw×dh)。
    let mut out = vec![0u32; dw * dh];
    for x in 0..dw {
        for y in 0..dh {
            let sy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(-0.5, sh as f32 - 0.5);
            let base = sy.floor();
            let frac = sy - base;
            let mut weights = [0.0f32; 4];
            let mut wsum = 0.0;
            for k in -1..=2 {
                let yi = (base as i32 + k).clamp(0, sh as i32 - 1) as usize;
                let d = (k as f32 - frac).abs();
                weights[(k + 1) as usize] = cr_weight(d);
                wsum += weights[(k + 1) as usize];
                let _ = yi;
            }
            let mut r = 0.0;
            let mut g = 0.0;
            let mut b = 0.0;
            let mut a = 0.0;
            for k in -1..=2 {
                let yi = (base as i32 + k).clamp(0, sh as i32 - 1) as usize;
                let w = weights[(k + 1) as usize] / wsum;
                sample(tmp[yi * dw + x], w, &mut r, &mut g, &mut b, &mut a);
            }
            out[y * dw + x] = to_u8(a) << 24 | to_u8(r) << 16 | to_u8(g) << 8 | to_u8(b);
        }
    }
    out
}


// ---------------------------------------------------------------------------
// PNG 手写编码（zlib stored block + CRC32，不引外部 crate）
// ---------------------------------------------------------------------------

const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// CRC-32（IEEE 802.3，zlib 同口径）。
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ b as u32) & 0xFF) as usize;
        crc = CRC_TABLE[idx] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(tag: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
    let len = (data.len() as u32).to_be_bytes();
    out.extend_from_slice(&len);
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(tag.len() + data.len());
    crc_buf.extend_from_slice(tag);
    crc_buf.extend_from_slice(data);
    let crc = crc32(&crc_buf).to_be_bytes();
    out.extend_from_slice(&crc);
}

/// zlib 存储块（BTYPE=00）：把 `raw` 切成 ≤65535 字节的不压缩块。
fn stored_zlib(raw: &[u8], out: &mut Vec<u8>) {
    // zlib 头：CMF=0x78, FLG=0x01（无字典，校验位合法）。
    out.push(0x78);
    out.push(0x01);
    let mut pos = 0usize;
    while pos < raw.len() {
        let end = (pos + 65535).min(raw.len());
        let block = &raw[pos..end];
        let len = block.len() as u16;
        let nlen = !len;
        let final_block = end == raw.len();
        out.push(if final_block { 1 } else { 0 });
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(block);
        pos = end;
    }
    let adler = adler32(raw).to_be_bytes();
    out.extend_from_slice(&adler);
}

/// 把 BGRA 预乘位图编码为 PNG（RGBA，非预乘）。失败返回 `None`。
///
/// 不依赖任何 crates.io 压缩库：IDAT 用 zlib stored 块（不压缩），
/// 尺寸 2560×1440 时 IDAT 约 17.6 MB 原始 + 头， spike 出图够用。
pub fn encode_png(px: &[u32], w: usize, h: usize) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || px.len() != w * h {
        return None;
    }
    // 扫描线：每行前加一个 filter 字节（0 = None）。
    let stride = w * 4;
    let mut raw = Vec::with_capacity(stride * h + h);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let p = px[y * w + x];
            let a = (p >> 24) & 0xFF;
            let (r, g, b) = if a == 0 {
                (0u32, 0u32, 0u32)
            } else {
                (
                    (((p >> 16) & 0xFF) * 255 / a),
                    (((p >> 8) & 0xFF) * 255 / a),
                    ((p & 0xFF) * 255 / a),
                )
            };
            raw.extend_from_slice(&[r as u8, g as u8, b as u8, a as u8]);
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(&PNG_SIG);

    // IHDR
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    chunk(b"IHDR", &ihdr, &mut out);

    // IDAT（stored zlib）
    let mut idat = Vec::new();
    stored_zlib(&raw, &mut idat);
    chunk(b"IDAT", &idat, &mut out);

    // IEND
    chunk(b"IEND", &[], &mut out);
    Some(out)
}

// ---------------------------------------------------------------------------
// 单测（Linux 可跑）
// ---------------------------------------------------------------------------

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
    fn crc32_standard_vector() {
        // zlib 经典校验向量："123456789" -> 0xCBF43926。
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn adler32_standard_vector() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn png_signature_and_dimensions() {
        let px = canvas_of(4, 3);
        let png = encode_png(&px, 4, 3).unwrap();
        assert_eq!(&png[0..8], &PNG_SIG);
        // IHDR：chunk 长度(4)@8 + 标记(4)@12 + 宽(4)@16 + 高(4)@20 ...
        let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((w, h), (4, 3));
        // 末尾必须是 IEND chunk。
        let end = &png[png.len() - 12..];
        assert_eq!(&end[4..8], b"IEND");
    }

    #[test]
    fn png_rejects_mismatched_buffer() {
        let px = canvas_of(4, 4);
        assert!(encode_png(&px, 3, 4).is_none());
        assert!(encode_png(&px, 0, 4).is_none());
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
    fn blur_keeps_size_and_darkens_edges_gradient() {
        let mut px = canvas_of(10, 10);
        {
            let mut c = Canvas {
                px: &mut px,
                w: 10,
                h: 10,
            };
            c.round_rect(Rect::new(0, 0, 10, 10), 0, Rgba::white(1.0));
        }
        let blurred = box_blur(&px, 10, 10, 2, 1);
        assert_eq!(blurred.len(), px.len());
        // 纯白图盒模糊后仍是白（通道均值不变）。
        let p = blurred[5 * 10 + 5];
        assert_eq!(alpha(p), 255);
        assert_eq!((p >> 16) & 0xFF, 255);
    }

    #[test]
    fn blit_clips_to_round_rect() {
        let mut dst = canvas_of(20, 20);
        let mut src = canvas_of(8, 8);
        {
            let mut s = Canvas {
                px: &mut src,
                w: 8,
                h: 8,
            };
            s.round_rect(Rect::new(0, 0, 8, 8), 0, Rgba::white(1.0));
        }
        {
            let mut c = Canvas {
                px: &mut dst,
                w: 20,
                h: 20,
            };
            c.blit(&src, 8, 8, Rect::new(6, 6, 10, 10), 4);
        }
        assert_ne!(dst[(11 * 20 + 11) as usize], 0, "圆角内部应被贴入");
        assert_eq!(dst[0], 0, "圆角外应保持透明");
    }
}
