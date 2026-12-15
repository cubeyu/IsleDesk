//! 浅色 Win11 蓝飘带壁纸（对照 `spec.svg` 的 `wall` / `rib1` / `rib2` 定义）。
//!
//! 路线不变：壁纸整屏画成不透明 BGRA，内存里三遍盒式模糊出一张副本，
//! 玻璃面板采样这张模糊图；不依赖 DComp 背景刷，离屏 PNG 与分层窗口同底图。

use isle_core::paint::box_blur;

/// 线性插值两个 RGB。
fn lerp(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    (
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t).round() as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t).round() as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t).round() as u8,
    )
}

/// 三锚点对角渐变：`#dfe9f6 → #c2d6ee → #a7c0e3`。
fn base(t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    if t < 0.45 {
        lerp((223, 233, 246), (194, 214, 238), t / 0.45)
    } else {
        lerp((194, 214, 238), (167, 192, 227), (t - 0.45) / 0.55)
    }
}

/// 竖向柔边飘带掩码：中心 x 随高度轻微漂移，左右各 `hw` 内软过渡。
fn ribbon_mask(x: f32, y: f32, h: f32, cx: f32, drift: f32, hw: f32) -> f32 {
    let cy = cx + drift * (y / h - 0.5);
    let d = (x - cy).abs();
    let edge = hw * 0.45;
    (1.0 - ((d - hw + edge) / edge).clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

/// 确定性 LCG 轻噪点（±2/255）。
fn noise(x: usize, y: usize) -> f32 {
    let mut n = (x as u64).wrapping_mul(374_761_393) ^ (y as u64).wrapping_mul(668_265_263);
    n = n.wrapping_mul(636_413_623).wrapping_add(144_269_504_089);
    ((n >> 33) & 0xFF) as f32 / 255.0 * 2.0 - 1.0
}

/// 生成不透明壁纸与三遍模糊后的副本。返回 `(壁纸, 模糊壁纸)`，都是 BGRA。
pub fn build(w: usize, h: usize) -> (Vec<u32>, Vec<u32>) {
    let mut wall = vec![0xFF_FF_FF_FFu32; w * h];
    let wf = w as f32;
    let hf = h as f32;

    for y in 0..h {
        let v = y as f32 / hf;
        for x in 0..w {
            let u = x as f32 / wf;
            let mut c = base((u + v) * 0.5);

            // rib1：#3d8bff → #0b3fbe，主蓝飘带。
            let m1 = ribbon_mask(x as f32, v, hf, wf * 0.55, -100.0, wf * 0.24);
            let rib1 = lerp((61, 139, 255), (11, 63, 190), v);
            c = blend(c, rib1, m1 * 0.72);

            // rib2：#1f6fff → #062a86，右侧叠一条。
            let m2 = ribbon_mask(x as f32, v, hf, wf * 0.71, 140.0, wf * 0.20);
            let rib2 = lerp((31, 111, 255), (6, 42, 134), v);
            c = blend(c, rib2, m2 * 0.55);

            // 右下角深蓝压角 #0a2e7d。
            let corner = ((u - 0.72).max(0.0) * (v - 0.35).max(0.0) * 3.0).clamp(0.0, 1.0);
            c = blend(c, (10, 46, 125), corner * 0.40);

            // 左上白色柔斑。
            let bx = (x as f32 - wf * 0.27) / (wf * 0.18);
            let by = (y as f32 - hf * 0.30) / (hf * 0.22);
            let blob = (- (bx * bx + by * by)).exp() * 0.55;
            c = blend(c, (255, 255, 255), blob);

            let n = noise(x, y) * 2.0;
            let r = (c.0 as f32 + n).clamp(0.0, 255.0) as u8;
            let g = (c.1 as f32 + n).clamp(0.0, 255.0) as u8;
            let b = (c.2 as f32 + n).clamp(0.0, 255.0) as u8;

            wall[y * w + x] = 0xFF << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
        }
    }

    // 三遍盒式模糊：近似 SVG 的 Gaussian blur 34/22，软而不脏。
    let mut blurred = wall.clone();
    for _ in 0..3 {
        blurred = box_blur(&blurred, w, h, 14);
    }
    (wall, blurred)
}

fn blend(dst: (u8, u8, u8), src: (u8, u8, u8), k: f32) -> (u8, u8, u8) {
    let k = k.clamp(0.0, 1.0);
    (
        (dst.0 as f32 + (src.0 as f32 - dst.0 as f32) * k).round() as u8,
        (dst.1 as f32 + (src.1 as f32 - dst.1 as f32) * k).round() as u8,
        (dst.2 as f32 + (src.2 as f32 - dst.2 as f32) * k).round() as u8,
    )
}
