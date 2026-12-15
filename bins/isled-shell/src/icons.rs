//! SDF 绘制的应用图标 / 文件占位图标。
//!
//! spike 阶段不读真实 `.ico`（那是 `isle-win32::iconcache` 的活）：所有图标用
//! 圆角渐变底 + 白色/彩色几何字形画出来，保证整屏不出现 emoji、不贴外部位图。
//! 配色与圆角口径跟随 `isle_core::tokens`，字形位置按 tile 边长比例缩放。

use isle_core::dock::Rect;
use isle_core::paint::{Canvas, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Finder,
    Safari,
    Mail,
    Messages,
    Music,
    Photos,
    Terminal,
    Settings,
    Folder,
    Doc,
    Image,
    Note,
    Pdf,
    AppStore,
}

/// 一个图标的静态描述：标签 + 字形 + 底色（上 / 下渐变）。
#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub label: &'static str,
    pub glyph: Glyph,
    pub base: (u8, u8, u8),
    pub base2: (u8, u8, u8),
    pub running: bool,
}

const WHITE: Rgba = Rgba::rgb(255, 255, 255, 0.95);

fn lerp_c(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> Rgba {
    Rgba::rgb(
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t).round() as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t).round() as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t).round() as u8,
        1.0,
    )
}

/// Dock 常驻的 8 个图标（顺序即排列顺序；悬停下标见 [`crate::pose::Pose::HOVER_INDEX`]）。
pub fn dock_tiles() -> [Tile; 8] {
    [
        Tile { label: "访达", glyph: Glyph::Finder, base: (96, 165, 250), base2: (37, 99, 235), running: true },
        Tile { label: "Safari", glyph: Glyph::Safari, base: (255, 255, 255), base2: (226, 232, 240), running: true },
        Tile { label: "邮件", glyph: Glyph::Mail, base: (96, 165, 250), base2: (29, 78, 216), running: false },
        Tile { label: "信息", glyph: Glyph::Messages, base: (52, 199, 89), base2: (22, 163, 74), running: true },
        Tile { label: "音乐", glyph: Glyph::Music, base: (250, 45, 72), base2: (190, 18, 60), running: true },
        Tile { label: "照片", glyph: Glyph::Photos, base: (255, 255, 255), base2: (230, 235, 245), running: false },
        Tile { label: "终端", glyph: Glyph::Terminal, base: (44, 44, 48), base2: (20, 20, 22), running: false },
        Tile { label: "设置", glyph: Glyph::Settings, base: (142, 142, 147), base2: (99, 99, 102), running: false },
    ]
}

/// 访达网格里的 8 个文件 / 文件夹占位。
pub fn finder_grid() -> [Tile; 8] {
    [
        Tile { label: "隔空投送", glyph: Glyph::AppStore, base: (96, 165, 250), base2: (37, 99, 235), running: false },
        Tile { label: "最近使用", glyph: Glyph::Image, base: (251, 191, 36), base2: (217, 119, 6), running: false },
        Tile { label: "应用程序", glyph: Glyph::AppStore, base: (167, 139, 250), base2: (124, 58, 237), running: false },
        Tile { label: "桌面", glyph: Glyph::Folder, base: (96, 165, 250), base2: (59, 130, 246), running: false },
        Tile { label: "文稿", glyph: Glyph::Doc, base: (226, 232, 240), base2: (148, 163, 184), running: false },
        Tile { label: "图片", glyph: Glyph::Image, base: (52, 211, 153), base2: (16, 185, 129), running: false },
        Tile { label: "下载", glyph: Glyph::Note, base: (253, 224, 71), base2: (202, 138, 4), running: false },
        Tile { label: "手册.pdf", glyph: Glyph::Pdf, base: (248, 113, 113), base2: (220, 38, 38), running: false },
    ]
}

/// 台前调度卡片占位（取不到真实 DWM 缩略图时的渐变底 + 标题）。
pub fn stage_cards() -> [(&'static str, (u8, u8, u8), (u8, u8, u8)); 4] {
    [
        ("浏览器", (59, 130, 246), (124, 58, 237)),
        ("代码", (30, 41, 59), (15, 23, 42)),
        ("文档", (226, 232, 240), (100, 116, 139)),
        ("音乐", (244, 63, 94), (159, 18, 57)),
    ]
}

/// 画一枚 tile。`rect` 为物理像素；圆角取边长的 22%。
pub fn draw_tile(canvas: &mut Canvas, rect: Rect, tile: &Tile) {
    let radius = (rect.w as f32 * 0.22).round() as i32;
    canvas.round_rect_band(rect, radius, lerp_c(tile.base, tile.base2, 0.0), lerp_c(tile.base, tile.base2, 1.0));

    let cx = rect.x as f32 + rect.w as f32 / 2.0;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let s = rect.w as f32;
    glyph(canvas, tile.glyph, cx, cy, s);
}

fn glyph(canvas: &mut Canvas, g: Glyph, cx: f32, cy: f32, s: f32) {
    match g {
        Glyph::Finder => {
            canvas.circle(cx, cy, s * 0.30, WHITE);
            let dark = Rgba::rgb(37, 99, 235, 0.95);
            canvas.circle(cx - s * 0.11, cy - s * 0.05, s * 0.045, dark);
            canvas.circle(cx + s * 0.11, cy - s * 0.05, s * 0.045, dark);
            canvas.line(cx - s * 0.12, cy + s * 0.10, cx, cy + s * 0.18, s * 0.05, dark);
            canvas.line(cx, cy + s * 0.18, cx + s * 0.12, cy + s * 0.10, s * 0.05, dark);
        }
        Glyph::Safari => {
            let red = Rgba::rgb(220, 38, 38, 0.95);
            canvas.circle_stroke(cx, cy, s * 0.28, s * 0.06, red);
            canvas.triangle(
                (cx - s * 0.05, cy + s * 0.08),
                (cx + s * 0.05, cy + s * 0.08),
                (cx, cy - s * 0.24),
                red,
            );
            canvas.triangle(
                (cx - s * 0.05, cy - s * 0.08),
                (cx + s * 0.05, cy - s * 0.08),
                (cx, cy + s * 0.24),
                WHITE,
            );
        }
        Glyph::Mail => {
            let r = Rect::new(
                (cx - s * 0.26).round() as i32,
                (cy - s * 0.19).round() as i32,
                (s * 0.52).round() as i32,
                (s * 0.38).round() as i32,
            );
            canvas.round_rect(r, (s * 0.07) as i32, WHITE);
            canvas.line(cx - s * 0.22, cy - s * 0.14, cx, cy + s * 0.05, s * 0.035, Rgba::rgb(29, 78, 216, 0.9));
            canvas.line(cx + s * 0.22, cy - s * 0.14, cx, cy + s * 0.05, s * 0.035, Rgba::rgb(29, 78, 216, 0.9));
        }
        Glyph::Messages => {
            let r = Rect::new(
                (cx - s * 0.26).round() as i32,
                (cy - s * 0.20).round() as i32,
                (s * 0.52).round() as i32,
                (s * 0.36).round() as i32,
            );
            canvas.round_rect(r, (s * 0.16) as i32, WHITE);
            canvas.triangle(
                (cx - s * 0.10, cy + s * 0.14),
                (cx - s * 0.20, cy + s * 0.14),
                (cx - s * 0.14, cy + s * 0.28),
                WHITE,
            );
        }
        Glyph::Music => {
            canvas.line(cx + s * 0.06, cy - s * 0.24, cx + s * 0.06, cy + s * 0.10, s * 0.05, WHITE);
            canvas.line(cx + s * 0.06, cy - s * 0.24, cx + s * 0.22, cy - s * 0.18, s * 0.05, WHITE);
            canvas.circle(cx - s * 0.06, cy + s * 0.12, s * 0.11, WHITE);
            canvas.circle(cx + s * 0.06, cy + s * 0.10, s * 0.11, WHITE);
        }
        Glyph::Photos => {
            let dots = [
                (251, 191, 36), (248, 113, 113), (167, 139, 250),
                (52, 211, 153), (96, 165, 250), (251, 146, 60),
            ];
            for (i, c) in dots.iter().enumerate() {
                let a = i as f32 / 6.0 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                canvas.circle(cx + a.cos() * s * 0.18, cy + a.sin() * s * 0.18, s * 0.085, Rgba::rgb(c.0, c.1, c.2, 1.0));
            }
            canvas.circle(cx, cy, s * 0.09, WHITE);
        }
        Glyph::Terminal => {
            canvas.line(cx - s * 0.18, cy - s * 0.14, cx - s * 0.02, cy, s * 0.055, WHITE);
            canvas.line(cx - s * 0.02, cy, cx - s * 0.18, cy + s * 0.14, s * 0.055, WHITE);
            let bar = Rect::new(
                (cx + s * 0.04).round() as i32,
                (cy + s * 0.08).round() as i32,
                (s * 0.18).round() as i32,
                (s * 0.06).round() as i32,
            );
            canvas.round_rect(bar, 2, WHITE);
        }
        Glyph::Settings => {
            canvas.circle_stroke(cx, cy, s * 0.20, s * 0.07, WHITE);
            canvas.circle(cx, cy, s * 0.08, WHITE);
            for i in 0..6 {
                let a = i as f32 / 6.0 * std::f32::consts::TAU;
                canvas.line(
                    cx + a.cos() * s * 0.22, cy + a.sin() * s * 0.22,
                    cx + a.cos() * s * 0.32, cy + a.sin() * s * 0.32,
                    s * 0.06, WHITE,
                );
            }
        }
        Glyph::Folder => {
            let tab = Rect::new(
                (cx - s * 0.26).round() as i32,
                (cy - s * 0.18).round() as i32,
                (s * 0.20).round() as i32,
                (s * 0.12).round() as i32,
            );
            canvas.round_rect(tab, (s * 0.04) as i32, WHITE.fade(0.85));
            let body = Rect::new(
                (cx - s * 0.26).round() as i32,
                (cy - s * 0.10).round() as i32,
                (s * 0.52).round() as i32,
                (s * 0.32).round() as i32,
            );
            canvas.round_rect(body, (s * 0.06) as i32, WHITE);
        }
        Glyph::Doc | Glyph::Note | Glyph::Pdf => {
            let body = Rect::new(
                (cx - s * 0.20).round() as i32,
                (cy - s * 0.26).round() as i32,
                (s * 0.40).round() as i32,
                (s * 0.52).round() as i32,
            );
            canvas.round_rect(body, (s * 0.06) as i32, WHITE);
            let line_c = match g {
                Glyph::Pdf => Rgba::rgb(220, 38, 38, 0.9),
                _ => Rgba::rgb(100, 116, 139, 0.9),
            };
            for k in 0..3 {
                let ly = cy - s * 0.12 + k as f32 * s * 0.13;
                canvas.line(cx - s * 0.11, ly, cx + s * 0.11, ly, s * 0.03, line_c);
            }
        }
        Glyph::Image => {
            canvas.circle(cx - s * 0.12, cy - s * 0.12, s * 0.07, WHITE.fade(0.9));
            canvas.triangle(
                (cx - s * 0.22, cy + s * 0.18),
                (cx - s * 0.02, cy - s * 0.02),
                (cx + s * 0.10, cy + s * 0.18),
                WHITE,
            );
            canvas.triangle(
                (cx + s * 0.02, cy + s * 0.18),
                (cx + s * 0.14, cy + s * 0.02),
                (cx + s * 0.24, cy + s * 0.18),
                WHITE,
            );
        }
        Glyph::AppStore => {
            canvas.line(cx - s * 0.16, cy + s * 0.20, cx, cy - s * 0.22, s * 0.06, WHITE);
            canvas.line(cx, cy - s * 0.22, cx + s * 0.16, cy + s * 0.20, s * 0.06, WHITE);
            canvas.line(cx - s * 0.10, cy + s * 0.02, cx + s * 0.10, cy + s * 0.02, s * 0.05, WHITE);
        }
    }
}
