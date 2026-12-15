//! Genie 最小化动画挂载点（留给 Dock 点按接线；本模块不改动 `dock.rs`）。
//!
//! Dock 点按最小化时从这里调 [`play_genie_minimize`]：抓目标窗口快照 → 朝槽位播一次
//! genie 动画；源窗口的状态处置（最小化 / 账本还原）由调用方负责，本模块只负责动画，
//! 不改源窗口的 z 序、不抢焦点。

#[cfg(windows)]
use isle_win32::genie_anim::{self, AnimRect, PlayResult};
#[cfg(windows)]
use isle_win32::RawHandle;

/// 朝 Dock 槽位播一次 genie 最小化。
///
/// `target_hwnd`：目标窗口句柄（只读其状态）；
/// `from_rect` / `to_rect`：源窗口矩形与槽位矩形 `(left, top, right, bottom)`。
/// 播放失败（抓不到快照 / 建不出分层窗口）返回 `None`。
#[cfg(windows)]
#[allow(dead_code)] // 留给 Dock 点按接线，暂未被调用
pub fn play_genie_minimize(
    target_hwnd: RawHandle,
    from_rect: (i32, i32, i32, i32),
    to_rect: (i32, i32, i32, i32),
) -> Option<PlayResult> {
    let from = AnimRect {
        left: from_rect.0,
        top: from_rect.1,
        right: from_rect.2,
        bottom: from_rect.3,
    };
    let to = AnimRect {
        left: to_rect.0,
        top: to_rect.1,
        right: to_rect.2,
        bottom: to_rect.3,
    };
    genie_anim::play_minimize(target_hwnd, from, to)
}
