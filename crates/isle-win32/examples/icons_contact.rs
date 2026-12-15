//! 临时审计工具：把 [`isle_win32::appicons::builtin_apps`] 全部条目拼成 contact sheet。
//!
//! 用法：`cargo +stable-x86_64-pc-windows-gnu run -p isle-win32 --example icons_contact`
//! 出图到 `docs/mvp/icons-contact.png`。本工具不进 release 运行路径，只用于人工目检。

use core::ffi::c_void;
use std::path::PathBuf;

use isle_core::png;
use isle_win32::appicons::{self, IconBitmap};

use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DeleteDC, DeleteObject, DIB_RGB_COLORS,
    ExtTextOutW, HBITMAP, HDC, HFONT, HGDIOBJ, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

const COLS: i32 = 8;
const CELL: i32 = 90;
const LABEL: i32 = 20;
const ICON_PX: i32 = 64;
/// 深灰底：便于目检白边 / 全黑块。
const BG: u32 = 0xFF1E_2228;

fn main() {
    let apps = appicons::builtin_apps();
    let rows = (apps.len() as i32 + COLS - 1) / COLS;
    let w = COLS * CELL;
    let h = rows * (CELL + LABEL);
    let mut canvas = vec![BG; (w * h) as usize];

    let mut ok = 0usize;
    let mut fallback = 0usize;
    let mut black = 0usize;

    for (i, entry) in apps.iter().enumerate() {
        let col = i as i32 % COLS;
        let row = i as i32 / COLS;
        let cx = col * CELL;
        let cy = row * (CELL + LABEL);

        match appicons::app_icon(entry.key, ICON_PX) {
            Some(bmp) => {
                if is_black_block(&bmp) {
                    black += 1;
                } else {
                    ok += 1;
                }
                paste(&mut canvas, w, &bmp, cx + (CELL - ICON_PX) / 2, cy + (CELL - ICON_PX) / 2);
            }
            None => fallback += 1,
        }
        draw_text(
            &mut canvas,
            w,
            h,
            cx + 4,
            cy + CELL + 2,
            entry.name,
            13,
        );
    }

    // 逐键落盘单图 + 清单，便于定位错位 / 兜底项（审计用，不进 release 路径）。
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/mvp/sheet");
    std::fs::create_dir_all(&dir).expect("建 sheet 目录");
    let mut manifest = String::from("key\tname\tsource\tresolved\tw\th\n");
    for entry in apps.iter() {
        let bmp = appicons::app_icon(entry.key, ICON_PX);
        let source = match entry.source {
            isle_win32::appicons::IconSource::Dll { dll, index } => format!("dll:{dll}#{index}"),
            isle_win32::appicons::IconSource::Exe { path } => format!("exe:{path}"),
            isle_win32::appicons::IconSource::File { name } => format!("file:{name}"),
        };
        match &bmp {
            Some(b) => {
                let file = dir.join(format!("{}.png", entry.key));
                std::fs::write(&file, png::encode_bgra(&b.px, b.w as usize, b.h as usize))
                    .expect("写单图");
                manifest.push_str(&format!("{}\t{}\t{}\ttrue\t{}\t{}\n", entry.key, entry.name, source, b.w, b.h));
            }
            None => manifest.push_str(&format!("{}\t{}\t{}\tfalse\t0\t0\n", entry.key, entry.name, source)),
        }
    }
    std::fs::write(dir.join("manifest.tsv"), manifest).expect("写清单");

    let png_bytes = png::encode_bgra(&canvas, w as usize, h as usize);
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/mvp/icons-contact.png");
    std::fs::create_dir_all(out.parent().expect("父目录")).expect("建 docs/mvp");
    std::fs::write(&out, png_bytes).expect("写 contact sheet");

    println!("apps={} ok={} fallback={fallback} black={black}", apps.len(), ok);
    println!("sheet={}", out.display());
}

/// 把图标贴到画布居中（图标帧已是 `ICON_PX` 方形）。
fn paste(canvas: &mut [u32], w: i32, bmp: &IconBitmap, x: i32, y: i32) {
    for row in 0..bmp.h {
        for col in 0..bmp.w {
            let dx = x + col;
            let dy = y + row;
            if dx < 0 || dy < 0 || dx >= w || dy >= bmp.h + y {
                continue;
            }
            let idx = (dy * w + dx) as usize;
            canvas[idx] = bmp.px[(row * bmp.w + col) as usize];
        }
    }
}

/// 全黑块判定：不透明像素里近黑（亮度 < 16）占比超过 80%。
fn is_black_block(bmp: &IconBitmap) -> bool {
    let mut opaque = 0usize;
    let mut dark = 0usize;
    for p in &bmp.px {
        let a = (p >> 24) & 0xFF;
        if a == 0 {
            continue;
        }
        opaque += 1;
        let r = (p >> 16) & 0xFF;
        let g = (p >> 8) & 0xFF;
        let b = p & 0xFF;
        let luminance = (r + g + b) / 3;
        if luminance < 16 {
            dark += 1;
        }
    }
    opaque > 0 && dark * 5 >= opaque * 4
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is_cjk(s: &str) -> bool {
    s.chars()
        .find(|c| !c.is_ascii())
        .map(|c| (0x3000..=0x9FFF).contains(&(c as u32)))
        .unwrap_or(false)
}

/// 白字 GDI 渲染到 32bpp DIB，按覆盖率预乘源覆盖到主画布。
fn draw_text(
    canvas: &mut [u32],
    w: i32,
    h: i32,
    x: i32,
    y: i32,
    text: &str,
    size_px: i32,
) {
    unsafe {
        let dc: HDC = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return;
        }
        let face = wide(if is_cjk(text) { "Microsoft YaHei UI" } else { "Segoe UI" });
        let font: HFONT = CreateFontW(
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
            let _ = DeleteDC(dc);
            return;
        }
        let old_font: HGDIOBJ = SelectObject(dc, font as HGDIOBJ);

        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB as u32,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let bmi = BITMAPINFO {
            bmiHeader: header,
            bmiColors: [Default::default(); 1],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp: HBITMAP = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            let _ = SelectObject(dc, old_font);
            let _ = DeleteObject(font as HGDIOBJ);
            let _ = DeleteDC(dc);
            return;
        }
        let old_bmp: HGDIOBJ = SelectObject(dc, bmp as HGDIOBJ);

        let glyph = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        for p in glyph.iter_mut() {
            *p = 0;
        }
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FFFFFF);
        let wstr = wide(text);
        ExtTextOutW(
            dc,
            x,
            y,
            0,
            std::ptr::null(),
            wstr.as_ptr(),
            (wstr.len() - 1) as u32,
            std::ptr::null(),
        );

        let ink = 0.92f32;
        for gy in 0..h {
            for gx in 0..w {
                let p = glyph[(gy * w + gx) as usize];
                let r = ((p >> 16) & 0xFF) as f32;
                let g = ((p >> 8) & 0xFF) as f32;
                let b = (p & 0xFF) as f32;
                let cov = r.max(g).max(b) / 255.0;
                if cov <= 0.003 {
                    continue;
                }
                let idx = (gy * w + gx) as usize;
                let dst = canvas[idx];
                let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
                let inv = 1.0 - cov;
                let dr = ((dst >> 16) & 0xFF) as f32;
                let dg = ((dst >> 8) & 0xFF) as f32;
                let db = (dst & 0xFF) as f32;
                let nr = (255.0 * ink * cov + dr * inv).clamp(0.0, 255.0) as u32;
                let ng = (255.0 * ink * cov + dg * inv).clamp(0.0, 255.0) as u32;
                let nb = (255.0 * ink * cov + db * inv).clamp(0.0, 255.0) as u32;
                let na = (cov + da * inv).clamp(0.0, 1.0);
                canvas[idx] = ((na * 255.0).clamp(0.0, 255.0) as u32) << 24 | nr << 16 | ng << 8 | nb;
            }
        }

        let _ = SelectObject(dc, old_bmp);
        let _ = DeleteObject(bmp as HGDIOBJ);
        let _ = SelectObject(dc, old_font);
        let _ = DeleteObject(font as HGDIOBJ);
        let _ = DeleteDC(dc);
    }
}
