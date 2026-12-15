//! 指针输入：命中测试、`TrackMouseEvent`、`WM_MOUSEMOVE` 的落地（Win32 侧）。
//!
//! 纯逻辑在 [`isle_core::input`]；这里只和消息打交道。
//!
//! v0.0.3 的 P0「真鼠标悬停不放大」根因（已确认）：`dock.rs` 的 wndproc 里
//! `WM_MOUSEMOVE => 0`——消息到了但被丢弃，悬停只能靠帧循环轮询指针，
//! 而帧循环在"静止且无脏区"时会停摆，于是真指针永远唤不醒放大。
//! `ISLEDESK_DOCK_FORCE_HOVER=3` 绕开了输入链路，所以看起来"算法是通的"。
//!
//! 这里的职责：把 `WM_MOUSEMOVE / WM_MOUSELEAVE / WM_NCHITTEST` 变成
//! [`InputEvent`]，并保证离开事件一定登记得起来（否则最后一次悬停会永远留着）。

use isle_core::input::{HoverState, Slot};
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Controls::{HOVER_DEFAULT, WM_MOUSELEAVE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HTCLIENT, HTTRANSPARENT, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST,
};

/// 一次输入带来的语义变化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// 悬停目标变了（`None` = 移到面板空白处/移出）。
    Hover(Option<usize>),
    /// 左键放下（点击）。
    Press,
    /// 指针已离开窗口。
    Leave,
}

/// 指针消息的接线器：上层每帧把当前布局喂进来，wndproc 里转发消息。
#[derive(Debug)]
pub struct PointerInput {
    state: HoverState,
    origin: (i32, i32),
    slots: Vec<Slot>,
    panel: Slot,
}

impl PointerInput {
    pub fn new() -> Self {
        Self {
            state: HoverState::new(),
            origin: (0, 0),
            slots: Vec::new(),
            panel: Slot::new(0, 0, 0, 0),
        }
    }

    /// 布局变化后同步几何（窗口原点 + 槽位 + 面板矩形，均为物理像素）。
    pub fn set_geometry(&mut self, origin: (i32, i32), slots: Vec<Slot>, panel: Slot) {
        self.origin = origin;
        self.slots = slots;
        self.panel = panel;
    }

    pub fn target(&self) -> Option<usize> {
        self.state.target()
    }

    /// 处理一条窗口消息；不认识的返回 `None`。
    ///
    /// - `WM_MOUSEMOVE`：解码窗口内坐标（i16 符号扩展）→ 换算屏幕坐标 →
    ///   喂给状态机；需要时登记 `TrackMouseEvent(TME_LEAVE)`。仅在悬停目标
    ///   变化时回 [`InputEvent::Hover`]，否则 `None`。
    /// - `WM_MOUSELEAVE`：清空悬停，回 [`InputEvent::Leave`]。上层收到 `Leave`
    ///   应当收起弹簧（等价于一次 `Hover(None)`），不要再等 `Hover` 事件。
    /// - `WM_LBUTTONUP`：回 [`InputEvent::Press`]。
    /// - `WM_NCHITTEST`：应答值塞不进 [`InputEvent`]，这里返回 `None`；
    ///   wndproc 直接调 [`hit_test`] 取 `HTCLIENT` / `HTTRANSPARENT` 并返回。
    pub fn handle(
        &mut self,
        hwnd: isize,
        msg: u32,
        _wparam: usize,
        lparam: isize,
    ) -> Option<InputEvent> {
        match msg {
            WM_MOUSEMOVE => {
                let (lx, ly) = local_from_lparam(lparam);
                let sx = self.origin.0 + lx;
                let sy = self.origin.1 + ly;
                let inside_panel = self.panel.contains(lx, ly);
                let changed = self
                    .state
                    .on_move(sx, sy, self.origin, &self.slots, inside_panel);
                if self.state.wants_track_leave() && track_leave(hwnd) {
                    self.state.mark_tracked();
                }
                changed.map(InputEvent::Hover)
            }
            WM_MOUSELEAVE => {
                // 目标原本非空时，这里同时承载"清空悬停"的语义；上层按 Leave 收起弹簧即可。
                let _ = self.state.on_leave();
                Some(InputEvent::Leave)
            }
            WM_LBUTTONUP => Some(InputEvent::Press),
            WM_NCHITTEST => None,
            _ => None,
        }
    }

    /// 轮询兜底：`WM_MOUSEMOVE` 在某些合成/远程桌面下会漏，帧循环里调一次。
    ///
    /// 只做位置同步并回变化事件；不在这里登记 `TrackMouseEvent`（离开登记
    /// 由 `WM_MOUSEMOVE` 路径负责，避免轮询反复重登记）。
    pub fn poll(&mut self) -> Option<InputEvent> {
        let (sx, sy) = cursor_screen()?;
        let lx = sx - self.origin.0;
        let ly = sy - self.origin.1;
        let inside_panel = self.panel.contains(lx, ly);
        let changed = self
            .state
            .on_move(sx, sy, self.origin, &self.slots, inside_panel);
        changed.map(InputEvent::Hover)
    }
}

impl Default for PointerInput {
    fn default() -> Self {
        Self::new()
    }
}

/// `TrackMouseEvent(TME_LEAVE | TME_NONCLIENT)`：不登记就收不到 `WM_MOUSELEAVE`。
///
/// 失败（返回 0）时返回 `false`，不 panic；下次进入窗口状态机会再次尝试登记。
pub fn track_leave(hwnd: isize) -> bool {
    unsafe {
        let mut tme: TRACKMOUSEEVENT = core::mem::zeroed();
        tme.cbSize = core::mem::size_of::<TRACKMOUSEEVENT>() as u32;
        tme.dwFlags = TME_LEAVE | TME_NONCLIENT;
        tme.hwndTrack = hwnd as HWND;
        tme.dwHoverTime = HOVER_DEFAULT;
        TrackMouseEvent(&mut tme) != 0
    }
}

/// 光标屏幕坐标（物理像素）。委托给 [`crate::apps::cursor_pos`]，不重复封装。
pub fn cursor_screen() -> Option<(i32, i32)> {
    crate::apps::cursor_pos()
}

/// `WM_NCHITTEST` 的应答：面板内 `HTCLIENT`，面板外 `HTTRANSPARENT`（点击穿透）。
///
/// `panel` 是窗口内坐标矩形，`origin` 是窗口左上角屏幕坐标。分层窗口按像素
/// alpha 做命中，透明区自然穿透；这里只需保证"面板内一定 `HTCLIENT`"，
/// 否则悬停永远进不来。取不到坐标/矩形为空时落 `HTTRANSPARENT`，不 panic。
pub fn hit_test(
    _hwnd: isize,
    screen_x: i32,
    screen_y: i32,
    panel: Slot,
    origin: (i32, i32),
) -> isize {
    let lx = screen_x - origin.0;
    let ly = screen_y - origin.1;
    if panel.contains(lx, ly) {
        HTCLIENT as isize
    } else {
        HTTRANSPARENT as isize
    }
}

/// 从 `WM_MOUSEMOVE` 的 `lparam` 解码窗口内坐标。
///
/// 低 16 位 x、高 16 位 y；必须先转 `i16` 再符号扩展到 `i32`，
/// 否则高 DPI / 负坐标下会把负数或大坐标错位成正的小值。
fn local_from_lparam(lparam: isize) -> (i32, i32) {
    let lp = lparam as u32;
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// 从客户区消息 `lparam` 解出客户区像素坐标。
///
/// 与 Win32 `GET_X_LPARAM` / `GET_Y_LPARAM` 同口径：低 16 位 x、高 16 位 y，
/// 各先按 `i16` 符号扩展到 `i32`（负坐标 / 高 DPI 下不能按无符号取）。
/// 坐标一定可解码，故恒为 `Some`；`Option` 保留给未来可能的失败语义。
pub fn pointer_from_client_lparam(lparam: LPARAM) -> Option<(i32, i32)> {
    let lp = lparam as u32;
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    Some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lparam解出正常坐标() {
        // (120, 48)：低 16 位 120，高 16 位 48。
        let lp: LPARAM = (48i32 << 16 | 120) as isize;
        assert_eq!(pointer_from_client_lparam(lp), Some((120, 48)));
    }

    #[test]
    fn lparam符号扩展负数坐标() {
        // 低 16 位 0xFFFF = -1，高 16 位 0xFFFE = -2。
        let lp: LPARAM = 0xFFFE_FFFFu32 as isize;
        assert_eq!(pointer_from_client_lparam(lp), Some((-1, -2)));
    }

    #[test]
    fn lparam边界65535解码为负一() {
        let lp: LPARAM = u32::MAX as isize;
        assert_eq!(pointer_from_client_lparam(lp), Some((-1, -1)));
        let lp: LPARAM = 0x0000_0000isize;
        assert_eq!(pointer_from_client_lparam(lp), Some((0, 0)));
    }
}
