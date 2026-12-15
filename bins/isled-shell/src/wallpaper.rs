//! 数学绘制的 Sonoma 深色壁纸 + 自己的背景模糊（不依赖 DComp 背景刷）。
//!
//! 路线（见 spike 记录：DComp 背景刷在 GDI 截图里会全黑）：壁纸整屏画成不透明
//! BGRA，再在内存里做三遍可分离盒式模糊，玻璃面板采样这张模糊图，截圆角 SDF。
//! 这样离屏 PNG 与分层窗口走的是同一张底图，截出来的玻璃才成立。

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

/// 壁纸竖向渐变锚点：深蓝 → 紫 → 暖橙地平线 → 回收到暗紫。
const STOPS: [(f32, (u8, u8, u8)); 5] = [
    (0.00, (21, 29, 61)),
    (0.40, (43, 40, 96)),
    (0.68, (74, 47, 94)),
    (0.86, (138, 74, 82)),
    (1.00, (36, 26, 46)),
];

fn gradient(t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let mut i = 0;
    while i < STOPS.len() - 2 && t > STOPS[i + 1].0 {
        i += 1;
    }
    let (t0, c0) = STOPS[i];
    let (t1, c1) = STOPS[i + 1];
    let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
    lerp(c0, c1, k)
}

/// 轻噪点：确定性 LCG，避免每帧出图都跳变。
fn noise(x: usize, y: usize) -> f32 {
    let mut n = (x as u64).wrapping_mul(374_761_393) ^ (y as u64).wrapping_mul(668_265_263);
    n = n.wrapping_mul(636_413_623).wrapping_add(144_269_504_089);
    ((n >> 33) & 0xFF) as f32 / 255.0 * 2.0 - 1.0
}

/// 生成不透明壁纸与三遍模糊后的副本。返回 `(壁纸, 模糊壁纸)`，都是 BGRA。
pub fn build(w: usize, h: usize) -> (Vec<u32>, Vec<u32>) {
    let mut wall = vec![0xFF_FF_FF_FFu32; w * h];
    let cx = w as f32 * 0.5;
    let horizon = h as f32 * 0.86;

    for y in 0..h {
        let t = y as f32 / h as f32;
        let base = gradient(t);
        for x in 0..w {
            // 地平线暖光：径向衰减的橙色光晕。
            let dx = (x as f32 - cx) / (w as f32 * 0.55);
            let dy = (y as f32 - horizon) / (h as f32 * 0.22);
            let glow = (- (dx * dx + dy * dy)).exp();
            let warm = (232.0, 145.0, 90.0);
            let r = (base.0 as f32 + (warm.0 - base.0 as f32) * glow * 0.35)
                .round()
                .clamp(0.0, 255.0) as u8;
            let g = (base.1 as f32 + (warm.1 - base.1 as f32) * glow * 0.30)
                .round()
                .clamp(0.0, 255.0) as u8;
            let b = (base.2 as f32 + (warm.2 - base.2 as f32) * glow * 0.22)
                .round()
                .clamp(0.0, 255.0) as u8;

            let n = noise(x, y) * 3.0;
            let r = (r as f32 + n).clamp(0.0, 255.0) as u8;
            let g = (g as f32 + n).clamp(0.0, 255.0) as u8;
            let b = (b as f32 + n).clamp(0.0, 255.0) as u8;

            // BGRA，不透明。
            wall[y * w + x] = 0xFF << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
        }
    }

    // 三遍盒式模糊：单遍半径 8 ≈ 高斯 σ≈8，三遍叠加得到软而不脏的背景模糊。
    let mut blurred = wall.clone();
    for _ in 0..3 {
        blurred = box_blur(&blurred, w, h, 8);
    }
    (wall, blurred)
}
