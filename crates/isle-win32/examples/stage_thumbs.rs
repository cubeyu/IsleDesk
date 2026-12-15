//! 台前调度真窗口缩略图验收样张。
//!
//! 跑法（仓库根目录）：
//! ```
//! cargo +stable-x86_64-pc-windows-gnu run --release -p isle-win32 --example stage_thumbs
//! ```
//! 枚举当前真实窗口 → 对前 6 个抓 300×190 缩略图 → 拼一张 contact sheet：
//! 每格 300×190 画面 + 标题条，落盘 `docs/mvp/stage-thumbs.png`。
//!
//! 目检口径：没有黑块 / 没有拉伸变形 / 没有把 Shell 自己的表面抓进来。

use core::ffi::c_void;
use std::path::PathBuf;

use isle_core::png;
use isle_win32::wincap::{capture_thumbnail, list_stage_windows};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DIB_RGB_COLORS, DEFAULT_CHARSET,
    ETO_CLIPPED, ExtTextOutW, HBITMAP, HDC, HFONT, HGDIOBJ, RGBQUAD, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};

const CELL_W: i32 = 300;
const CELL_H: i32 = 190;
const LABEL_H: i32 = 28;
const COLS: i32 = 3;
const ROWS: i32 = 2;
const GAP: i32 = 14;
const MARGIN: i32 = 18;
const MAX_SHOWN: usize = 6;

const BG: u32 = 0xFF_1E_1E_24;
const BORDER: u32 = 0xFF_34_34_3E;
const PLACEHOLDER: u32 = 0xFF_3A_3A_44;
const LABEL_COLOR: u32 = 0xFF_EE_EE_EE;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0u16]).collect()
}

fn sheet_size() -> (i32, i32) {
    let w = MARGIN * 2 + COLS * CELL_W + (COLS - 1) * GAP;
    let h = MARGIN * 2 + ROWS * (CELL_H + LABEL_H) + (ROWS - 1) * GAP;
    (w, h)
}

struct Sheet {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Sheet {
    fn new(w: i32, h: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let header = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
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
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(
                dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            Some(Self {
                dc,
                bmp,
                old,
                bits: bits as *mut u32,
                w,
                h,
            })
        }
    }

    fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        for row in y..y + h {
            let start = (row * self.w + x) as usize;
            let end = start + w as usize;
            self.pixels_mut()[start..end].fill(color);
        }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    fn blit_thumb(&mut self, cell_x: i32, cell_y: i32, thumb: &[u32]) {
        for row in 0..CELL_H {
            let src_start = (row * CELL_W) as usize;
            let dst_start = ((cell_y + row) * self.w + cell_x) as usize;
            self.pixels_mut()[dst_start..dst_start + CELL_W as usize]
                .copy_from_slice(&thumb[src_start..src_start + CELL_W as usize]);
        }
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

fn cell_origin(index: usize) -> (i32, i32) {
    let col = (index % COLS as usize) as i32;
    let row = (index / COLS as usize) as i32;
    let x = MARGIN + col * (CELL_W + GAP);
    let y = MARGIN + row * (CELL_H + LABEL_H + GAP);
    (x, y)
}

fn truncate_label(title: &str, max_chars: usize) -> String {
    let mut chars: Vec<char> = title.chars().collect();
    if chars.len() > max_chars {
        chars.truncate(max_chars);
        chars.push('…');
    }
    chars.into_iter().collect()
}

fn main() {
    let out_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("docs/mvp/stage-thumbs.png"));

    let windows = list_stage_windows(MAX_SHOWN + 2);
    println!("枚举到 {} 个可进台前调度的窗口：", windows.len());
    let mut success = 0usize;
    let mut failed: Vec<(String, String)> = Vec::new();

    let (sheet_w, sheet_h) = sheet_size();
    let mut sheet = match Sheet::new(sheet_w, sheet_h) {
        Some(s) => s,
        None => {
            eprintln!("创建 sheet DIB 失败");
            std::process::exit(1);
        }
    };
    sheet.fill_rect(0, 0, sheet_w, sheet_h, BG);

    // 字体：中文走雅黑，拉丁走 Segoe UI；这里用雅黑一版通吃。
    let face = wide("Microsoft YaHei UI");
    let font: HFONT = unsafe {
        CreateFontW(
            -14,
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
        )
    };
    let old_font = if !font.is_null() {
        Some(unsafe { SelectObject(sheet.dc, font as HGDIOBJ) })
    } else {
        None
    };
    unsafe {
        SetBkMode(sheet.dc, TRANSPARENT as i32);
        SetTextColor(sheet.dc, LABEL_COLOR);
    }

    for (index, win) in windows.iter().take(MAX_SHOWN).enumerate() {
        let (x, y) = cell_origin(index);
        let label_y = y + CELL_H;

        let thumb = capture_thumbnail(win.hwnd, CELL_W, CELL_H);
        match thumb {
            Some(px) => {
                sheet.blit_thumb(x, y, &px);
                success += 1;
                println!(
                    "  [{:>2}] z={} pid={} exe={} 抓取成功  {}×{}  《{}》",
                    index,
                    win.z,
                    win.pid,
                    win.exe,
                    CELL_W,
                    CELL_H,
                    win.title
                );
            }
            None => {
                sheet.fill_rect(x, y, CELL_W, CELL_H, PLACEHOLDER);
                failed.push((win.exe.clone(), win.title.clone()));
                println!(
                    "  [{:>2}] z={} pid={} exe={} 抓取失败  《{}》",
                    index, win.z, win.pid, win.exe, win.title
                );
            }
        }

        // 边框 + 标题条文字。
        sheet.fill_rect(x, y + CELL_H, CELL_W, 2, BORDER);
        let label = truncate_label(&format!("{}. {}", win.z + 1, win.title), 38);
        let wide_label = wide(&label);
        let rect = RECT {
            left: x + 8,
            top: label_y + 6,
            right: x + CELL_W - 8,
            bottom: label_y + LABEL_H,
        };
        unsafe {
            ExtTextOutW(
                sheet.dc,
                x + 8,
                label_y + 5,
                ETO_CLIPPED,
                &rect,
                wide_label.as_ptr(),
                (wide_label.len() - 1) as u32,
                std::ptr::null(),
            );
        }
    }

    if let Some(old) = old_font {
        unsafe {
            SelectObject(sheet.dc, old);
            let _ = DeleteObject(font as HGDIOBJ);
        }
    }

    let bytes = png::encode_bgra(sheet.pixels(), sheet_w as usize, sheet_h as usize);
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).expect("建 docs/mvp 目录");
    }
    std::fs::write(&out_path, bytes).expect("写 contact sheet PNG");

    println!();
    println!("成功 {} / 失败 {} / 共 {} 格", success, failed.len(), success + failed.len());
    if !failed.is_empty() {
        println!("失败明细：");
        for (exe, title) in &failed {
            println!("  - {exe} 《{title}》");
        }
    }
    println!("contact sheet: {}", out_path.display());
}
