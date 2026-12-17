//! 分层窗口合成用的 32bpp DIB 与 `UpdateLayeredWindow` 提交。
//!
//! Dock 走「逐像素合成 + 分层窗口」路线：先用 [`Dib`] 画好一整张 BGRA 位图，
//! 再整张提交给窗口，避免 `WM_PAINT` 抖动。约定：
//! - 位图自上而下（`biHeight` 为负），像素为**预乘 alpha** 的 BGRA。
//! - 任何 Win32 失败都不 panic，返回 `None` / [`WinError`]。

use core::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, RGBQUAD,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::error::WinError;
use crate::RawHandle;

/// 一张自上而下的 32bpp DIB 及其兼容 DC。
pub struct Dib {
    hdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

// 只在创建它的线程（UI 线程）上使用；跨线程不共享，故手动放宽 Send。
unsafe impl Send for Dib {}

impl Dib {
    /// 新建 `width × height` 的 32bpp DIB（内容清零 = 全透明）。
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let hdc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if hdc.is_null() {
            return None;
        }

        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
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
        let bmp = unsafe {
            CreateDIBSection(
                hdc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            )
        };
        if bmp.is_null() || bits.is_null() {
            unsafe {
                let _ = DeleteDC(hdc);
            }
            return None;
        }

        let old = unsafe { SelectObject(hdc, bmp) };
        Some(Self {
            hdc,
            bmp,
            old,
            bits: bits as *mut u32,
            width,
            height,
        })
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    /// 供 GDI 绘制使用（`DrawIconEx` 等），以 `isize` 暴露。
    pub fn hdc(&self) -> RawHandle {
        self.hdc as isize
    }

    /// 可写像素视图（BGRA，预乘 alpha）。
    pub fn pixels(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    /// 整张清零（全透明）。
    pub fn clear(&mut self) {
        for px in self.pixels() {
            *px = 0;
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                let _ = SelectObject(self.hdc, self.old);
            }
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.hdc);
        }
    }
}

/// 从一张 DIB 里切出的一块源矩形（左上角 `x, y`，尺寸 `w × h`）。
///
/// 四个都是 `i32`，位置调用太容易把宽高错当左上角传，所以打包成一个类型。
#[derive(Clone, Copy, Debug)]
pub struct SrcRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl SrcRect {
    /// 整张 DIB。
    pub fn whole(dib: &Dib) -> Self {
        Self {
            x: 0,
            y: 0,
            w: dib.width,
            h: dib.height,
        }
    }
}

/// 把整张 DIB 提交到分层窗口，并同时移动窗口到 `(x, y)`（屏幕坐标）。
pub fn present(hwnd: RawHandle, dib: &Dib, x: i32, y: i32) -> Result<(), WinError> {
    present_rect(hwnd, dib, x, y, SrcRect::whole(dib))
}

/// 提交 DIB 里的一块 `src.w × src.h` 到窗口，窗口变成 `src.w × src.h` 并落在 `(x, y)`。
///
/// 为什么要这么切：岛的宽度是**弹簧推出来的连续值**（192 → 480 之间每一帧都不同），
/// 每帧重建一张 DIB 太浪费；这里一张最宽的缓冲不动，只换 `psize` + `pptSrc`。
pub fn present_rect(
    hwnd: RawHandle,
    dib: &Dib,
    x: i32,
    y: i32,
    rect: SrcRect,
) -> Result<(), WinError> {
    let SrcRect {
        x: src_x,
        y: src_y,
        w,
        h,
    } = rect;
    if w <= 0 || h <= 0 || src_x < 0 || src_y < 0 || src_x + w > dib.width || src_y + h > dib.height
    {
        return Err(WinError::unsupported("UpdateLayeredWindow(源矩形越界)"));
    }
    let dst = POINT { x, y };
    let size = SIZE { cx: w, cy: h };
    let src = POINT { x: src_x, y: src_y };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let ok = unsafe {
        UpdateLayeredWindow(
            hwnd as HWND,
            std::ptr::null_mut(),
            &dst,
            &size,
            dib.hdc,
            &src,
            0,
            &blend,
            ULW_ALPHA,
        )
    };
    if ok == 0 {
        Err(WinError::last("UpdateLayeredWindow"))
    } else {
        Ok(())
    }
}
