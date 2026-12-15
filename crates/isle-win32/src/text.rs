//! 纯软件文字光栅（GDI 出字，alpha 覆盖率提取，预乘进我们自己的画布）。
//!
//! 背景：整仓此前没有任何文字绘制代码。顶栏菜单、时钟、Dock 标签、访达窗口都需要字，
//! 而 `UpdateLayeredWindow` 分层窗口拿不到 GDI 的字体平滑，所以走固定路线：
//!
//! 1. `CreateFontW`（`ANTIALIASED_QUALITY`，**禁用 ClearType 子像素**，否则边缘出现
//!    彩色描边）+ `SetBkMode(TRANSPARENT)`；
//! 2. 白字画到一张黑底 32bpp DIB；
//! 3. 取 `max(r,g,b)/255` 当覆盖率 alpha，按目标色做预乘混合；
//! 4. 中文走 `Microsoft YaHei UI`，拉丁 / 数字走 `Segoe UI`，按字符分段排版。
//!
//! 本模块只在 Windows 编译（`#![cfg(windows)]` 在 crate 级）。

use core::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GetDC,
    GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, DEFAULT_CHARSET, DIB_RGB_COLORS,
    FW_BOLD, FW_NORMAL, HBITMAP, HFONT, RGBQUAD, TRANSPARENT,
};

/// 一张光栅化好的文字精灵：预乘 BGRA，行优先。
#[derive(Clone, Debug)]
pub struct TextSprite {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

const PAD: i32 = 2;

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3000..=0x303F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xFF00..=0xFFEF | 0x2014 | 0x2018 | 0x2019 | 0x201C | 0x201D
    )
}

#[derive(Clone, Copy)]
enum Face {
    YaHei,
    Segoe,
}

const SEGOE_FACE: [u16; 32] = {
    let mut arr = [0u16; 32];
    let bytes = "Segoe UI";
    let mut i = 0;
    while i < bytes.len() {
        arr[i] = bytes.as_bytes()[i] as u16;
        i += 1;
    }
    arr
};

const YAHEI_FACE: [u16; 32] = {
    let mut arr = [0u16; 32];
    let bytes = "Microsoft YaHei UI";
    let mut i = 0;
    while i < bytes.len() {
        arr[i] = bytes.as_bytes()[i] as u16;
        i += 1;
    }
    arr
};

fn face_name(face: Face) -> &'static [u16; 32] {
    match face {
        Face::YaHei => &YAHEI_FACE,
        Face::Segoe => &SEGOE_FACE,
    }
}

fn create_font(face: Face, font_px: i32, bold: bool) -> HFONT {
    let weight = (if bold { FW_BOLD } else { FW_NORMAL }) as i32;
    // lfHeight 取负值：按字符高度（em）指定，正字号在 150% 缩放下才对得上。
    unsafe {
        CreateFontW(
            -font_px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            face_name(face).as_ptr(),
        )
    }
}

/// 把字符串切成同字体的连续段：`(face, utf16)`。
fn split_runs(text: &str) -> Vec<(Face, Vec<u16>)> {
    let mut runs: Vec<(Face, Vec<u16>)> = Vec::new();
    for ch in text.chars() {
        let face = if is_cjk(ch) { Face::YaHei } else { Face::Segoe };
        let push = match runs.last() {
            Some((last, _)) => match (last, &face) {
                (Face::YaHei, Face::YaHei) => false,
                (Face::Segoe, Face::Segoe) => false,
                _ => true,
            },
            None => true,
        };
        if push {
            runs.push((face, Vec::new()));
        }
        let run = runs.last_mut().expect("just pushed");
        let mut code = [0u16; 2];
        let len = ch.encode_utf16(&mut code).len();
        run.1.extend_from_slice(&code[..len]);
    }
    runs
}

/// 测量一段文字在指定字号下的宽高（物理像素）。
pub fn measure(text: &str, font_px: i32, bold: bool) -> (i32, i32) {
    unsafe {
        let screen = GetDC(ptr::null_mut());
        if screen.is_null() {
            return (0, font_px);
        }
        let mem = CreateCompatibleDC(screen);
        ReleaseDC(ptr::null_mut(), screen);
        if mem.is_null() {
            return (0, font_px);
        }
        let mut total_w = 0i32;
        let mut max_h = font_px;
        for (face, utf16) in split_runs(text) {
            let font = create_font(face, font_px, bold);
            let old = SelectObject(mem, font);
            let mut size = SIZE { cx: 0, cy: 0 };
            let ok = GetTextExtentPoint32W(
                mem,
                utf16.as_ptr(),
                utf16.len() as i32,
                &mut size,
            );
            SelectObject(mem, old);
            DeleteObject(font);
            if ok != 0 {
                total_w += size.cx;
                max_h = max_h.max(size.cy);
            }
        }
        DeleteDC(mem);
        (total_w, max_h)
    }
}

/// 光栅化文字。`color` 为目标 RGB（直通），`alpha` 为整体不透明度 0..1。
///
/// 失败（GDI 拿不到 DC / 位图）时返回 `None`，上层用占位块兜底。
pub fn rasterize(
    text: &str,
    font_px: i32,
    bold: bool,
    color: (u8, u8, u8),
    alpha: f32,
) -> Option<TextSprite> {
    if text.is_empty() || font_px <= 0 {
        return None;
    }
    let runs = split_runs(text);
    unsafe {
        let screen = GetDC(ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        ReleaseDC(ptr::null_mut(), screen);
        if mem.is_null() {
            return None;
        }

        // 先量总宽高。
        let mut total_w = 0i32;
        let mut max_h = font_px;
        let mut run_sizes: Vec<(i32, i32)> = Vec::with_capacity(runs.len());
        for (face, utf16) in &runs {
            let font = create_font(*face, font_px, bold);
            let old = SelectObject(mem, font);
            let mut size = SIZE { cx: 0, cy: 0 };
            let ok = GetTextExtentPoint32W(mem, utf16.as_ptr(), utf16.len() as i32, &mut size);
            SelectObject(mem, old);
            DeleteObject(font);
            if ok == 0 {
                size.cx = 0;
                size.cy = font_px;
            }
            total_w += size.cx;
            max_h = max_h.max(size.cy);
            run_sizes.push((size.cx, size.cy));
        }

        let w = total_w + 2 * PAD;
        let h = max_h + 2 * PAD;
        if w <= 0 || h <= 0 {
            DeleteDC(mem);
            return None;
        }

        let header = BITMAPINFOHEADER {
            biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // 顶朝下
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let bmi = BITMAPINFO {
            bmiHeader: header,
            bmiColors: [RGBQUAD::default(); 1],
        };
        let mut bits: *mut c_void = ptr::null_mut();
        let bmp: HBITMAP = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(mem);
            return None;
        }
        let old_bmp = SelectObject(mem, bmp);

        // 黑底（白字靠亮度提取覆盖率）。
        let dst = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        for p in dst.iter_mut() {
            *p = 0;
        }

        SetBkMode(mem, TRANSPARENT as i32);
        SetTextColor(mem, 0x00FF_FFFF); // 白（BGRA 字面值）

        let mut x = PAD;
        for ((face, utf16), (rw, rh)) in runs.iter().zip(run_sizes.iter()) {
            let font = create_font(*face, font_px, bold);
            let old = SelectObject(mem, font);
            // 垂直方向按字号基线对齐：略往上抬 pad，避免下沿被切。
            let _ = rh;
            let _ = TextOutW(mem, x, PAD, utf16.as_ptr(), utf16.len() as i32);
            x += rw;
            SelectObject(mem, old);
            DeleteObject(font);
        }

        // 亮度 → 覆盖率 → 目标色预乘。
        let (cr, cg, cb) = color;
        let a_scale = alpha.clamp(0.0, 1.0);
        let mut px = Vec::with_capacity((w * h) as usize);
        for p in dst.iter() {
            let b = (p & 0xFF) as f32;
            let g = ((p >> 8) & 0xFF) as f32;
            let r = ((p >> 16) & 0xFF) as f32;
            let cov = (b.max(g).max(r) / 255.0) * a_scale;
            if cov <= 0.003 {
                px.push(0);
            } else {
                let a = (cov * 255.0).round() as u32;
                let pr = (cr as f32 * cov).round() as u32;
                let pg = (cg as f32 * cov).round() as u32;
                let pb = (cb as f32 * cov).round() as u32;
                px.push((a << 24) | (pr << 16) | (pg << 8) | pb);
            }
        }

        SelectObject(mem, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem);
        Some(TextSprite { w, h, px })
    }
}

/// 便捷封装：量一段文字宽度（物理像素），供布局预留空间。
pub fn text_width(text: &str, font_px: i32, bold: bool) -> i32 {
    measure(text, font_px, bold).0
}
