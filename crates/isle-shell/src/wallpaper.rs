//! 浅色 Win11 蓝飘带壁纸（对照 `spec.svg` 的 `wall` / `rib1` / `rib2` 定义）。
//!
//! 路线：先在 160×90 的小缓冲上算底色线性渐变 + 3 个径向光斑 + 2 条
//! 旋转 20~30°、长短轴比 4:1 的大椭圆，再双三次上采样到 2560×1440。
//! 柔边由低分辨率上采样自然产生，不在高分辨率上画硬条带。
//! 内存里三遍盒式模糊出一张副本，供玻璃面板取背景；不依赖 DComp 背景刷。

use isle_core::paint::box_blur;

/// 小缓冲分辨率（短边 90，保持 16:9）。
const SW: usize = 160;
const SH: usize = 90;

fn lerp(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

/// 三锚点对角渐变：`#dfe9f6 → #c2d6ee → #a7c0e3`。
fn base(t: f32) -> (f32, f32, f32) {
    let t = t.clamp(0.0, 1.0);
    if t < 0.45 {
        lerp((223.0, 233.0, 246.0), (194.0, 214.0, 238.0), t / 0.45)
    } else {
        lerp((194.0, 214.0, 238.0), (167.0, 192.0, 227.0), (t - 0.45) / 0.55)
    }
}

fn blend(dst: (f32, f32, f32), src: (f32, f32, f32), k: f32) -> (f32, f32, f32) {
    let k = k.clamp(0.0, 1.0);
    (
        dst.0 + (src.0 - dst.0) * k,
        dst.1 + (src.1 - dst.1) * k,
        dst.2 + (src.2 - dst.2) * k,
    )
}

/// 确定性 LCG 轻噪点（在小缓冲内叠加，上采样后自然抹平）。
fn noise(x: usize, y: usize) -> f32 {
    let mut n = (x as u64).wrapping_mul(374_761_393) ^ (y as u64).wrapping_mul(668_265_263);
    n = n.wrapping_mul(636_413_623).wrapping_add(144_269_504_089);
    ((n >> 33) & 0xFF) as f32 / 255.0 * 2.0 - 1.0
}

/// 旋转椭圆掩码：返回 0..1 内部强度，边缘按距离柔化。
fn ellipse(
    x: f32,
    y: f32,
    cx: f32,
    cy: f32,
    half_long: f32,
    half_short: f32,
    deg: f32,
) -> f32 {
    let dx = x - cx;
    let dy = y - cy;
    let th = deg.to_radians();
    let (s, c) = th.sin_cos();
    let rx = dx * c - dy * s;
    let ry = dx * s + dy * c;
    let m = (rx * rx) / (half_long * half_long) + (ry * ry) / (half_short * half_short);
    (1.0 - m).clamp(0.0, 1.0).powf(0.55)
}

/// 径向光斑（高斯衰减）。
fn blob(x: f32, y: f32, cx: f32, cy: f32, radius: f32) -> f32 {
    let dx = (x - cx) / radius;
    let dy = (y - cy) / radius;
    (-(dx * dx + dy * dy)).exp()
}

/// Catmull-Rom 一维权重。
fn cubic(t: f32) -> f32 {
    let t = t.abs();
    if t < 1.0 {
        1.5 * t * t * t - 2.0 * t * t + 1.0
    } else if t < 2.0 {
        -0.5 * t * t * t + 2.5 * t * t - 4.0 * t + 2.0
    } else {
        0.0
    }
}

/// 在小缓冲上采样一点（越界钳制）。
fn sample_small(buf: &[[f32; 3]], sx: i32, sy: i32) -> [f32; 3] {
    let sx = sx.clamp(0, SW as i32 - 1) as usize;
    let sy = sy.clamp(0, SH as i32 - 1) as usize;
    buf[sy * SW + sx]
}

/// 生成不透明壁纸与三遍模糊后的副本。返回 `(壁纸, 模糊壁纸)`，都是 BGRA。
pub fn build(w: usize, h: usize) -> (Vec<u32>, Vec<u32>) {
    // 1) 小缓冲：底色 + 光斑 + 旋转椭圆。
    let mut small: Vec<[f32; 3]> = vec![[0.0; 3]; SW * SH];
    for y in 0..SH {
        for x in 0..SW {
            let u = x as f32 / (SW - 1) as f32;
            let v = y as f32 / (SH - 1) as f32;
            let mut c = base((u + v) * 0.5);

            // 左上白色柔斑。
            let w1 = blob(x as f32, y as f32, SW as f32 * 0.26, SH as f32 * 0.30, SW as f32 * 0.24);
            c = blend(c, (255.0, 255.0, 255.0), w1 * 0.50);

            // 中部提亮柔斑。
            let w2 = blob(x as f32, y as f32, SW as f32 * 0.55, SH as f32 * 0.50, SW as f32 * 0.30);
            c = blend(c, (236.0, 244.0, 253.0), w2 * 0.30);

            // 右下深蓝压角 `#0a2e7d`。
            let w3 = blob(x as f32, y as f32, SW as f32 * 0.88, SH as f32 * 0.92, SW as f32 * 0.34);
            c = blend(c, (10.0, 46.0, 125.0), w3 * 0.40);

            // 椭圆 1：#3d8bff → #0b3fbe，旋转 25°，长短轴 4:1，alpha 0.30。
            let e1 = ellipse(
                x as f32,
                y as f32,
                SW as f32 * 0.52,
                SH as f32 * 0.50,
                SW as f32 * 0.30,
                SW as f32 * 0.075,
                25.0,
            );
            let rib1 = lerp((61.0, 139.0, 255.0), (11.0, 63.0, 190.0), v);
            c = blend(c, rib1, e1 * 0.30);

            // 椭圆 2：#1f6fff → #062a86，旋转 -20°，alpha 0.25。
            let e2 = ellipse(
                x as f32,
                y as f32,
                SW as f32 * 0.70,
                SH as f32 * 0.55,
                SW as f32 * 0.26,
                SW as f32 * 0.065,
                -20.0,
            );
            let rib2 = lerp((31.0, 111.0, 255.0), (6.0, 42.0, 134.0), v);
            c = blend(c, rib2, e2 * 0.25);

            // 噪点叠加在小缓冲上，上采样后被抹平；幅度压到 ±1.5 避免纹素网格步阶。
            let n = noise(x, y) * 1.5;
            c.0 += n;
            c.1 += n;
            c.2 += n;

            small[y * SW + x] = [c.0, c.1, c.2];
        }
    }

    // 2) 双三次上采样到全尺寸。
    let mut wall = vec![0xFF_FF_FF_FFu32; w * h];
    let wf = w as f32;
    let hf = h as f32;
    for y in 0..h {
        let sv = y as f32 / (hf - 1.0) * (SH - 1) as f32;
        let sy = sv.floor() as i32;
        let vy = sv - sy as f32;
        for x in 0..w {
            let su = x as f32 / (wf - 1.0) * (SW - 1) as f32;
            let sx = su.floor() as i32;
            let vx = su - sx as f32;

            let mut acc = [0.0f32; 3];
            let mut wsum = 0.0f32;
            for j in -1..=2 {
                let wy = cubic(vy - j as f32);
                if wy == 0.0 {
                    continue;
                }
                for i in -1..=2 {
                    let wx = cubic(vx - i as f32);
                    if wx == 0.0 {
                        continue;
                    }
                    let k = wx * wy;
                    let p = sample_small(&small, sx + i, sy + j);
                    acc[0] += p[0] * k;
                    acc[1] += p[1] * k;
                    acc[2] += p[2] * k;
                    wsum += k;
                }
            }
            let inv = if wsum > 0.0 { 1.0 / wsum } else { 1.0 };
            let r = (acc[0] * inv).clamp(0.0, 255.0).round() as u32;
            let g = (acc[1] * inv).clamp(0.0, 255.0).round() as u32;
            let b = (acc[2] * inv).clamp(0.0, 255.0).round() as u32;
            wall[y * w + x] = 0xFF << 24 | (r << 16) | (g << 8) | b;
        }
    }

    // 3) 上采样后一道轻盒式模糊，抹平小缓冲纹素网格的步阶（保持基本清晰）。
    let wall = box_blur(&wall, w, h, 2);

    // 4) 三遍盒式模糊副本（玻璃背景采样用）。
    let mut blurred = wall.clone();
    for _ in 0..3 {
        blurred = box_blur(&blurred, w, h, 14);
    }
    (wall, blurred)
}
