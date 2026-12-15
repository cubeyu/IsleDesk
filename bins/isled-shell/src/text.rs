//! 文字光栅：GDI 画到 32bpp DIB，取覆盖率 alpha 做预乘混合。
//!
//! 做法（ spike 记录的口径）：
//! - `CreateFontW`，`ANTIALIASED_QUALITY`，**禁用 ClearType 子像素**（否则彩色描边）；
//! - `SetBkMode(TRANSPARENT)`，白字画到黑底 32bpp DIB；
//! - 覆盖率取 `max(r,g,b)/255`，再按目标色预乘源覆盖到主画布；
//! - 中文走 `Microsoft YaHei UI`，拉丁走 `Segoe UI`。
//!
//! 非 Windows 平台编译一个空实现，保证 `cargo test --workspace` 跨平台可跑。

use isle_core::paint::Rgba;

use crate::scene::{Align, TextSink};

#[cfg(windows)]
mod imp {
    use super::*;
    use core::ffi::c_void;
    use windows_sys::Win32::Foundation::SIZE;
    use windows_sys::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC,
        CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DeleteDC, DeleteObject, DIB_RGB_COLORS,
        ExtTextOutW, GetTextExtentPoint32W, HBITMAP, HDC, HFONT, HGDIOBJ, SelectObject,
        SetBkMode, SetTextColor, TRANSPARENT,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0u16]).collect()
    }

    fn is_cjk(s: &str) -> bool {
        s.chars()
            .find(|c| !c.is_ascii())
            .map(|c| (0x3000..=0x9FFF).contains(&(c as u32)))
            .unwrap_or(false)
    }

    fn face_name(s: &str) -> Vec<u16> {
        let name = if is_cjk(s) { "Microsoft YaHei UI" } else { "Segoe UI" };
        wide(name)
    }

    /// 一次性字体 + 内存 DC 句柄，随用随建随销。
    struct FontDc {
        hdc: HDC,
        font: HFONT,
        old: HGDIOBJ,
    }

    impl FontDc {
        fn new(size_px: i32, text: &str) -> Option<Self> {
            unsafe {
                let hdc = CreateCompatibleDC(std::ptr::null_mut());
                if hdc.is_null() {
                    return None;
                }
                let face = face_name(text);
                let font = CreateFontW(
                    -size_px,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    ANTIALIASED_QUALITY as u32,
                    0,
                    face.as_ptr(),
                );
                if font.is_null() {
                    let _ = DeleteDC(hdc);
                    return None;
                }
                let old = SelectObject(hdc, font as HGDIOBJ);
                Some(Self { hdc, font, old })
            }
        }
    }

    impl Drop for FontDc {
        fn drop(&mut self) {
            unsafe {
                let _ = SelectObject(self.hdc, self.old);
                let _ = DeleteObject(self.font as HGDIOBJ);
                let _ = DeleteDC(self.hdc);
            }
        }
    }

    pub struct GdiSink;

    impl GdiSink {
        fn measure_raw(&self, text: &str, size_px: i32) -> (i32, i32) {
            let Some(fd) = FontDc::new(size_px, text) else {
                return (size_px * text.len() as i32, size_px);
            };
            let w = wide(text);
            let mut size = SIZE { cx: 0, cy: 0 };
            unsafe {
                GetTextExtentPoint32W(fd.hdc, w.as_ptr(), (w.len() - 1) as i32, &mut size);
            }
            (size.cx.max(1), size.cy.max(1))
        }
    }

    impl TextSink for GdiSink {
        fn measure(&mut self, text: &str, size_px: i32) -> (i32, i32) {
            self.measure_raw(text, size_px)
        }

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
        ) {
            let (tw, th) = self.measure_raw(text, size_px);
            let pad = size_px;
            let dib_w = tw + pad * 2;
            let dib_h = th + pad * 2;
            if dib_w <= 0 || dib_h <= 0 {
                return;
            }

            let Some(fd) = FontDc::new(size_px, text) else { return };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let header = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dib_w,
                biHeight: -dib_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let bmi = BITMAPINFO { bmiHeader: header, bmiColors: [Default::default(); 1] };
            let bmp: HBITMAP = unsafe {
                CreateDIBSection(fd.hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0)
            };
            if bmp.is_null() || bits.is_null() {
                return;
            }
            let old: HGDIOBJ = unsafe { SelectObject(fd.hdc, bmp as HGDIOBJ) };

            let glyph =
                unsafe { std::slice::from_raw_parts_mut(bits as *mut u32, (dib_w * dib_h) as usize) };
            for p in glyph.iter_mut() {
                *p = 0;
            }
            unsafe {
                SetBkMode(fd.hdc, TRANSPARENT as i32);
                // 白字黑底：覆盖率取灰度。
                SetTextColor(fd.hdc, 0x00FFFFFF);
                let wstr = wide(text);
                ExtTextOutW(
                    fd.hdc,
                    pad,
                    pad,
                    0,
                    std::ptr::null(),
                    wstr.as_ptr(),
                    (wstr.len() - 1) as u32,
                    std::ptr::null(),
                );
            }

            let origin_x = match align {
                Align::Left => x,
                Align::Center => x - tw / 2,
                Align::Right => x - tw,
            };

            // 覆盖率 = max(r,g,b)/255；按目标色预乘源覆盖到主画布。
            for gy in 0..dib_h {
                for gx in 0..dib_w {
                    let p = glyph[gy as usize * dib_w as usize + gx as usize];
                    let r = ((p >> 16) & 0xFF) as f32;
                    let g = ((p >> 8) & 0xFF) as f32;
                    let b = (p & 0xFF) as f32;
                    let cov = (r.max(g).max(b) / 255.0).clamp(0.0, 1.0);
                    if cov <= 0.003 {
                        continue;
                    }
                    // SVG 的 y 是基线；GDI 给的是字格顶边，按 0.78em 抬回基线。
                    let ascent = (size_px as f32 * 0.78).round() as i32;
                    let dx = origin_x + gx - pad;
                    let dy = y - ascent + gy - pad;
                    if dx < 0 || dy < 0 || dx >= w || dy >= h {
                        continue;
                    }
                    let idx = (dy * w + dx) as usize;
                    let dst = canvas[idx];
                    let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
                    let inv = 1.0 - cov;
                    let sr = color.r * cov;
                    let sg = color.g * cov;
                    let sb = color.b * cov;
                    let db = (dst & 0xFF) as f32;
                    let dg = ((dst >> 8) & 0xFF) as f32;
                    let dr = ((dst >> 16) & 0xFF) as f32;
                    let na = cov + da * inv;
                    canvas[idx] = ((sb + db * inv).clamp(0.0, 255.0) as u32)
                        | (((sg + dg * inv).clamp(0.0, 255.0) as u32) << 8)
                        | (((sr + dr * inv).clamp(0.0, 255.0) as u32) << 16)
                        | ((na * 255.0).clamp(0.0, 255.0) as u32) << 24;
                }
            }

            unsafe {
                let _ = SelectObject(fd.hdc, old);
                let _ = DeleteObject(bmp as HGDIOBJ);
            }
        }
    }
}

/// 跨平台文字槽：Windows 走 GDI，其余平台空实现。
#[cfg(windows)]
pub type Sink = imp::GdiSink;
#[cfg(not(windows))]
pub struct Sink;

#[cfg(not(windows))]
impl TextSink for Sink {
    fn measure(&mut self, text: &str, size_px: i32) -> (i32, i32) {
        (text.len() as i32 * size_px * 3 / 4, size_px)
    }
    fn draw(
        &mut self,
        _canvas: &mut [u32],
        _w: i32,
        _h: i32,
        _x: i32,
        _y: i32,
        _text: &str,
        _size_px: i32,
        _color: Rgba,
        _align: Align,
    ) {
    }
}

#[cfg(windows)]
impl Default for imp::GdiSink {
    fn default() -> Self {
        Self
    }
}
