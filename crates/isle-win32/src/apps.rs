//! 桌面集成薄封装：图标提取、Shell 启动、工作区与指针位置、窗口 DPI。
//!
//! 句柄统一以 `isize` 暴露，上层不需要 import `windows-sys`。

use core::ffi::c_void;
use std::path::Path;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplaySettingsW,
    GetDC, GetDIBits, GetDeviceCaps, GetMonitorInfoW, GetObjectW, MonitorFromWindow, ReleaseDC,
    SelectObject, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DEVMODEW, DIB_RGB_COLORS,
    ENUM_CURRENT_SETTINGS, HBITMAP, HBRUSH, HDC, LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    SHGFI_SHELLICONSIZE, SHGFI_USEFILEATTRIBUTES,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, EnumWindows, FindWindowW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetIconInfo, GetWindowLongPtrW, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    PrivateExtractIconsW, SystemParametersInfoW, DI_NORMAL, GWL_EXSTYLE, GWL_STYLE, HICON,
    ICONINFO, SPI_GETCLIENTAREAANIMATION, SPI_GETWORKAREA, SW_SHOWNORMAL, WS_EX_TOOLWINDOW,
    WS_MAXIMIZE,
};

use crate::error::WinError;
use crate::registry::wide;
use crate::RawHandle;

/// 图标提取的首选边长（先拿 256px 再缩放，避免放大糊）。
pub const ICON_SOURCE_PX: i32 = 256;

/// 一次性向上取的边长上限：再大也没有应用会出图，纯粹是浪费一次 GDI 调用。
const ICON_MAX_PX: i32 = 512;

/// 声明进程按 Per-Monitor V2 感知 DPI。
///
/// 不声明的话，在 125% / 150% 缩放下系统会把整张分层窗口位图拉伸，
/// Dock 的图标和描边都会发虚；声明后我们按真实 DPI 自己画。
/// 必须在创建任何窗口之前调用（失败只影响清晰度，不影响功能）。
pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// 抓一块屏幕区域（物理像素），返回预乘 BGRA 像素。
///
/// 用途：Dock 的"真玻璃"。`UpdateLayeredWindow` 提交的位图与 DWM 的 blur 是两套东西，
/// 分层窗口拿不到系统亚克力，所以只能自己把**身后那块桌面**采下来、自己模糊，
/// 再叠一层半透明渐变（ADR-009 §6.8.7 的思路，用 GDI 实现，不引入 WinRT）。
///
/// 调用时机很关键：必须在 Dock 窗口不可见时抓，否则抓到的是 Dock 自己。
pub fn capture_screen(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u32>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        if mem.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen);
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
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
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(
            mem,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if bmp.is_null() || bits.is_null() {
            DeleteDC(mem);
            ReleaseDC(std::ptr::null_mut(), screen);
            return None;
        }
        let old = SelectObject(mem, bmp);
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
        SelectObject(mem, old);

        let mut out = None;
        if ok != 0 {
            let src = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
            // GDI 写出来的 alpha 是垃圾值，这里统一置为不透明（我们只取颜色）
            let px: Vec<u32> = src
                .iter()
                .map(|p| (p & 0x00FF_FFFF) | 0xFF00_0000)
                .collect();
            out = Some(px);
        }
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        out
    }
}

/// 一帧图标像素：**预乘** BGRA，行优先，`px.len() == w * h`。
///
/// 预乘是这条管线的硬约定：Dock 把这一帧直接 `over` 到玻璃底上，直通 alpha 会在
/// 半透明边缘留下白边（边缘像素的颜色没有被 alpha 加权，混出来偏亮）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

impl Frame {
    fn new(w: i32, h: i32, px: Vec<u32>) -> Option<Self> {
        if w <= 0 || h <= 0 || px.len() != (w as usize) * (h as usize) {
            return None;
        }
        Some(Self { w, h, px })
    }

    /// 边长（方形图标取任一边）。
    pub fn side(&self) -> i32 {
        self.w.max(self.h)
    }
}

/// 从可执行文件 / DLL 提取图标；失败返回 `None`。
///
/// 这是给"只想要一个 HICON"的老调用方留的入口，拿的是 256 px 的源帧。
/// 要画到具体边长上（Dock 的图标格就是），用 [`icon_frame_from_path`]：它按目标尺寸
/// 取原生帧并做预乘，不经过 GDI 的拉伸。
pub fn extract_icon(path: &str) -> Option<RawHandle> {
    extract_icon_at(path, ICON_SOURCE_PX)
}

/// 按目标边长提取图标：**优先取资源里这个尺寸的原生帧**。
///
/// 回退链（前一步拿不到才走下一步）：
/// 1. `PrivateExtractIconsW`：exe / dll / ico 资源里的原生帧，Windows 任务栏也走这条路；
/// 2. `ExtractIconExW`：老式大图标（只有 32 px 的资源）；
/// 3. `SHGetFileInfoW` + `SHGFI_ICON`：让 shell 按文件类型给图标（快捷方式、文档、UWP）；
/// 4. `SHGetFileInfoW` + `SHGFI_USEFILEATTRIBUTES`：文件已经不在（卸载了 / 只有扩展名）
///    也给出类型图标，避免槽位空着。
pub fn extract_icon_at(path: &str, px: i32) -> Option<RawHandle> {
    let px = px.clamp(8, ICON_MAX_PX);
    let w = wide(path);

    // 1. 资源原生帧。cx/cy 传目标尺寸，Windows 会挑最接近的那一帧（不是拉伸 256）。
    let mut icon: HICON = std::ptr::null_mut();
    let count = unsafe {
        PrivateExtractIconsW(w.as_ptr(), 0, px, px, &mut icon, std::ptr::null_mut(), 1, 0)
    };
    if count > 0 && !icon.is_null() {
        return Some(icon as isize);
    }

    // 2. 老式大图标。
    let mut large: HICON = std::ptr::null_mut();
    let count = unsafe { ExtractIconExW(w.as_ptr(), 0, &mut large, std::ptr::null_mut(), 1) };
    if count > 0 && !large.is_null() {
        return Some(large as isize);
    }

    // 3. shell 按文件类型给图标。
    if let Some(icon) = shell_icon(path, 0, SHGFI_ICON | SHGFI_LARGEICON | SHGFI_SHELLICONSIZE) {
        return Some(icon);
    }

    // 4. 文件不存在也给类型图标（扩展名仍然能查出来）。
    shell_icon(path, FILE_ATTRIBUTE_NORMAL, SHGFI_ICON | SHGFI_LARGEICON).or_else(|| {
        shell_icon(
            path,
            FILE_ATTRIBUTE_NORMAL,
            SHGFI_ICON | SHGFI_USEFILEATTRIBUTES,
        )
    })
}

fn shell_icon(path: &str, attributes: u32, flags: u32) -> Option<RawHandle> {
    let w = wide(path);
    let mut info: SHFILEINFOW = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SHGetFileInfoW(
            w.as_ptr(),
            attributes,
            &mut info,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ok == 0 || info.hIcon.is_null() {
        None
    } else {
        Some(info.hIcon as isize)
    }
}

/// 销毁本进程创建的图标。
pub fn destroy_icon(icon: RawHandle) {
    if icon != 0 {
        unsafe {
            let _ = DestroyIcon(icon as HICON);
        }
    }
}

/// 把 HICON 栅格化成预乘 BGRA（原始尺寸，不缩放）。
///
/// 走 `GetIconInfo` + `GetDIBits` 直接读图标自己的 32bpp 位图：alpha 是应用作者给的，
/// 不用猜。老式图标（8bpp + AND 掩码）没有 alpha，退回"白底 / 黑底各画一次再解方程"。
pub fn icon_frame(icon: RawHandle) -> Option<Frame> {
    if icon == 0 {
        return None;
    }
    let bits = IconBitmaps::of(icon as HICON)?;
    let side = bits.w.max(bits.h);
    if bits.bits_pixel == 32 {
        if let Some(px) = bits.read_color() {
            // 有些图标声明 32bpp 但 alpha 全 0（老工具导出的），这时颜色位图没有
            // 透明度信息，必须回退到掩码采样，否则整块变成不透明方块。
            if px.iter().any(|p| (p >> 24) != 0) {
                return Frame::new(bits.w, bits.h, premultiply(px));
            }
        }
    }
    dither_frame(icon as HICON, side)
}

/// 栅格化到指定边长：拿到原生帧后按需重采样（预乘空间、tent 核，不用 GDI 拉伸）。
pub fn icon_frame_at(icon: RawHandle, px: i32) -> Option<Frame> {
    let px = px.clamp(1, ICON_MAX_PX);
    let native = icon_frame(icon)?;
    if native.w == px && native.h == px {
        return Some(native);
    }
    resample(&native, px, px)
}

/// 从路径一步拿到某边长的预乘帧：提取 → 栅格化 → 释放 HICON。
///
/// 需要重复取同一个路径时别直接调它，走 `iconcache::IconCache`，那里有内存 LRU
/// 与磁盘缓存，避免每次重新解 PE 资源。
pub fn icon_frame_from_path(path: &str, px: i32) -> Option<Frame> {
    let px = px.clamp(1, ICON_MAX_PX);
    let icon = extract_icon_at(path, px)?;
    let frame = icon_frame_at(icon, px);
    destroy_icon(icon);
    frame
}

/// 预乘：`c' = c * a / 255`，四舍五入。alpha 为 0 的像素整块清零。
fn premultiply(px: Vec<u32>) -> Vec<u32> {
    px.into_iter()
        .map(|p| {
            let a = p >> 24;
            match a {
                255 => p,
                0 => 0,
                _ => {
                    let r = ((p >> 16) & 0xFF) * a / 255;
                    let g = ((p >> 8) & 0xFF) * a / 255;
                    let b = (p & 0xFF) * a / 255;
                    (a << 24) | (r << 16) | (g << 8) | b
                }
            }
        })
        .collect()
}

/// 一块 32bpp 顶朝下的 DIB，用完自动回收 DC 与位图。
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: *mut core::ffi::c_void,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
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
                biCompression: 0, // BI_RGB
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
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp =
                CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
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

    fn fill(&mut self, color: u32) {
        for px in self.pixels_mut() {
            *px = color;
        }
    }

    fn draw(&mut self, icon: HICON) {
        unsafe {
            let _ = DrawIconEx(
                self.dc,
                0,
                0,
                icon,
                self.w,
                self.h,
                0,
                std::ptr::null_mut::<core::ffi::c_void>() as HBRUSH,
                DI_NORMAL,
            );
        }
    }

    fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h) as usize) }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

/// `GetIconInfo` 带出来的两张位图，析构时归还（GetIconInfo 的位图是调用方的）。
struct IconBitmaps {
    color: HBITMAP,
    mask: HBITMAP,
    w: i32,
    h: i32,
    bits_pixel: u16,
}

impl IconBitmaps {
    fn of(icon: HICON) -> Option<Self> {
        let mut info: ICONINFO = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetIconInfo(icon, &mut info) };
        if ok == 0 {
            return None;
        }
        let (w, h, bits_pixel) = bitmap_shape(info.hbmColor)
            .or_else(|| bitmap_shape(info.hbmMask))
            .unwrap_or((0, 0, 0));
        if w <= 0 || h <= 0 {
            unsafe {
                if !info.hbmColor.is_null() {
                    let _ = DeleteObject(info.hbmColor);
                }
                if !info.hbmMask.is_null() {
                    let _ = DeleteObject(info.hbmMask);
                }
            }
            return None;
        }
        Some(Self {
            color: info.hbmColor,
            mask: info.hbmMask,
            w,
            h,
            bits_pixel,
        })
    }

    /// 读颜色位图的 32bpp 内容（顶朝下 BGRA）。位深不足 32 时返回 `None`：
    /// `GetDIBits` 会替我们"补"一份 alpha=255 的结果，那是假的透明度。
    fn read_color(&self) -> Option<Vec<u32>> {
        if self.color.is_null() || self.bits_pixel != 32 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let header = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.w,
                biHeight: -self.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bmi = BITMAPINFO {
                bmiHeader: header,
                bmiColors: [RGBQUAD::default(); 1],
            };
            let mut px = vec![0u32; (self.w * self.h) as usize];
            let got = GetDIBits(
                dc,
                self.color,
                0,
                self.h as u32,
                px.as_mut_ptr() as *mut core::ffi::c_void,
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(dc);
            if got == 0 {
                None
            } else {
                Some(px)
            }
        }
    }
}

impl Drop for IconBitmaps {
    fn drop(&mut self) {
        unsafe {
            if !self.color.is_null() {
                let _ = DeleteObject(self.color);
            }
            if !self.mask.is_null() {
                let _ = DeleteObject(self.mask);
            }
        }
    }
}

fn bitmap_shape(bmp: HBITMAP) -> Option<(i32, i32, u16)> {
    if bmp.is_null() {
        return None;
    }
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetObjectW(
            bmp,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bm as *mut BITMAP as *mut core::ffi::c_void,
        )
    };
    if ok == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        None
    } else {
        Some((bm.bmWidth, bm.bmHeight, bm.bmBitsPixel))
    }
}

/// 老式图标（没有 alpha 通道）的透明度反解。
///
/// 同一枚图标分别画在纯白底与纯黑底上。设原色 `c`、alpha `a`：
/// 白底结果 = `c·a + 255·(1−a)`，黑底结果 = `c·a`，于是 `a = 255 − (白 − 黑)`。
/// 逐通道取最大值当 alpha 的估计（任一通道的差值都不会超过 `255(1−a)`），
/// 预乘色直接取黑底结果（正好是 `c·a`）。
fn dither_frame(icon: HICON, side: i32) -> Option<Frame> {
    let side = side.clamp(1, ICON_MAX_PX);
    let mut white = Dib::new(side, side)?;
    let mut black = Dib::new(side, side)?;
    white.fill(0xFFFF_FFFF);
    black.fill(0xFF00_0000);
    white.draw(icon);
    black.draw(icon);

    let mut out = Vec::with_capacity((side * side) as usize);
    for (w, b) in white.pixels().iter().zip(black.pixels().iter()) {
        let delta = |shift: u32| ((w >> shift) & 0xFF).saturating_sub((b >> shift) & 0xFF);
        let a = 255u32
            .saturating_sub(delta(16))
            .max(255 - delta(8))
            .max(255 - delta(0))
            .min(255);
        out.push(if a == 0 {
            0
        } else {
            (a << 24) | (b & 0x00FF_FFFF)
        });
    }
    Frame::new(side, side, out)
}

/// 预乘空间的重采样：tent 核，缩小与放大走同一套权重（缩小自动展宽支撑域，
/// 相当于带抗锯齿的 box 滤波；放大就是双线性）。直通 alpha 直接在颜色上插值会
/// 在边缘渗出背景色，所以这里全程在预乘通道上算，最后再夹一遍 `c <= a`。
pub fn resample(src: &Frame, dst_w: i32, dst_h: i32) -> Option<Frame> {
    let (sw, sh) = (src.w, src.h);
    let (dw, dh) = (dst_w, dst_h);
    if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
        return None;
    }
    if sw == dw && sh == dh {
        return Some(src.clone());
    }

    let xs = axis_weights(sw, dw)?;
    let ys = axis_weights(sh, dh)?;
    let (usw, ush) = (sw as usize, sh as usize);
    let (udw, udh) = (dw as usize, dh as usize);

    // 先把源拆成四个 f32 通道（a, r, g, b 都是预乘后的值）。
    let mut planes: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0f32; usw * ush]);
    for (i, value) in src.px.iter().enumerate() {
        planes[0][i] = ((value >> 24) & 0xFF) as f32;
        planes[1][i] = ((value >> 16) & 0xFF) as f32;
        planes[2][i] = ((value >> 8) & 0xFF) as f32;
        planes[3][i] = (value & 0xFF) as f32;
    }

    // 横向：ush 行 × udw 列。
    let mut horiz: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0f32; udw * ush]);
    for (plane, src_plane) in planes.iter().enumerate() {
        for y in 0..ush {
            let row = y * usw;
            for (dx, weights) in xs.iter().enumerate() {
                let mut acc = 0f32;
                for (sx, weight) in weights {
                    acc += src_plane[row + sx] * weight;
                }
                horiz[plane][y * udw + dx] = acc;
            }
        }
    }

    // 纵向：udh 行 × udw 列。
    let mut out = vec![0u32; udw * udh];
    for dy in 0..udh {
        for dx in 0..udw {
            let mut channel = [0f32; 4];
            for (plane, plane_value) in horiz.iter().enumerate() {
                let mut acc = 0f32;
                for (sy, weight) in &ys[dy] {
                    acc += plane_value[sy * udw + dx] * weight;
                }
                channel[plane] = acc;
            }
            let a = channel[0].round().clamp(0.0, 255.0) as u32;
            let clamp_premul = |value: f32| -> u32 { value.round().clamp(0.0, a as f32) as u32 };
            out[dy * udw + dx] = if a == 0 {
                0
            } else {
                (a << 24)
                    | (clamp_premul(channel[1]) << 16)
                    | (clamp_premul(channel[2]) << 8)
                    | clamp_premul(channel[3])
            };
        }
    }
    Frame::new(dw, dh, out)
}

/// 一维权重表：`src` 个像素采样到 `dst` 个像素，每格给出 （源下标, 权重）。
fn axis_weights(src: i32, dst: i32) -> Option<Vec<Vec<(usize, f32)>>> {
    if src <= 0 || dst <= 0 {
        return None;
    }
    let scale = src as f32 / dst as f32;
    // 缩小：支撑域跟着放大，滤掉高频避免锯齿；放大：支撑域 1 格（双线性）。
    let support = scale.max(1.0);
    let mut table = Vec::with_capacity(dst as usize);
    for index in 0..dst {
        let center = (index as f32 + 0.5) * scale - 0.5;
        let begin = (center - support).ceil() as i32;
        let end = (center + support).floor() as i32;
        let mut weights: Vec<(usize, f32)> = Vec::new();
        let mut total = 0f32;
        for source in begin..=end {
            let distance = (source as f32 - center).abs();
            if distance >= support {
                continue;
            }
            let weight = 1.0 - distance / support;
            if weight <= 0.0 {
                continue;
            }
            let clamped = source.clamp(0, src - 1) as usize;
            weights.push((clamped, weight));
            total += weight;
        }
        if weights.is_empty() || total <= 0.0 {
            let nearest = center.round().clamp(0.0, (src - 1) as f32) as usize;
            weights.push((nearest, 1.0));
            total = 1.0;
        }
        for (_, weight) in weights.iter_mut() {
            *weight /= total;
        }
        table.push(weights);
    }
    Some(table)
}

/// 用 Shell 打开目标（可执行文件路径、文档或 `ms-settings:` 这类 URI）。
pub fn shell_open(target: &str) -> Result<(), WinError> {
    let op = wide("open");
    let file = wide(target);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW 返回值 <= 32 表示失败
    if result as isize <= 32 {
        Err(WinError::last("ShellExecuteW"))
    } else {
        Ok(())
    }
}

/// 主屏工作区（扣除任务栏）：`(x, y, 宽, 高)`。
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rc as *mut RECT as *mut c_void, 0)
    };
    if ok == 0 {
        return None;
    }
    Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
}

/// 系统是否允许动画（`SPI_GETCLIENTAREAANIMATION`）。关闭时表面应直落目标，不做过渡。
pub fn animations_enabled() -> bool {
    let mut on: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut on as *mut i32 as *mut c_void,
            0,
        )
    };
    ok != 0 && on != 0
}

/// 当前显示模式（调用线程所在主屏）的刷新率，单位 Hz；取不到或返回 0/1 时按 60。
///
/// 帧驱动用它算每帧该有多长（开发文档 §10：帧节拍跟所在屏走，不写死 16 ms）。
pub fn refresh_hz() -> u32 {
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    if ok == 0 {
        return 60;
    }
    match dm.dmDisplayFrequency {
        // 1 = 硬件默认（"default"），并不代表 1 Hz
        0 | 1 => 60,
        hz => hz,
    }
}

/// 当前指针位置（屏幕坐标）。
pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt: POINT = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok == 0 {
        None
    } else {
        Some((pt.x, pt.y))
    }
}

/// 找归属可执行文件与 `target` 同名的顶层可见窗口（Dock 悬停预览的源窗口匹配）。
///
/// `target` 是 Dock 项：exe 路径取文件名；URI 没有可执行文件名，不参与匹配。
/// 枚举过滤口径照 Muelle `usage/clients.rs`：窗口可见、非工具窗口、有标题。
pub fn windows_for_target(target: &str) -> Vec<RawHandle> {
    let key = exe_file_name(target).to_ascii_lowercase();
    if key.is_empty() {
        return Vec::new();
    }
    let mut candidates: Vec<RawHandle> = Vec::new();
    // SAFETY: 回调同步执行，`candidates` 在 `EnumWindows` 返回前一直存活。
    unsafe {
        let _ = EnumWindows(
            Some(collect_candidate),
            (&mut candidates as *mut Vec<RawHandle>) as LPARAM,
        );
    }
    candidates.retain(|&hwnd| {
        process_image_name(hwnd).is_some_and(|name| name.to_ascii_lowercase() == key)
    });
    candidates
}

/// 窗口仍在、可见且未最小化（源窗口关闭 / 最小化时预览要注销并收起）。
pub fn window_is_alive_visible(hwnd: RawHandle) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe {
        let h = hwnd as HWND;
        IsWindow(h) != 0 && IsWindowVisible(h) != 0 && IsIconic(h) == 0
    }
}

/// 枚举回调：收可见、非工具窗口、有标题的顶层窗口句柄。
unsafe extern "system" fn collect_candidate(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = &mut *(lparam as *mut Vec<RawHandle>);
    if IsWindowVisible(hwnd) != 0
        && (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW as isize) == 0
        && GetWindowTextLengthW(hwnd) > 0
        && !is_shell_window(hwnd)
    {
        out.push(hwnd as RawHandle);
    }
    TRUE
}

/// 窗口所属进程的映像文件名（含扩展名，小写前保留原样）；取不到返回 `None`。
fn process_image_name(hwnd: RawHandle) -> Option<String> {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd as HWND, &mut pid);
    }
    if pid == 0 {
        return None;
    }
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        let _ = CloseHandle(proc);
        if ok == 0 {
            return None;
        }
        let image = String::from_utf16_lossy(&buf[..len as usize]);
        Some(
            Path::new(&image)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string(),
        )
    }
}

/// 从 Dock 项里取可执行文件名：路径取文件名；裸名字原样返回；URI 视为空。
fn exe_file_name(target: &str) -> String {
    let t = target.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.contains('\\') {
        Path::new(t)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    } else {
        t.to_string()
    }
}

/// 窗口所在显示器的 DPI；取不到时按 96。
pub fn window_dpi(hwnd: RawHandle) -> u32 {
    // 没有窗口时（`--diagnose` 在 Dock 建窗之前就要报几何）退回系统 DPI。
    // 传 0 给 GetDpiForWindow 会得到 96，正是"诊断说 96、实际是 144"的假数据来源。
    if hwnd == 0 {
        // windows-sys 0.101 没有导出 GetDpiForSystem，改用屏幕 DC 的 LOGPIXELSX
        // （进程已是 per-monitor v2，单屏机器上这就是该屏 DPI）。
        let sys = unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                0
            } else {
                let v = GetDeviceCaps(dc, LOGPIXELSX as i32);
                ReleaseDC(std::ptr::null_mut(), dc);
                v
            }
        };
        return if sys <= 0 { 96 } else { sys as u32 };
    }
    let dpi = unsafe { GetDpiForWindow(hwnd as HWND) };
    if dpi == 0 {
        96
    } else {
        dpi
    }
}

/// 一块屏的几何信息（全部为物理像素，调用方已声明 per-monitor v2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenInfo {
    /// 显示器矩形 `(x, y, w, h)`
    pub monitor: (i32, i32, i32, i32),
    /// 工作区矩形（系统扣掉任务栏后给应用用的区域）
    pub work: (i32, i32, i32, i32),
    /// 任务栏矩形（找得到时）。自动隐藏的任务栏也会返回它"藏起来"的位置。
    pub taskbar: Option<(i32, i32, i32, i32)>,
    /// 该屏 DPI（96 = 100%）
    pub dpi: u32,
}

/// 任务栏预留高度（DIP）：任务栏自动隐藏时工作区＝整个屏幕，Dock 若贴底就会
/// 正好压在被唤出的任务栏上（用户看到的就是"任务栏挡住 Dock"）。
pub const TASKBAR_RESERVE_DIP: f64 = 48.0;

impl ScreenInfo {
    /// 给 Dock 用的可用底边：自动隐藏的任务栏也要给它留位置。
    ///
    /// 规则：`工作区底边` 与 `显示器底边 - 任务栏预留` 取更靠上的那个。
    /// - 任务栏常显：工作区底边本来就是任务栏顶边 → 取它；
    /// - 任务栏自动隐藏：工作区＝整屏，但任务栏一唤出就会盖住底部 → 预留 48 DIP。
    pub fn bottom_limit(&self) -> i32 {
        let mon_bottom = self.monitor.1 + self.monitor.3;
        let reserve = if self.taskbar.is_some() {
            crate::apps::px_dip(TASKBAR_RESERVE_DIP, self.dpi)
        } else {
            0
        };
        let work_bottom = self.work.1 + self.work.3;
        work_bottom.min(mon_bottom - reserve)
    }
}

/// DIP → 物理像素（四舍五入），给上层算预留高度用。
pub fn px_dip(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

/// 取窗口所在屏的 monitor / work / taskbar / dpi。
pub fn screen_info(hwnd: RawHandle) -> ScreenInfo {
    let h = hwnd as HWND;
    unsafe {
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (mon, work) = if !monitor.is_null() && GetMonitorInfoW(monitor, &mut mi) != 0 {
            (
                (
                    mi.rcMonitor.left,
                    mi.rcMonitor.top,
                    mi.rcMonitor.right - mi.rcMonitor.left,
                    mi.rcMonitor.bottom - mi.rcMonitor.top,
                ),
                (
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right - mi.rcWork.left,
                    mi.rcWork.bottom - mi.rcWork.top,
                ),
            )
        } else {
            ((0, 0, 0, 0), (0, 0, 0, 0))
        };
        ScreenInfo {
            monitor: mon,
            work,
            taskbar: taskbar_rect(),
            dpi: window_dpi(hwnd).max(96),
        }
    }
}

/// 主任务栏矩形（`Shell_TrayWnd`）；找不到返回 `None`（无 shell 的精简环境）。
pub fn taskbar_rect() -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let cls = wide("Shell_TrayWnd");
        let hwnd = FindWindowW(cls.as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return None;
        }
        Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top))
    }
}

/// 前台窗口是否全屏（覆盖所在显示器 ≥ 98%），用于 Dock 避让。
///
/// 只做几何判断，不碰 `SHQueryUserNotificationState`：那套状态还包含"演示模式""忙"
/// 等语义，会把不该隐藏的场景也算进来。跳过本进程自己的窗口（否则托盘弹窗会把自己藏了），
/// 最小化的窗口按"不是全屏"处理。
pub fn foreground_is_fullscreen(self_pid: u32) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == self_pid {
            return false;
        }
        if IsIconic(fg) != 0 {
            return false;
        }
        // **最大化的普通窗口不算全屏**：任务栏自动隐藏时工作区＝整屏，
        // 一个最大化窗口也能覆盖 98%+ 面积——不排掉它，Dock 会被一直藏起来，
        // 表现就是"刚才还在、切个窗口就没了"。全屏应用通常没有 WS_MAXIMIZE。
        if (GetWindowLongW(fg, GWL_STYLE) as u32 & WS_MAXIMIZE) != 0 {
            return false;
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(fg, &mut wr) == 0 {
            return false;
        }
        let monitor = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        let (mw, mh) = ((m.right - m.left) as f64, (m.bottom - m.top) as f64);
        if mw <= 0.0 || mh <= 0.0 {
            return false;
        }
        let ix = (wr.right.min(m.right) - wr.left.max(m.left)).max(0) as f64;
        let iy = (wr.bottom.min(m.bottom) - wr.top.max(m.top)).max(0) as f64;
        if (ix * iy) / (mw * mh) < 0.98 {
            return false;
        }
        // 桌面本身、任务栏、开始菜单也会"占满整屏"——它们不是要避让的全屏应用。
        // 不加这条过滤，在精简 shell / 远程会话里会把 Dock 一直藏起来，
        // 表现正是"IsWindowVisible 还是 TRUE（历史上曾误判），屏幕上却什么都没有"。
        !is_shell_window(fg)
    }
}

/// 是否是 shell 自己的窗口（桌面 / 任务栏 / 开始菜单），这些不触发全屏避让。
fn is_shell_window(hwnd: HWND) -> bool {
    unsafe {
        let desktop = FindWindowW(wide("Progman").as_ptr(), std::ptr::null());
        if !desktop.is_null() && desktop == hwnd {
            return true;
        }
        let tray = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if !tray.is_null() && tray == hwnd {
            return true;
        }
        let secondary = FindWindowW(wide("Shell_SecondaryTrayWnd").as_ptr(), std::ptr::null());
        if !secondary.is_null() && secondary == hwnd {
            return true;
        }
        // 开始菜单 / 搜索 / 通知中心都挂在 explorer 的 UI 宿主下，
        // 用类名兜住最常见的几个。
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n <= 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&buf[..n as usize]);
        matches!(
            cls.as_str(),
            "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
                | "Shell_TrayWnd"
                | "Progman"
                | "WorkerW"
                | "MultitaskingViewFrame"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn solid(w: i32, h: i32, value: u32) -> Frame {
        Frame {
            w,
            h,
            px: vec![value; (w * h) as usize],
        }
    }

    #[test]
    fn premultiply_scales_color_by_alpha() {
        // 半透明红：a=128，预乘后红通道必须跟着掉到 128，不能还是 255。
        assert_eq!(premultiply(vec![0x80FF_0000]), vec![0x8080_0000]);
        // 不透明的保持原样，全透明的清零。
        assert_eq!(premultiply(vec![0xFF12_3456]), vec![0xFF12_3456]);
        assert_eq!(premultiply(vec![0x0012_3456]), vec![0x0000_0000]);
    }

    #[test]
    fn resample_downscale_averages_uniform_block() {
        let src = solid(4, 4, 0xFF20_4060);
        let dst = resample(&src, 2, 2).expect("2x2 帧");
        assert_eq!((dst.w, dst.h), (2, 2));
        for value in &dst.px {
            assert_eq!(*value, 0xFF20_4060, "纯色块缩小后仍是同色");
        }
    }

    #[test]
    fn resample_upscale_keeps_color() {
        let src = solid(1, 1, 0xFF33_6699);
        let dst = resample(&src, 3, 3).expect("3x3 帧");
        for value in &dst.px {
            assert_eq!(*value, 0xFF33_6699);
        }
    }

    #[test]
    fn resample_never_lets_color_exceed_alpha() {
        // 棋盘的透明 / 不透明交界最容易出白边：预乘空间里必须满足 c <= a。
        let mut src = Frame {
            w: 8,
            h: 8,
            px: vec![0; 64],
        };
        for y in 0..8 {
            for x in 0..8 {
                if (x + y) % 2 == 0 {
                    src.px[(y * 8 + x) as usize] = 0xFFFF_FFFF;
                }
            }
        }
        let dst = resample(&src, 3, 3).expect("3x3 帧");
        for value in &dst.px {
            let a = value >> 24;
            let r = (value >> 16) & 0xFF;
            let g = (value >> 8) & 0xFF;
            let b = value & 0xFF;
            assert!(r <= a && g <= a && b <= a, "预乘不变式被破坏：{value:08x}");
        }
    }

    #[test]
    fn resample_refuses_degenerate_sizes() {
        let src = solid(4, 4, 0xFF00_0000);
        assert!(resample(&src, 0, 4).is_none());
        assert!(resample(&src, 4, -1).is_none());
        assert_eq!(resample(&src, 4, 4).expect("同尺寸直通").px, src.px);
    }

    #[test]
    fn frame_rejects_shape_mismatch() {
        assert!(Frame::new(2, 2, vec![0; 3]).is_none());
        assert!(Frame::new(0, 2, vec![]).is_none());
        assert_eq!(Frame::new(2, 3, vec![0; 6]).map(|f| f.side()), Some(3));
    }

    const FRAME_MAGIC: &[u8; 8] = b"ISLEFRM1";

    fn write_frame(path: &Path, frame: &Frame) -> std::io::Result<()> {
        let mut bytes = Vec::with_capacity(16 + frame.px.len() * 4);
        bytes.extend_from_slice(FRAME_MAGIC);
        bytes.extend_from_slice(&frame.w.to_le_bytes());
        bytes.extend_from_slice(&frame.h.to_le_bytes());
        for value in &frame.px {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        std::fs::write(path, bytes)
    }

    /// 审计目标：默认拿 Dock 出厂那六个，环境变量可覆盖（用 `;` 分隔）。
    fn audit_targets() -> Vec<String> {
        if let Ok(list) = std::env::var("ISLEDESK_ICON_AUDIT_TARGETS") {
            let items: Vec<String> = list
                .split(';')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let pf86 = std::env::var("ProgramFiles(x86)")
            .unwrap_or_else(|_| "C:\\Program Files (x86)".to_string());
        let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
        vec![
            format!("{win}\\explorer.exe"),
            format!("{win}\\System32\\notepad.exe"),
            format!("{local}\\Microsoft\\WindowsApps\\wt.exe"),
            format!("{win}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
            format!("{pf86}\\Microsoft\\Edge\\Application\\msedge.exe"),
            format!("{win}\\ImmersiveControlPanel\\SystemSettings.exe"),
        ]
        .into_iter()
        .filter(|path| Path::new(path).exists())
        .collect()
    }

    /// 审计用 dump：把"目标尺寸原生帧"（新）与"256 源 + GDI 拉伸"（v0.0.3 老路径）
    /// 逐尺寸写盘，交给 `tools/icon` 拼像素对比图。
    ///
    /// 只有设了 `ISLEDESK_ICON_DUMP_DIR` 才写盘，普通 `cargo test` 什么都不做。
    #[test]
    fn dump_icon_frames_for_audit() {
        let Ok(dir) = std::env::var("ISLEDESK_ICON_DUMP_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("建审计目录");
        let mut manifest = String::from("kind\tpx\tindex\tlabel\tpath\tfile\n");

        for (index, path) in audit_targets().iter().enumerate() {
            let label = Path::new(path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("item{index}"));
            for px in [40, 60, 80, 90, 120] {
                if let Some(frame) = icon_frame_from_path(path, px) {
                    let file = format!("new-{index}-{px}.frm");
                    if write_frame(&dir.join(&file), &frame).is_ok() {
                        manifest
                            .push_str(&format!("new\t{px}\t{index}\t{label}\t{path}\t{file}\n"));
                    }
                }
                if let Some(icon) = extract_icon_at(path, ICON_SOURCE_PX) {
                    if let Some(frame) = dither_frame(icon as HICON, px) {
                        let file = format!("old-{index}-{px}.frm");
                        if write_frame(&dir.join(&file), &frame).is_ok() {
                            manifest.push_str(&format!(
                                "old\t{px}\t{index}\t{label}\t{path}\t{file}\n"
                            ));
                        }
                    }
                    destroy_icon(icon);
                }
            }
        }
        std::fs::write(dir.join("manifest.tsv"), manifest).expect("写清单");
    }
}
