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

use core::cell::RefCell;

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetTextExtentPoint32W,
    SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, FF_DONTCARE, HDC, HGDIOBJ, OUT_TT_PRECIS, TRANSPARENT,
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

/// 这段文字是否该走中文字体（含任何 `> 0x2E80` 的字符）。
pub fn is_wide_text(text: &str) -> bool {
    text.chars().any(|c| (c as u32) > 0x2E80)
}

/// 建一个与 [`draw_text`] 用同一组字高 / 字体族（[`TextStyle`] 的 `font_px` / `cjk`）的字体。
///
/// 度量与绘制必须共用这一份：否则「量出来的宽」和「画出来的宽」会悄悄分叉，
/// 字要么被裁一截、要么右边空一大片。
fn create_font(font_px: i32, cjk: bool) -> HGDIOBJ {
    let face = if cjk { FACE_CJK } else { FACE_LATIN };
    let face_w = wide(face);
    // windows-sys 0.101 里 `CreateFontW` 的字体属性全按 `u32` 收（`FONT_CHARSET` 等别名是 u8），
    // 这里显式加宽，别让它报 E0308。
    unsafe {
        CreateFontW(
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
        )
    }
}

/// 一次落字的样式：字高像素、字色、整体不透明度（0..1）、对齐、字体族。
///
/// 这五项在调用点几乎都是常量字面量，拼进参数表会把 `draw_text` 顶到 11 参
/// （`clippy::too_many_arguments` 8 参起报）。几何 `(x, y, w, h)` **刻意不收**：
/// 各表面的矩形来自不同来源（`BarGeom` 派生值 / `isle_core::layout::Rect` /
/// `Geom::title_rect`），收成结构体就得先裁决用哪一套 `Rect`，那条历史不在本次范围内。
pub struct TextStyle {
    /// 字高（像素）。DPI 换算由调用方做完，这里不再乘。
    pub font_px: i32,
    /// 字色（`R, G, B`），合成时按 `alpha` 预乘。
    pub rgb: (u8, u8, u8),
    /// 整体不透明度（0..1）；非有限值按 1.0 处理。
    pub alpha: f32,
    /// 水平对齐。
    pub align: TextAlign,
    /// `true` 走中文字体族（`Microsoft YaHei UI`），`false` 走拉丁（`Segoe UI`）。
    pub cjk: bool,
}

/// 把 `text` 画进 `target` 的 `(x, y, w, h)` 矩形，样式见 [`TextStyle`]。
/// 返回是否真的画上了（字体建不出来 / 矩形为空给 `false`）。
pub fn draw_text(
    target: &mut Dib,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    style: &TextStyle,
) -> bool {
    if text.is_empty() || style.font_px <= 0 || w <= 0 || h <= 0 {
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

    let mut text_w: Vec<u16> = text.encode_utf16().collect();
    text_w.push(0);

    let drawn = unsafe {
        let dc = mask.hdc() as HDC;
        let hfont = create_font(style.font_px, style.cjk);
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
                | match style.align {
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
    let a_max = if style.alpha.is_finite() {
        style.alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let tw = target.width();
    let (sr, sg, sb) = (style.rgb.0 as f32, style.rgb.1 as f32, style.rgb.2 as f32);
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

/// GDI 真度量：`GetTextExtentPoint32W`，实现 [`isle_core::textfit::Measurer`]。
///
/// 为什么不拿 [`measure_text_px`] 凑合：那是按字符分箱的**估算**（拉丁 0.55 em / CJK 1.0 em），
/// 顶栏 / 舞台留白够用，但岛上的读数要顶到电池图标边上，估宽错 2 px 就是「字压到图形上」或
/// 「和图标之间空一道缝」。真度量直接问 GDI：字体由 [`create_font`] 建，字高与字体族取的是
/// [`TextStyle`] 里同样那两个字段，所以**量出来的宽 = 画出来的宽**。
///
/// 成本控制：一张内存 DC + 按（字号, 中文字体?）缓存的 `HFONT`，量一条文本只是一次
/// `SelectObject` + `GetTextExtentPoint32W`。句柄是 `*mut c_void`（不是 `Send`），
/// 所以这个类型只能在建它的那个线程用 —— 岛是单线程（消息泵线程）窗口，正好。
///
/// 字号一栏**收的是像素**：DPI 换算在调用方（`island_content::px`）做完，这里不再乘。
pub struct GdiMeasurer {
    dc: HDC,
    /// （字号, 走中文字体?）→ `HFONT`。字体只建一次，之后反复选。
    fonts: RefCell<Vec<((i32, bool), HGDIOBJ)>>,
}

impl GdiMeasurer {
    /// 建一张与屏幕兼容的内存 DC。`None` 表示 GDI 不给 DC（缺资源），调用方退到估算。
    pub fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(core::ptr::null_mut()) };
        if dc.is_null() {
            return None;
        }
        Some(Self {
            dc,
            fonts: RefCell::new(Vec::new()),
        })
    }

    fn font(&self, font_px: i32, cjk: bool) -> Option<HGDIOBJ> {
        let key = (font_px, cjk);
        if let Some((_, h)) = self.fonts.borrow().iter().find(|(k, _)| *k == key) {
            return Some(*h);
        }
        let hfont = create_font(font_px, cjk);
        if hfont.is_null() {
            return None;
        }
        self.fonts.borrow_mut().push((key, hfont));
        Some(hfont)
    }

    /// 文本宽度（像素）。空串 / 字号非正 / GDI 调用失败给 `0`（上层据此当「量不出」）。
    pub fn measure(&self, text: &str, font_px: i32, cjk: bool) -> i32 {
        if text.is_empty() || font_px <= 0 {
            return 0;
        }
        let Some(hfont) = self.font(font_px, cjk) else {
            return 0;
        };
        let text_w: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE { cx: 0, cy: 0 };
        let ok = unsafe {
            let old: HGDIOBJ = SelectObject(self.dc, hfont);
            let ok =
                GetTextExtentPoint32W(self.dc, text_w.as_ptr(), text_w.len() as i32, &mut size);
            SelectObject(self.dc, old);
            ok
        };
        if ok == 0 {
            0
        } else {
            size.cx.max(0)
        }
    }
}

impl Drop for GdiMeasurer {
    fn drop(&mut self) {
        unsafe {
            for (_, h) in self.fonts.borrow().iter() {
                DeleteObject(*h);
            }
            DeleteDC(self.dc);
        }
    }
}

impl isle_core::textfit::Measurer for GdiMeasurer {
    fn width_px(&self, text: &str, font_px: i32) -> i32 {
        self.measure(text, font_px, is_wide_text(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isle_core::textfit::Measurer;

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

    #[test]
    fn gdi_度量器给正宽且宽文更宽() {
        let Some(m) = GdiMeasurer::new() else {
            panic!("CreateCompatibleDC 失败");
        };
        let two = m.measure("82", 20, false);
        let four = m.measure("8282", 20, false);
        let cjk = m.measure("电量", 17, true);
        let latin = m.measure("ab", 17, false);
        assert!(two > 0, "两位数字宽 {two} 应大于 0");
        assert!(four > two, "四位数 {four} 应宽于两位数 {two}");
        assert!(cjk > latin, "中文 {cjk} 应宽于等字数的拉丁 {latin}");
        // 空串不算宽：布局里 0 表示「没有这段字」。
        assert_eq!(m.measure("", 20, false), 0);
        // 同一个度量器反复量：字体是缓存的，结果不能漂。
        assert_eq!(m.measure("82", 20, false), two);
    }

    #[test]
    fn gdi_度量器满足_fit_with_契约() {
        let Some(m) = GdiMeasurer::new() else {
            panic!("CreateCompatibleDC 失败");
        };
        for max in [40, 58, 72, 96] {
            let f = isle_core::textfit::fit_with(&m, "正在播放一首很长很长的歌", max, 20);
            let w = m.width_px(&f.text, 20);
            assert!(
                w <= max,
                "max={max} 时 fit_with 给出 {:?} 宽 {w}，越界了",
                f.text
            );
            assert!(!f.text.is_empty(), "max={max} 时不该截成空串");
        }
    }
}
