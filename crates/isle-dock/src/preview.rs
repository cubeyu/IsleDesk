//! 悬停缩略图：一个**独立的分层小窗**，内容是 `wincap::capture_thumbnail` 真抓的窗口画面。
//!
//! 为什么单独开窗而不是画进 Dock 窗口：Dock 窗口只有 120 px 高（96 面板 + 上下溢出），
//! 缩略图要浮在面板**上方**。塞进同一个 DIB 会让 Dock 的命中区域跟着变大，
//! 于是"鼠标一移到缩略图上 Dock 就认为离开了"——那正是全屏叠层那条老路的变种。
//!
//! 红线照旧：`WS_EX_NOACTIVATE`（不抢焦点）、`WM_PAINT` 交 `DefWindowProcW`、
//! 不用 `WDA_EXCLUDEFROMCAPTURE`（它会让窗口从截图里消失，验收取不到证据）。
//!
//! 抓不到就 `hide()` + 由调用方打"降级"诊断行，**绝不拿占位图冒充真缩略图**。

#![cfg(windows)]

use core::ffi::c_void;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, ShowWindow, SW_HIDE,
    SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use isle_core::pix::{Img, ImgMut};

use crate::{blit_over, fill_round_rect};

const CLASS: &str = "IsleDeskDockPreview";

/// 整窗尺寸：缩略图 240×150 + 四周 12 px 内边距。
pub const PW: i32 = 264;
pub const PH: i32 = 174;
/// 缩略图像素尺寸（抓取目标尺寸，等比铺满）。
pub const THUMB_W: i32 = 240;
pub const THUMB_H: i32 = 150;
/// 圆角（物理像素）。
const RADIUS: i32 = 18;

/// 一块缩略图浮层。
pub struct Preview {
    hwnd: HWND,
    dib: isle_win32::surface::Dib,
    visible: bool,
}

fn class_wide() -> Vec<u16> {
    CLASS.encode_utf16().chain([0u16]).collect()
}

impl Preview {
    /// 建窗（不显示）。建不起来返回 `None`，调用方据此降级。
    pub fn create() -> Option<Self> {
        let hinstance = unsafe { GetModuleHandleW(core::ptr::null_mut()) };
        let class = class_wide();
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: core::ptr::null_mut(),
            hCursor: core::ptr::null_mut(),
            hbrBackground: core::ptr::null_mut(),
            lpszMenuName: core::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        unsafe {
            RegisterClassW(&wc);
        }
        let title: Vec<u16> = "IsleDesk Dock Preview\0".encode_utf16().collect();
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                hinstance,
                core::ptr::null::<c_void>(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        Some(Self {
            hwnd,
            dib: isle_win32::surface::Dib::new(PW, PH)?,
            visible: false,
        })
    }

    /// 显示一张缩略图（BGRA 预乘，`tw×th` 必须等于 `THUMB_W×THUMB_H`）。
    ///
    /// `screen_x/screen_y` 是**整窗左上角**的屏幕坐标。
    pub fn show(&mut self, thumb: &[u32], screen_x: i32, screen_y: i32) {
        if thumb.len() != (THUMB_W * THUMB_H) as usize {
            return;
        }
        {
            let mut cv = {
                let px = self.dib.pixels();
                for p in px.iter_mut() {
                    *p = 0;
                }
                ImgMut::new(px, PW, PH)
            };
            // 底板：半透明深色圆角卡片
            fill_round_rect(&mut cv, 0, 0, PW, PH, RADIUS, 0xE6_1C_1F_26);
            // 缩略图：居中贴，四周留 12
            let ox = (PW - THUMB_W) / 2;
            let oy = (PH - THUMB_H) / 2;
            blit_over(&mut cv, Img::new(thumb, THUMB_W, THUMB_H), ox, oy);
            // 一圈 1 px 亮边：压住截图边缘的毛刺，也让"这是真画面"更明显
            {
                let px = cv.as_px_mut();
                for x in ox..ox + THUMB_W {
                    for y in [oy, oy + THUMB_H - 1] {
                        let d = &mut px[(y * PW + x) as usize];
                        *d = 0x40_FF_FF_FF;
                    }
                }
                for y in oy..oy + THUMB_H {
                    for x in [ox, ox + THUMB_W - 1] {
                        let d = &mut px[(y * PW + x) as usize];
                        *d = 0x40_FF_FF_FF;
                    }
                }
            }
            clip_round(&mut cv, 0, 0, PW, PH, RADIUS);
        }
        let _ = isle_win32::surface::present(self.hwnd as isize, &self.dib, screen_x, screen_y);
        if !self.visible {
            unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.visible = true;
        }
    }

    /// 收起浮层（保留窗口对象，下次直接复用）。
    pub fn hide(&mut self) {
        if self.visible {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.visible = false;
        }
    }

    /// 关窗（`WM_DESTROY` 时调）。
    pub fn destroy(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = core::ptr::null_mut();
            self.visible = false;
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

/// 四角裁圆（和 Dock 面板同一套判据；预乘 RGBA 直接清零即"透"）。
fn clip_round(dst: &mut ImgMut<'_, u32>, x0: i32, y0: i32, w: i32, h: i32, radius: i32) {
    let (dw, dh) = (dst.w(), dst.h());
    let dst = dst.as_px_mut();
    let r = radius.max(0).min(w / 2).min(h / 2);
    for y in 0..h {
        let ty = y0 + y;
        if ty < 0 || ty >= dh {
            continue;
        }
        for x in 0..w {
            if !(x < r || x >= w - r) || !(y < r || y >= h - r) {
                continue;
            }
            let ccx = if x < r { r } else { w - r - 1 };
            let ccy = if y < r { r } else { h - r - 1 };
            let dx = x - ccx;
            let dy = y - ccy;
            if dx * dx + dy * dy > r * r {
                let tx = x0 + x;
                if tx >= 0 && tx < dw {
                    dst[(ty * dw + tx) as usize] = 0;
                }
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    // 只用 UpdateLayeredWindow 出画；WM_PAINT 交回默认处理（自己重绘 = 重绘风暴）。
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
