//! 台前调度（Stage Manager）窗口枚举与真窗口缩略图抓取。
//!
//! - [`list_stage_windows`]：`EnumWindows` 收集顶层窗口，按 z 序（0 = 最前台）过滤掉
//!   工具窗 / 自进程 / 过小 / 不可见 / Shell 自绘表面，产出 [`StageWindow`] 列表。
//! - [`capture_thumbnail`]：先 `PrintWindow(PW_RENDERFULLCONTENT)` 进 32bpp DIB，
//!   全黑 / 全同色则回退到 `DWMWA_EXTENDED_FRAME_BOUNDS` + `BitBlt(CAPTUREBLT)`；
//!   两条都失败返回 `None`，**不回传黑图**。缩放是分离式 box 面积平均（降采样）/
//!   双线性（放大），不走 `StretchBlt`（GDI 在 32bpp 间会抹掉 alpha）。
//!
//! 句柄以 `usize` 进出公开 API，与本 crate 其他模块一致；像素布局是预乘 BGRA `u32`
//! （`0xAARRGGBB` 内存序为 B,G,R,A），与 [`crate::apps::Frame`] / `isle-core` 画布对齐。

use core::ffi::c_void;
use std::path::Path;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetWindowDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    RGBQUAD, SRCCOPY,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, GWL_EXSTYLE,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// `PrintWindow` 标志：让浏览器 / UWP 走硬件合成内容而不是只画客户区背景。
const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;

/// 可进台前调度的最小窗口尺寸（物理像素），低于此值的浮窗 / 搜索框不收。
const MIN_W: i32 = 240;
const MIN_H: i32 = 160;

/// Shell 自己的表面类名（桌面 / 任务栏 / 开始菜单 / 多任务视图），枚举时一律排除。
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "MultitaskingViewFrame",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "StartMenuWnd",
    "Xaml_WindowedPopupClass",
];

/// 一个可进台前调度的窗口。
#[derive(Debug, Clone)]
pub struct StageWindow {
    /// 原生 `HWND`（以 `usize` 传递，避免上层依赖 windows-sys）。
    pub hwnd: usize,
    /// 窗口标题；空标题的窗口不会被枚举出来。
    pub title: String,
    /// 进程 exe 文件名（小写、无路径）；取不到给空串。
    pub exe: String,
    /// 所属进程 PID。
    pub pid: u32,
    /// ALT-TAB 顺序位次，0 = 最前台。
    pub z: i32,
    /// 是否最小化（本枚举默认不收最小化窗口，字段保留给上层判断状态）。
    pub minimized: bool,
    /// 扩展帧边界 `(x, y, w, h)`（物理像素，DWM 帧含标题栏与边框）。
    pub rect: (i32, i32, i32, i32),
}

/// 枚举可进台前调度的窗口，按 z 序从前往后，已过滤工具窗 / 自进程 / 过小 / 不可见。
///
/// `max` 是返回条数上限；`EnumWindows` 本身就是 z 序，位次直接按收集顺序自增。
pub fn list_stage_windows(max: usize) -> Vec<StageWindow> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut ctx = EnumCtx {
        max,
        self_pid,
        items: Vec::new(),
    };
    // SAFETY: 回调同步执行，`ctx` 在 `EnumWindows` 返回前一直存活。
    unsafe {
        let _ = EnumWindows(Some(enum_callback), (&mut ctx as *mut EnumCtx) as LPARAM);
    }
    ctx.items
}

/// 抓一张窗口画面，输出 BGRA 预乘、紧密排列、尺寸 `w×h`（等比裁切铺满）。
///
/// 回退链：`PrintWindow(PW_RENDERFULLCONTENT)` → 全黑 / 全同色则
/// `DwmGetWindowAttribute(EXTENDED_FRAME_BOUNDS)` + `BitBlt(CAPTUREBLT)`；
/// 两条都失败返回 `None`，由调用方画占位，不要把黑图塞给上层。
pub fn capture_thumbnail(hwnd: usize, w: i32, h: i32) -> Option<Vec<u32>> {
    if hwnd == 0 || w <= 0 || h <= 0 {
        return None;
    }
    let hwnd = hwnd as HWND;
    let (_, _, sw, sh) = frame_bounds(hwnd)?;

    // 1. PrintWindow：对普通 Win32 / 浏览器 / UWP 都能拿到合成内容。
    if let Some(px) = print_window(hwnd, sw, sh) {
        if !looks_empty(&px, sw, sh) {
            return resize_cover(&px, sw, sh, w, h);
        }
    }
    // 2. 回退：从窗口 DC 直接 BitBlt（开了硬件合成 / 最小化残留时 PrintWindow 会出黑图）。
    if let Some(px) = blt_window(hwnd, sw, sh) {
        if !looks_empty(&px, sw, sh) {
            return resize_cover(&px, sw, sh, w, h);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 枚举
// ---------------------------------------------------------------------------

struct EnumCtx {
    max: usize,
    self_pid: u32,
    items: Vec<StageWindow>,
}

unsafe extern "system" fn enum_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumCtx);
    if ctx.items.len() < ctx.max {
        if let Some(mut window) = describe(hwnd, ctx.self_pid) {
            window.z = ctx.items.len() as i32;
            ctx.items.push(window);
        }
    }
    TRUE
}

/// 逐项过滤并提取窗口信息；不合格返回 `None`。
unsafe fn describe(hwnd: HWND, self_pid: u32) -> Option<StageWindow> {
    if IsWindow(hwnd) == 0 {
        return None;
    }
    if IsWindowVisible(hwnd) == 0 {
        return None;
    }
    if IsIconic(hwnd) != 0 {
        // 最小化窗口抓不到稳定画面，不进台前调度列表。
        return None;
    }

    let title_len = GetWindowTextLengthW(hwnd);
    if title_len <= 0 {
        return None;
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if (ex_style & WS_EX_TOOLWINDOW as isize) != 0 {
        return None;
    }
    if (ex_style & WS_EX_NOACTIVATE as isize) != 0 {
        return None;
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == self_pid {
        return None;
    }

    let mut class_buf = [0u16; 128];
    let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
    if class_len > 0 {
        let class = String::from_utf16_lossy(&class_buf[..class_len as usize]);
        if SHELL_CLASSES.contains(&class.as_str()) {
            return None;
        }
    }

    let (x, y, w, h) = frame_bounds(hwnd)?;
    if w < MIN_W || h < MIN_H {
        return None;
    }

    let mut title_buf = vec![0u16; (title_len + 1) as usize];
    let read = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
    let title = String::from_utf16_lossy(&title_buf[..read as usize]);
    if title.trim().is_empty() {
        return None;
    }

    Some(StageWindow {
        hwnd: hwnd as usize,
        title,
        exe: exe_file_name(pid),
        pid,
        z: 0,
        minimized: false,
        rect: (x, y, w, h),
    })
}

/// 窗口所属进程的映像文件名（小写、无路径）；取不到返回空串。
fn exe_file_name(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(proc);
        if ok == 0 {
            return String::new();
        }
        let image = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&image)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

/// DWM 扩展帧边界（含标题栏 / 边框）；取不到退回 `GetWindowRect`。
fn frame_bounds(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rc as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if hr >= 0 && rc.right > rc.left && rc.bottom > rc.top {
            return Some((rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top));
        }
        let mut wr: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut wr) != 0 && wr.right > wr.left && wr.bottom > wr.top {
            Some((wr.left, wr.top, wr.right - wr.left, wr.bottom - wr.top))
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 抓取
// ---------------------------------------------------------------------------

// 本地 extern：`windows-sys 0.101` 把 `PrintWindow` 挂在未启用的 `Win32_Storage_Xps`
// 特性下，这里直接声明 user32 导出，避免给 Cargo.toml 加特性。
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> BOOL;
}

/// 一块 32bpp 顶朝下 DIB，用完自动回收 DC 与位图。
struct Dib {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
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
                biHeight: -h, // 顶朝下，行序与 Rust 像素缓冲一致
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
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp =
                CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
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

/// `PrintWindow` 抓整窗内容到 32bpp DIB；失败返回 `None`。
fn print_window(hwnd: HWND, w: i32, h: i32) -> Option<Vec<u32>> {
    let dib = Dib::new(w, h)?;
    // SAFETY: `dib.dc` 是配套内存 DC，位图已选入；`hwnd` 由调用方校验过。
    let ok = unsafe { PrintWindow(hwnd, dib.dc, PW_RENDERFULLCONTENT) };
    if ok == 0 {
        return None;
    }
    Some(dib.pixels().to_vec())
}

/// 回退：从窗口 DC `BitBlt` 整窗（`CAPTUREBLT` 带上分层窗口合成内容）。
fn blt_window(hwnd: HWND, w: i32, h: i32) -> Option<Vec<u32>> {
    unsafe {
        let win_dc = GetWindowDC(hwnd);
        if win_dc.is_null() {
            return None;
        }
        let dib = Dib::new(w, h)?;
        let ok = BitBlt(dib.dc, 0, 0, w, h, win_dc, 0, 0, SRCCOPY | CAPTUREBLT);
        ReleaseDC(hwnd, win_dc);
        if ok == 0 {
            return None;
        }
        Some(dib.pixels().to_vec())
    }
}

/// 全黑 / 全同色检测：64×64 网格采样，≥99% 黑 或 ≥99% 同色判定为无效画面。
fn looks_empty(px: &[u32], sw: i32, sh: i32) -> bool {
    if sw <= 0 || sh <= 0 || px.len() < (sw * sh) as usize {
        return true;
    }
    const GRID: i32 = 64;
    let mut black = 0usize;
    let mut same = 0usize;
    let mut reference: Option<(u32, u32, u32)> = None;
    let mut total = 0usize;

    for gy in 0..GRID {
        let y = (gy * sh / GRID).clamp(0, sh - 1);
        for gx in 0..GRID {
            let x = (gx * sw / GRID).clamp(0, sw - 1);
            let p = px[(y * sw + x) as usize];
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            if r == 0 && g == 0 && b == 0 {
                black += 1;
            }
            match reference {
                None => reference = Some((r, g, b)),
                Some((rr, gg, bb)) if rr == r && gg == g && bb == b => same += 1,
                Some(_) => {}
            }
            total += 1;
        }
    }

    let ratio = |n: usize| n as f32 / total.max(1) as f32;
    ratio(black) >= 0.99 || ratio(same) >= 0.99
}

// ---------------------------------------------------------------------------
// 重采样（分离式 box 面积平均 / 双线性，预乘前在直通色上算）
// ---------------------------------------------------------------------------

/// 等比裁切铺满：先按目标宽高比居中裁掉两边，再重采样到 `dw×dh`。
fn resize_cover(src: &[u32], sw: i32, sh: i32, dw: i32, dh: i32) -> Option<Vec<u32>> {
    if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
        return None;
    }
    if src.len() < (sw * sh) as usize {
        return None;
    }

    let sa = sw as f32 / sh as f32;
    let da = dw as f32 / dh as f32;
    let (cw, ch) = if sa > da {
        let cw = (sh as f32 * da).round().clamp(1.0, sw as f32) as i32;
        (cw, sh)
    } else {
        let ch = (sw as f32 / da).round().clamp(1.0, sh as f32) as i32;
        (sw, ch)
    };
    let cx = ((sw - cw) / 2).max(0);
    let cy = ((sh - ch) / 2).max(0);

    // 拆 R/G/B 三通道（源 DIB alpha 不可信，窗口缩略图按不透明处理）。
    let mut planes = [
        vec![0f32; (cw * ch) as usize],
        vec![0f32; (cw * ch) as usize],
        vec![0f32; (cw * ch) as usize],
    ];
    for y in 0..ch {
        for x in 0..cw {
            let p = src[((cy + y) * sw + cx + x) as usize];
            let i = (y * cw + x) as usize;
            planes[0][i] = ((p >> 16) & 0xFF) as f32;
            planes[1][i] = ((p >> 8) & 0xFF) as f32;
            planes[2][i] = (p & 0xFF) as f32;
        }
    }

    let resampled = planes
        .iter()
        .map(|plane| resample_plane(plane, cw, ch, dw, dh))
        .collect::<Vec<_>>();

    let mut out = Vec::with_capacity((dw * dh) as usize);
    for i in 0..(dw * dh) as usize {
        let clamp8 = |v: f32| v.round().clamp(0.0, 255.0) as u32;
        let r = clamp8(resampled[0][i]);
        let g = clamp8(resampled[1][i]);
        let b = clamp8(resampled[2][i]);
        // 不透明窗口画面：alpha=255，预乘分量即直通分量。
        out.push(0xFF_000000 | (r << 16) | (g << 8) | b);
    }
    Some(out)
}

/// 单通道分离式重采样：横向 `cw→dw`，再纵向 `ch→dh`。
fn resample_plane(plane: &[f32], cw: i32, ch: i32, dw: i32, dh: i32) -> Vec<f32> {
    // 横向：ch 行 × dw 列。
    let mut tmp = vec![0f32; (ch * dw) as usize];
    for y in 0..ch {
        let row = &plane[(y * cw) as usize..((y + 1) * cw) as usize];
        let sampled = sample_axis(row, cw, dw);
        tmp[(y * dw) as usize..((y + 1) * dw) as usize].copy_from_slice(&sampled);
    }
    // 纵向：dw 列 × dh 行。
    let mut out = vec![0f32; (dh * dw) as usize];
    for x in 0..dw {
        let col: Vec<f32> = (0..ch).map(|y| tmp[(y * dw + x) as usize]).collect();
        let sampled = sample_axis(&col, ch, dh);
        for y in 0..dh {
            out[(y * dw + x) as usize] = sampled[y as usize];
        }
    }
    out
}

/// 一维重采样：降采样走 box 面积平均（带边缘重叠权重），放大走双线性。
fn sample_axis(line: &[f32], src: i32, dst: i32) -> Vec<f32> {
    let scale = src as f32 / dst as f32;
    let mut out = Vec::with_capacity(dst as usize);
    for d in 0..dst {
        let center = (d as f32 + 0.5) * scale - 0.5;
        let value = if scale >= 1.0 {
            // box：目标格对应源区间 [d*scale, (d+1)*scale)，逐像素按重叠长度加权平均。
            let left = d as f32 * scale;
            let right = (d as f32 + 1.0) * scale;
            let i0 = left.floor().max(0.0) as i32;
            let i1 = (right.ceil() - 1.0).min((src - 1) as f32) as i32;
            let mut acc = 0f32;
            let mut weight_sum = 0f32;
            for i in i0..=i1 {
                let a = left.max(i as f32);
                let b = right.min((i + 1) as f32);
                let w = (b - a).max(0.0);
                acc += line[i as usize] * w;
                weight_sum += w;
            }
            if weight_sum > 0.0 {
                acc / weight_sum
            } else {
                let nearest = center.round().clamp(0.0, (src - 1) as f32) as usize;
                line[nearest]
            }
        } else {
            // 双线性：左右邻居按小数部分插值。
            let i0 = center.floor().clamp(0.0, (src - 1) as f32) as i32;
            let mut frac = center - i0 as f32;
            if i0 >= src - 1 {
                frac = 0.0;
            }
            let i1 = (i0 + 1).min(src - 1);
            line[i0 as usize] * (1.0 - frac) + line[i1 as usize] * frac
        };
        out.push(value);
    }
    out
}

// ---------------------------------------------------------------------------
// 单测（不依赖真实窗口：纯像素管线）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_frame_is_rejected() {
        let (w, h) = (8, 8);
        let px = vec![0u32; (w * h) as usize];
        assert!(looks_empty(&px, w, h));
    }

    #[test]
    fn uniform_color_is_rejected() {
        let (w, h) = (8, 8);
        let px = vec![0xFF_30_40_50u32; (w * h) as usize];
        assert!(looks_empty(&px, w, h));
    }

    #[test]
    fn mixed_frame_is_kept() {
        let (w, h) = (8, 8);
        let mut px = vec![0xFF_10_20_30u32; (w * h) as usize];
        for p in px.iter_mut().step_by(3) {
            *p = 0xFF_C0_80_40;
        }
        assert!(!looks_empty(&px, w, h));
    }

    #[test]
    fn cover_resample_hits_target_size() {
        let src = vec![0xFF_20_40_60u32; (40 * 30) as usize];
        let out = resize_cover(&src, 40, 30, 300, 190).expect("重采样成功");
        assert_eq!(out.len(), (300 * 190) as usize);
        // 纯色块面积平均后仍是同色，不出现摩尔纹偏色。
        assert!(out.iter().all(|p| *p == 0xFF_20_40_60));
    }

    #[test]
    fn cover_resample_crops_without_distortion() {
        // 源 100×100（正方）→ 目标 300×190（宽幅）：应居中裁成宽幅再缩放，不拉伸。
        let src: Vec<u32> = (0..100 * 100)
            .map(|i| {
                let y = (i / 100) as u32;
                0xFF_00_00_00 | (y << 16)
            })
            .collect();
        let out = resize_cover(&src, 100, 100, 300, 190).expect("重采样成功");
        assert_eq!(out.len(), (300 * 190) as usize);
        // 裁掉的是左右，垂直方向仍覆盖完整高度：上下行的红色梯度应保留。
        let top = out[0];
        let bottom = out[(190 * 300 - 1) as usize];
        assert_ne!(top, bottom);
    }

    #[test]
    fn resample_rejects_degenerate() {
        let src = vec![0xFF_11_22_33u32; 16];
        assert!(resize_cover(&src, 4, 4, 0, 4).is_none());
        assert!(resize_cover(&src, 4, 4, 4, -1).is_none());
        assert!(resize_cover(&src, 4, 4, 4, 4).is_some());
    }

    #[test]
    fn sample_axis_downscale_averages_block() {
        let line = vec![0.0f32, 10.0, 10.0, 10.0];
        let out = sample_axis(&line, 4, 2);
        assert_eq!(out.len(), 2);
        // 第一格覆盖 0、1 两像素，平均 5；第二格覆盖 2、3，平均 10。
        assert!((out[0] - 5.0).abs() < 0.01);
        assert!((out[1] - 10.0).abs() < 0.01);
    }
}
