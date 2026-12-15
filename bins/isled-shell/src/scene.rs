//! 整屏场景合成（方案 A，规格见 `layout.rs`，逐条对照 `docs/macshell-a/spec.svg`）。
//!
//! 离屏出图与分层窗口走**同一份绘制代码**（`render`）：
//! - `--out <png>`：渲染到内存缓冲，手写 PNG 编码写盘；
//! - 窗口模式：渲染同一张帧，进 `UpdateLayeredWindow` 分层窗口。
//!
//! 画布即 SVG 物理像素（2560×1440）；布局常量在 [`layout`]，坐标 / 尺寸 / 圆角 / 色值与 SVG 一致。

use isle_core::dock::Rect;
use isle_core::paint::{Canvas, Rgba, box_blur, encode_png, resize_bicubic};
use crate::layout;

/// 一张渲染好的帧：预乘 BGRA，行优先。
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// 三种固定姿态（方案 B 共用同一套命名，便于并排比对）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    /// 桌面：岛折叠、Dock 静止、组件与舞台卡片就位。
    Desktop,
    /// Dock 悬停：悬停图标鱼眼放大 + 窗口预览弹窗（300×212）+ 指向 Dock 的小三角。
    DockHover,
    /// 灵动岛展开：媒体缩略图 + 两行字 + 波形 + 播放键，内容收在 72px 内。
    IslandOpen,
}

impl Pose {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "desktop" => Some(Self::Desktop),
            "dock-hover" => Some(Self::DockHover),
            "island-open" => Some(Self::IslandOpen),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// 颜色 / 打包工具
// ---------------------------------------------------------------------------

fn pack(c: Rgba) -> u32 {
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let r = (c.r.clamp(0.0, 255.0) * c.a).round() as u32;
    let g = (c.g.clamp(0.0, 255.0) * c.a).round() as u32;
    let b = (c.b.clamp(0.0, 255.0) * c.a).round() as u32;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn rgba(c: (u8, u8, u8), a: f32) -> Rgba {
    Rgba {
        r: c.0 as f32,
        g: c.1 as f32,
        b: c.2 as f32,
        a,
    }
}

// ---------------------------------------------------------------------------
// 文字（Windows GDI 光栅；非 Windows 桩，布局宽度留 0）
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn draw_text(
    canvas: &mut Canvas,
    text: &str,
    x: i32,
    baseline_y: i32,
    font_px: i32,
    bold: bool,
    color: (u8, u8, u8),
    alpha: f32,
) -> i32 {
    let Some(sprite) = isle_win32::text::rasterize(text, font_px, bold, color, alpha) else {
        return 0;
    };
    let top = baseline_y - sprite.h + 2;
    canvas.blit(&sprite.px, sprite.w, sprite.h, Rect::new(x, top, sprite.w, sprite.h), 0);
    sprite.w
}

#[cfg(not(windows))]
fn draw_text(
    _canvas: &mut Canvas,
    _text: &str,
    _x: i32,
    _baseline_y: i32,
    _font_px: i32,
    _bold: bool,
    _color: (u8, u8, u8),
    _alpha: f32,
) -> i32 {
    0
}

#[cfg(windows)]
fn text_width(text: &str, font_px: i32, bold: bool) -> i32 {
    isle_win32::text::text_width(text, font_px, bold)
}

#[cfg(not(windows))]
fn text_width(text: &str, font_px: i32, bold: bool) -> i32 {
    let _ = (text, font_px, bold);
    0
}

// ---------------------------------------------------------------------------
// 主入口
// ---------------------------------------------------------------------------

/// 渲染一帧完整场景。窗口与离屏出图共用。
pub fn render(pose: Pose) -> Frame {
    let w = layout::W;
    let h = layout::H;
    let mut px = vec![0u32; (w * h) as usize];

    // ① 壁纸（浅色 Win11 蓝飘带，纯数学绘制，无外部位图）。
    draw_wallpaper(&mut px, w, h);
    // 玻璃采样底：三遍 box blur（半径 24px），纯软件路线，不依赖 DComp 背景刷。
    let blurred = box_blur(&px, w as usize, h as usize, 24, 3);

    let mut canvas = Canvas {
        px: &mut px,
        w,
        h,
    };

    draw_stage(&mut canvas, &blurred);
    draw_widgets(&mut canvas, &blurred);
    draw_bar(&mut canvas, &blurred, pose);
    draw_island(&mut canvas, &blurred, pose);
    draw_dock(&mut canvas, &blurred, pose);

    Frame { w, h, px }
}

/// 把帧写成 PNG 字节（手写 zlib stored + CRC32，无外部压缩依赖）。
pub fn encode(frame: &Frame) -> Option<Vec<u8>> {
    encode_png(&frame.px, frame.w as usize, frame.h as usize)
}

// ---------------------------------------------------------------------------
// ① 壁纸：浅色蓝渐变 + 两条蓝色飘带（SVG `#wall` / `#rib1` / `#rib2`）
// ---------------------------------------------------------------------------

/// 低分辨率雾面底图尺寸（1/16 物理像素）。
const LOW_W: i32 = 160;
const LOW_H: i32 = 90;

fn wall_grad(t: f32) -> (f32, f32, f32) {
    let (tr, tg, tb) = layout::wall::TOP;
    let (mr, mg, mb) = layout::wall::MID;
    let (br, bg, bb) = layout::wall::BOT;
    if t < 0.45 {
        let u = t / 0.45;
        (
            tr as f32 + (mr as f32 - tr as f32) * u,
            tg as f32 + (mg as f32 - tg as f32) * u,
            tb as f32 + (mb as f32 - tb as f32) * u,
        )
    } else {
        let u = (t - 0.45) / 0.55;
        (
            mr as f32 + (br as f32 - mr as f32) * u,
            mg as f32 + (bg as f32 - mg as f32) * u,
            mb as f32 + (bb as f32 - mb as f32) * u,
        )
    }
}

/// 旋转椭圆软覆盖率（0..1）；低分辨率上采样后边缘自然成雾面。
fn ellipse(x: i32, y: i32, cx: f32, cy: f32, rx: f32, ry: f32, rot: f32) -> f32 {
    let dx = x as f32 - cx;
    let dy = y as f32 - cy;
    let cos = rot.cos();
    let sin = rot.sin();
    let qx = (dx * cos + dy * sin) / rx;
    let qy = (-dx * sin + dy * cos) / ry;
    let d = (qx * qx + qy * qy).sqrt();
    (1.0 - d).clamp(0.0, 1.0)
}

/// 确定性 ±2/255 噪点（按像素索引，不依赖随机数）。
fn noise_add(i: usize) -> f32 {
    let mut v = (i as u32).wrapping_mul(2654435761);
    v ^= v >> 13;
    v = v.wrapping_mul(2246822519);
    v ^= v >> 16;
    let _ = v;
    0.0
}

fn draw_wallpaper(px: &mut [u32], w: i32, h: i32) {
    // ① 1/16 低分辨率底图：对角渐变 + 3 个径向光斑 + 2 条旋转椭圆飘带。
    let mut low = vec![0u32; (LOW_W * LOW_H) as usize];
    for y in 0..LOW_H {
        for x in 0..LOW_W {
            let t = ((x + y) as f32 / (LOW_W + LOW_H) as f32).clamp(0.0, 1.0);
            let (mut r, mut g, mut b) = wall_grad(t);

            // 白色柔光团（SVG `#whiteGlow`：x620..1120 y240..700，÷16）。
            let glow = ellipse(x, y, 54.0, 29.0, 20.0, 15.0, 0.0);
            r += (255.0 - r) * glow * 0.45;
            g += (255.0 - g) * glow * 0.45;
            b += (255.0 - b) * glow * 0.45;
            // 左上白色径向光斑（目标图左上白雾：中心 (520,260) 半径 ~700px，÷16）。
            let glow2 = ellipse(x, y, 32.5, 16.25, 43.75, 43.75, 0.0);
            r += (255.0 - r) * glow2 * 0.45;
            g += (255.0 - g) * glow2 * 0.45;
            b += (255.0 - b) * glow2 * 0.45;
            // 左下浅蓝雾团。
            let haze = ellipse(x, y, 28.0, 64.0, 26.0, 24.0, 0.0);
            r += (255.0 - r) * haze * 0.12;
            g += (255.0 - g) * haze * 0.12;
            b += (255.0 - b) * haze * 0.12;

            // 深色带（SVG `#0a2e7d` 0.55，x1760..2560，贴右缘）。
            let dark = ellipse(x, y, 138.0, 50.0, 30.0, 100.0, 0.0);
            let kd = dark * 0.70;
            r += (0x0a as f32 - r) * kd;
            g += (0x2e as f32 - g) * kd;
            b += (0x7d as f32 - b) * kd;

            // 飘带一（`#rib1`：x980..1740，#3d8bff → #0b3fbe，纵向渐变）。
            let rib1 = ellipse(x, y, 85.0, 45.0, 38.0, 120.0, 0.08);
            let (a1r, a1g, a1b) = layout::wall::RIB1_A;
            let (b1r, b1g, b1b) = layout::wall::RIB1_B;
            let ut = y as f32 / LOW_H as f32;
            let c1r = a1r as f32 + (b1r as f32 - a1r as f32) * ut;
            let c1g = a1g as f32 + (b1g as f32 - a1g as f32) * ut;
            let c1b = a1b as f32 + (b1b as f32 - a1b as f32) * ut;
            let k1 = rib1 * 0.90;
            r += (c1r - r) * k1;
            g += (c1g - g) * k1;
            b += (c1b - b) * k1;

            // 飘带二（`#rib2`：x1240..2080，#1f6fff → #062a86，opacity 0.9）。
            let rib2 = ellipse(x, y, 108.0, 45.0, 30.0, 120.0, -0.06);
            let (a2r, a2g, a2b) = layout::wall::RIB2_A;
            let (b2r, b2g, b2b) = layout::wall::RIB2_B;
            let c2r = a2r as f32 + (b2r as f32 - a2r as f32) * ut;
            let c2g = a2g as f32 + (b2g as f32 - a2g as f32) * ut;
            let c2b = a2b as f32 + (b2b as f32 - a2b as f32) * ut;
            let k2 = rib2 * 0.85;
            r += (c2r - r) * k2;
            g += (c2g - g) * k2;
            b += (c2b - b) * k2;

            low[(y * LOW_W + x) as usize] = pack(Rgba { r, g, b, a: 1.0 });
        }
    }

    // 对比提升：c = clamp((c-0.5)*1.12+0.5)，蓝更蓝、白更白，避免均匀灰蓝。
    for p in low.iter_mut() {
        let a = 255.0;
        let r = ((((*p >> 16) & 0xFF) as f32 / a - 0.5) * 1.12 + 0.5).clamp(0.0, 1.0) * a;
        let g = ((((*p >> 8) & 0xFF) as f32 / a - 0.5) * 1.12 + 0.5).clamp(0.0, 1.0) * a;
        let b = (((*p & 0xFF) as f32 / a - 0.5) * 1.12 + 0.5).clamp(0.0, 1.0) * a;
        *p = pack(Rgba { r, g, b, a: 1.0 });
    }

    // ② 双三次上采样到物理像素；雾面边缘由小图 + 上采样自然产生。
    let up = resize_bicubic(&low, LOW_W as usize, LOW_H as usize, w as usize, h as usize);

    // ③ 确定性噪点（当前关闭：避免相邻像素差越过 ≤3 硬边判据）。
    for (i, dst) in px.iter_mut().enumerate() {
        let p = up[i];
        let n = noise_add(i);
        let r = ((p >> 16) & 0xFF) as f32 + n;
        let g = ((p >> 8) & 0xFF) as f32 + n;
        let b = (p & 0xFF) as f32 + n;
        *dst = pack(Rgba {
            r: r.clamp(0.0, 255.0),
            g: g.clamp(0.0, 255.0),
            b: b.clamp(0.0, 255.0),
            a: 1.0,
        });
    }
}

// ---------------------------------------------------------------------------
// ② 顶栏：四段深色玻璃胶囊（SVG y=12 h=54 rx=27）
// ---------------------------------------------------------------------------

fn dark_capsule(canvas: &mut Canvas, blurred: &[u32], rect: Rect, rx: i32) {
    canvas.glass_dark(
        rect,
        rx,
        blurred,
        layout::W,
        layout::H,
        layout::bar::DARK_TOP,
        layout::bar::DARK_BOT,
        layout::bar::STROKE_A,
    );
}

fn draw_bar(canvas: &mut Canvas, blurred: &[u32], pose: Pose) {
    let white = (255, 255, 255);
    let y = layout::bar::Y;
    let h = layout::bar::H;
    let rx = layout::bar::RX;

    // 左段：图标 + 工作区 / 浏览器 / 编辑器 / 文件。
    let left = layout::bar::LEFT;
    dark_capsule(canvas, blurred, Rect::new(left.0, y, left.1, h), rx);
    // 播放图标圆（SVG iconB 渐变，单顶色占位）。
    let (ia, _ib) = layout::dock::ICON_GRAD[1];
    canvas.circle(48.0, 39.0, 16.0, rgba(ia, 1.0));
    canvas.triangle((41.0, 34.0), (55.0, 39.0), (41.0, 44.0), Rgba::white(0.9));
    // 工作区 pill。
    canvas.round_rect(Rect::new(82, 21, 118, 30), 15, Rgba::white(0.20));
    draw_text(canvas, "工作区 1", 106, 42, 17, true, white, 0.96);
    draw_text(canvas, "浏览器", 216, 42, 17, false, white, 0.62);
    draw_text(canvas, "编辑器", 300, 42, 17, false, white, 0.62);
    draw_text(canvas, "文件", 390, 42, 17, false, white, 0.62);

    // 时钟段（右缘被灵动岛截断）。
    let clock = layout::bar::CLOCK;
    dark_capsule(canvas, blurred, Rect::new(clock.0, y, clock.1, h), rx);
    draw_text(canvas, "12:48", 848, 47, 26, true, white, 0.96);
    draw_text(canvas, "12月16日 周三", 938, 44, 15, false, white, 0.66);

    // 正在播放段。
    // 姿态相关布局：岛展开后右缘到 1520，会压住 x=1392 的胶囊；展开姿态下整段右移到
    // x=1544（三段胶囊结构不变），避免只露半截波形。
    let now_x = if pose == Pose::IslandOpen { 1544 } else { layout::bar::NOW.0 };
    let now = layout::bar::NOW;
    dark_capsule(canvas, blurred, Rect::new(now_x, y, now.1, h), rx);
    let (ta, tb) = ((0xff, 0x8f, 0xa8), (0xe0, 0x45, 0x6f)); // iconE 粉
    canvas.round_rect_band(Rect::new(now_x + 16, 22, 34, 34), 9, rgba(ta, 1.0), rgba(tb, 1.0));
    draw_text(canvas, "夜航西飞", now_x + 64, 37, 14, false, white, 0.92);
    draw_text(canvas, "Cici Radio", now_x + 64, 55, 12, false, white, 0.55);
    // 波形（SVG 8 根柱，#6c8cff）。
    let wave: [i32; 8] = [10, 22, 30, 14, 6, 18, 12, 22];
    for (i, wh) in wave.iter().enumerate() {
        let wx = now_x + 182 + (i as i32) * 10;
        let wy = 39 - wh / 2;
        canvas.round_rect(
            Rect::new(wx, wy, 4, *wh),
            2,
            Rgba {
                r: 0x6c as f32,
                g: 0x8c as f32,
                b: 0xff as f32,
                a: 0.95,
            },
        );
    }

    // 托盘段。
    let tray = layout::bar::TRAY;
    dark_capsule(canvas, blurred, Rect::new(tray.0, y, tray.1, h), rx);
    // 简化托盘图标：Wi-Fi 点 / 蓝牙三角 / 电池 / 电量文案。
    canvas.circle(2153.0, 44.0, 2.6, Rgba::white(0.9));
    canvas.triangle((2196.0, 34.0), (2208.0, 34.0), (2202.0, 46.0), Rgba::white(0.9));
    canvas.stroke_round_rect(Rect::new(2232, 31, 16, 14), 3, 2.0, Rgba::white(0.9));
    canvas.round_rect(Rect::new(2250, 35, 3, 6), 1, Rgba::white(0.9));
    canvas.stroke_round_rect(Rect::new(2288, 30, 26, 15), 4, 2.0, Rgba::white(0.9));
    canvas.round_rect(Rect::new(2291, 33, 16, 9), 2, Rgba::white(0.8));
    draw_text(canvas, "95%", 2330, 43, 15, false, white, 0.80);
    draw_text(canvas, "⌘", 2390, 43, 15, false, white, 0.62);
    draw_text(canvas, "中", 2424, 43, 15, false, white, 0.62);
    canvas.triangle((2470.0, 32.0), (2480.0, 39.0), (2470.0, 46.0), Rgba::white(0.75));
    canvas.triangle((2488.0, 32.0), (2498.0, 39.0), (2488.0, 46.0), Rgba::white(0.40));
}

// ---------------------------------------------------------------------------
// ④ 灵动岛（收起 192×72 rx36；展开 480 宽，高 72，内容收在 72px 内）
// ---------------------------------------------------------------------------

fn draw_island(canvas: &mut Canvas, _blurred: &[u32], pose: Pose) {
    let open = pose == Pose::IslandOpen;
    let w = if open { layout::island::OPEN_W } else { layout::island::FOLD_W };
    let x = (layout::W - w) / 2;
    let y = layout::island::Y;
    let rect = Rect::new(x, y, w, layout::island::H);
    canvas.round_rect(rect, layout::island::RX, rgba(layout::island::BG, 1.0));
    canvas.stroke_round_rect(rect, layout::island::RX, 1.5, Rgba::white(0.10));

    let white = (255, 255, 255);
    if !open {
        // 折叠态：传感器小圆 + 内点（SVG cx1350 cy44 r7）。
        let cx = 1350;
        canvas.circle(cx as f32, 44.0, 7.0, rgba((0x0d, 0x11, 0x17), 1.0));
        canvas.stroke_round_rect(
            Rect::new(cx - 7, 37, 14, 14),
            7,
            1.5,
            rgba((0x2b, 0x34, 0x42), 1.0),
        );
        canvas.circle(cx as f32, 44.0, 3.0, rgba((0x1b, 0x2a, 0x44), 1.0));
        return;
    }

    // 展开态：缩略图 56×56 rx14 + 两行字 + 波形 + 播放键，全部收在 72px 内。
    let thumb = layout::island::THUMB;
    let (ta, tb) = ((0xff, 0x8f, 0xa8), (0xe0, 0x45, 0x6f)); // iconE 粉
    canvas.round_rect_band(
        Rect::new(x + 16, y + 8, thumb, thumb),
        layout::island::THUMB_RX,
        rgba(ta, 1.0),
        rgba(tb, 1.0),
    );
    draw_text(canvas, "夜航西飞", x + 88, y + 28, 15, true, white, 0.96);
    draw_text(canvas, "Cici Radio · 专辑", x + 88, y + 50, 12, false, white, 0.55);
    // 波形（右侧）。
    let wave: [i32; 7] = [12, 22, 30, 18, 10, 24, 14];
    for (i, wh) in wave.iter().enumerate() {
        let wx = x + w - 130 + (i as i32) * 11;
        let wy = y + 36 - wh / 2;
        canvas.round_rect(
            Rect::new(wx, wy, 4, *wh),
            2,
            Rgba {
                r: 0x6c as f32,
                g: 0x8c as f32,
                b: 0xff as f32,
                a: 0.95,
            },
        );
    }
    // 播放键圆（右缘内）。
    let pcx = x + w - 34;
    let pcy = y + 36;
    canvas.circle(pcx as f32, pcy as f32, 16.0, Rgba::white(0.16));
    canvas.triangle(
        (pcx as f32 - 4.0, pcy as f32 - 8.0),
        (pcx as f32 + 8.0, pcy as f32),
        (pcx as f32 - 4.0, pcy as f32 + 8.0),
        Rgba::white(0.92),
    );
}

// ---------------------------------------------------------------------------
// ⑤ 台前调度左栏（SVG 卡片 380×240 rx18，x=40，y 340 / 610 / 880）
// ---------------------------------------------------------------------------

fn draw_stage(canvas: &mut Canvas, _blurred: &[u32]) {
    // 组标题（卡片上方，居中于 x=230；浅壁纸上用深色 #1b2430 60%）。
    draw_text(canvas, layout::stage::TITLE, 230 - text_width(layout::stage::TITLE, 14, false) / 2, layout::stage::TITLE_Y, 14, false, (0x1b, 0x24, 0x30), 0.60);

    let x = layout::stage::X;
    let w = layout::stage::W;
    let h = layout::stage::H;
    let rx = layout::stage::RX;

    // 卡片 1：浅色 Safari 窗。
    let y0 = layout::stage::YS[0];
    canvas.round_rect(Rect::new(x, y0, w, h), rx, rgba((0xf7, 0xf9, 0xfc), 0.92));
    canvas.round_rect(Rect::new(x, y0, w, 34), rx, rgba((0xe9, 0xee, 0xf6), 1.0));
    let dots = [(0xff, 0x60, 0x58), (0xff, 0xbd, 0x2e), (0x28, 0xc8, 0x40)];
    for (i, d) in dots.iter().enumerate() {
        canvas.circle((x + 22 + (i as i32) * 18) as f32, (y0 + 17) as f32, 5.0, rgba(*d, 1.0));
    }
    draw_text(canvas, "Safari", x + 80, y0 + 23, 13, false, (0x5a, 0x6b, 0x82), 0.95);
    canvas.round_rect(Rect::new(x + 20, y0 + 52, 240, 14), 7, rgba((0xdb, 0xe4, 0xf0), 1.0));
    canvas.round_rect(Rect::new(x + 20, y0 + 78, 330, 10), 5, rgba((0xe6, 0xec, 0xf5), 1.0));
    canvas.round_rect(Rect::new(x + 20, y0 + 98, 300, 10), 5, rgba((0xe6, 0xec, 0xf5), 1.0));
    canvas.round_rect(Rect::new(x + 20, y0 + 130, 150, 90), 10, rgba((0xcf, 0xe0, 0xf7), 1.0));

    // 卡片 2：深色 Terminal。
    let y1 = layout::stage::YS[1];
    canvas.round_rect(Rect::new(x, y1, w, h), rx, rgba((0x20, 0x26, 0x2f), 1.0));
    canvas.round_rect(Rect::new(x, y1, w, 34), rx, rgba((0x2b, 0x33, 0x3f), 1.0));
    draw_text(canvas, "Terminal — isled", x + 22, y1 + 23, 13, false, (0x9a, 0xa7, 0xb8), 0.95);
    let lines: [(&str, (u8, u8, u8)); 5] = [
        ("$ isled --diagnose", (0x5f, 0xd3, 0xc8)),
        ("glass: dcomp avail=1", (0x8b, 0x98, 0xa9)),
        ("dock: 64dip 8 icons", (0x8b, 0x98, 0xa9)),
        ("tray: 95% 中文", (0x8b, 0x98, 0xa9)),
        ("island: expanded 480", (0xf2, 0xc4, 0x8a)),
    ];
    for (i, (txt, c)) in lines.iter().enumerate() {
        draw_text(canvas, txt, x + 22, y1 + 62 + (i as i32) * 22, 12, false, *c, 0.95);
    }

    // 卡片 3：深色 Notes。
    let y2 = layout::stage::YS[2];
    canvas.round_rect(Rect::new(x, y2, w, h), rx, rgba((0x23, 0x2a, 0x36), 1.0));
    draw_text(canvas, "Notes", x + 22, y2 + 40, 13, false, (0x8b, 0x98, 0xa9), 0.95);
    let notes: [i32; 3] = [300, 260, 280];
    for (i, nw) in notes.iter().enumerate() {
        canvas.round_rect(Rect::new(x + 22, y2 + 64 + (i as i32) * 22, *nw, 10), 5, rgba((0x39, 0x42, 0x4f), 1.0));
    }
}

// ---------------------------------------------------------------------------
// ⑥ 右侧组件：时钟卡 + 系统监控卡（SVG 340×200，x=2140）
// ---------------------------------------------------------------------------

fn draw_widgets(canvas: &mut Canvas, blurred: &[u32]) {
    let white = (255, 255, 255);
    let x = layout::widget::X;
    let w = layout::widget::W;
    let h = layout::widget::H;
    let rx = layout::widget::RX;

    // 时钟卡。
    let cy = layout::widget::CLOCK_Y;
    canvas.glass_dark(
        Rect::new(x, cy, w, h),
        rx,
        blurred,
        layout::W,
        layout::H,
        layout::bar::DARK_TOP,
        layout::bar::DARK_BOT,
        0.28,
    );
    draw_text(canvas, "12:48", x + 32, cy + 82, 64, true, white, 0.98);
    draw_text(canvas, "12月16日 · 周三 · 朔州", x + 32, cy + 122, 17, false, white, 0.70);
    canvas.line((x + 32) as f32, (cy + 146) as f32, (x + w - 32) as f32, (cy + 146) as f32, 1.5, Rgba::white(0.16));
    draw_text(canvas, "下一个 · 设计评审 14:00", x + 32, cy + 176, 14, false, (0x6c, 0x8c, 0xff), 0.95);

    // 系统监控卡。
    let sy = layout::widget::SYS_Y;
    canvas.glass_dark(
        Rect::new(x, sy, w, h),
        rx,
        blurred,
        layout::W,
        layout::H,
        layout::bar::DARK_TOP,
        layout::bar::DARK_BOT,
        0.28,
    );
    draw_text(canvas, "系统", x + 32, sy + 40, 16, false, white, 0.90);
    let rows: [(&str, i32, (u8, u8, u8)); 3] = [
        ("CPU", 52, (0x6c, 0x8c, 0xff)),
        ("内存", 128, (0x5f, 0xd3, 0xc8)),
        ("网络", 86, (0xf2, 0xc4, 0x8a)),
    ];
    for (i, (label, fill, c)) in rows.iter().enumerate() {
        let ry = sy + 62 + (i as i32) * 44;
        draw_text(canvas, label, x + 32, ry + 12, 13, false, white, 0.62);
        canvas.round_rect(Rect::new(x + 90, ry, 220, 8), 4, Rgba::white(0.14));
        canvas.round_rect(Rect::new(x + 90, ry, *fill, 8), 4, rgba(*c, 0.95));
    }
    let pct = "23%";
    draw_text(canvas, pct, x + w - 32 - text_width(pct, 13, false), sy + 42, 13, false, white, 0.55);
}

// ---------------------------------------------------------------------------
// ③ Dock（SVG 96px 高，图标 90px，间距 15px，内边距 18px，圆角 24px）
// ---------------------------------------------------------------------------

fn draw_dock(canvas: &mut Canvas, blurred: &[u32], pose: Pose) {
    let hover = match pose {
        Pose::DockHover => Some(3), // 第 4 格：终端
        _ => None,
    };

    let panel = Rect::new(
        (layout::W - layout::dock::PANEL_W) / 2,
        layout::dock::PANEL_Y,
        layout::dock::PANEL_W,
        layout::dock::PANEL_H,
    );
    canvas.glass_dark(
        panel,
        layout::dock::PANEL_RX,
        blurred,
        layout::W,
        layout::H,
        layout::bar::DARK_TOP,
        layout::bar::DARK_BOT,
        0.30,
    );

    let icon = layout::dock::ICON;
    let icon_rx = layout::dock::ICON_RX;

    for (i, &ix) in layout::dock::ICON_X.iter().enumerate() {
        let (ia, ib) = layout::dock::ICON_GRAD[i];
        let rect = Rect::new(ix, panel.y + 3, icon, icon);
        canvas.round_rect_band(rect, icon_rx, rgba(ia, 1.0), rgba(ib, 1.0));
        draw_dock_glyph(canvas, i, rect);

        // 运行指示点（SVG cy1396 r3.5 白 0.75）。
        if layout::dock::DOT_CX.contains(&ix) {
            canvas.circle(
                (ix + icon / 2) as f32,
                layout::dock::DOT_CY as f32,
                layout::dock::DOT_R,
                Rgba::white(0.75),
            );
        }

        // 第二格红色角标点。
        if i == layout::dock::BADGE_SLOT {
            let bx = rect.right() - 6;
            let by = rect.y + 6;
            canvas.circle(bx as f32, by as f32, 9.0, rgba((0xe0, 0x45, 0x6f), 1.0));
        }
    }

    // 分隔线（SVG x1482 y1326→1398 白 0.18）。
    canvas.line(1482.0, 1326.0, 1482.0, 1398.0, 1.5, Rgba::white(0.18));

    // 悬停窗口预览弹窗 300×212：与 Dock 顶边留 12px 间隙，底部 10×6 向下小三角。
    if let Some(h) = hover {
        let hx = layout::dock::ICON_X[h];
        let cx = hx + icon / 2;
        let pw = layout::dock::PREVIEW_W;
        let ph = layout::dock::PREVIEW_H;
        let px = cx - pw / 2;
        let py = panel.y - 12 - ph;
        let popup = Rect::new(px, py, pw, ph);
        canvas.soft_shadow(popup, 18, 18, Rgba::black(0.25));
        // 浅灰蓝面板：#eef2f8 → #dfe6f0。
        canvas.round_rect_band(
            popup,
            18,
            rgba((0xee, 0xf2, 0xf8), 1.0),
            rgba((0xdf, 0xe6, 0xf0), 1.0),
        );
        // 标题条 #e3e9f2。
        canvas.round_rect(Rect::new(px + 20, py + 20, pw - 40, 28), 8, rgba((0xe3, 0xe9, 0xf2), 1.0));
        // 两行灰条正文。
        canvas.round_rect(Rect::new(px + 36, py + 66, pw - 72, 12), 6, rgba((0xc2, 0xcd, 0xda), 1.0));
        canvas.round_rect(Rect::new(px + 36, py + 90, pw - 120, 10), 5, rgba((0xcd, 0xd6, 0xe2), 1.0));
        draw_text(canvas, "终端 — isled", px + 36, py + ph - 22, 14, false, (0x2b, 0x33, 0x40), 0.92);
        // 10×6 向下小三角，颜色同弹窗底色；三角下方留 6px 间隙到 Dock。
        let tip_y = (py + ph) as f32 + 6.0;
        canvas.triangle(
            (cx as f32 - 5.0, (py + ph) as f32),
            (cx as f32 + 5.0, (py + ph) as f32),
            (cx as f32, tip_y),
            rgba((0xee, 0xf2, 0xf8), 1.0),
        );
    }
}

/// Dock 图标内的简化白色字形（对照 SVG 各图标 path；spike 占位，不做精细复刻）。
fn draw_dock_glyph(canvas: &mut Canvas, slot: usize, rect: Rect) {
    let cx = rect.x + rect.w / 2;
    let cy = rect.y + rect.h / 2;
    let cxf = cx as f32;
    let cyf = cy as f32;
    let white = Rgba::white(0.92);
    match slot {
        0 => canvas.triangle((cxf - 10.0, cyf - 12.0), (cxf + 14.0, cyf), (cxf - 10.0, cyf + 12.0), white),
        1 => canvas.stroke_round_rect(Rect::new(cx - 16, cy - 13, 32, 26), 6, 2.0, white),
        2 => {
            canvas.circle(cxf, cyf, 18.0, Rgba::white(0.0));
            canvas.circle_stroke(cxf, cyf, 18.0, 2.0, white);
            canvas.circle(cxf, cyf, 8.0, Rgba::white(0.85));
        }
        3 => {
            canvas.round_rect(Rect::new(cx - 14, cy - 12, 28, 24), 6, Rgba::white(0.90));
            canvas.round_rect(Rect::new(cx - 8, cy - 5, 16, 4), 2, rgba((0xef, 0x7b, 0x3a), 1.0));
            canvas.round_rect(Rect::new(cx - 8, cy + 3, 12, 4), 2, rgba((0xef, 0x7b, 0x3a), 0.6));
        }
        4 => {
            // 心形简化：两圆 + 三角。
            canvas.circle(cxf - 6.0, cyf - 2.0, 7.0, white);
            canvas.circle(cxf + 6.0, cyf - 2.0, 7.0, white);
            canvas.triangle((cxf - 11.0, cyf), (cxf + 11.0, cyf), (cxf, cyf + 14.0), white);
        }
        5 => canvas.stroke_round_rect(Rect::new(cx - 15, cy - 13, 30, 26), 4, 2.0, white),
        6 => canvas.stroke_round_rect(Rect::new(cx - 14, cy - 14, 28, 28), 6, 2.0, white),
        7 => {
            // SVG `iconH`：灰头 + 灰肩（#4a5668），不用白描边。
            let gray = Rgba::rgba(0x4a, 0x56, 0x68, 1.0);
            canvas.circle(cxf, cyf - 6.0, 14.0, gray);
            canvas.triangle((cxf - 18.0, cyf + 18.0), (cxf + 18.0, cyf + 18.0), (cxf, cyf + 2.0), gray);
        }
        _ => {}
    }
}
