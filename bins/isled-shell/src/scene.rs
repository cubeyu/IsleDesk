//! 整屏场景合成，几何 / 配色逐条对齐 `docs/macshell-b/spec.svg`。
//!
//! 坐标系即 SVG 画布物理像素（2560×1440）。绘制顺序：
//! 壁纸 → 台前调度 → 右侧组件 → 弹窗（悬停）→ Dock → 顶栏 → 灵动岛。
//! 文字不在这里光栅：本模块只声明 [`TextSink`] 接口，GDI 实现在 `text.rs`。

use isle_core::dock::Rect;
use isle_core::paint::{Canvas, Rgba};

use crate::icons;
use crate::layout::{self, DockSlot};
use crate::pose::Pose;

/// 物理画面尺寸（同 SVG viewBox）。
pub const PHYS_W: i32 = layout::W;
pub const PHYS_H: i32 = layout::H;

fn ink(a: f32) -> Rgba {
    Rgba::rgb(layout::INK.0, layout::INK.1, layout::INK.2, a)
}
fn accent(a: f32) -> Rgba {
    Rgba::rgb(layout::ACCENT.0, layout::ACCENT.1, layout::ACCENT.2, a)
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
    #[allow(dead_code)]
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

/// 一帧场景。
pub struct Scene<'a> {
    canvas: Canvas<'a>,
    wall: &'a [u32],
    #[allow(dead_code)]
    wall_blur: &'a [u32],
    pose: Pose,
}

impl<'a> Scene<'a> {
    pub fn new(px: &'a mut [u32], wall: &'a [u32], wall_blur: &'a [u32], pose: Pose) -> Self {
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
        if self.pose == Pose::DockHover {
            self.paint_popup(sink);
        }
        self.paint_dock(sink);
        self.paint_menubar(sink);
        self.paint_island(sink);
    }

    fn paint_wallpaper(&mut self) {
        let n = (PHYS_W * PHYS_H) as usize;
        for i in 0..n {
            self.canvas.px[i] = self.wall[i];
        }
    }

    // ---- 玻璃 ----

    /// 浅色玻璃：柔影 + `glassLight` 竖向半透渐变 + 细亮边（对照 SVG `#glassLight` / `#keenedge`）。
    fn light_glass(&mut self, rect: Rect, radius: i32, shadow: Shadow) {
        match shadow {
            Shadow::Large => self.canvas.soft_shadow(
                Rect::new(rect.x, rect.y + 18, rect.w, rect.h),
                radius,
                24,
                Rgba::rgb(10, 23, 48, 0.30),
            ),
            Shadow::Small => self.canvas.soft_shadow(
                Rect::new(rect.x, rect.y + 8, rect.w, rect.h),
                radius,
                12,
                Rgba::rgb(10, 23, 48, 0.24),
            ),
            Shadow::None => {}
        }
        let top = Rgba::white(0.72);
        let bottom = Rgba::rgb(242, 246, 252, 0.52);
        self.canvas.round_rect_band(rect, radius, top, bottom);
        self.canvas.stroke_round_rect(rect, radius, 2, Rgba::white(0.30));
    }

    // ---- 顶栏 ----

    fn paint_menubar(&mut self, sink: &mut dyn TextSink) {
        self.light_glass(layout::BAR, layout::BAR_RADIUS, Shadow::Small);

        // 深色圆形 logo + 白色叶形。
        self.canvas.circle(
            layout::LOGO_CX as f32,
            layout::LOGO_CY as f32,
            layout::LOGO_R as f32,
            ink(1.0),
        );
        self.canvas.circle(
            layout::LOGO_CX as f32,
            layout::LOGO_CY as f32 - 1.0,
            5.5,
            Rgba::white(0.92),
        );

        // 左侧菜单：访达加粗，其余 78% 不透明。
        for (text, x, bold) in layout::MENU {
            let color = if bold { ink(1.0) } else { ink(0.78) };
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                x,
                layout::MENU_Y,
                text,
                16,
                color,
                Align::Left,
            );
        }

        // Wi-Fi 半圆罩（`M2216 40 a13 13 0 0 1 26 0 z`）+ 下方小点。
        self.canvas.circle(2229.0, 42.0, 12.0, ink(0.85));
        self.canvas.circle(2229.0, 44.0, 2.6, ink(0.85));

        // 定位箭头（`M2272 34 l6 -12 6 12 …`）。
        self.canvas.triangle(
            (2272.0, 34.0),
            (2284.0, 34.0),
            (2278.0, 22.0),
            ink(0.85),
        );

        // 电池轮廓 + 触点。
        let batt = Rect::new(2308, 31, 16, 14);
        self.canvas.stroke_round_rect(batt, 3, 2, ink(0.80));
        self.canvas.round_rect(Rect::new(2326, 35, 3, 6), 1, ink(0.80));

        // 日期（右对齐）+ 大号时间（右对齐）。
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            layout::DATE_X,
            layout::DATE_Y,
            "周三 12月16日",
            14,
            ink(0.80),
            Align::Right,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            layout::TIME_X,
            layout::TIME_Y,
            "12:48",
            15,
            ink(1.0),
            Align::Right,
        );
    }

    // ---- 灵动岛 ----

    fn paint_island(&mut self, sink: &mut dyn TextSink) {
        let open = self.pose == Pose::IslandOpen;
        let panel = if open { layout::ISLAND_OPEN } else { layout::ISLAND_COLLAPSED };
        // 收起态不画外投影，避免面板下方多出一截深色圆弧凸起。
        if open {
            self.canvas.soft_shadow(
                Rect::new(panel.x, panel.y + 18, panel.w, panel.h),
                layout::ISLAND_RADIUS,
                24,
                Rgba::rgb(10, 23, 48, 0.30),
            );
        }
        self.canvas
            .round_rect(panel, layout::ISLAND_RADIUS, Rgba::rgb(4, 6, 10, 1.0));
        self.canvas.stroke_round_rect(panel, layout::ISLAND_RADIUS, 2, Rgba::white(0.12));

        if !open {
            // 收起态：只显示 28×28 小封面 + 一行时间/状态 + 右侧电量圆点；
            // 曲名 / 波形 / 播放键 / 进度条一律不画，子元素全部收在胶囊圆角内。
            let art = Rect::new(
                panel.x + 14,
                panel.y + (panel.h - layout::ISLAND_COVER_SM) / 2,
                layout::ISLAND_COVER_SM,
                layout::ISLAND_COVER_SM,
            );
            icons::draw_island_cover(&mut self.canvas, art);
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                art.right() + 14,
                panel.y + 44,
                "12:48",
                13,
                Rgba::white(0.92),
                Align::Left,
            );
            self.canvas.circle(
                (panel.right() - 20) as f32,
                (panel.y + panel.h / 2) as f32,
                layout::ISLAND_DOT_R as f32,
                Rgba::white(0.80),
            );
            return;
        }

        // 展开态：封面 + 标题 / 副标题 + 波形 + 播放键。
        icons::draw_island_cover(&mut self.canvas, layout::ISLAND_ART);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            layout::ISLAND_TITLE_X,
            layout::ISLAND_TITLE_Y,
            "夜航西飞",
            15,
            Rgba::white(1.0),
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            layout::ISLAND_SUB_X,
            layout::ISLAND_SUB_Y,
            "Cici Radio · 岛屿电台",
            12,
            Rgba::white(0.55),
            Align::Left,
        );

        // 8 根波形（#f2c48a）。
        let wave: [(i32, i32, i32, i32); 8] = [
            (1300, 36, 4, 10),
            (1310, 28, 4, 22),
            (1320, 24, 4, 30),
            (1330, 32, 4, 16),
            (1340, 38, 4, 8),
            (1350, 26, 4, 26),
            (1360, 34, 4, 14),
            (1370, 40, 4, 6),
        ];
        for (x, y, w, h) in wave {
            self.canvas
                .round_rect(Rect::new(x, y, w, h), 2, accent(1.0));
        }

        // 播放键。
        self.canvas.circle(
            layout::ISLAND_PLAY_CX as f32,
            layout::ISLAND_PLAY_CY as f32,
            layout::ISLAND_PLAY_R as f32,
            Rgba::white(0.12),
        );
        self.canvas.triangle(
            (layout::ISLAND_PLAY_CX as f32 - 4.0, layout::ISLAND_PLAY_CY as f32 - 7.0),
            (layout::ISLAND_PLAY_CX as f32 + 7.0, layout::ISLAND_PLAY_CY as f32),
            (layout::ISLAND_PLAY_CX as f32 - 4.0, layout::ISLAND_PLAY_CY as f32 + 7.0),
            Rgba::white(0.9),
        );

        // 面板外沿下方进度条：轨道 + 已播 188/480（#f2c48a 85%，加粗到肉眼可见）。
        self.canvas.round_rect(layout::ISLAND_PROGRESS_TRACK, 2, Rgba::white(0.18));
        self.canvas.round_rect(
            Rect::new(
                layout::ISLAND_PROGRESS_TRACK.x,
                layout::ISLAND_PROGRESS_TRACK.y,
                layout::ISLAND_PROGRESS_W,
                layout::ISLAND_PROGRESS_TRACK.h,
            ),
            2,
            accent(0.95),
        );
    }

    // ---- 台前调度 ----

    fn paint_stage(&mut self, sink: &mut dyn TextSink) {
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            layout::STAGE_TITLE_X,
            layout::STAGE_TITLE_Y,
            "台前调度 · 4 窗",
            14,
            ink(0.78),
            Align::Left,
        );

        self.paint_finder_card(sink);
        self.paint_safari_card(sink);
        self.paint_terminal_card(sink);
    }

    fn paint_finder_card(&mut self, sink: &mut dyn TextSink) {
        let card = layout::CARD_FINDER;
        self.canvas.soft_shadow(
            Rect::new(card.x, card.y + 18, card.w, card.h),
            14,
            24,
            Rgba::rgb(10, 23, 48, 0.18),
        );
        self.canvas
            .round_rect(card, 14, Rgba::rgb(248, 250, 253, 1.0));
        // 标题栏。
        self.canvas
            .round_rect(Rect::new(card.x, card.y, card.w, 28), 14, Rgba::rgb(233, 238, 246, 1.0));
        self.window_lights(70, 84, 98, 390, 4);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            116,
            395,
            "Finder — IsleDesk",
            11,
            ink(0.85),
            Align::Left,
        );
        // 图标格 + 右侧大块。
        let muted = Rgba::rgb(201, 214, 232, 1.0);
        let pale = Rgba::rgb(219, 229, 242, 1.0);
        for (x, y) in [(70, 418), (122, 418), (174, 418)] {
            self.canvas.round_rect(Rect::new(x, y, 44, 44), 7, muted);
        }
        for (x, y) in [(70, 470), (122, 470)] {
            self.canvas.round_rect(Rect::new(x, y, 44, 44), 7, pale);
        }
        self.canvas
            .round_rect(Rect::new(230, 418, 112, 96), 8, Rgba::rgb(238, 242, 248, 1.0));

        // 当前窗强调描边。
        self.canvas.stroke_round_rect(layout::FINDER_RING, 16, 3, accent(0.95));
    }

    fn paint_safari_card(&mut self, sink: &mut dyn TextSink) {
        let card = layout::CARD_SAFARI;
        self.canvas.soft_shadow(
            Rect::new(card.x, card.y + 8, card.w, card.h),
            14,
            12,
            Rgba::rgb(10, 23, 48, 0.18),
        );
        self.canvas
            .round_rect(card, 14, Rgba::rgb(255, 255, 255, 0.94));
        self.canvas
            .round_rect(Rect::new(card.x, card.y, card.w, 28), 14, Rgba::rgb(233, 238, 246, 1.0));
        self.window_lights(58, 72, 86, 600, 4);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            104,
            605,
            "Safari",
            11,
            ink(0.85),
            Align::Left,
        );
        let bar = Rgba::rgb(219, 228, 240, 1.0);
        let line = Rgba::rgb(230, 236, 245, 1.0);
        self.canvas.round_rect(Rect::new(58, 628, 190, 10), 5, bar);
        self.canvas.round_rect(Rect::new(58, 648, 264, 7), 3, line);
        self.canvas.round_rect(Rect::new(58, 662, 230, 7), 3, line);
        self.canvas
            .round_rect(Rect::new(58, 686, 122, 70), 8, Rgba::rgb(207, 224, 247, 1.0));
        self.canvas
            .round_rect(Rect::new(192, 686, 130, 70), 8, Rgba::rgb(227, 235, 247, 1.0));
    }

    fn paint_terminal_card(&mut self, sink: &mut dyn TextSink) {
        let card = layout::CARD_TERMINAL;
        self.canvas.soft_shadow(
            Rect::new(card.x, card.y + 8, card.w, card.h),
            14,
            12,
            Rgba::rgb(10, 23, 48, 0.18),
        );
        self.canvas
            .round_rect(card, 14, Rgba::rgb(32, 38, 47, 1.0));
        self.canvas
            .round_rect(Rect::new(card.x, card.y, card.w, 28), 14, Rgba::rgb(43, 51, 63, 1.0));
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            58,
            811,
            "Terminal — isled",
            11,
            Rgba::rgb(154, 167, 184, 1.0),
            Align::Left,
        );
        let lines: [(&str, i32, Rgba); 6] = [
            ("$ isled --glass test", 842, Rgba::rgb(95, 211, 200, 1.0)),
            ("glass dcomp Δ=+198.00", 862, Rgba::rgb(139, 152, 169, 1.0)),
            ("cpu idle 0.00%  ws 13.7MB", 882, Rgba::rgb(139, 152, 169, 1.0)),
            ("taskbar hidden (SW_HIDE)", 902, accent(1.0)),
            ("island 480x72 @(1040,8)", 922, Rgba::rgb(139, 152, 169, 1.0)),
            ("dock 972x96 @(794,1314)", 942, Rgba::rgb(139, 152, 169, 1.0)),
        ];
        for (text, y, color) in lines {
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                58,
                y,
                text,
                11,
                color,
                Align::Left,
            );
        }
    }

    /// 三盏红黄绿灯。
    fn window_lights(&mut self, x1: i32, x2: i32, x3: i32, cy: i32, r: i32) {
        self.canvas.circle(x1 as f32, cy as f32, r as f32, Rgba::rgb(255, 96, 88, 1.0));
        self.canvas.circle(x2 as f32, cy as f32, r as f32, Rgba::rgb(255, 189, 46, 1.0));
        self.canvas.circle(x3 as f32, cy as f32, r as f32, Rgba::rgb(40, 200, 64, 1.0));
    }

    // ---- 右侧组件 ----

    fn paint_widgets(&mut self, sink: &mut dyn TextSink) {
        // 天气卡。
        self.light_glass(layout::WEATHER, 28, Shadow::Large);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2172,
            404,
            "22°",
            58,
            ink(1.0),
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2172,
            436,
            "晴 · 朔州",
            15,
            ink(0.70),
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2172,
            462,
            "最高 26° 最低 11° · 空气 良",
            13,
            ink(0.62),
            Align::Left,
        );
        let hours: [(i32, &str, i32); 5] = [
            (2200, "14时", 10),
            (2262, "16时", 8),
            (2324, "18时", 6),
            (2386, "20时", 6),
            (2448, "22时", 4),
        ];
        for (x, label, bh) in hours {
            self.canvas
                .round_rect(Rect::new(x - 8, 480, 16, bh), 3, accent(1.0));
            sink.draw(
                &mut self.canvas.px,
                PHYS_W,
                PHYS_H,
                x,
                500,
                label,
                12,
                ink(0.60),
                Align::Center,
            );
        }

        // 今天卡。
        self.light_glass(layout::TODAY, 28, Shadow::Large);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2172,
            596,
            "今天",
            16,
            ink(1.0),
            Align::Left,
        );
        self.canvas.round_rect(Rect::new(2172, 612, 4, 40), 2, accent(1.0));
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2192,
            628,
            "设计评审 · 岛与 Dock 对齐",
            14,
            ink(1.0),
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2192,
            648,
            "14:00 – 15:00 · 线上",
            12,
            ink(0.62),
            Align::Left,
        );
        self.canvas
            .round_rect(Rect::new(2172, 670, 4, 40), 2, Rgba::rgb(127, 178, 255, 1.0));
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2192,
            686,
            "打包 v0.0.5",
            14,
            ink(1.0),
            Align::Left,
        );
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            2192,
            706,
            "16:30 · 本机",
            12,
            ink(0.62),
            Align::Left,
        );
    }

    // ---- 窗口预览弹窗 ----

    fn paint_popup(&mut self, sink: &mut dyn TextSink) {
        let card = layout::POPUP;
        self.canvas.soft_shadow(
            Rect::new(card.x, card.y + 18, card.w, card.h),
            18,
            24,
            Rgba::rgb(10, 23, 48, 0.30),
        );
        self.canvas
            .round_rect(card, 18, Rgba::rgb(247, 250, 255, 0.96));
        self.canvas
            .round_rect(Rect::new(card.x, card.y, card.w, 34), 18, Rgba::rgb(233, 238, 246, 1.0));
        self.window_lights(1102, 1118, 1134, 983, 4);
        sink.draw(
            &mut self.canvas.px,
            PHYS_W,
            PHYS_H,
            1154,
            988,
            "Safari — cubeyu.github.io",
            12,
            Rgba::rgb(90, 107, 130, 1.0),
            Align::Left,
        );
        let bar = Rgba::rgb(219, 228, 240, 1.0);
        let line = Rgba::rgb(230, 236, 245, 1.0);
        self.canvas.round_rect(Rect::new(1102, 1018, 180, 12), 6, bar);
        self.canvas.round_rect(Rect::new(1102, 1042, 260, 8), 4, line);
        self.canvas.round_rect(Rect::new(1102, 1060, 230, 8), 4, line);
        self.canvas
            .round_rect(Rect::new(1102, 1090, 118, 66), 10, Rgba::rgb(207, 224, 247, 1.0));
        self.canvas
            .round_rect(Rect::new(1232, 1090, 118, 66), 10, Rgba::rgb(227, 235, 247, 1.0));
        // 指向 Dock 的小三角。
        let tri = layout::POPUP_TRI;
        self.canvas.triangle(
            (tri[0].0, tri[0].1),
            (tri[1].0, tri[1].1),
            (tri[2].0, tri[2].1),
            Rgba::rgb(247, 250, 255, 0.96),
        );
    }

    // ---- Dock ----

    fn paint_dock(&mut self, sink: &mut dyn TextSink) {
        self.light_glass(layout::DOCK, layout::DOCK_RADIUS, Shadow::Large);

        let hover = self.pose == Pose::DockHover;
        let slots = if hover {
            layout::DOCK_HOVER
                .iter()
                .map(|s| DockSlot {
                    rect: s.rect,
                    top: s.top,
                    bottom: s.bottom,
                    glyph: s.glyph,
                })
                .collect::<Vec<_>>()
        } else {
            let total = 8 * layout::ICON_BASE + 7 * layout::ICON_GAP;
            let x0 = layout::DOCK.x + (layout::DOCK.w - total) / 2;
            layout::DOCK_HOVER
                .iter()
                .enumerate()
                .map(|(i, s)| DockSlot {
                    rect: Rect::new(
                        x0 + i as i32 * (layout::ICON_BASE + layout::ICON_GAP),
                        layout::DOCK.y + 3,
                        layout::ICON_BASE,
                        layout::ICON_BASE,
                    ),
                    top: s.top,
                    bottom: s.bottom,
                    glyph: s.glyph,
                })
                .collect::<Vec<_>>()
        };

        for slot in &slots {
            icons::draw_dock_icon(&mut self.canvas, slot);
        }

        // 运行指示点（前 5 枚）。
        let dots: [i32; 5] = if hover {
            [857, 967, 1088, 1227, 1366]
        } else {
            let total = 8 * layout::ICON_BASE + 7 * layout::ICON_GAP;
            let x0 = layout::DOCK.x + (layout::DOCK.w - total) / 2;
            [0i32, 1, 2, 3, 4].map(|i| x0 + i * (layout::ICON_BASE + layout::ICON_GAP) + layout::ICON_BASE / 2)
        };
        for cx in dots {
            self.canvas
                .circle(cx as f32, 1397.0, 3.0, ink(0.45));
        }
        // 悬停预览窗由 `paint_popup` 绘制；SVG 未另画 tooltip 药丸。
        let _ = hover;
        let _ = sink;
    }
}

/// 柔影档位。
#[derive(Clone, Copy, Debug)]
enum Shadow {
    Large,
    Small,
    #[allow(dead_code)]
    None,
}
