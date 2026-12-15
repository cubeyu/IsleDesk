//! Dock 图标悬停预览：把源窗口通过 DWM 缩略图贴进一个分层置顶小窗。
//!
//! 机制移植自 Muelle（MIT，Copyright (c) 2026 Muelle contributors）：源窗口**不抓位图**，
//! 直接 `DwmRegisterThumbnail` 贴进预览窗客户区；底板沿用仓库现有玻璃画法与 tokens。
//!
//! 生命周期（与 `dock.rs` 帧循环接线）：
//! - 指针悬停同一图标 ≥ [`HOVER_DELAY_MS`] 且对应窗口可见 → 弹出；
//! - 离开 / 换图标 → [`HIDE_DELAY_MS`] 后收起；
//! - 源窗口关闭 / 最小化 → 注销缩略图并收起。
//!
//! 开关：`ISLEDESK_DOCK_PREVIEW=0` 关闭；`ISLEDESK_DOCK_PREVIEW_DUMP=<abs bmp>`
//! 把底板位图写盘供 QA 取证。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use isle_core::dock::{Layout, Rect};
use isle_core::surface::Appearance;
use isle_core::tokens::Color;

use isle_win32::apps;
use isle_win32::surface::{present, Dib};
use isle_win32::thumbnail::Thumbnail;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowPos, ShowWindow,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

/// 悬停多久才弹预览（毫秒）。
const HOVER_DELAY_MS: Duration = Duration::from_millis(300);
/// 离开 / 换图标后多久收起（毫秒）。
const HIDE_DELAY_MS: Duration = Duration::from_millis(150);
/// 预览缩略图最大宽 / 高（物理像素）。
const PREVIEW_MAX_W: i32 = 320;
const PREVIEW_MAX_H: i32 = 240;
/// 底板内边距：缩略图与底板边缘的留白。
const PREVIEW_PAD: i32 = 10;
/// 预览底板圆角（物理像素）。
const PREVIEW_RADIUS: i32 = 12;
/// 预览底板距图标上沿的间隙（物理像素）。
const PREVIEW_GAP: i32 = 12;

/// 预览窗口类名。
const PREVIEW_CLASS: &str = "IsleDesk.DockPreview.Window";

/// 预览诊断打点，落到 `%APPDATA%\IsleDesk\isled.log`（只在弹出 / 跳过边界写，不刷帧）。
fn log(msg: &str) {
    crate::app::log_event("preview", msg);
}

/// 激活中的预览。
struct Active {
    /// 源窗口句柄。
    source: isize,
    /// 对应的 Dock 格索引。
    index: usize,
    /// DWM 缩略图（RAII：持有期间注册有效，析构即注销）。
    #[allow(dead_code)]
    thumbnail: Thumbnail,
}

/// 悬停预览运行态。挂在 `Dock` 后面，全部在 UI 线程访问。
pub(crate) struct Preview {
    active: Option<Active>,
    /// 收起调度时刻；`None` = 不在待收态。
    hide_at: Option<Instant>,
    /// 当前悬停起算时刻（≥300 ms 才弹）。
    hover_since: Option<Instant>,
    /// 预览窗口类是否已注册。
    class_registered: bool,
    /// 预览顶层窗口句柄（复用；收起只隐藏不销毁）。
    hwnd: isize,
    /// 底板离屏位图。
    surface: Option<Dib>,
    /// 已记过一次"弹不出"日志的悬停格：避免 240 Hz 把日志刷爆。
    last_miss: Option<usize>,
}

impl Preview {
    pub(crate) fn new() -> Self {
        Self {
            active: None,
            hide_at: None,
            hover_since: None,
            class_registered: false,
            hwnd: 0,
            surface: None,
            last_miss: None,
        }
    }

    /// `ISLEDESK_DOCK_PREVIEW=0/off/false/no/disabled` 关闭预览。
    fn disabled() -> bool {
        matches!(
            std::env::var("ISLEDESK_DOCK_PREVIEW")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "0" | "off" | "false" | "no" | "disabled"
        )
    }

    /// 每帧按当前悬停目标推进预览（弹 / 待收 / 保持）。
    ///
    /// `hover` 为当前悬停格；`targets` 为 Dock 项目标；`layout` 几何用于算贴图位置。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(
        &mut self,
        hover: Option<usize>,
        targets: &[String],
        layout: &Layout,
        win_x: i32,
        win_y: i32,
        app: &Appearance,
        now: Instant,
    ) {
        if Self::disabled() {
            self.hide();
            return;
        }
        let desired = hover.filter(|&i| targets.get(i).is_some());

        match &self.active {
            Some(active) if Some(active.index) == desired => {
                // 同一格保持：源窗口没了才收。
                if !apps::window_is_alive_visible(active.source) {
                    self.hide();
                }
                return;
            }
            Some(_) => {
                // 换图标 / 离开：150 ms 后再真收，避免指针在格间抖动反复弹收。
                if self.hide_at.is_none() {
                    self.hide_at = Some(now + HIDE_DELAY_MS);
                }
                return;
            }
            None => {}
        }

        match desired {
            Some(index) => {
                let since = self.hover_since.get_or_insert(now);
                if now.duration_since(*since) < HOVER_DELAY_MS {
                    return;
                }
                let Some(target) = targets.get(index).cloned() else {
                    return;
                };
                let tile = layout
                    .tiles
                    .get(index)
                    .map(|t| Rect::new(win_x + t.x, win_y + t.y, t.w, t.h));
                if let Some(tile) = tile {
                    self.open(index, &target, &tile, app);
                }
            }
            None => self.hover_since = None,
        }
    }

    /// 定时器兜底：待收到点收起；源窗口关闭 / 最小化立即收起。
    pub(crate) fn tick(&mut self, now: Instant) {
        if let Some(due) = self.hide_at {
            if now >= due {
                self.hide();
                return;
            }
        }
        if let Some(active) = &self.active {
            if !apps::window_is_alive_visible(active.source) {
                self.hide();
            }
        }
    }

    /// 立即收起：注销缩略图、隐藏底板窗口。
    pub(crate) fn hide(&mut self) {
        self.active = None; // 缩略图 RAII 注销
        self.hide_at = None;
        self.hover_since = None;
        self.last_miss = None;
        if self.hwnd != 0 {
            unsafe {
                ShowWindow(self.hwnd as HWND, SW_HIDE);
            }
        }
    }

    /// 进程退出时清理：收起并销毁预览窗口。
    pub(crate) fn shutdown(&mut self) {
        self.hide();
        if self.hwnd != 0 {
            unsafe {
                let _ = DestroyWindow(self.hwnd as HWND);
            }
            self.hwnd = 0;
        }
        self.surface = None;
    }

    // ------------------------------------------------------------------
    // 内部
    // ------------------------------------------------------------------

    /// 弹出某一格的预览：找源窗口 → 注册缩略图 → 摆位 → 画底板 → 显示。
    /// 同一条"弹不出"原因只记一次，换格 / 收起后再记。
    fn miss(&mut self, index: usize, msg: &str) {
        if self.last_miss != Some(index) {
            self.last_miss = Some(index);
            log(msg);
        }
    }

    fn open(&mut self, index: usize, target: &str, tile: &Rect, app: &Appearance) {
        let sources = apps::windows_for_target(target);
        if sources.is_empty() {
            self.miss(
                index,
                &format!("open 跳过：未找到归属 `{target}` 的可见顶层窗口"),
            );
            return;
        }
        let Some(&source) = sources.first() else {
            return;
        };
        if !apps::window_is_alive_visible(source) {
            self.miss(index, "open 跳过：源窗口已关闭 / 最小化");
            return;
        }
        if !self.ensure_window() {
            self.miss(index, "open 失败：预览窗创建失败");
            return;
        }
        let thumbnail = match Thumbnail::register(self.hwnd, source) {
            Ok(t) => t,
            Err(e) => {
                self.miss(index, &format!("DwmRegisterThumbnail 失败：{e}"));
                return;
            }
        };
        let (src_w, src_h) = thumbnail.source_size().unwrap_or((16, 9));
        let (tw, th) = fit_thumbnail(src_w, src_h);

        let pad = PREVIEW_PAD;
        let w = tw + 2 * pad;
        let h = th + 2 * pad;
        let (x, y) = place(tile, w, h);

        self.present_backdrop(w, h, app, x, y);

        let thumb_rect = RECT {
            left: pad,
            top: pad,
            right: pad + tw,
            bottom: pad + th,
        };
        // 照 Muelle：可见、不透明、贴客户区外的标题栏也保留（source_client_area_only=false）。
        if thumbnail.update(thumb_rect, 255, true, false).is_err() {
            self.miss(index, "DwmUpdateThumbnailProperties 失败");
            return;
        }

        unsafe {
            ShowWindow(self.hwnd as HWND, SW_SHOWNOACTIVATE);
            SetWindowPos(
                self.hwnd as HWND,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }

        self.last_miss = None;
        log(&format!(
            "预览弹出：index={index} source={source} 源尺寸={src_w}x{src_h} 预览={w}x{h} @({x},{y})"
        ));
        self.active = Some(Active {
            source,
            index,
            thumbnail,
        });
    }

    /// 建窗（复用）；类只注册一次。失败返回 `false`。
    fn ensure_window(&mut self) -> bool {
        if self.hwnd != 0 {
            return true;
        }
        let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
        if hinstance.is_null() {
            return false;
        }
        if !self.class_registered {
            let class = wide(PREVIEW_CLASS);
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(preview_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            if unsafe { RegisterClassW(&wc) } == 0 {
                return false;
            }
            self.class_registered = true;
        }

        let title = wide("IsleDesk Preview");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                wide(PREVIEW_CLASS).as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return false;
        }
        self.hwnd = hwnd as isize;
        true
    }

    /// 画玻璃底板并提交到预览窗口（缩略图由 DWM 贴在底板之上）。
    fn present_backdrop(&mut self, w: i32, h: i32, app: &Appearance, x: i32, y: i32) {
        self.surface = Dib::new(w, h);
        let Some(ref mut surf) = self.surface else {
            return;
        };
        surf.clear();
        paint_backdrop(surf.pixels(), w, h, app);

        if let Some(dump) = dump_path() {
            dump_bmp(&dump, surf);
        }
        let _ = present(self.hwnd, surf, x, y);
    }
}

/// 按源窗口宽高比把缩略图收进 `PREVIEW_MAX_W × PREVIEW_MAX_H`。
fn fit_thumbnail(src_w: i32, src_h: i32) -> (i32, i32) {
    let ratio = if src_w > 0 && src_h > 0 {
        src_w as f32 / src_h as f32
    } else {
        16.0 / 9.0
    };
    let mut tw = PREVIEW_MAX_W as f32;
    let mut th = tw / ratio;
    if th > PREVIEW_MAX_H as f32 {
        th = PREVIEW_MAX_H as f32;
        tw = th * ratio;
    }
    (tw.round().max(8.0) as i32, th.round().max(8.0) as i32)
}

/// 贴到图标上方 12 px，水平居中于图标；夹进工作区。
fn place(tile: &Rect, w: i32, h: i32) -> (i32, i32) {
    let cx = tile.x + tile.w / 2;
    let mut x = cx - w / 2;
    let mut y = tile.y - PREVIEW_GAP - h;
    if let Some((wx, _wy, ww, wh)) = apps::work_area() {
        x = x.clamp(wx, wx + ww - w.max(1));
        y = y.clamp(0, wh - h.max(1));
    }
    (x, y)
}

/// 圆角矩形有符号距离（<0 在内部）；与 `dock.rs` 同一套 SDF 口径。
fn sdf_round_rect(x: f32, y: f32, rect: Rect, radius: f32) -> f32 {
    let r = radius
        .max(0.0)
        .min(rect.w as f32 / 2.0)
        .min(rect.h as f32 / 2.0);
    let cx = rect.x as f32 + rect.w as f32 / 2.0;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    let qx = (x - cx).abs() - (rect.w as f32 / 2.0 - r);
    let qy = (y - cy).abs() - (rect.h as f32 / 2.0 - r);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// 画半透明玻璃底板：竖向渐变罩层 + 1px 描边，取值全来自 `app.material` tokens。
fn paint_backdrop(px: &mut [u32], w: i32, h: i32, app: &Appearance) {
    let mat = app.material;
    let rect = Rect::new(0, 0, w, h);
    let radius = PREVIEW_RADIUS as f32;
    let border = mat.border.color;

    for y in 0..h {
        let t = y as f32 / h.max(1) as f32;
        let fill = lerp_color(mat.fill, mat.fill_2, t);
        for x in 0..w {
            let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            px[(y * w + x) as usize] = premul(fill, cov);
        }
    }

    // 描边：沿圆角矩形外沿 1px，alpha 取 token 边框色。
    let half = mat.border.width.max(1.0) / 2.0;
    for y in 0..h {
        for x in 0..w {
            let d = sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let cov = (half + 0.5 - d.abs()).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = (y * w + x) as usize;
                px[idx] = premul(border, cov * border.a);
            }
        }
    }
}

/// 竖向渐变插值（直通颜色空间，alpha 一起插值）。
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: (a.r as f32 + (b.r as f32 - a.r as f32) * t).round() as u8,
        g: (a.g as f32 + (b.g as f32 - a.g as f32) * t).round() as u8,
        b: (a.b as f32 + (b.b as f32 - a.b as f32) * t).round() as u8,
        a: a.a + (b.a - a.a) * t,
    }
}

/// 直通颜色 → 预乘 BGRA（`cov` 为圆角 / 描边覆盖率 0..1）。
fn premul(c: Color, cov: f32) -> u32 {
    let a = (c.a * cov).clamp(0.0, 1.0);
    if a <= 0.0 {
        return 0;
    }
    let ar = (c.r as f32 * a).round().clamp(0.0, 255.0) as u32;
    let ag = (c.g as f32 * a).round().clamp(0.0, 255.0) as u32;
    let ab = (c.b as f32 * a).round().clamp(0.0, 255.0) as u32;
    let aa = (a * 255.0).round() as u32;
    ab | (ag << 8) | (ar << 16) | (aa << 24)
}

/// QA 取证路径：`ISLEDESK_DOCK_PREVIEW_DUMP=<abs bmp>`。
fn dump_path() -> Option<PathBuf> {
    let v = std::env::var_os("ISLEDESK_DOCK_PREVIEW_DUMP")?;
    let p = PathBuf::from(v);
    p.parent().is_some().then_some(p)
}

/// 把底板 DIB 写成 32bpp BMP（仅 QA dump 用，失败静默）。
fn dump_bmp(path: &PathBuf, dib: &mut Dib) {
    let w = dib.width();
    let h = dib.height();
    let px = dib.pixels();
    let image_bytes = (w as u32) * (h as u32) * 4;
    let mut out = Vec::with_capacity((54 + image_bytes) as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(54 + image_bytes).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&image_bytes.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..h).rev() {
        for x in 0..w {
            out.extend_from_slice(&px[(y * w + x) as usize].to_le_bytes());
        }
    }
    let _ = std::fs::write(path, out);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 预览窗口过程：分层窗口走 `UpdateLayeredWindow` 提交，不处理自绘消息。
unsafe extern "system" fn preview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect_ratio() {
        // 16:9 宽屏：宽吃满 320，高 180。
        let (tw, th) = fit_thumbnail(1600, 900);
        assert_eq!((tw, th), (320, 180));
        // 竖屏：高吃满 240，宽按比例收窄。
        let (tw, th) = fit_thumbnail(600, 1000);
        assert_eq!(th, 240);
        assert!(tw < 240);
    }

    #[test]
    fn fit_falls_back_to_wide_on_bad_source() {
        let (tw, th) = fit_thumbnail(0, 0);
        assert!(tw > 0 && th > 0);
        assert!((tw as f32 / th as f32 - 16.0 / 9.0).abs() < 0.01);
    }

    #[test]
    fn premul_zero_alpha_is_transparent() {
        let c = Color::rgba(200, 100, 50, 0.5);
        assert_eq!(premul(c, 0.0), 0);
        let p = premul(c, 1.0);
        assert_eq!(p >> 24, 128);
    }
}
