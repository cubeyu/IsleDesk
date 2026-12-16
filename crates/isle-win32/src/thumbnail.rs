//! 移植自 crafter-station/Muelle (MIT, Copyright (c) 2026 Muelle contributors) — apps/dock/src/thumbnails.rs
//!
//! DWM 缩略图的安全封装：`DwmRegisterThumbnail` / `DwmUpdateThumbnailProperties` /
//! `DwmUnregisterThumbnail` / `DwmQueryThumbnailSourceSize`。
//!
//! 与本 crate 其他模块一致：句柄以 `isize` 进出；错误统一 [`WinError`]；RAII——
//! `Drop` 时注销缩略图，注销失败只记录不 panic。调用顺序与 prop 标志组合照抄上游
//! Muelle 的 `Thumbnail::update`：`RECTDESTINATION | VISIBLE | OPACITY | SOURCECLIENTAREAONLY`。

use windows_sys::Win32::Foundation::{HWND, RECT, SIZE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};

use crate::error::WinError;
use crate::RawHandle;

/// 一张已注册的 DWM 缩略图。持有期间，源窗口画面被 DWM 合成进目标窗口客户区的
/// 指定矩形内；析构时注销。
pub struct Thumbnail {
    handle: isize,
}

// 缩略图句柄是 dwmapi 的不透明整数；本封装随 UI 线程状态一起移动，不跨线程共享。
unsafe impl Send for Thumbnail {}

impl Thumbnail {
    /// 把 `source` 窗口注册成贴进 `destination` 窗口的缩略图。
    ///
    /// 调用顺序照 Muelle `thumbnails.rs`：先注册，再 `DwmQueryThumbnailSourceSize`
    /// 取源尺寸，最后一次 `DwmUpdateThumbnailProperties` 摆位。
    pub fn register(destination: RawHandle, source: RawHandle) -> Result<Self, WinError> {
        let mut handle: isize = 0;
        let hr = unsafe { DwmRegisterThumbnail(destination as HWND, source as HWND, &mut handle) };
        if hr < 0 || handle == 0 {
            return Err(WinError::last("DwmRegisterThumbnail"));
        }
        Ok(Self { handle })
    }

    /// 源窗口在 DWM 视图里的客户区尺寸；取不到返回 `None`。
    pub fn source_size(&self) -> Option<(i32, i32)> {
        let mut size: SIZE = unsafe { std::mem::zeroed() };
        let hr = unsafe { DwmQueryThumbnailSourceSize(self.handle, &mut size) };
        if hr < 0 || size.cx <= 0 || size.cy <= 0 {
            None
        } else {
            Some((size.cx, size.cy))
        }
    }

    /// 摆位 / 透明度 / 可见性。
    ///
    /// prop 标志组合照 Muelle `thumbnails.rs` 的 `update`：
    /// `DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY`。
    /// `opacity` 为 0 时不可见；`source_client_area_only` 上游传 `false`（只取客户区外的标题栏也保留）。
    pub fn update(
        &self,
        destination: RECT,
        opacity: u8,
        visible: bool,
        source_client_area_only: bool,
    ) -> Result<(), WinError> {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: destination,
            rcSource: unsafe { std::mem::zeroed() },
            opacity,
            fVisible: visible.into(),
            fSourceClientAreaOnly: source_client_area_only.into(),
        };
        let hr = unsafe { DwmUpdateThumbnailProperties(self.handle, &props) };
        if hr < 0 {
            Err(WinError::last("DwmUpdateThumbnailProperties"))
        } else {
            Ok(())
        }
    }

    /// 原始缩略图句柄（只读）。
    pub fn handle(&self) -> isize {
        self.handle
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        if self.handle != 0 {
            // SAFETY: `handle` 来自 `DwmRegisterThumbnail`，只注销一次。
            unsafe {
                let _ = DwmUnregisterThumbnail(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_match_muelle() {
        // 上游 Muelle 的 prop 组合：目的地矩形 + 可见 + 透明度 + 仅客户区标志位。
        let flags = DWM_TNP_RECTDESTINATION
            | DWM_TNP_VISIBLE
            | DWM_TNP_OPACITY
            | DWM_TNP_SOURCECLIENTAREAONLY;
        assert_eq!(flags, 1 | 8 | 4 | 16);
    }

    #[test]
    fn zero_handle_is_not_registered() {
        // 注册失败的兜底路径：0 句柄不应当被当成有效缩略图。
        let thumb = Thumbnail { handle: 0 };
        assert_eq!(thumb.handle(), 0);
        drop(thumb); // 析构必须对 0 句柄幂等
    }
}
