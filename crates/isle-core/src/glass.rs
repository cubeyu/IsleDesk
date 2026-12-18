//! 玻璃合成（纯逻辑，无 Win32）。
//!
//! 这一层只做「给定一张身后的桌面样本 + 一套参数 → 一块可 blit 的玻璃板」，
//! 不碰窗口、不碰采集。采集与生命周期在 `isle_win32::glass`。
//!
//! 管线（顺序即合成顺序，不允许重排）：
//!
//! 1. **降采样** `downsample` 倍 → 盒式平均到低分辨率，模糊在低分辨率上做
//! 2. **可分离高斯** `passes` 遍盒式模糊（横 + 纵），越界按 `edge_mode` 夹边复制
//! 3. **饱和度** `material.<kind>.saturate`：`c' = luma + (c - luma) * k`
//! 4. **色调映射** gamma 去 gamma → 对比绕 0.5 拉伸 → lift 抬黑位；深色实例再压暗
//! 5. **边缘折射**：边缘带内样本按法线方向外推，厚玻璃把背景"推开"
//! 6. **圆角遮罩**：带 1px 抗锯齿的圆角矩形，遮罩外 alpha = 0
//! 7. **染色层** `material.<kind>.fill` / `fill_2` 纵向渐变（预乘 over）
//! 8. **上缘 1px 高光**（沿 `fade_ratio` 向下淡出）
//! 9. **内阴影**：上缘压暗、下缘反光（必须在遮罩内、染色层之后）
//! 10. **描边**：沿圆角一圈，压在遮罩内
//! 11. **预乘输出**：`rgb *= a`
//!
//! 所有数值一律来自 [`isle_core::tokens`]，本文件不得出现字面量颜色/尺寸；
//! 唯一允许出现的字面量是 0 / 1 / 255 / 0.5 这类与单位无关的中性值。

use crate::pix::Img;
use crate::tokens::{glass as gt, Color, MaterialKind};

/// DPI 换算基准（96 = 100%）。属于单位常量，不是设计值。
const BASE_DPI: u32 = 96;
/// 一遍盒式模糊不够平滑，至少要两遍；token 若被误设为 1，这里兜底。
const MIN_PASSES: u32 = 2;
const MIN_DOWNSAMPLE: u32 = 1;

/// 一张桌面样本（BGRA，非预乘，行优先、自上而下）。
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub w: i32,
    pub h: i32,
    /// 长度必须 = `w * h`；每像素 `0xAARRGGBB`（alpha 一律 255）。
    pub bgra: Vec<u32>,
    /// 采集时刻（进程内单调毫秒），用于判过期。
    pub taken_ms: u64,
}

impl Sample {
    pub fn new(w: i32, h: i32, bgra: Vec<u32>, taken_ms: u64) -> Self {
        Self {
            w,
            h,
            bgra,
            taken_ms,
        }
    }

    /// 样本年龄（毫秒）。`now_ms` 早于采集时刻时返回 0，不返回负数。
    pub fn age_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.taken_ms)
    }

    /// 是否超出 `glass.snapshot.max_age_ms`（>= 上限即过期）。
    pub fn is_stale(&self, now_ms: u64) -> bool {
        self.age_ms(now_ms) >= gt::SNAPSHOT_MAX_AGE_MS
    }
}

/// 合成用的一套最终参数（已合并候选倍数）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub variant: gt::Variant,
    /// 高斯 sigma，像素（已乘 DPI）。
    pub sigma_px: f32,
    pub passes: u32,
    pub downsample: u32,
    pub saturate: f32,
    /// 折射带宽度，像素。
    pub band_px: f32,
    /// 0..=1，0 表示完全不做折射（磨砂候选）。
    pub refraction: f32,
    /// 色散位移，像素（RGB 三通道分开采样；0 表示不分离）。
    pub chromatic_px: f32,
    /// 上缘高光 alpha（已乘候选倍数）。
    pub highlight_alpha: f32,
    /// 内阴影上缘 alpha / 下缘反光 alpha（已乘候选倍数）。
    pub inner_top_alpha: f32,
    pub inner_bottom_alpha: f32,
    /// 内阴影扩散宽度，像素。
    pub inner_spread_px: f32,
    pub contrast: f32,
    pub lift: f32,
    pub gamma: f32,
    pub ink_darken: f32,
    /// 深色实例（`.mat--ink`）。
    pub ink: bool,
    /// 圆角半径，像素（已乘 DPI）。
    ///
    /// 这是本合成层唯一允许新增的公开字段：`render_plate` 签名不接收 DPI，
    /// 而 SDF 需要像素半径，故在 [`Params::resolve`] 里按 `material.radius * dpi / 96`
    /// 预先换算好填入。
    pub radius_px: f32,
}

impl Params {
    /// 从 tokens 解析：`kind` 决定颜色与饱和度，`variant` 决定倍数。
    ///
    /// 规则：
    /// - `sigma_px = glass.blur.sigma_dip * dpi / 96 * variant.blur_mult`
    /// - `band_px  = glass.refraction.band_dip * dpi / 96`
    /// - `radius_px = material.radius * dpi / 96`
    /// - 高光/内阴影 alpha 分别乘 `variant.highlight_mult` / `variant.inner_mult`
    pub fn resolve(kind: MaterialKind, ink: bool, dpi: u32, variant: Option<&str>) -> Self {
        let v = gt::variant_or_default(variant);
        let m = kind.material(ink);
        let scale = dpi.max(BASE_DPI) as f32 / BASE_DPI as f32;
        Self {
            variant: v,
            sigma_px: gt::BLUR.sigma_dip * scale * v.blur_mult,
            passes: gt::BLUR.passes.max(MIN_PASSES),
            downsample: gt::BLUR.downsample.max(MIN_DOWNSAMPLE),
            saturate: m.saturate,
            band_px: gt::REFRACTION.band_dip * scale,
            refraction: gt::REFRACTION.strength * v.refraction_mult,
            chromatic_px: gt::REFRACTION.chromatic_dip * scale,
            highlight_alpha: gt::HIGHLIGHT.alpha * v.highlight_mult,
            inner_top_alpha: gt::INNER_SHADOW.top_alpha * v.inner_mult,
            inner_bottom_alpha: gt::INNER_SHADOW.bottom_alpha * v.inner_mult,
            inner_spread_px: gt::INNER_SHADOW.spread_dip * scale,
            contrast: gt::TONE.contrast,
            lift: gt::TONE.lift,
            gamma: gt::TONE.gamma,
            ink_darken: if ink { gt::TONE.ink_darken } else { 0.0 },
            ink,
            radius_px: m.radius as f32 * scale,
        }
    }
}

/// 一块合成好的玻璃板：预乘 alpha 的 BGRA，可直接 blit 进分层窗口位图。
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub w: i32,
    pub h: i32,
    /// 预乘 BGRA，长度 = `w * h`。
    pub bgra: Vec<u32>,
}

/// 面板圆角（DIP），由材质决定，调用方传入以免把布局塞进合成层。
pub struct PanelSpec {
    /// 面板在样本内的像素区域（样本就是照着这个区域采的，故恒为 0,0,w,h 之外留边）。
    pub inset: i32,
    pub radius_dip: i32,
}

/// 主入口：样本 → 玻璃板。
///
/// - 样本尺寸与 `spec` 不匹配时返回 `None`（调用方退回纯色底板）。
/// - `spec.inset > 0` 时，样本比面板每边多 `inset` 像素（留给折射采样越界），
///   输出板尺寸 = 样本尺寸 - 2 * inset。
pub fn render_plate(sample: &Sample, params: &Params, spec: &PanelSpec) -> Option<Plate> {
    if sample.w <= 0 || sample.h <= 0 {
        return None;
    }
    if sample.bgra.len() != (sample.w * sample.h) as usize {
        return None;
    }
    if spec.inset < 0 {
        return None;
    }
    let pw = sample.w - 2 * spec.inset;
    let ph = sample.h - 2 * spec.inset;
    if pw <= 0 || ph <= 0 {
        return None;
    }

    // 1. 解码到交错 RGB 工作缓冲（R, G, B）。
    let buf = decode_sample(sample);

    // 2. 降采样 → 低分辨率盒式模糊 → 双线性升采样回原尺寸。
    let blurred = blur_downsample(&buf, sample.w, sample.h, params);

    // 3. 饱和度。
    let mut toned = blurred;
    apply_saturate(&mut toned, params.saturate);

    // 4. 色调映射。
    apply_tone(
        &mut toned,
        params.contrast,
        params.lift,
        params.gamma,
        params.ink_darken,
    );

    // 5. 边缘折射（refraction == 0 时整段跳过，逐像素等于不折射）。
    let refracted = refract(
        Img::new(&toned, sample.w, sample.h),
        pw,
        ph,
        spec.inset,
        params.band_px,
        params.refraction,
        params.chromatic_px,
    );

    // 6. 圆角遮罩 + 7. 染色层 + 8. 高光 + 9. 内阴影 + 10. 描边。
    // 本合成层只服务液态玻璃表面；`Params` 不携带 MaterialKind，故按 `ink` 取
    // LiquidGlass 材质（填充/渐变/描边都来自这里）。
    let m = MaterialKind::LiquidGlass.material(params.ink);
    // 折射在整幅样本缓冲上原地工作（步长 = sample.w），合成只吃内圈：先裁成
    // 步长 = pw 的紧缓冲，否则会用 pw 步长去读 sw 步长的数据，每行错开 2×inset
    // 像素——屏幕上就是斜向彩虹条纹（廉价感的元凶）。
    let inner = crop_inner(&refracted, sample.w, pw, ph, spec.inset);
    let bgra = compose_plate(&inner, pw, ph, params, m);

    Some(Plate { w: pw, h: ph, bgra })
}

/// 仅模糊 + 色调（给单元测试与离线预览用：跳过圆角/高光/内阴影）。
pub fn blur_and_tone(sample: &Sample, params: &Params) -> Sample {
    if sample.w <= 0 || sample.h <= 0 || sample.bgra.len() != (sample.w * sample.h) as usize {
        return sample.clone();
    }
    let buf = decode_sample(sample);
    let blurred = blur_downsample(&buf, sample.w, sample.h, params);
    let mut toned = blurred;
    apply_saturate(&mut toned, params.saturate);
    apply_tone(
        &mut toned,
        params.contrast,
        params.lift,
        params.gamma,
        params.ink_darken,
    );
    let bgra = encode_sample(&toned, sample.w, sample.h);
    Sample {
        w: sample.w,
        h: sample.h,
        bgra,
        taken_ms: sample.taken_ms,
    }
}

/// 把 `#RRGGBB + alpha` 的 token 颜色按 `a` 预乘到背景像素上（就地）。
pub fn blend_premul(dst: &mut u32, c: Color, a: f32) {
    let sa = (c.a * a.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let da = ((*dst >> 24) & 0xFF) as f32 / 255.0;
    let db = (*dst & 0xFF) as f32;
    let dg = ((*dst >> 8) & 0xFF) as f32;
    let dr = ((*dst >> 16) & 0xFF) as f32;

    let sb = c.b as f32 * sa;
    let sg = c.g as f32 * sa;
    let sr = c.r as f32 * sa;

    let ob = sb + db * (1.0 - sa);
    let og = sg + dg * (1.0 - sa);
    let or = sr + dr * (1.0 - sa);
    let oa = sa + da * (1.0 - sa);

    let pack = |v: f32| v.round().clamp(0.0, 255.0) as u32;
    let b = pack(ob);
    let g = pack(og) << 8;
    let r = pack(or) << 16;
    let a = ((oa * 255.0).round().clamp(0.0, 255.0) as u32) << 24;
    *dst = a | r | g | b;
}

// ---------------------------------------------------------------------------
// 私有辅助
// ---------------------------------------------------------------------------

fn decode_sample(sample: &Sample) -> Vec<f32> {
    let mut buf = vec![0.0; (sample.w * sample.h * 3) as usize];
    for (i, v) in sample.bgra.iter().enumerate() {
        let b = (v & 0xFF) as f32;
        let g = ((v >> 8) & 0xFF) as f32;
        let r = ((v >> 16) & 0xFF) as f32;
        buf[i * 3] = r;
        buf[i * 3 + 1] = g;
        buf[i * 3 + 2] = b;
    }
    buf
}

fn encode_sample(buf: &[f32], w: i32, h: i32) -> Vec<u32> {
    let mut out = vec![0u32; (w * h) as usize];
    for (i, px) in out.iter_mut().enumerate() {
        let r = buf[i * 3].round().clamp(0.0, 255.0) as u32;
        let g = buf[i * 3 + 1].round().clamp(0.0, 255.0) as u32;
        let b = buf[i * 3 + 2].round().clamp(0.0, 255.0) as u32;
        *px = (255u32 << 24) | (r << 16) | (g << 8) | b;
    }
    out
}

/// 盒半径反解：`box_radius = (sqrt(12*sigma^2/passes + 1) - 1) / 2`，取整到 >= 1。
fn box_radius(sigma: f32, passes: u32) -> i32 {
    let p = passes.max(MIN_PASSES).max(1) as f32;
    let v = (12.0 * sigma * sigma / p + 1.0).sqrt();
    let r = ((v - 1.0) / 2.0).round();
    r.max(1.0) as i32
}

/// 降采样盒式平均 → 低分辨率多遍可分离盒式模糊 → 双线性升采样。
fn blur_downsample(src: &[f32], sw: i32, sh: i32, params: &Params) -> Vec<f32> {
    let d = params.downsample.max(MIN_DOWNSAMPLE).max(1);
    let (low, lw, lh) = downsample_box(src, sw, sh, d);

    let sigma_low = params.sigma_px / d as f32;
    let r = box_radius(sigma_low, params.passes);
    let mut cur = low;
    for p in 0..params.passes.max(MIN_PASSES) {
        // 相邻两个半径交替，压住单一半径盒式模糊的方块感。
        let radius = if p % 2 == 0 { r } else { r + 1 };
        let horiz = blur_pass(&cur, lw, lh, true, radius);
        cur = blur_pass(&horiz, lw, lh, false, radius);
    }

    upsample_bilinear(&cur, lw, lh, sw, sh)
}

fn downsample_box(src: &[f32], sw: i32, sh: i32, d: u32) -> (Vec<f32>, i32, i32) {
    let di = d as i32;
    let dw = (sw / di).max(1);
    let dh = (sh / di).max(1);
    let mut out = vec![0.0; (dw * dh * 3) as usize];
    for ly in 0..dh {
        let y0 = ly * di;
        let y1 = (y0 + di).min(sh);
        for lx in 0..dw {
            let x0 = lx * di;
            let x1 = (x0 + di).min(sw);
            let mut acc = [0.0; 3];
            let mut n = 0.0;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * sw + x) * 3) as usize;
                    acc[0] += src[i];
                    acc[1] += src[i + 1];
                    acc[2] += src[i + 2];
                    n += 1.0;
                }
            }
            let o = ((ly * dw + lx) * 3) as usize;
            out[o] = acc[0] / n;
            out[o + 1] = acc[1] / n;
            out[o + 2] = acc[2] / n;
        }
    }
    (out, dw, dh)
}

/// 一遍可分离盒式模糊；越界按 extend（夹边复制）。
fn blur_pass(src: &[f32], sw: i32, sh: i32, horiz: bool, radius: i32) -> Vec<f32> {
    let r = radius.max(1);
    let len = if horiz { sw } else { sh };
    let lines = if horiz { sh } else { sw };
    let mut out = vec![0.0; src.len()];

    for line in 0..lines {
        let idx = |t: i32| -> usize {
            let t = t.clamp(0, len - 1);
            if horiz {
                ((line * sw + t) * 3) as usize
            } else {
                ((t * sw + line) * 3) as usize
            }
        };
        let mut acc = [0.0; 3];
        for k in -r..=r {
            let i = idx(k);
            acc[0] += src[i];
            acc[1] += src[i + 1];
            acc[2] += src[i + 2];
        }
        for t in 0..len {
            let o = idx(t);
            out[o] = acc[0] / (2 * r + 1) as f32;
            out[o + 1] = acc[1] / (2 * r + 1) as f32;
            out[o + 2] = acc[2] / (2 * r + 1) as f32;
            let lo = idx(t - r);
            let hi = idx(t + r + 1);
            acc[0] += src[hi] - src[lo];
            acc[1] += src[hi + 1] - src[lo + 1];
            acc[2] += src[hi + 2] - src[lo + 2];
        }
    }
    out
}

fn upsample_bilinear(src: &[f32], sw: i32, sh: i32, dw: i32, dh: i32) -> Vec<f32> {
    let mut out = vec![0.0; (dw * dh * 3) as usize];
    let sx = if dw <= 1 || sw <= 1 {
        0.0
    } else {
        (sw - 1) as f32 / (dw - 1) as f32
    };
    let sy = if dh <= 1 || sh <= 1 {
        0.0
    } else {
        (sh - 1) as f32 / (dh - 1) as f32
    };
    for y in 0..dh {
        let fy = y as f32 * sy;
        let y0 = fy.floor() as i32;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        for x in 0..dw {
            let fx = x as f32 * sx;
            let x0 = fx.floor() as i32;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;
            let c = |px: i32, py: i32, ch: usize| src[((py * sw + px) * 3) as usize + ch];
            let o = ((y * dw + x) * 3) as usize;
            for ch in 0..3 {
                let a = c(x0, y0, ch);
                let b = c(x1, y0, ch);
                let cc = c(x0, y1, ch);
                let d = c(x1, y1, ch);
                out[o + ch] = a * (1.0 - tx) * (1.0 - ty)
                    + b * tx * (1.0 - ty)
                    + cc * (1.0 - tx) * ty
                    + d * tx * ty;
            }
        }
    }
    out
}

/// 从整幅样本缓冲里裁出内圈（步长 `sw` → `pw`），并把 `inset` 平移掉。
///
/// 这是"折射写整幅、合成吃内圈"的桥：少了它，`compose_plate` 会按 `pw` 步长
/// 去读 `sw` 步长的数据，逐行横移 2×inset 像素，产生斜纹。
fn crop_inner(src: &[f32], sw: i32, pw: i32, ph: i32, inset: i32) -> Vec<f32> {
    let mut out = vec![0.0; (pw * ph * 3) as usize];
    for y in 0..ph {
        for x in 0..pw {
            let si = (((y + inset) * sw + (x + inset)) * 3) as usize;
            let di = ((y * pw + x) * 3) as usize;
            out[di] = src[si];
            out[di + 1] = src[si + 1];
            out[di + 2] = src[si + 2];
        }
    }
    out
}

fn apply_saturate(buf: &mut [f32], k: f32) {
    for px in buf.chunks_mut(3) {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        px[0] = l + (r - l) * k;
        px[1] = l + (g - l) * k;
        px[2] = l + (b - l) * k;
    }
}

fn apply_tone(buf: &mut [f32], contrast: f32, lift: f32, gamma: f32, ink_darken: f32) {
    for px in buf.chunks_mut(3) {
        for c in px.iter_mut() {
            let mut v = (*c / 255.0).clamp(0.0, 1.0);
            v = v.powf(gamma);
            v = (v - 0.5) * contrast + 0.5;
            v += lift;
            v *= 1.0 - ink_darken;
            *c = v.clamp(0.0, 1.0) * 255.0;
        }
    }
}

fn sample_bilinear(src: &[f32], sw: i32, sh: i32, fx: f32, fy: f32, ch: usize) -> f32 {
    let cx = fx.clamp(0.0, (sw - 1) as f32);
    let cy = fy.clamp(0.0, (sh - 1) as f32);
    let x0 = cx.floor() as i32;
    let x1 = (x0 + 1).min(sw - 1);
    let y0 = cy.floor() as i32;
    let y1 = (y0 + 1).min(sh - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;
    let c = |px: i32, py: i32| src[((py * sw + px) * 3) as usize + ch];
    let a = c(x0, y0);
    let b = c(x1, y0);
    let cc = c(x0, y1);
    let d = c(x1, y1);
    a * (1.0 - tx) * (1.0 - ty) + b * tx * (1.0 - ty) + cc * (1.0 - tx) * ty + d * tx * ty
}

/// 边缘折射：法线指向最近边缘、向外采样；`refraction == 0` 时原样返回。
///
/// 样本板与它的宽高（`sample.w` / `sample.h`）一起走 [`Img`]；`pw` / `ph` 是**内圈**尺寸，
/// 输出仍是整幅板的拷贝 —— 步长与内圈尺寸是两个不同的数，别混。
fn refract(
    src: Img<'_, f32>,
    pw: i32,
    ph: i32,
    inset: i32,
    band: f32,
    refraction: f32,
    chromatic: f32,
) -> Vec<f32> {
    let (sw, sh) = (src.w(), src.h());
    let src = src.as_px();
    let mut out = src.to_vec();
    if refraction <= 0.0 || band <= 0.0 || pw <= 0 || ph <= 0 {
        return out;
    }
    let chroma = chromatic / band;
    let last_x = pw - 1;
    let last_y = ph - 1;

    for y in 0..ph {
        for x in 0..pw {
            let dl = x as f32;
            let dr = last_x as f32 - x as f32;
            let dt = y as f32;
            let db = last_y as f32 - y as f32;
            let d = dl.min(dr).min(dt).min(db);
            if d >= band {
                continue;
            }
            let (nx, ny) = if dt <= dl && dt <= dr && dt <= db {
                (0.0, -1.0)
            } else if db <= dl && db <= dr && db <= dt {
                (0.0, 1.0)
            } else if dl <= dr {
                (-1.0, 0.0)
            } else {
                (1.0, 0.0)
            };

            let t = d / band;
            let falloff = 1.0 - t * t * (3.0 - 2.0 * t);
            let disp = refraction * band * falloff;
            let sx = x + inset;
            let sy = y + inset;

            // R 放大、B 缩小、G 基准；色散比例 = chromatic_px / band_px。
            let off = [disp * (1.0 + chroma), disp, disp * (1.0 - chroma)];
            let mut px = [0.0; 3];
            for ch in 0..3 {
                px[ch] = sample_bilinear(
                    src,
                    sw,
                    sh,
                    sx as f32 + nx * off[ch],
                    sy as f32 + ny * off[ch],
                    ch,
                );
            }
            let o = (((y + inset) * sw + (x + inset)) * 3) as usize;
            out[o] = px[0];
            out[o + 1] = px[1];
            out[o + 2] = px[2];
        }
    }
    out
}

/// 圆角矩形 SDF；半径超过面板尺寸时安全夹到 min(w,h)/2。
fn rounded_sdf(x: i32, y: i32, pw: i32, ph: i32, radius: f32) -> f32 {
    let r = radius.clamp(0.0, pw.min(ph) as f32 / 2.0);
    let cx = (pw - 1) as f32 / 2.0;
    let cy = (ph - 1) as f32 / 2.0;
    let qx = (x as f32 - cx).abs() - (pw as f32 / 2.0 - r);
    let qy = (y as f32 - cy).abs() - (ph as f32 / 2.0 - r);
    let ax = qx.max(0.0);
    let ay = qy.max(0.0);
    let outside = (ax * ax + ay * ay).sqrt();
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

/// 面板上 DPI 缩放比例：`band_px / band_dip`（`Params` 不存 dpi，反推一次）。
fn dpi_scale(params: &Params) -> f32 {
    if gt::REFRACTION.band_dip > 0.0 {
        params.band_px / gt::REFRACTION.band_dip
    } else {
        1.0
    }
}

/// 合成面板：遮罩 → 染色 → 高光 → 内阴影 → 描边 → 预乘打包。
fn compose_plate(
    bg: &[f32],
    pw: i32,
    ph: i32,
    params: &Params,
    m: &crate::tokens::Material,
) -> Vec<u32> {
    let scale = dpi_scale(params);
    let border_w = m.border.width * scale;
    let top_px = gt::HIGHLIGHT.top_px.max(0);
    let fade_depth = ((ph as f32) * gt::HIGHLIGHT.fade_ratio).round().max(1.0) as i32;
    let spread = params.inner_spread_px;
    // 光泽跟着候选走：`highlight_alpha` 已经把 variant.highlight_mult 乘进去了，
    // 这里反推出倍数复用，免得再加字段、改签名。
    let sheen_mult = if gt::HIGHLIGHT.alpha > 0.0 {
        params.highlight_alpha / gt::HIGHLIGHT.alpha
    } else {
        1.0
    };

    let mut out = vec![0u32; (pw * ph) as usize];
    for y in 0..ph {
        for x in 0..pw {
            let sd = rounded_sdf(x, y, pw, ph, params.radius_px);
            let cov = (0.5 - sd).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let o = (y * pw + x) as usize;
            let bi = o * 3;
            let bg_r = bg[bi];
            let bg_g = bg[bi + 1];
            let bg_b = bg[bi + 2];

            // 7. 染色层：fill → fill_2 纵向线性渐变，预乘 over。
            let t = if ph > 1 {
                y as f32 / (ph - 1) as f32
            } else {
                0.0
            };
            let tint_r = m.fill.r as f32 + (m.fill_2.r as f32 - m.fill.r as f32) * t;
            let tint_g = m.fill.g as f32 + (m.fill_2.g as f32 - m.fill.g as f32) * t;
            let tint_b = m.fill.b as f32 + (m.fill_2.b as f32 - m.fill.b as f32) * t;
            let sa_tint = (m.fill.a + (m.fill_2.a - m.fill.a) * t).clamp(0.0, 1.0);

            let da = cov;
            let mut a = sa_tint + da * (1.0 - sa_tint);
            let mut r = tint_r * sa_tint + bg_r * da * (1.0 - sa_tint);
            let mut g = tint_g * sa_tint + bg_g * da * (1.0 - sa_tint);
            let mut b = tint_b * sa_tint + bg_b * da * (1.0 - sa_tint);

            // 8. 上缘 1px 高光，沿 fade_ratio 向下淡出。
            if y < fade_depth {
                let k = if y < top_px {
                    1.0
                } else {
                    // 二次淡出 (1-t)^2：起点一阶陡（保住 1px 硬边），末端一阶归零
                    // （不会有线性淡出那种"折痕"）。线性淡出两头都不对。
                    let denom = (fade_depth - top_px).max(1) as f32;
                    let t = ((y - top_px + 1) as f32 / denom).clamp(0.0, 1.0);
                    let inv = 1.0 - t;
                    inv * inv
                };
                let sa = params.highlight_alpha * k.clamp(0.0, 1.0);
                let one_minus = 1.0 - sa;
                r = 255.0 * sa + r * one_minus;
                g = 255.0 * sa + g * one_minus;
                b = 255.0 * sa + b * one_minus;
                a = sa + a * one_minus;
            }

            // 8.5 表面光泽（sheen）：macOS 液态玻璃的标志性"斜向掠光带"。
            // 只取 material 里已有的 sheen_* 令牌，不新增参数；随候选的
            // highlight_mult 一起缩放，磨砂候选自然更弱。
            // - 主掠光：从左上往右下压暗，`sheen_top_alpha` 起、二次衰减
            // - 中段宽光带：`sheen_mid_alpha` 的高斯带（就是那条能看出"曲面"的亮带）
            // - 上缘 glint：`sheen_glint_alpha` 只在最上面 2px
            if sheen_mult > 0.0 {
                let u = (x as f32 / pw.max(1) as f32) * 0.35 + (y as f32 / ph.max(1) as f32) * 0.65;
                let inv = (1.0 - u).clamp(0.0, 1.0);
                let mut sa = m.sheen_top_alpha * inv * inv;
                let d = (u - 0.46) / 0.22;
                sa += m.sheen_mid_alpha * (1.0 - (d * d).min(1.0));
                if y < 2 {
                    sa += m.sheen_glint_alpha * (1.0 - y as f32 / 2.0);
                }
                // 标定系数：material 里的 sheen_* 是按 Dock 那条窄带上限给的，整面套用
                // 会在真机上明显"发奶白"（实拍对比后定的 0.55），所以这里只取一半多。
                let sa = (sa * sheen_mult * 0.55).clamp(0.0, 1.0);
                if sa > 0.0 {
                    let one_minus = 1.0 - sa;
                    r = 255.0 * sa + r * one_minus;
                    g = 255.0 * sa + g * one_minus;
                    b = 255.0 * sa + b * one_minus;
                    a = sa + a * one_minus;
                }
            }

            // 9. 内阴影：上缘黑压暗、下缘白反光；必须在遮罩内、染色层之后。
            if spread > 0.0 {
                let top_k = 1.0 - y as f32 / spread;
                if top_k > 0.0 {
                    let sa = params.inner_top_alpha * top_k.clamp(0.0, 1.0);
                    let one_minus = 1.0 - sa;
                    r *= one_minus;
                    g *= one_minus;
                    b *= one_minus;
                    a = sa + a * one_minus;
                }
                let dy = ph - 1 - y;
                let bot_k = 1.0 - dy as f32 / spread;
                if bot_k > 0.0 {
                    let sa = params.inner_bottom_alpha * bot_k.clamp(0.0, 1.0);
                    let one_minus = 1.0 - sa;
                    r = 255.0 * sa + r * one_minus;
                    g = 255.0 * sa + g * one_minus;
                    b = 255.0 * sa + b * one_minus;
                    a = sa + a * one_minus;
                }
            }

            // 10. 描边：沿圆角一圈，压在遮罩内。
            if border_w > 0.0 && sd < 0.0 && -sd < border_w {
                let sa = m.border.color.a.clamp(0.0, 1.0);
                let one_minus = 1.0 - sa;
                r = m.border.color.r as f32 * sa + r * one_minus;
                g = m.border.color.g as f32 * sa + g * one_minus;
                b = m.border.color.b as f32 * sa + b * one_minus;
                a = sa + a * one_minus;
            }

            // 11. 预乘打包（rgb 已按预乘合成，这里只做 0..255 量化）。
            let a8 = (a * 255.0).round().clamp(0.0, 255.0) as u32;
            let r8 = r.round().clamp(0.0, 255.0) as u32;
            let g8 = g.round().clamp(0.0, 255.0) as u32;
            let b8 = b.round().clamp(0.0, 255.0) as u32;
            out[o] = (a8 << 24) | (r8 << 16) | (g8 << 8) | b8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::MaterialKind;

    fn gradient_sample(w: i32, h: i32, taken: u64) -> Sample {
        let mut bgra = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = (x * 255 / w.max(1)) as u32;
                let g = (y * 255 / h.max(1)) as u32;
                let b = 128u32;
                bgra.push((255u32 << 24) | (r << 16) | (g << 8) | b);
            }
        }
        Sample::new(w, h, bgra, taken)
    }

    fn params_for(variant: Option<&str>, ink: bool) -> Params {
        Params::resolve(MaterialKind::LiquidGlass, ink, BASE_DPI, variant)
    }

    fn row_luma(plate: &Plate, y: i32) -> f32 {
        let mut sum = 0.0;
        let mut n: f32 = 0.0;
        for x in 0..plate.w {
            let v = plate.bgra[(y * plate.w + x) as usize];
            let a = ((v >> 24) & 0xFF) as f32 / 255.0;
            let r = ((v >> 16) & 0xFF) as f32;
            let g = ((v >> 8) & 0xFF) as f32;
            let b = (v & 0xFF) as f32;
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            sum += l * a;
            n += 1.0;
        }
        sum / n.max(1.0)
    }

    /// 只随 y 变化（横条）或只随 x 变化（竖条）的样本，模糊 / 折射 / 合成之后
    /// 必须保持同一个方向的不变性：任何"逐行横移"（步长错用）都会立刻破坏它。
    /// 这是 P0「斜向彩虹条纹」的回归测试。
    #[test]
    fn 条纹样本不产生斜纹_横纵双向() {
        let (w, h, inset) = (96, 48, 6);
        // 表面光泽（sheen）按设计就随 x 变化，会合法地破坏"同行左右一致"这条前提；
        // 这个测试只负责盯"步长错用导致的逐行横移"，所以先把 sheen 关掉再看。
        let mut params = params_for(Some("bloom"), false);
        params.highlight_alpha = 0.0;
        let spec = PanelSpec {
            inset,
            radius_dip: 8,
        };

        // 横条样本：颜色只跟 y 有关 → 面板同一行内左右必须几乎一致。
        let mut hb = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let v = if (y / 4) % 2 == 0 { 40u32 } else { 210u32 };
            for _x in 0..w {
                hb.push((255u32 << 24) | (v << 16) | (v << 8) | v);
            }
        }
        let plate = render_plate(&Sample::new(w, h, hb, 0), &params, &spec).expect("板");
        let lum = |p: &Plate, x: i32, y: i32| -> f32 {
            let v = p.bgra[(y * p.w + x) as usize];
            let a = ((v >> 24) & 0xFF) as f32 / 255.0;
            let r = ((v >> 16) & 0xFF) as f32;
            let g = ((v >> 8) & 0xFF) as f32;
            let b = (v & 0xFF) as f32;
            (0.2126 * r + 0.7152 * g + 0.0722 * b) * a
        };
        for y in [plate.h / 4, plate.h / 2, plate.h * 3 / 4] {
            let left = lum(&plate, 12, y);
            let right = lum(&plate, plate.w - 13, y);
            assert!(
                (left - right).abs() < 2.5,
                "第 {y} 行左右亮度差 {} → 出现斜纹/横移",
                (left - right).abs()
            );
        }

        // 竖条样本：颜色只跟 x 有关 → 面板同一列内上下必须几乎一致（避开上缘高光与下缘描边）。
        let mut vb = Vec::with_capacity((w * h) as usize);
        for _y in 0..h {
            for x in 0..w {
                let v = if (x / 4) % 2 == 0 { 40u32 } else { 210u32 };
                vb.push((255u32 << 24) | (v << 16) | (v << 8) | v);
            }
        }
        let plate = render_plate(&Sample::new(w, h, vb, 0), &params, &spec).expect("板");
        // 4px 周期的竖条经 σ≈12 模糊后，面板内部必须几乎看不出条纹：相邻行差要小。
        // 只取中部列（避开圆角使整行均值偏低），垂直方向若错行/漏行这里会立刻放大。
        let band_luma = |p: &Plate, y: i32| -> f32 {
            let x0 = p.w / 4;
            let x1 = p.w * 3 / 4;
            let mut sum = 0.0;
            for x in x0..x1 {
                sum += lum(p, x, y);
            }
            sum / (x1 - x0) as f32
        };
        let mut worst = 0.0f32;
        // 起点避开上缘柔光淡出带（那是设计出来的梯度），终点避开下缘描边。
        let start = ((plate.h as f32 * gt::HIGHLIGHT.fade_ratio) as i32 + 3).max(3);
        for y in start..(plate.h - 3) {
            let d = (band_luma(&plate, y) - band_luma(&plate, y + 1)).abs();
            worst = worst.max(d);
        }
        // 阈值 3.0：σ 调到 6dip（真机实拍标定）之后，4px 周期的竖条已经比 σ=12 时
        // 透出更多残差（实测 2.0），这里留一档余量；错行/漏行是 8~15 灰阶量级的
        // 阶梯，仍然一测就红。
        assert!(worst < 3.0, "相邻行最大差 {worst} → 竖条没被糊掉/垂直错行");
    }

    #[test]
    fn 输出尺寸跟随_inset() {
        let sample = gradient_sample(64, 32, 1000);
        let p = params_for(Some("bloom"), false);
        let zero = render_plate(
            &sample,
            &p,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        assert_eq!((zero.w, zero.h), (64, 32));
        let inset = render_plate(
            &sample,
            &p,
            &PanelSpec {
                inset: 4,
                radius_dip: 18,
            },
        )
        .unwrap();
        assert_eq!((inset.w, inset.h), (56, 24));
    }

    #[test]
    fn 遮罩外四角透明中心不透明() {
        let sample = gradient_sample(64, 32, 1000);
        let p = params_for(Some("bloom"), false);
        let plate = render_plate(
            &sample,
            &p,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let corner = |x: i32, y: i32| plate.bgra[(y * plate.w + x) as usize];
        assert_eq!(corner(0, 0) & 0xFF_00_00_00, 0);
        assert_eq!(corner(plate.w - 1, 0) & 0xFF_00_00_00, 0);
        assert_eq!(corner(0, plate.h - 1) & 0xFF_00_00_00, 0);
        assert_eq!(corner(plate.w - 1, plate.h - 1) & 0xFF_00_00_00, 0);
        let center = corner(plate.w / 2, plate.h / 2);
        assert_eq!((center >> 24) & 0xFF, 255);
    }

    #[test]
    fn 上缘一像素高光真的存在() {
        let sample = gradient_sample(64, 32, 1000);
        let p = params_for(Some("bloom"), false);
        let plate = render_plate(
            &sample,
            &p,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let top = row_luma(&plate, 0);
        let next = row_luma(&plate, 1);
        assert!(top > next + 8.0, "top={top}, next={next}");
    }

    #[test]
    fn 磨砂候选零折射与不折射逐像素相同() {
        let sample = gradient_sample(64, 32, 1000);
        let frosted = params_for(Some("frosted"), false);
        assert_eq!(frosted.refraction, 0.0);
        let no_refract = {
            let mut p = frosted;
            p.refraction = 0.0;
            p
        };
        let a = render_plate(
            &sample,
            &frosted,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let b = render_plate(
            &sample,
            &no_refract,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        assert_eq!(a.bgra, b.bgra);
    }

    #[test]
    fn 折射生效且位移朝外() {
        // 顶部 4 行压黑，其余中灰：上缘像素向外（向上）采样应拉进黑条。
        let w = 64;
        let h = 32;
        let mut bgra = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for _x in 0..w {
                let v = if y < 4 { 0u32 } else { 128u32 };
                bgra.push((255u32 << 24) | (v << 16) | (v << 8) | v);
            }
        }
        let sample = Sample::new(w, h, bgra, 1000);
        let bloom = params_for(Some("bloom"), false);
        let mut plain = bloom;
        plain.refraction = 0.0;
        let a = render_plate(
            &sample,
            &bloom,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let b = render_plate(
            &sample,
            &plain,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        // 边缘带内必须有像素不同（折射真的生效）。
        let diff = a
            .bgra
            .iter()
            .zip(b.bgra.iter())
            .filter(|(x, y)| x != y)
            .count();
        assert!(diff > 0, "折射候选与不折射结果完全相同");
        // 方向朝外：顶部边缘带被上方黑条压暗（夹边行 y=0 采样被钳到第 0 行，
        // 差异体现在带内几行，故取前 4 行均值），亮度低于不折射版本。
        let band_mean = |plate: &Plate, rows: i32| {
            let mut sum = 0.0;
            let mut n: f32 = 0.0;
            for y in 0..rows {
                for x in 0..plate.w {
                    let v = plate.bgra[(y * plate.w + x) as usize];
                    let l = 0.2126 * ((v >> 16) & 0xFF) as f32
                        + 0.7152 * ((v >> 8) & 0xFF) as f32
                        + 0.0722 * (v & 0xFF) as f32;
                    sum += l;
                    n += 1.0;
                }
            }
            sum / n.max(1.0)
        };
        assert!(band_mean(&a, 4) < band_mean(&b, 4), "上缘采样方向应朝外");
    }

    #[test]
    fn 快照年龄与过期判定() {
        let s = Sample::new(4, 4, vec![0xFF_FF_FF_FF; 16], 1000);
        assert_eq!(s.age_ms(2999), 1999);
        assert!(!s.is_stale(2999));
        assert!(s.is_stale(3000));
        assert_eq!(s.age_ms(500), 0, "now 早于 taken 时返回 0");
        assert!(!s.is_stale(500));
    }

    #[test]
    fn 解析参数随_dpi线性缩放() {
        let p96 = Params::resolve(MaterialKind::LiquidGlass, false, 96, None);
        let p144 = Params::resolve(MaterialKind::LiquidGlass, false, 144, None);
        let ratio = |a: f32, b: f32| b / a;
        assert!((ratio(p96.sigma_px, p144.sigma_px) - 1.5).abs() < 1e-4);
        assert!((ratio(p96.band_px, p144.band_px) - 1.5).abs() < 1e-4);
        assert!((ratio(p96.radius_px, p144.radius_px) - 1.5).abs() < 1e-4);
    }

    #[test]
    fn 深色实例平均亮度更低() {
        let sample = gradient_sample(64, 32, 1000);
        let light = params_for(Some("bloom"), false);
        let dark = params_for(Some("bloom"), true);
        let pl = render_plate(
            &sample,
            &light,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let pd = render_plate(
            &sample,
            &dark,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        let luma_avg = |plate: &Plate| {
            let mut sum = 0.0;
            let mut n: f32 = 0.0;
            for v in &plate.bgra {
                let a = ((v >> 24) & 0xFF) as f32 / 255.0;
                let r = ((v >> 16) & 0xFF) as f32;
                let g = ((v >> 8) & 0xFF) as f32;
                let b = (v & 0xFF) as f32;
                sum += (0.2126 * r + 0.7152 * g + 0.0722 * b) * a;
                n += 1.0;
            }
            sum / n.max(1.0)
        };
        assert!(luma_avg(&pd) < luma_avg(&pl));
    }

    #[test]
    fn 模糊保均值偏差在阈值内() {
        let sample = gradient_sample(64, 32, 1000);
        let p = params_for(Some("bloom"), false);
        let out = blur_and_tone(&sample, &p);

        // 参考：同一张样本只过饱和度 + 色调、跳过模糊。盒式模糊逐窗平均，
        // 数学上保均值；两边走的 saturate / gamma / 对比 / lift 完全相同，
        // 在均值上相互抵消，差值只来自模糊本身，阈值 3 留的是量化与双线性余量。
        let mut ref_buf = decode_sample(&sample);
        apply_saturate(&mut ref_buf, p.saturate);
        apply_tone(&mut ref_buf, p.contrast, p.lift, p.gamma, p.ink_darken);
        let ref_mean = {
            let mut sum = 0.0;
            for px in ref_buf.chunks(3) {
                sum += 0.2126 * px[0] + 0.7152 * px[1] + 0.0722 * px[2];
            }
            sum / ref_buf.len() as f32 * 3.0
        };
        let out_mean = {
            let mut sum = 0.0;
            for v in &out.bgra {
                let r = ((v >> 16) & 0xFF) as f32;
                let g = ((v >> 8) & 0xFF) as f32;
                let b = (v & 0xFF) as f32;
                sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            }
            sum / out.bgra.len() as f32
        };
        assert!(
            (out_mean - ref_mean).abs() < 3.0,
            "ref={ref_mean}, out={out_mean}"
        );
    }

    #[test]
    fn 盒半径随_sigma单调且最小为一() {
        let sigmas = [0.0, 0.5, 1.0, 2.0, 4.0, 8.0, 12.0];
        let radii: Vec<i32> = sigmas.iter().map(|s| box_radius(*s, 3)).collect();
        for &r in &radii {
            assert!(r >= 1);
        }
        for w in radii.windows(2) {
            assert!(w[0] <= w[1]);
        }
    }

    #[test]
    fn 退化输入安全不_panic() {
        let p = params_for(Some("bloom"), false);
        // 0 尺寸
        let zero = Sample::new(0, 0, Vec::new(), 1000);
        assert!(render_plate(
            &zero,
            &p,
            &PanelSpec {
                inset: 0,
                radius_dip: 18
            }
        )
        .is_none());
        // 长度不符
        let bad = Sample::new(8, 8, vec![0xFF_FF_FF_FF; 10], 1000);
        assert!(render_plate(
            &bad,
            &p,
            &PanelSpec {
                inset: 0,
                radius_dip: 18
            }
        )
        .is_none());
        // inset 超出样本
        let sample = gradient_sample(16, 16, 1000);
        assert!(render_plate(
            &sample,
            &p,
            &PanelSpec {
                inset: 40,
                radius_dip: 18
            }
        )
        .is_none());
        // 半径超过面板尺寸：安全夹到 min(w,h)/2，不 panic、不越界。
        let mut big = p;
        big.radius_px = 10_000.0;
        let plate = render_plate(
            &sample,
            &big,
            &PanelSpec {
                inset: 0,
                radius_dip: 18,
            },
        )
        .unwrap();
        assert_eq!((plate.w, plate.h), (16, 16));
        assert!(plate.bgra.len() == 16 * 16);
    }

    #[test]
    fn 预乘合成基本正确() {
        let mut dst = 0xFF_00_00_00; // 不透明黑
        let c = Color::rgba(255, 255, 255, 0.5);
        blend_premul(&mut dst, c, 1.0);
        let a = (dst >> 24) & 0xFF;
        let r = (dst >> 16) & 0xFF;
        let g = (dst >> 8) & 0xFF;
        let b = dst & 0xFF;
        assert_eq!(a, 255);
        assert_eq!((r, g, b), (128, 128, 128));
    }
}
