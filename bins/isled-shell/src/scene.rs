//! 整屏场景合成：壁纸之上一次凑齐顶栏 / Dock / 灵动岛 / 台前调度 / 小组件 / 访达窗。
//!
//! 坐标系：设计稿是 DIP，真机 150% 缩放（DPI 144），绘制时统一乘 [`S`] 落到物理像素。
//! 所有尺寸口径来自 `isle_core::tokens`，不在绘制代码里另造数值。
//!
//! 文字不在这里光栅：本模块只声明 [`TextSink`] 接口，GDI 实现在 `text.rs`，
//! 这样纯逻辑部分（布局 / 玻璃 / 图标）可以在无窗口环境下单测。

use isle_core::dock::{DockMaterial, Hover, Layout, Metrics, Rect};
use isle_core::paint::{Canvas, Rgba};
use isle_core::tokens::color;

use crate::icons::{self, Tile};
use crate::pose::Pose;

/// DIP → 物理像素倍率：真机 2560×1440，缩放 150%。
pub const S: f32 = 1.5;
/// 物理画面尺寸。
pub const PHYS_W: i32 = 2560;
pub const PHYS_H: i32 = 1440;

fn pxf(dip: f32) -> f32 {
    dip * S
}

fn pxi(dip: f32) -> i32 {
    pxf(dip).round() as i32
}

fn rect(x_dip: f32, y_dip: f32, w_dip: f32, h_dip: f32) -> Rect {
    Rect::new(pxi(x_dip), pxi(y_dip), pxi(w_dip), pxi(h_dip))
}

/// 文字对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// 文字光栅接口：离屏出图与实时窗口用同一个实现。
pub trait TextSink {
    /// 测量文字尺寸（物理像素）。
    fn measure(&mut self, text: &str, size_px: i32) -> (i32, i32);
    /// 把文字画进画布。`size_px` 为物理像素字号。
    fn draw(
        &mut self,
        canvas: &mut [u32],
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        text: &str,
        size_px: i32,
        color: Rgba,
        align: Align,
    );
}

/// 玻璃面板的明暗偏好。
#[derive(Clone, Copy, Debug)]
struct Glass {
    /// 背景模糊采样强度 0..1。
    frost: f32,
    /// 深色压底透明度。
    ink: f32,
    /// 白色 tint 透明度。
    tint: f32,
    /// 外侧暗描边透明度。
    border: f32,
}

const GLASS_PANEL: Glass = Glass { frost: 0.55, ink: 0.30, tint: 0.12, border: 0.25 };
const GLASS_BAR: Glass = Glass { frost: 0.45, ink: 0.38, tint: 0.08, border: 0.18 };
const GLASS_ISLAND: Glass = Glass { frost: 0.35, ink: 0.62, tint: 0.06, border: 0.20 };

/// 一帧场景。
pub struct Scene<'a> {
    canvas: Canvas<'a>,
    wall: &'a [u32],
    wall_blur: &'a [u32],
    pose: Pose,
}

impl<'a> Scene<'a> {
    pub fn new(
        px: &'a mut [u32],
        wall: &'a [u32],
        wall_blur: &'a [u32],
        pose: Pose,
    ) -> Self {
        Self {
            canvas: Canvas { px, w: PHYS_W, h: PHYS_H },
            wall,
            wall_blur,
            pose,
        }
    }

    /// 合成整屏。
    pub fn render(&mut self, sink: &mut dyn TextSink) {
        self.paint_wallpaper();
        self.paint_stage(sink);
        self.paint_widgets(sink);
        self.paint_finder(sink);
        self.paint_dock(sink);
        self.paint_island(sink);
        self.paint_menubar(sink);
    }

    fn paint_wallpaper(&mut self) {
        let n = (PHYS_W * PHYS_H) as usize;
        for i in 0..n {
            self.canvas.px[i] = self.wall[i];
        }
    }

    // ---- 玻璃 ----

    /// 在圆角矩形内采样模糊壁纸，叠 tint / 压底 / 高光 / 描边 / 投影。
    fn paint_glass(&mut self, rect: Rect, radius: i32, glass: Glass) {
        // 底部投影：y+8、模糊 24、黑 0.35，按圆角 SDF 裁切。
        let shadow = Rect::new(rect.x, rect.y + pxi(8.0), rect.w, rect.h);
        self.canvas
            .soft_shadow(shadow, radius, pxi(24.0), Rgba::rgb(0, 0, 0, 0.35));

        let x0 = rect.x.max(0);
        let x1 = rect.right().min(PHYS_W);
        let y0 = rect.y.max(0);
        let y1 = rect.bottom().min(PHYS_H);

        for y in y0..y1 {
            for x in x0..x1 {
                let d = isle_core::paint::sdf_round_rect(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    rect,
                    radius as f32,
                );
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let idx = (y * PHYS_W + x) as usize;
                let src = self.wall_blur[idx];
                let (b, g, r, _) = isle_core::paint::unpack(src);
                self.canvas.blend(
                    x,
                    y,
                    Rgba {
                        r: r as f32,
                        g: g as f32,
                        b: b as f32,
                        a: glass.frost * cov,
                    },
                );
                self.canvas.blend(x, y, Rgba::rgb(10, 14, 24, glass.ink * cov));
                self.canvas.blend(x, y, Rgba::white(glass.tint * cov));
            }
        }

        // 顶部内高光 1px（rgba 255,255,255,0.12）。
        let band = pxi(1.0);
        for y in y0..(y0 + band).min(y1) {
            for x in x0..x1 {
                let d = isle_core::paint::sdf_round_rect(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    rect,
                    radius as f32,
                );
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.canvas.blend(x, y, Rgba::white(0.12 * cov));
                }
            }
        }
        // 外侧 0.5px 暗描边。
        self.canvas
            .stroke_round_rect(rect, radius, 1, Rgba::rgb(0, 0, 0, glass.border));
    }

    // ---- 顶栏 ----

    fn paint_menubar(&mut self, sink: &mut dyn TextSink) {
        let bar = rect(0.0, 0.0, 1707.0, 26.0);
        self.paint_glass(bar, 0, GLASS_BAR);

        let text_size = pxi(13.0);
        let fg = Rgba::from_token(color::TEXT_1);

        // 左侧 Apple 形 logo（几何：圆 + 叶片，不用 emoji）。
        let logo_x = pxf(14.0);
        let logo_y = pxf(13.0);
        self.canvas.circle(logo_x, logo_y, pxf(7.0), fg);
        self.canvas.circle(logo_x + pxf(3.0), logo_y - pxf(5.0), pxf(2.6), fg);

        let items = ["访达", "文件", "编辑", "显示", "前往", "窗口", "帮助"];
        let mut tx = pxi(34.0);
        for item in items {
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                tx,
                pxi(5.0),
                item,
                text_size,
                fg,
                Align::Left,
            );
            let (w, _) = sink.measure(item, text_size);
            tx += w + pxi(18.0);
        }

        // 右侧：拼音 / 蓝牙 / Wi-Fi / 电池 82% / 控制中心 / 时钟。
        let clock = "12月15日 周二 22:31";
        let (cw, _) = sink.measure(clock, text_size);
        let mut rx = PHYS_W - pxi(16.0) - cw;
        sink.draw(&mut self.canvas.px, PHYS_W, PHYS_H, rx, pxi(5.0), clock, text_size, fg, Align::Left);

        // 控制中心圆点组。
        rx -= pxi(28.0);
        self.canvas.circle(rx as f32, pxf(13.0), pxf(5.0), fg.fade(0.9));

        // 电池：外框 + 82% 电量 + 文字。
        rx -= pxi(54.0);
        let batt = Rect::new(rx, pxi(9.0), pxi(26.0), pxi(12.0));
        self.canvas.stroke_round_rect(batt, pxi(3.0), 1, fg.fade(0.8));
        self.canvas.round_rect(
            Rect::new(batt.x + pxi(2.0), batt.y + pxi(2.0), pxi(18.0), batt.h - pxi(4.0)),
            pxi(2.0),
            fg.fade(0.85),
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            rx + pxi(30.0),
            pxi(5.0),
            "82%",
            text_size,
            fg,
            Align::Left,
        );

        // Wi-Fi 三段弧。
        rx -= pxi(30.0);
        for k in 1..=3 {
            self.canvas.circle_stroke(
                rx as f32,
                pxf(14.0),
                pxf(4.0 * k as f32),
                pxf(1.4),
                fg.fade(0.9 - k as f32 * 0.15),
            );
        }

        // 蓝牙（简化叉形）。
        rx -= pxi(24.0);
        self.canvas.line(rx as f32 - pxf(4.0), pxf(9.0), rx as f32, pxf(13.0), pxf(1.6), fg.fade(0.9));
        self.canvas.line(rx as f32, pxf(13.0), rx as f32 + pxf(4.0), pxf(17.0), pxf(1.6), fg.fade(0.9));

        // 拼音输入指示。
        rx -= pxi(34.0);
        sink.draw(&mut self.canvas.px, PHYS_W, PHYS_H, rx, pxi(5.0), "拼", text_size, fg, Align::Left);
    }

    // ---- Dock ----

    fn paint_dock(&mut self, sink: &mut dyn TextSink) {
        let tiles = icons::dock_tiles();
        let m = Metrics::for_dpi(144, DockMaterial::LiquidGlass, 1.0);
        let hover = if self.pose == Pose::DockHover {
            Some(Hover::new(Pose::HOVER_INDEX, 1.0))
        } else {
            None
        };
        let layout = Layout::compute(tiles.len(), &m, hover);

        // 面板落位：底部居中，距底 16 DIP。
        let panel_w = layout.panel.w;
        let panel_h = layout.panel.h;
        let screen_x = (PHYS_W - panel_w) / 2;
        let screen_y = PHYS_H - pxi(16.0) - panel_h - m.overflow;
        let off_x = screen_x - m.shadow;
        let off_y = screen_y - m.shadow - m.overflow;

        let panel = Rect::new(screen_x, screen_y, panel_w, panel_h);
        self.paint_glass(panel, m.radius, GLASS_PANEL);

        let text_size = pxi(11.0);
        for (i, tile) in tiles.iter().enumerate() {
            let t = layout.tiles[i];
            let x = t.x + off_x;
            let y = t.y + off_y;
            let tile_rect = Rect::new(x, y, t.w, t.h);
            icons::draw_tile(&mut self.canvas, tile_rect, tile);

            // 运行指示点。
            if tile.running {
                let dot_cx = x + t.w / 2;
                let dot_y = y + t.h + m.dot_gap;
                self.canvas.circle(
                    dot_cx as f32,
                    (dot_y + m.indicator / 2) as f32,
                    m.indicator as f32 / 2.0,
                    Rgba::from_token(color::TEXT_1).fade(0.85),
                );
            }

            // 悬停 tooltip。
            if self.pose == Pose::DockHover && i == Pose::HOVER_INDEX {
                let (tw, _) = sink.measure(tile.label, text_size);
                let center = x + t.w / 2;
                let pill = Rect::new(
                    (center - tw / 2 - pxi(10.0)).max(0),
                    y - pxi(30.0),
                    tw + pxi(20.0),
                    pxi(22.0),
                );
                self.paint_glass(pill, pxi(10.0), GLASS_ISLAND);
                sink.draw(
                    &mut self.canvas.px,
                    PHYS_W,
                    PHYS_H,
                    pill.x + pxi(10.0),
                    pill.y + pxi(4.0),
                    tile.label,
                    text_size,
                    Rgba::from_token(color::TEXT_1),
                    Align::Left,
                );
            }
        }
    }

    // ---- 灵动岛 ----

    fn paint_island(&mut self, sink: &mut dyn TextSink) {
        let expanded = self.pose == Pose::IslandOpen;
        let metrics = isle_core::island::Metrics::tokens();
        let w_dip = if expanded { metrics.expanded_w_dip } else { metrics.collapsed_w_dip };
        let h_dip = if expanded { 120.0 } else { metrics.height_dip };
        let w = pxi(w_dip);
        let h = pxi(h_dip);
        let x = (PHYS_W - w) / 2;
        let y = pxi(32.0);
        let rect = Rect::new(x, y, w, h);
        self.paint_glass(rect, pxi(metrics.radius_dip), GLASS_ISLAND);

        let fg = Rgba::from_token(color::TEXT_1);
        let sub = Rgba::from_token(color::TEXT_2);
        let text_size = pxi(13.0);

        if !expanded {
            let icon_rect = Rect::new(x + pxi(12.0), y + pxi(12.0), pxi(24.0), pxi(24.0));
            icons::draw_tile(
                &mut self.canvas,
                icon_rect,
                &Tile {
                    label: "",
                    glyph: icons::Glyph::Music,
                    base: (250, 45, 72),
                    base2: (190, 18, 60),
                    running: false,
                },
            );
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                x + pxi(48.0),
                y + pxi(15.0),
                "22:31",
                text_size,
                fg,
                Align::Left,
            );
            self.canvas.circle(
                (x + w - pxi(18.0)) as f32,
                (y + h / 2) as f32,
                pxf(4.0),
                Rgba::from_token(color::OK),
            );
            return;
        }

        // 展开：媒体卡 + 两条通知。
        let pad = pxi(metrics.pad_dip);
        let art = Rect::new(x + pad, y + pad, pxi(36.0), pxi(36.0));
        icons::draw_tile(
            &mut self.canvas,
            art,
            &Tile {
                label: "",
                glyph: icons::Glyph::Music,
                base: (244, 63, 94),
                base2: (159, 18, 57),
                running: false,
            },
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            art.right() + pxi(12.0),
            y + pad,
            "夜航西飞",
            text_size,
            fg,
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            art.right() + pxi(12.0),
            y + pad + pxi(18.0),
            "陈绮贞 · 时间的歌",
            pxi(12.0),
            sub,
            Align::Left,
        );

        // 播放控制：上一首 / 播放 / 下一首。
        let ctrl_y = (y + pad + pxi(18.0)) as f32;
        let ctrl_x = (x + w - pad - pxi(72.0)) as f32;
        self.canvas.triangle(
            (ctrl_x + pxf(6.0), ctrl_y - pxf(6.0)),
            (ctrl_x + pxf(6.0), ctrl_y + pxf(6.0)),
            (ctrl_x, ctrl_y),
            fg,
        );
        self.canvas.circle(ctrl_x + pxf(24.0), ctrl_y, pxf(7.0), fg.fade(0.9));
        self.canvas.triangle(
            (ctrl_x + pxf(42.0), ctrl_y - pxf(6.0)),
            (ctrl_x + pxf(42.0), ctrl_y + pxf(6.0)),
            (ctrl_x + pxf(48.0), ctrl_y),
            fg,
        );

        // 进度条 42%。
        let bar = Rect::new(x + pad, y + pad + pxi(46.0), w - 2 * pad, pxi(4.0));
        self.canvas
            .progress_bar(bar, 0.42, Rgba::white(0.18), fg.fade(0.9));

        // 两条通知行。
        let rows = [
            ("信息", "麦希屿：晚上一起看新片吗"),
            ("提醒事项", "22:30 提交本周 spike 截图"),
        ];
        for (k, (app, body)) in rows.iter().enumerate() {
            let ry = y + pad + pxi(62.0) + k as i32 * pxi(24.0);
            self.canvas.circle(
                (x + pad + pxi(6.0)) as f32,
                (ry + pxi(9.0)) as f32,
                pxf(6.0),
                Rgba::from_token(color::ACCENT_2),
            );
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                x + pad + pxi(22.0),
                ry,
                app,
                pxi(12.0),
                fg,
                Align::Left,
            );
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                x + pad + pxi(72.0),
                ry,
                body,
                pxi(12.0),
                sub,
                Align::Left,
            );
        }
    }

    // ---- 台前调度侧栏 ----

    fn paint_stage(&mut self, sink: &mut dyn TextSink) {
        let cards = icons::stage_cards();
        let card_w = pxi(140.0);
        let card_h = pxi(84.0);
        let gap = pxi(12.0);
        let x = pxi(16.0);
        let y0 = pxi(64.0);
        let text_size = pxi(12.0);
        let fg = Rgba::from_token(color::TEXT_1);

        for (i, (title, c0, c1)) in cards.iter().enumerate() {
            let y = y0 + i as i32 * (card_h + gap);
            let rect = Rect::new(x, y, card_w, card_h);
            self.paint_glass(rect, pxi(14.0), GLASS_PANEL);

            // 缩略图：取不到真实 DWM 窗口缩略图时用渐变占位。
            for yy in rect.y..rect.bottom() {
                let t = (yy - rect.y) as f32 / card_h as f32;
                let col = Rgba::rgb(
                    (c0.0 as f32 + (c1.0 as f32 - c0.0 as f32) * t).round() as u8,
                    (c0.1 as f32 + (c1.1 as f32 - c0.1 as f32) * t).round() as u8,
                    (c0.2 as f32 + (c1.2 as f32 - c0.2 as f32) * t).round() as u8,
                    0.55,
                );
                for xx in rect.x..rect.right() {
                    let d = isle_core::paint::sdf_round_rect(
                        xx as f32 + 0.5,
                        yy as f32 + 0.5,
                        rect,
                        pxf(14.0),
                    );
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.canvas.blend(xx, yy, col.fade(cov));
                    }
                }
            }
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                rect.x + pxi(12.0),
                rect.bottom() - pxi(24.0),
                title,
                text_size,
                fg,
                Align::Left,
            );

            // 当前舞台高亮描边。
            if i == 0 {
                self.canvas
                    .stroke_round_rect(rect, pxi(14.0), 1, Rgba::rgb(255, 255, 255, 0.55));
            }
        }
    }

    // ---- 桌面小组件 ----

    fn paint_widgets(&mut self, sink: &mut dyn TextSink) {
        let x = pxi(1491.0);
        let w = pxi(200.0);
        let fg = Rgba::from_token(color::TEXT_1);
        let sub = Rgba::from_token(color::TEXT_2);

        // 时钟卡。
        let clock = Rect::new(x, pxi(64.0), w, pxi(140.0));
        self.paint_glass(clock, pxi(20.0), GLASS_PANEL);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            clock.x + pxi(18.0),
            clock.y + pxi(18.0),
            "22:31",
            pxi(28.0),
            fg,
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            clock.x + pxi(18.0),
            clock.y + pxi(62.0),
            "12月15日 周二",
            pxi(13.0),
            sub,
            Align::Left,
        );

        // 天气卡（取数口径移植自 Muelle `muelle-weather`，spike 用静态占位）。
        let weather = Rect::new(x, pxi(216.0), w, pxi(150.0));
        self.paint_glass(weather, pxi(20.0), GLASS_PANEL);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            weather.x + pxi(18.0),
            weather.y + pxi(16.0),
            "朔州",
            pxi(13.0),
            sub,
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            weather.x + pxi(18.0),
            weather.y + pxi(38.0),
            "18°",
            pxi(28.0),
            fg,
            Align::Left,
        );
        let gx = weather.x + w - pxi(44.0);
        let gy = weather.y + pxi(44.0);
        self.canvas.circle(gx as f32, gy as f32, pxf(10.0), Rgba::from_token(color::WARN).fade(0.9));
        self.canvas.round_rect(
            Rect::new(gx - pxi(12.0), gy + pxi(4.0), pxi(24.0), pxi(12.0)),
            pxi(6.0),
            fg.fade(0.85),
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            weather.x + pxi(18.0),
            weather.y + pxi(96.0),
            "体感 20° · 风 12 km/h",
            pxi(12.0),
            sub,
            Align::Left,
        );

        // 系统卡：CPU / 内存双环。
        let system = Rect::new(x, pxi(378.0), w, pxi(170.0));
        self.paint_glass(system, pxi(20.0), GLASS_PANEL);
        self.ring(system.x + pxi(52.0), system.y + pxi(76.0), pxi(28.0), 0.38, Rgba::from_token(color::ACCENT_1));
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            system.x + pxi(36.0),
            system.y + pxi(116.0),
            "CPU",
            pxi(12.0),
            sub,
            Align::Left,
        );
        self.ring(system.x + pxi(148.0), system.y + pxi(76.0), pxi(28.0), 0.62, Rgba::from_token(color::ACCENT_2));
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            system.x + pxi(132.0),
            system.y + pxi(116.0),
            "内存",
            pxi(12.0),
            sub,
            Align::Left,
        );
    }

    /// 进度环：轨道 + 彩色弧。
    fn ring(&mut self, cx: i32, cy: i32, r: i32, value: f32, color: Rgba) {
        self.canvas
            .circle_stroke(cx as f32, cy as f32, r as f32, pxf(5.0), Rgba::white(0.15));
        let sweep = value.clamp(0.0, 1.0) * std::f32::consts::TAU;
        let steps = 48;
        for k in 0..=steps {
            let a = -std::f32::consts::FRAC_PI_2 + sweep * k as f32 / steps as f32;
            let px_x = cx as f32 + a.cos() * r as f32;
            let px_y = cy as f32 + a.sin() * r as f32;
            self.canvas.circle(px_x, px_y, pxf(3.5), color);
        }
    }

    // ---- 访达窗口 ----

    fn paint_finder(&mut self, sink: &mut dyn TextSink) {
        let rect = rect(520.0, 138.0, 760.0, 480.0);
        self.paint_glass(rect, pxi(10.0), GLASS_PANEL);

        let fg = Rgba::from_token(color::TEXT_1);
        let sub = Rgba::from_token(color::TEXT_2);
        let text_size = pxi(12.0);

        // 标题栏：红黄绿三灯 + 标题。
        let lights = [
            Rgba::rgb(255, 95, 86, 1.0),
            Rgba::rgb(255, 189, 46, 1.0),
            Rgba::rgb(39, 201, 63, 1.0),
        ];
        for (k, c) in lights.iter().enumerate() {
            self.canvas.circle(
                (rect.x + pxi(18.0 + k as f32 * 20.0)) as f32,
                (rect.y + pxi(22.0)) as f32,
                pxf(6.0),
                *c,
            );
        }
        let (tw, _) = sink.measure("访达 — 桌面", text_size);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            rect.x + (rect.w - tw) / 2,
            rect.y + pxi(14.0),
            "访达 — 桌面",
            text_size,
            fg,
            Align::Left,
        );

        // 分隔线。
        self.canvas.line(
            rect.x as f32,
            (rect.y + pxi(44.0)) as f32,
            rect.right() as f32,
            (rect.y + pxi(44.0)) as f32,
            1.0,
            Rgba::white(0.10),
        );

        // 左栏。
        let side_w = pxi(180.0);
        let sections: [(&str, &[&str]); 2] = [
            ("收藏", &["隔空投送", "最近使用", "应用程序", "桌面", "文稿", "下载"]),
            ("位置", &["iCloud 云盘", "网络"]),
        ];
        let mut sy = rect.y + pxi(58.0);
        for (title, items) in sections.iter() {
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                rect.x + pxi(16.0),
                sy,
                title,
                pxi(11.0),
                sub,
                Align::Left,
            );
            sy += pxi(20.0);
            for item in *items {
                sink.draw(
                    &mut self.canvas.px,
                    PHYS_W,
                    PHYS_H,
                    rect.x + pxi(26.0),
                    sy,
                    item,
                    text_size,
                    fg,
                    Align::Left,
                );
                sy += pxi(22.0);
            }
            sy += pxi(10.0);
        }

        // 图标网格 4 列 × 2 行。
        let grid = icons::finder_grid();
        let grid_x0 = rect.x + side_w + pxi(20.0);
        let grid_y0 = rect.y + pxi(64.0);
        let cell_w = pxi(120.0);
        let cell_h = pxi(110.0);
        for (i, tile) in grid.iter().enumerate() {
            let col = i % 4;
            let row = i / 4;
            let cx = grid_x0 + col as i32 * cell_w;
            let cy = grid_y0 + row as i32 * cell_h;
            let icon = Rect::new(cx + pxi(22.0), cy, pxi(56.0), pxi(56.0));
            icons::draw_tile(&mut self.canvas, icon, tile);
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                cx,
                cy + pxi(64.0),
                tile.label,
                pxi(11.0),
                fg,
                Align::Left,
            );
        }

        // 底部状态条。
        self.canvas.line(
            rect.x as f32,
            (rect.bottom() - pxi(28.0)) as f32,
            rect.right() as f32,
            (rect.bottom() - pxi(28.0)) as f32,
            1.0,
            Rgba::white(0.10),
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            rect.x + pxi(16.0),
            rect.bottom() - pxi(20.0),
            "8 个项目，可用 412.6 GB",
            pxi(11.0),
            sub,
            Align::Left,
        );
    }
}
