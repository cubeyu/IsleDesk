//! GDI 文本落到 32bpp DIB（顶栏时钟 / 舞台卡标题）。
//!
//! 为什么不能直接把 `DrawTextW` 画进目标 DIB：GDI 不管 alpha 通道，它只会改 RGB，
//! 留下的 A 是旧值或 0。分层窗口按**预乘 alpha**合成，A 错了字要么整块透明、
//! 要么亮得像贴纸。这里的做法是：
//!
//! 1. 建一张临时 DIB，铺黑 + 用白字 `DrawTextW` 画一遍，得到一张**灰度覆盖率掩码**；
//! 2. 按掩码把指定颜色以预乘 alpha 正常 `src over dst` 合到目标 DIB。
//!
//! 这样文字边缘的抗锯齿、颜色、透明度都在我们手里，跟 `isle_core::paint::Rgba` 的
//! 混合口径一致（预乘、`out_a = a + da·(1-a)`）。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, DrawTextW, SelectObject, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, HDC, HGDIOBJ, OUT_TT_PRECIS,
    TRANSPARENT,
};

use crate::surface::Dib;

/// 水平对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// 字体族：给中文留一条独立通道（`Segoe UI` 对中文会走字体链接，字重会跳）。
const FACE_LATIN: &str = "Segoe UI";
const FACE_CJK: &str = "Microsoft YaHei UI";

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

/// 把 `text` 画进 `target` 的 `(x, y, w, h)` 矩形，`font_px` 为字高像素、`rgb` 为字色、
/// `alpha` 为整体不透明度（0..1）。返回是否真的画上了（字体建不出来 / 矩形为空给 `false`）。
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    target: &mut Dib,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    font_px: i32,
    rgb: (u8, u8, u8),
    alpha: f32,
    align: TextAlign,
    cjk: bool,
) -> bool {
    if text.is_empty() || font_px <= 0 || w <= 0 || h <= 0 {
        return false;
    }
    // 夹到目标 DIB 内，越界部分直接不画（不 panic、不写坏内存）。
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(target.width());
    let y1 = (y + h).min(target.height());
    let rw = x1 - x0;
    let rh = y1 - y0;
    if rw <= 0 || rh <= 0 {
        return false;
    }

    let Some(mut mask) = Dib::new(rw, rh) else {
        return false;
    };
    mask.clear();

    let face = if cjk { FACE_CJK } else { FACE_LATIN };
    let face_w = wide(face);
    let mut text_w: Vec<u16> = text.encode_utf16().collect();
    text_w.push(0);

    let drawn = unsafe {
        let dc = mask.hdc() as HDC;
        // windows-sys 0.101 里 `CreateFontW` 的字体属性全按 `u32` 收（`FONT_CHARSET` 等别名是 u8），
        // 这里显式加宽，别让它报 E0308。
        let hfont = CreateFontW(
            -font_px,
            0,
            0,
            0,
            600, // semibold
            0u32,
            0u32,
            0u32,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face_w.as_ptr(),
        );
        if hfont.is_null() {
            false
        } else {
            let old: HGDIOBJ = SelectObject(dc, hfont);
            SetBkMode(dc, TRANSPARENT as i32);
            // 掩码里只要"亮度"，所以白字黑底。
            SetTextColor(dc, 0x00FF_FFFF);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: rw,
                bottom: rh,
            };
            let flags = DT_SINGLELINE
                | DT_VCENTER
                | DT_NOPREFIX
                | match align {
                    TextAlign::Left => DT_LEFT,
                    TextAlign::Center => DT_CENTER,
                    TextAlign::Right => DT_RIGHT,
                };
            // 显式给长度，不依赖尾零。
            let n = (text_w.len() - 1) as i32;
            let ok = DrawTextW(dc, text_w.as_ptr(), n, &mut rc, flags) != 0;
            SelectObject(dc, old);
            DeleteObject(hfont);
            ok
        }
    };
    if !drawn {
        return false;
    }

    // 按掩码合成（预乘 alpha）。
    let a_max = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let tw = target.width();
    let (sr, sg, sb) = (rgb.0 as f32, rgb.1 as f32, rgb.2 as f32);
    let mask_px = mask.pixels();
    let dst = target.pixels();
    for row in 0..rh {
        for col in 0..rw {
            let m = mask_px[(row * rw + col) as usize];
            // 白字：任一通道即覆盖率，取蓝通道足够。
            let cover = (m & 0xFF) as f32 / 255.0;
            if cover <= 0.004 {
                continue;
            }
            let a = cover * a_max;
            let di = ((y0 + row) * tw + (x0 + col)) as usize;
            let d = dst[di];
            let da = ((d >> 24) & 0xFF) as f32 / 255.0;
            let dr = ((d >> 16) & 0xFF) as f32;
            let dg = ((d >> 8) & 0xFF) as f32;
            let db = (d & 0xFF) as f32;
            let out_a = a + da * (1.0 - a);
            let out_r = sr * a + dr * (1.0 - a);
            let out_g = sg * a + dg * (1.0 - a);
            let out_b = sb * a + db * (1.0 - a);
            dst[di] = pack(out_a, out_r, out_g, out_b);
        }
    }
    true
}

fn pack(a: f32, r: f32, g: f32, b: f32) -> u32 {
    let q = |v: f32| -> u32 {
        if !v.is_finite() || v <= 0.0 {
            0
        } else if v >= 255.0 {
            255
        } else {
            v.round() as u32
        }
    };
    (q(a * 255.0) << 24) | (q(r) << 16) | (q(g) << 8) | q(b)
}

/// 这段文字的像素宽度（排版用，避免上层各写一套估算）。
pub fn measure_text_px(text: &str, font_px: i32, cjk: bool) -> i32 {
    // 中文全角 ≈ 1.0 em，拉丁 ≈ 0.55 em；只用于留白，不参与验收判据。
    let mut units = 0.0f32;
    for ch in text.chars() {
        let wide_ch = (ch as u32) > 0x2E80;
        units += if wide_ch { 1.0 } else { 0.55 };
    }
    let _ = cjk;
    (units * font_px as f32).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 预乘打包不越界() {
        let p = pack(1.0, 300.0, -5.0, 128.4);
        assert_eq!(p >> 24, 255);
        assert_eq!((p >> 16) & 0xFF, 255);
        assert_eq!((p >> 8) & 0xFF, 0);
        assert_eq!(p & 0xFF, 128);
    }

    #[test]
    fn 量宽中文比拉丁宽() {
        let cjk_w = measure_text_px("退出", 23, true);
        let latin_w = measure_text_px("OK", 23, false);
        assert!(cjk_w > latin_w, "cjk={cjk_w} latin={latin_w}");
    }
}
