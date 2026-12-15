//! 从可执行文件提取真实图标并转 32 位 RGBA。
//!
//! 用途：Dock 底部图标格、舞台卡标题栏都要拿**真图标**，不再用几何示意块。
//!
//! 取图顺序（逐级降级，任何一步失败就退下一级）：
//! 1. `ExtractIconExW` 取 exe 自带的大图标（32×32，exe 内嵌多尺寸时取系统首选）；
//! 2. `SHGetFileInfoW(SHGFI_ICON | SHGFI_LARGEICON)` 取 32×32（老 exe / 系统 dll）；
//! 再把 HICON 用 `GetIconInfo` 拆成颜色位图 + 掩码，`GetDIBits` 读成 32bpp 顶朝下 BGRA，
//! 缺失 alpha 的图标用掩码补，最后双线性缩放到请求尺寸并转 RGBA。
//!
//! 本模块只做"取一张图"，不缓存（缓存由上层 `iconcache` / Dock 负责）。

use std::path::Path;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, ICONINFO, HICON,
};

/// 把可执行文件的图标转成 `size_px × size_px` 的 RGBA 像素（行优先，每像素 R,G,B,A）。
///
/// 返回 `(pixels, width, height)`；取不到图标返回 `None`（不 panic、不返回空图）。
pub fn icon_rgba(exe_path: &Path, size_px: u32) -> Option<(Vec<u8>, u32, u32)> {
    if size_px == 0 || size_px > 1024 {
        return None;
    }
    let path_wide = to_wide(exe_path.as_os_str().to_string_lossy().as_ref());

    // 1) 优先拿 jumbo（256）——现代图标才有这个尺寸，失败返回 0 个图标。
    let mut hicon: HICON = std::ptr::null_mut();
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        ExtractIconExW(
            path_wide.as_ptr(),
            0,
            &mut hicon,
            std::ptr::null_mut(),
            1,
        )
    };
    let _ = icon_id;
    let mut icon = if extracted > 0 && !hicon.is_null() {
        hicon
    } else {
        // 2) 退到 shell 的大图标（32×32）。
        let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            SHGetFileInfoW(
                path_wide.as_ptr(),
                0,
                &mut info,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if ok == 0 || info.hIcon.is_null() {
            return None;
        }
        info.hIcon
    };

    let raw = hicon_to_rgba(icon);
    unsafe { DestroyIcon(icon) };
    icon = std::ptr::null_mut();
    let _ = icon;

    let (pixels, w, h) = raw?;
    if w == size_px && h == size_px {
        return Some((pixels, w, h));
    }
    let scaled = resample_rgba(&pixels, w, h, size_px, size_px);
    Some((scaled, size_px, size_px))
}

/// HICON → (RGBA, w, h)。内部拆 `GetIconInfo` 的颜色位图，读不到就返回 `None`。
fn hicon_to_rgba(icon: HICON) -> Option<(Vec<u8>, u32, u32)> {
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    if unsafe { GetIconInfo(icon, &mut info) } == 0 {
        return None;
    }
    let color = info.hbmColor;
    let mask = info.hbmMask;

    let cleanup = |color: HGDIOBJ, mask: HGDIOBJ| unsafe {
        if !color.is_null() {
            DeleteObject(color);
        }
        if !mask.is_null() {
            DeleteObject(mask);
        }
    };

    if color.is_null() {
        // 单色图标：只有掩码，画成"前景黑 / 背景透明"已足够（极少见）。
        cleanup(color, mask);
        return None;
    }

    // 读位图尺寸。
    let mut bmp: BITMAP = unsafe { std::mem::zeroed() };
    let got = unsafe {
        GetObjectW(
            color,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bmp as *mut BITMAP as *mut core::ffi::c_void,
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        cleanup(color, mask);
        return None;
    }
    let (w, h) = (bmp.bmWidth as u32, bmp.bmHeight as u32);

    // 32bpp 顶朝下 BGRA。
    let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w as i32;
    bi.bmiHeader.biHeight = -(h as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    bi.bmiHeader.biSizeImage = w * h * 4;

    let mut buf = vec![0u8; (w * h * 4) as usize];
    let hdc = unsafe { GetDC(std::ptr::null_mut() as HWND) };
    if hdc.is_null() {
        cleanup(color, mask);
        return None;
    }
    let lines = unsafe {
        GetDIBits(
            hdc,
            color,
            0,
            h,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            &mut bi,
            DIB_RGB_COLORS,
        )
    };
    unsafe { ReleaseDC(std::ptr::null_mut() as HWND, hdc) };
    if lines == 0 {
        cleanup(color, mask);
        return None;
    }

    // alpha 全 0 说明这张图标没带 alpha 通道（老格式），用掩码补：掩码位 1 = 透明。
    let has_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
    let mask_bits = if has_alpha {
        None
    } else {
        read_mask_bits(mask, w, h)
    };

    let mut out = vec![0u8; (w * h * 4) as usize];
    for i in 0..(w * h) as usize {
        let b = buf[i * 4];
        let g = buf[i * 4 + 1];
        let r = buf[i * 4 + 2];
        let a = if has_alpha {
            buf[i * 4 + 3]
        } else {
            match &mask_bits {
                Some(bits) => {
                    if bits.get(i).copied().unwrap_or(true) {
                        0
                    } else {
                        255
                    }
                }
                None => 255,
            }
        };
        out[i * 4] = r;
        out[i * 4 + 1] = g;
        out[i * 4 + 2] = b;
        out[i * 4 + 3] = a;
    }

    cleanup(color, mask);
    Some((out, w, h))
}

/// 读 1bpp 掩码位图，返回逐像素 `true = 透明`。
fn read_mask_bits(mask: HGDIOBJ, w: u32, h: u32) -> Option<Vec<bool>> {
    if mask.is_null() {
        return None;
    }
    let mut bi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w as i32;
    bi.bmiHeader.biHeight = -(h as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 1;
    bi.bmiHeader.biCompression = BI_RGB;

    let stride = ((w + 31) / 32 * 4) as usize;
    let mut buf = vec![0u8; stride * h as usize];
    let hdc = unsafe { GetDC(std::ptr::null_mut() as HWND) };
    if hdc.is_null() {
        return None;
    }
    let lines = unsafe {
        GetDIBits(
            hdc,
            mask,
            0,
            h,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            &mut bi,
            DIB_RGB_COLORS,
        )
    };
    unsafe { ReleaseDC(std::ptr::null_mut() as HWND, hdc) };
    if lines == 0 {
        return None;
    }

    let mut bits = vec![false; (w * h) as usize];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let byte = buf[y * stride + x / 8];
            let bit = (byte >> (7 - (x % 8))) & 1;
            bits[y * w as usize + x] = bit == 1;
        }
    }
    Some(bits)
}

/// 面积平均（box filter）缩放 RGBA；alpha 按预乘加权，避免边缘发灰。
pub fn resample_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    for dy in 0..dh {
        let y0 = (dy as u64 * sh as u64 / dh as u64) as u32;
        let y1 = (((dy + 1) as u64 * sh as u64 + dh as u64 - 1) / dh as u64).min(sh as u64) as u32;
        for dx in 0..dw {
            let x0 = (dx as u64 * sw as u64 / dw as u64) as u32;
            let x1 =
                (((dx + 1) as u64 * sw as u64 + dw as u64 - 1) / dw as u64).min(sw as u64) as u32;
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1.max(y0 + 1).min(sh) {
                for x in x0..x1.max(x0 + 1).min(sw) {
                    let i = ((y * sw + x) * 4) as usize;
                    let pa = src[i + 3] as u64;
                    r += src[i] as u64 * pa;
                    g += src[i + 1] as u64 * pa;
                    b += src[i + 2] as u64 * pa;
                    a += pa;
                    n += 1;
                }
            }
            let o = ((dy * dw + dx) * 4) as usize;
            if a > 0 {
                out[o] = (r / a) as u8;
                out[o + 1] = (g / a) as u8;
                out[o + 2] = (b / a) as u8;
                out[o + 3] = (a / n.max(1)) as u8;
            }
        }
    }
    out
}

/// RGBA → PNG（自测导出用；只用 stored deflate 块，不引第三方编码库）。
pub fn write_png(
    path: &Path,
    rgba: &[u8],
    w: u32,
    h: u32,
) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity((h as usize) * (1 + w as usize * 4));
    for y in 0..h as usize {
        raw.push(0); // 过滤类型 0（None）
        let start = y * w as usize * 4;
        raw.extend_from_slice(&rgba[start..start + w as usize * 4]);
    }

    let mut zlib = vec![0x78, 0x01];
    zlib.extend_from_slice(&stored_deflate(&raw));
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 bit, RGBA, deflate, 无滤波, 非隔行
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png)
}

fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = Vec::with_capacity(4 + data.len());
    body.extend_from_slice(kind);
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// 无压缩 deflate（BTYPE=00）：每块最多 65535 字节。
fn stored_deflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65535 * 5 + 5);
    let mut offset = 0usize;
    while offset < data.len() {
        let len = (data.len() - offset).min(65535);
        let last = offset + len == data.len();
        out.push(if last { 1 } else { 0 });
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&(!(len as u16)).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + len]);
        offset += len;
    }
    out
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sys32(name: &str) -> PathBuf {
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        PathBuf::from(win).join("System32").join(name)
    }

    /// 自测：把 explorer.exe / chrome.exe / notepad.exe 的图标导成 PNG。
    ///
    /// 运行：`cargo +stable-x86_64-pc-windows-gnu test -p isle-win32 appicon -- --nocapture`
    #[test]
    fn export_three_icons() {
        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("sysapi");
        std::fs::create_dir_all(&out_dir).ok();

        let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let candidates: Vec<(&str, PathBuf)> = vec![
            ("explorer", PathBuf::from(&win).join("explorer.exe")),
            ("chrome", {
                let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
                PathBuf::from(pf).join(r"Google\Chrome\Application\chrome.exe")
            }),
            ("notepad", sys32("notepad.exe")),
        ];

        for (name, path) in &candidates {
            match icon_rgba(path, 90) {
                Some((px, w, h)) => {
                    let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0 && p[3] != 255);
                    let min_a = px.chunks_exact(4).map(|p| p[3]).min().unwrap_or(0);
                    let png = out_dir.join(format!("{name}-90.png"));
                    let _ = write_png(&png, &px, w, h);
                    println!(
                        "icon_rgba({}, 90) -> {}x{} has_alpha={} min_alpha={} bytes={} png={}",
                        path.display(),
                        w,
                        h,
                        has_alpha,
                        min_a,
                        px.len(),
                        png.display()
                    );
                }
                None => println!("icon_rgba({}, 90) -> None", path.display()),
            }
        }
    }

    #[test]
    fn resample_keeps_size_and_alpha() {
        let src = vec![255u8; 4 * 4 * 4]; // 4x4 白
        let out = resample_rgba(&src, 4, 4, 2, 2);
        assert_eq!(out.len(), 2 * 2 * 4);
        assert_eq!(out[3], 255);
    }
}