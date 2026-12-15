//! 整屏场景合成：壁纸 → 台前调度侧栏 → 桌面组件 → 访达窗口 → 顶栏 → 灵动岛 → Dock。
//!
//! 离屏出图与分层窗口走**同一份绘制代码**（`render`），两条路径只是提交方式不同：
//! - `--out <png>`：渲染到内存缓冲，手写 PNG 编码写盘；
//! - 窗口模式：渲染同一张帧，进 `UpdateLayeredWindow` 分层窗口。
//!
//! 尺寸基准：真机 2560×1440 物理像素，Windows 缩放 150%（DPI 144），DIP 视口 1707×960。
//! 所有布局先按 DIP 算，绘制时乘 [`SCALE`]。

use isle_core::dock::Rect;
use isle_core::dock::elastic::Band;
use isle_core::paint::{Canvas, Rgba, box_blur, encode_png};
use isle_core::stage;
use isle_core::tokens;

/// 物理像素宽（150% 缩放下的真机分辨率）。
pub const PHYS_W: i32 = 2560;
/// 物理像素高。
pub const PHYS_H: i32 = 1440;
/// DIP → 物理像素缩放（150%）。
pub const SCALE: f32 = 1.5;
/// DIP 视口宽。
pub const DIP_W: i32 = 1707;
/// DIP 视口高。
pub const DIP_H: i32 = 960;

/// 三种固定姿态（方案 B 共用同一套命名，便于并排比对）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    /// 桌面：岛折叠、Dock 静止、访达窗口打开。
    Desktop,
    /// Dock 悬停：第 4 个图标鱼眼放大 + 上方 tooltip。
    DockHover,
    /// 灵动岛展开：媒体卡 + 两条通知。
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

/// 一张渲染好的帧：预乘 BGRA，行优先。
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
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

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// DIP 矩形 → 物理像素矩形（画布 API 一律收物理像素）。
fn pr(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(
        (x as f32 * SCALE).round() as i32,
        (y as f32 * SCALE).round() as i32,
        (w as f32 * SCALE).round() as i32,
        (h as f32 * SCALE).round() as i32,
    )
}

/// 确定性像素噪点哈希（0..255）。
fn hash2(x: i32, y: i32) -> u32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263));
    h ^= h >> 13;
    h = h.wrapping_mul(1274126177);
    h ^= h >> 16;
    h
}

// ---------------------------------------------------------------------------
// 壁纸：纯数学 Sonoma 深色渐变 + 极轻噪点（不用外部位图）
// ---------------------------------------------------------------------------

fn wallpaper_color(x: f32, y: f32) -> Rgba {
    let t = (y / DIP_H as f32).clamp(0.0, 1.0);
    // 深蓝 -> 紫 -> 暖橙地平线（三段线性）。
    let top = (20.0, 27.0, 51.0);
    let mid = (51.0, 38.0, 77.0);
    let bot = (138.0, 69.0, 48.0);
    let (r, g, b) = if t < 0.55 {
        let u = t / 0.55;
        (
            lerp(top.0, mid.0, u),
            lerp(top.1, mid.1, u),
            lerp(top.2, mid.2, u),
        )
    } else {
        let u = (t - 0.55) / 0.45;
        (
            lerp(mid.0, bot.0, u),
            lerp(mid.1, bot.1, u),
            lerp(mid.2, bot.2, u),
        )
    };
    // 地平线暖光：中心在画面下沿，半径 620 DIP 的软辉光。
    let gx = DIP_W as f32 * 0.5;
    let gy = DIP_H as f32 * 0.96;
    let d = ((x - gx).powi(2) + (y - gy).powi(2)).sqrt();
    let glow = (1.0 - d / 620.0).max(0.0) * 0.22;
    let r = r + (255.0 - r) * glow;
    let g = g + (170.0 - g) * glow;
    let b = b + (110.0 - b) * glow;
    // 极轻噪点：±5/255，alpha 1.0，避免纯色塑料感。
    let n = (hash2(x as i32, y as i32) % 256) as f32 / 255.0;
    let j = (n - 0.5) * 10.0;
    Rgba {
        r: r + j,
        g: g + j,
        b: b + j,
        a: 1.0,
    }
}

// ---------------------------------------------------------------------------
// 文字（Windows GDI 光栅；非 Windows 桩，布局宽度留 0）
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn text_px(dip: i32) -> i32 {
    (dip as f32 * SCALE).round() as i32
}

/// 在画布上写一段文字，返回精灵物理宽。
#[cfg(windows)]
fn draw_text(
    canvas: &mut Canvas,
    text: &str,
    x_dip: f32,
    y_dip: f32,
    font_dip: i32,
    bold: bool,
    color: (u8, u8, u8),
    alpha: f32,
) -> i32 {
    let Some(sprite) = isle_win32::text::rasterize(text, text_px(font_dip), bold, color, alpha)
    else {
        return 0;
    };
    let x = (x_dip * SCALE).round() as i32;
    let y = (y_dip * SCALE).round() as i32;
    canvas.blit(
        &sprite.px,
        sprite.w,
        sprite.h,
        Rect::new(x, y, sprite.w, sprite.h),
        0,
    );
    sprite.w
}

#[cfg(not(windows))]
fn draw_text(
    _canvas: &mut Canvas,
    _text: &str,
    _x_dip: f32,
    _y_dip: f32,
    _font_dip: i32,
    _bold: bool,
    _color: (u8, u8, u8),
    _alpha: f32,
) -> i32 {
    0
}

#[cfg(not(windows))]
fn text_width(text: &str, font_dip: i32, bold: bool) -> i32 {
    let _ = (text, font_dip, bold);
    0
}

#[cfg(windows)]
fn text_width(text: &str, font_dip: i32, bold: bool) -> i32 {
    isle_win32::text::text_width(text, text_px(font_dip), bold)
}

// ---------------------------------------------------------------------------
// 主入口
// ---------------------------------------------------------------------------

/// 渲染一帧完整场景。窗口与离屏出图共用。
pub fn render(pose: Pose) -> Frame {
    let w = PHYS_W;
    let h = PHYS_H;
    let mut px = vec![0u32; (w * h) as usize];

    // ① 壁纸（不透明底）。
    for y in 0..h {
        for x in 0..w {
            let c = wallpaper_color(x as f32 / SCALE, y as f32 / SCALE);
            px[(y * w + x) as usize] = pack(c);
        }
    }
    // 玻璃采样底：三遍 box blur（半径 24px），纯软件路线，不依赖 DComp 背景刷。
    let blurred = box_blur(&px, w as usize, h as usize, 24, 3);

    let mut canvas = Canvas {
        px: &mut px,
        w,
        h,
    };

    draw_stage(&mut canvas, &blurred);
    draw_widgets(&mut canvas, &blurred);
    draw_finder(&mut canvas, &blurred);
    draw_bar(&mut canvas, &blurred);
    draw_island(&mut canvas, &blurred, pose);
    draw_dock(&mut canvas, &blurred, pose);

    Frame { w, h, px }
}

/// 把帧写成 PNG 字节（手写 zlib stored + CRC32，无外部压缩依赖）。
pub fn encode(frame: &Frame) -> Option<Vec<u8>> {
    encode_png(&frame.px, frame.w as usize, frame.h as usize)
}

// ---------------------------------------------------------------------------
// ② 顶栏（高 26 DIP，全宽玻璃）
// ---------------------------------------------------------------------------

fn draw_bar(canvas: &mut Canvas, blurred: &[u32]) {
    let bar_h = 26; // 任务规格 26 DIP（生产 token BAR_HEIGHT=36，spike 取 26）
    let rect = pr(0, 0, DIP_W, bar_h);
    canvas.glass(rect, 0, blurred, PHYS_W, PHYS_H, 0.15);

    let text1 = (tokens::color::TEXT_1.r, tokens::color::TEXT_1.g, tokens::color::TEXT_1.b);
    let text2 = (tokens::color::TEXT_2.r, tokens::color::TEXT_2.g, tokens::color::TEXT_2.b);

    // 左：苹果 logo + 菜单。
    let mut x = 14.0;
    draw_apple_logo(canvas, x, (bar_h as f32 - 18.0) / 2.0, 18.0);
    x += 26.0;
    let menus = ["访达", "文件", "编辑", "显示", "前往", "窗口", "帮助"];
    for (i, m) in menus.iter().enumerate() {
        let w = text_width(m, 13, i == 0);
        draw_text(canvas, m, x, 6.0, 13, i == 0, text1, 0.96);
        x += w as f32 / SCALE + 14.0;
    }

    // 右：拼音 / 蓝牙 / Wi-Fi / 电池 / 控制中心 / 时间日期。
    let right = ["拼音", "蓝牙", "Wi-Fi", "电池 82%", "控制中心", "12月15日 周二 22:31"];
    let mut rx = DIP_W as f32 - 14.0;
    for (i, r) in right.iter().enumerate().rev() {
        let w = text_width(r, 13, false);
        rx -= w as f32 / SCALE;
        let color = if i == right.len() - 1 { text1 } else { text2 };
        draw_text(canvas, r, rx, 6.0, 13, false, color, 0.95);
        rx -= 16.0;
    }
}

/// 极简苹果标识：主体圆 + 叶芽（非 emoji，纯几何）。
fn draw_apple_logo(canvas: &mut Canvas, x: f32, y: f32, size: f32) {
    let cx = x + size / 2.0;
    let body = Rgba::white(0.95);
    canvas.circle(cx, y + size * 0.56, size * 0.36, body);
    canvas.circle(cx - size * 0.18, y + size * 0.5, size * 0.26, body);
    canvas.circle(cx + size * 0.18, y + size * 0.5, size * 0.26, body);
    // 叶芽
    canvas.circle(cx + size * 0.16, y + size * 0.16, size * 0.13, body);
}

// ---------------------------------------------------------------------------
// ③ Dock（底部居中悬浮圆角条，鱼眼放大 + 运行指示点）
// ---------------------------------------------------------------------------

struct DockApp {
    label: &'static str,
    path: Option<&'static str>,
    hue: (u8, u8, u8),
    running: bool,
}

/// Dock 图标清单。真实图标走 `apps::icon_frame_from_path`，取不到就用色块占位。
const DOCK_APPS: &[DockApp] = &[
    DockApp {
        label: "访达",
        path: Some(r"C:\Windows\explorer.exe"),
        hue: (91, 141, 239),
        running: true,
    },
    DockApp {
        label: "浏览器",
        path: Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        hue: (55, 184, 200),
        running: true,
    },
    DockApp {
        label: "邮件",
        path: None,
        hue: (154, 165, 177),
        running: false,
    },
    DockApp {
        label: "终端",
        path: Some(r"C:\Windows\System32\cmd.exe"),
        hue: (76, 175, 130),
        running: true,
    },
    DockApp {
        label: "音乐",
        path: None,
        hue: (139, 123, 216),
        running: false,
    },
    DockApp {
        label: "照片",
        path: None,
        hue: (217, 138, 75),
        running: false,
    },
    DockApp {
        label: "日历",
        path: None,
        hue: (216, 122, 154),
        running: false,
    },
    DockApp {
        label: "设置",
        path: Some(r"C:\Windows\System32\Settings.exe"),
        hue: (110, 130, 153),
        running: true,
    },
];

fn draw_dock(canvas: &mut Canvas, blurred: &[u32], pose: Pose) {
    let icon = tokens::size::DOCK_ICON; // 40 DIP
    let pad = tokens::size::DOCK_PAD; // 8
    let gap = tokens::size::DOCK_GAP; // 10
    let radius = tokens::size::DOCK_RADIUS; // 16：源自 Seelen --radius-l（apps-menu.scss）— 见 vendor/seelen/LICENSE
    let n = DOCK_APPS.len();
    let slot = icon + gap;
    let row_w = n as i32 * icon + (n - 1) as i32 * gap;

    let hover = match pose {
        Pose::DockHover => Some(3), // 第 4 个：终端
        _ => None,
    };

    let band = match hover {
        Some(i) => {
            let l = i as f64 * slot as f64;
            let r = l + icon as f64;
            Band::with_focus(
                row_w as f64,
                l + icon as f64 / 2.0,
                tokens::size::DOCK_MAGNIFY_MAX_SCALE,
                tokens::size::DOCK_MAGNIFY_RANGE as f64,
                Some((l, r)),
            )
        }
        None => Band::new(
            row_w as f64,
            row_w as f64 / 2.0,
            1.0,
            tokens::size::DOCK_MAGNIFY_RANGE as f64,
        ),
    };

    let panel_w = {
        let bl = band.map(0.0);
        let br = band.map(row_w as f64);
        ((br - bl).max(row_w as f64)).round() as i32
    };
    let panel_h = icon + 2 * pad;
    let panel_x = (DIP_W - panel_w) / 2;
    let panel_y = DIP_H - 12 - panel_h;
    let panel = pr(panel_x, panel_y, panel_w, panel_h);
    let band_left = band.map(0.0);
    canvas.glass(panel, (radius as f32 * SCALE).round() as i32, blurred, PHYS_W, PHYS_H, 0.15);

    let mut tooltip: Option<(f32, &str)> = None;

    for (i, app) in DOCK_APPS.iter().enumerate() {
        let l = i as f64 * slot as f64;
        let r = l + icon as f64;
        let l2 = band.map(l);
        let r2 = band.map(r);
        let center = (l2 + r2) / 2.0;
        let scale = band.local_scale((l + r) / 2.0);
        let size = (icon as f64 * scale).round() as i32;
        let size_phys = (size as f32 * SCALE).round() as i32;

        let cx = panel.x + ((center - band_left) * SCALE as f64).round() as i32;
        let cy = panel.y + (panel.h - size_phys) / 2;
        let dst = Rect::new(cx - size_phys / 2, cy, size_phys, size_phys);

        // 真实图标优先；取不到画圆角色块占位。
        let mut drawn = false;
        #[cfg(windows)]
        if let Some(path) = app.path {
            if let Some(frame) = isle_win32::apps::icon_frame_from_path(path, size_phys) {
                canvas.blit(&frame.px, frame.w, frame.h, dst, (size_phys as f32 * 0.25) as i32);
                drawn = true;
            }
        }
        if !drawn {
            let (r, g, b) = app.hue;
            let block = Rgba {
                r: r as f32,
                g: g as f32,
                b: b as f32,
                a: 1.0,
            };
            let block_radius = (size_phys as f32 * 0.25).round() as i32;
            canvas.round_rect(dst, block_radius, block);
            // 占位内芯：半透明白色圆角小方块，避免纯色块发闷。
            let inner = Rect::new(
                dst.x + size_phys / 4,
                dst.y + size_phys / 4,
                size_phys / 2,
                size_phys / 2,
            );
            canvas.round_rect(inner, block_radius / 2, Rgba::white(0.22));
        }

        // 运行指示点（tokens DOCK_INDICATOR 直径）。
        if app.running {
            let dot_r = (tokens::size::DOCK_INDICATOR as f32 * SCALE / 2.0).round();
            let dot_cy = (panel.y + panel.h) as f32 - dot_r - 3.0 * SCALE;
            canvas.circle(
                cx as f32,
                dot_cy,
                dot_r,
                Rgba {
                    r: tokens::color::TEXT_1.r as f32,
                    g: tokens::color::TEXT_1.g as f32,
                    b: tokens::color::TEXT_1.b as f32,
                    a: tokens::opacity::INDICATOR_IDLE,
                },
            );
        }

        if Some(i) == hover {
            tooltip = Some((panel_x as f32 + (center - band_left) as f32 / SCALE, app.label));
        }
    }

    // 悬停 tooltip：图标上方玻璃胶囊 + 标签。
    if let Some((cx, label)) = tooltip {
        let label_w_dip = text_width(label, 13, false) as f32 / SCALE;
        let pill_w = label_w_dip + 16.0;
        let pill_h = 24.0;
        let pill_x = cx - pill_w / 2.0;
        let pill_y = panel_y as f32 - pill_h - 6.0;
        let pill = Rect::new(
            (pill_x * SCALE).round() as i32,
            (pill_y * SCALE).round() as i32,
            (pill_w * SCALE).round() as i32,
            (pill_h * SCALE).round() as i32,
        );
        canvas.glass(pill, (10.0 * SCALE) as i32, blurred, PHYS_W, PHYS_H, 0.15);
        draw_text(
            canvas,
            label,
            pill_x + 8.0,
            pill_y + 5.0,
            13,
            false,
            (
                tokens::color::TEXT_1.r,
                tokens::color::TEXT_1.g,
                tokens::color::TEXT_1.b,
            ),
            0.96,
        );
    }
}

// ---------------------------------------------------------------------------
// ④ 灵动岛（折叠 128×48 / 展开 320 宽，tokens 尺寸）
// ---------------------------------------------------------------------------

fn draw_island(canvas: &mut Canvas, blurred: &[u32], pose: Pose) {
    let expanded = pose == Pose::IslandOpen;
    let w = if expanded {
        tokens::size::ISLAND_W_EXPANDED
    } else {
        tokens::size::ISLAND_W
    };
    let h = if expanded { 124 } else { tokens::size::ISLAND_H };
    let radius = tokens::size::ISLAND_RADIUS;
    let x = (DIP_W - w) / 2;
    let y = tokens::size::BAR_HEIGHT + 6; // 顶栏下方 6 DIP
    let rect = Rect::new(
        (x as f32 * SCALE).round() as i32,
        (y as f32 * SCALE).round() as i32,
        (w as f32 * SCALE).round() as i32,
        (h as f32 * SCALE).round() as i32,
    );
    canvas.glass(rect, (radius as f32 * SCALE).round() as i32, blurred, PHYS_W, PHYS_H, 0.15);

    let text1 = (tokens::color::TEXT_1.r, tokens::color::TEXT_1.g, tokens::color::TEXT_1.b);
    let text2 = (tokens::color::TEXT_2.r, tokens::color::TEXT_2.g, tokens::color::TEXT_2.b);

    if !expanded {
        // 折叠态：小图标 + 时间 + 电量点。
        let icon_block = pr(x + 11, y + (h - 26) / 2, 26, 26);
        canvas.round_rect(icon_block, (10.0 * SCALE) as i32, Rgba {
            r: tokens::color::ACCENT_2.r as f32,
            g: tokens::color::ACCENT_2.g as f32,
            b: tokens::color::ACCENT_2.b as f32,
            a: 1.0,
        });
        draw_text(canvas, "22:31", x as f32 + 44.0, y as f32 + 15.0, 15, true, text1, 0.96);
        // 电量点：右侧绿色小圆 + 电池外框。
        let dot_x = (x + w - 20) as f32 * SCALE;
        let dot_y = (y + h / 2) as f32 * SCALE;
        canvas.circle(dot_x, dot_y, 4.0 * SCALE / 2.0, Rgba {
            r: tokens::color::OK.r as f32,
            g: tokens::color::OK.g as f32,
            b: tokens::color::OK.b as f32,
            a: 0.95,
        });
        return;
    }

    // 展开态：媒体卡 + 两条通知。
    // 专辑色块 44×44。
    let album = pr(x + 16, y + 14, 44, 44);
    let album_grad = Rgba {
        r: tokens::color::ACCENT_2.r as f32,
        g: tokens::color::ACCENT_2.g as f32,
        b: tokens::color::ACCENT_3.r as f32,
        a: 1.0,
    };
    canvas.round_rect_band(album, 10, album_grad, Rgba {
        r: tokens::color::ACCENT_3.r as f32,
        g: tokens::color::ACCENT_3.g as f32,
        b: tokens::color::DANGER.r as f32,
        a: 1.0,
    });
    draw_text(canvas, "夜曲", x as f32 + 72.0, y as f32 + 16.0, 14, true, text1, 0.97);
    draw_text(canvas, "周杰伦 — 床边故事", x as f32 + 72.0, y as f32 + 36.0, 12, false, text2, 0.92);
    // 进度条。
    let bar = pr(x + 72, y + 60, w - 88, 4);
    canvas.progress_bar(
        bar,
        0.42,
        Rgba::white(0.18),
        Rgba {
            r: tokens::color::ACCENT_1.r as f32,
            g: tokens::color::ACCENT_1.g as f32,
            b: tokens::color::ACCENT_1.b as f32,
            a: 1.0,
        },
    );

    // 通知行 1 / 2。
    let notices = [
        ("信息", "对方已收到你的消息", tokens::color::ACCENT_1),
        ("日历", "22:30 产品评审会", tokens::color::ACCENT_3),
    ];
    for (i, (app, body, c)) in notices.iter().enumerate() {
        let ny = y + 78 + i as i32 * 22;
        canvas.circle(
            (x + 26) as f32 * SCALE,
            ny as f32 * SCALE,
            5.0 * SCALE / 2.0,
            Rgba {
                r: c.r as f32,
                g: c.g as f32,
                b: c.b as f32,
                a: 0.95,
            },
        );
        draw_text(canvas, app, x as f32 + 40.0, ny as f32 + 2.0, 12, true, text1, 0.94);
        draw_text(canvas, body, x as f32 + 86.0, ny as f32 + 2.0, 12, false, text2, 0.92);
    }
}

// ---------------------------------------------------------------------------
// ⑤ 台前调度侧栏（卡片 140×84 / 圆角 14 / 间距 12，重写自 stage-manager-for-windows MIT）
// ---------------------------------------------------------------------------

fn draw_stage(canvas: &mut Canvas, blurred: &[u32]) {
    let apps = ["访达", "终端", "浏览器", "设置"];
    let spec = stage::StageSpec::default_macos(Some(0));
    let mut cards = stage::layout(12, 40, 168, DIP_H - 80, &apps, &spec);

    for card in cards.iter_mut() {
        let r = card.rect;
        card.rect = pr(r.x, r.y, r.w, r.h);
    }

    let text1 = (tokens::color::TEXT_1.r, tokens::color::TEXT_1.g, tokens::color::TEXT_1.b);
    let hues = [
        (91, 141, 239),
        (76, 175, 130),
        (55, 184, 200),
        (110, 130, 153),
    ];

    for (i, card) in cards.iter().enumerate() {
        let (r, g, b) = hues[i % hues.len()];
        canvas.glass(card.rect, 14, blurred, PHYS_W, PHYS_H, 0.14);

        // 缩略图占位：上半部渐变 + 应用名。
        let thumb = Rect::new(
            card.rect.x,
            card.rect.y,
            card.rect.w,
            (card.rect.h as f32 * 0.62) as i32,
        );
        let top = Rgba {
            r: r as f32,
            g: g as f32,
            b: b as f32,
            a: 0.55,
        };
        let bot = Rgba {
            r: (r as f32 * 0.6),
            g: (g as f32 * 0.6),
            b: (b as f32 * 0.6),
            a: 0.55,
        };
        canvas.round_rect_band(thumb, 14, top, bot);
        draw_text(
            canvas,
            card.app,
            card.rect.x as f32 / SCALE + 10.0,
            card.rect.bottom() as f32 / SCALE - 22.0,
            12,
            card.active,
            text1,
            0.95,
        );

        if card.active {
            // 当前舞台：1.5px 高亮描边 + 略提亮。
            canvas.stroke_round_rect(card.rect, 14, 1.5, Rgba::white(0.62));
            canvas.round_rect_band(
                card.rect,
                14,
                Rgba::white(0.06),
                Rgba::white(0.06),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// ⑥ 桌面组件（时钟 / 天气 / 系统卡，圆角 20 玻璃）
// ---------------------------------------------------------------------------

fn draw_widgets(canvas: &mut Canvas, blurred: &[u32]) {
    let col_w = 168;
    let col_x = DIP_W - col_w - 16;
    let gap = 12;
    let mut y = 40;

    let text1 = (tokens::color::TEXT_1.r, tokens::color::TEXT_1.g, tokens::color::TEXT_1.b);
    let text2 = (tokens::color::TEXT_2.r, tokens::color::TEXT_2.g, tokens::color::TEXT_2.b);

    // 时钟卡：大字号时间 + 日期。
    let clock_h = 118;
    let clock = pr(col_x, y, col_w, clock_h);
    canvas.glass(clock, 20, blurred, PHYS_W, PHYS_H, 0.14);
    draw_text(canvas, "22:31", col_x as f32 + 18.0, y as f32 + 22.0, 24, true, text1, 0.97);
    draw_text(canvas, "12月15日 周二", col_x as f32 + 18.0, y as f32 + 66.0, 12, false, text2, 0.92);
    y += clock_h + gap;

    // 天气卡：朔州 晴 −3°，高 −1° 低 −9°。
    let weather_h = 108;
    let weather = pr(col_x, y, col_w, weather_h);
    canvas.glass(weather, 20, blurred, PHYS_W, PHYS_H, 0.14);
    draw_text(canvas, "朔州", col_x as f32 + 18.0, y as f32 + 14.0, 13, false, text2, 0.92);
    draw_text(canvas, "晴 −3°", col_x as f32 + 18.0, y as f32 + 36.0, 22, true, text1, 0.97);
    draw_text(canvas, "高 −1°   低 −9°", col_x as f32 + 18.0, y as f32 + 76.0, 12, false, text2, 0.9);
    y += weather_h + gap;

    // 系统卡：CPU / 内存环形。
    let sys_h = 108;
    let sys = pr(col_x, y, col_w, sys_h);
    canvas.glass(sys, 20, blurred, PHYS_W, PHYS_H, 0.14);
    draw_system_ring(canvas, col_x + 44, y + 50, 42, "CPU", text1, text2);
    draw_system_ring(canvas, col_x + 124, y + 50, 68, "内存", text1, text2);
}

fn draw_system_ring(
    canvas: &mut Canvas,
    cx_dip: i32,
    cy_dip: i32,
    pct: i32,
    label: &str,
    text1: (u8, u8, u8),
    text2: (u8, u8, u8),
) {
    let cx = cx_dip as f32 * SCALE;
    let cy = cy_dip as f32 * SCALE;
    let r = 20.0 * SCALE;
    let w = 5.0 * SCALE;
    // 轨道。
    canvas.circle_stroke(cx, cy, r, w, Rgba::white(0.16));
    // 进度弧：用分段线段逼近（spike 占位，环形比例正确即可）。
    let end = -std::f32::consts::FRAC_PI_2 + 2.0 * std::f32::consts::PI * pct as f32 / 100.0;
    let start = -std::f32::consts::FRAC_PI_2;
    let steps = 24;
    let accent = Rgba {
        r: tokens::color::ACCENT_1.r as f32,
        g: tokens::color::ACCENT_1.g as f32,
        b: tokens::color::ACCENT_1.b as f32,
        a: 0.95,
    };
    for i in 0..steps {
        let a0 = start + (end - start) * i as f32 / steps as f32;
        let a1 = start + (end - start) * (i + 1) as f32 / steps as f32;
        let x0 = cx + r * a0.cos();
        let y0 = cy + r * a0.sin();
        let x1 = cx + r * a1.cos();
        let y1 = cy + r * a1.sin();
        canvas.line(x0, y0, x1, y1, w, accent);
    }
    draw_text(canvas, &format!("{pct}%"), cx_dip as f32 - 16.0 / SCALE, cy_dip as f32 - 9.0, 12, true, text1, 0.95);
    draw_text(canvas, label, cx_dip as f32 - 14.0, cy_dip as f32 + 16.0, 11, false, text2, 0.85);
}

// ---------------------------------------------------------------------------
// ⑦ 访达窗口（760×480，标题栏三灯 + 侧栏 + 图标网格 + 状态条）
// ---------------------------------------------------------------------------

fn draw_finder(canvas: &mut Canvas, blurred: &[u32]) {
    let wx = 360;
    let wy = 180;
    let win = pr(wx, wy, 760, 480);
    // 10：源自 Seelen --radius-m（index.scss）— 见 vendor/seelen/LICENSE
    canvas.glass(win, 10, blurred, PHYS_W, PHYS_H, 0.12);

    let text1 = (tokens::color::TEXT_1.r, tokens::color::TEXT_1.g, tokens::color::TEXT_1.b);
    let text2 = (tokens::color::TEXT_2.r, tokens::color::TEXT_2.g, tokens::color::TEXT_2.b);

    // 标题栏：红黄绿三灯 + 居中标题。
    let lights = [
        (tokens::color::DANGER.r, tokens::color::DANGER.g, tokens::color::DANGER.b),
        (tokens::color::WARN.r, tokens::color::WARN.g, tokens::color::WARN.b),
        (tokens::color::OK.r, tokens::color::OK.g, tokens::color::OK.b),
    ];
    for (i, (r, g, b)) in lights.iter().enumerate() {
        let lx = win.x + 18 + i as i32 * 22;
        let ly = win.y + 18;
        canvas.circle(lx as f32, ly as f32, 6.0 * SCALE, Rgba {
            r: *r as f32,
            g: *g as f32,
            b: *b as f32,
            a: 1.0,
        });
    }
    let title = "访达 — 桌面";
    let tw = text_width(title, 13, false);
    draw_text(
        canvas,
        title,
        wx as f32 + (760.0 - tw as f32 / SCALE) / 2.0,
        wy as f32 + 12.0,
        13,
        false,
        text1,
        0.95,
    );

    // 侧栏。
    let sidebar_w = 180;
    let sections: [(&str, &[&str]); 2] = [
        (
            "收藏",
            &["隔空投送", "最近使用", "应用程序", "桌面", "文稿", "下载"],
        ),
        ("位置", &["iCloud 云盘", "网络"]),
    ];
    let mut sy = wy + 44;
    for (header, items) in sections.iter() {
        draw_text(canvas, header, wx as f32 + 18.0, sy as f32, 11, true, text2, 0.95);
        sy += 26;
        for item in *items {
            // 小色块条目图标。
            let dot = pr(wx + 18, sy - 10, 12, 12);
            canvas.round_rect(dot, 3, Rgba {
                r: tokens::color::ACCENT_2.r as f32,
                g: tokens::color::ACCENT_2.g as f32,
                b: tokens::color::ACCENT_2.b as f32,
                a: 0.8,
            });
            draw_text(canvas, item, wx as f32 + 40.0, sy as f32 - 12.0, 12, false, text2, 0.92);
            sy += 22;
        }
        sy += 10;
    }

    // 主体图标网格 8 项（4 列 × 2 行）。
    let grid_x = wx + sidebar_w + 24;
    let grid_y = wy + 48;
    let cell = 120;
    let icons = ["文稿", "图片", "音乐", "影片", "下载", "文件夹", "应用程序", "桌面"];
    let hues = [
        (91, 141, 239),
        (216, 122, 154),
        (139, 123, 216),
        (55, 184, 200),
        (217, 138, 75),
        (154, 165, 177),
        (76, 175, 130),
        (110, 130, 153),
    ];
    for (i, name) in icons.iter().enumerate() {
        let col = i % 4;
        let row = i / 4;
        let ix = grid_x + col as i32 * cell;
        let iy = grid_y + row as i32 * 110;
        let (r, g, b) = hues[i % hues.len()];
        let block = pr(ix, iy, 56, 56);
        canvas.round_rect(block, 10, Rgba {
            r: r as f32,
            g: g as f32,
            b: b as f32,
            a: 1.0,
        });
        draw_text(canvas, name, ix as f32, iy as f32 + 64.0, 11, false, text2, 0.9);
    }

    // 底部状态条。
    let status = "8 个项目，可用 412.6 GB";
    draw_text(
        canvas,
        status,
        wx as f32 + 18.0,
        wy as f32 + 480.0 - 24.0,
        11,
        false,
        text2,
        0.85,
    );
}
