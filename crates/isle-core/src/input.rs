//! 指针 → 槽位（纯逻辑，无 Win32）。
//!
//! 只做两件事：DPI 换算、以及在"槽位矩形数组 + 指针位置"上求命中索引。
//! 窗口消息、TrackMouseEvent 在 `isle_win32::input`。
//!
//! **为什么单独抽一层**：v0.0.3 真机验收的 P0「真鼠标悬停不放大」，
//! 根因在输入链路而不是放大算法——`ISLEDESK_DOCK_FORCE_HOVER=3` 能放大，
//! 真指针不能。放大算法（弹簧 + 布局重算）与指针来源必须解耦，
//! 否则每次改动都得靠真机鼠标复现。

/// DPI 换算基准（96 = 100%）。单位常量，不是设计值。
const BASE_DPI: u32 = 96;

/// 屏幕/窗口内的一个矩形（物理像素，左上原点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Slot {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// DIP → 物理像素（四舍五入，至少 1）。
///
/// `dpi` 传 0 时按基准 96 处理，不会除零或 panic。
pub fn dip_to_px(dip: f32, dpi: u32) -> i32 {
    let dpi = dpi.max(BASE_DPI);
    let v = dip * dpi as f32 / BASE_DPI as f32;
    (v.round() as i32).max(1)
}

/// 物理像素 → DIP。
///
/// `dpi` 传 0 时按基准 96 处理，不会除零或 panic。
pub fn px_to_dip(px: i32, dpi: u32) -> f32 {
    let dpi = dpi.max(BASE_DPI);
    px as f32 * BASE_DPI as f32 / dpi as f32
}

/// 指针（屏幕物理像素）命中哪个槽位；`origin` 是窗口左上角的屏幕坐标。
///
/// 槽位矩形是**窗口内**坐标。指针不在任何槽位内返回 `None`。
/// 矩形右/下边界为开区间（`x < x+w`），贴边不命中。
pub fn slot_at(px: i32, py: i32, origin: (i32, i32), slots: &[Slot]) -> Option<usize> {
    let (lx, ly) = (px - origin.0, py - origin.1);
    slots.iter().position(|s| s.contains(lx, ly))
}

/// 悬停状态机：把"指针位置序列"收敛成"当前悬停槽位"。
///
/// 不变量：
/// - 指针移出所有槽位 → `target` 立刻变 `None`（不等 WM_MOUSELEAVE）；
/// - 重复收到同一位置不产生"变化"事件（避免空转重绘）；
/// - `leave_seen` 只在真正离开窗口时置位，供上层决定是否撤销 TrackMouseEvent；
/// - `target.is_some() ⟹ inside`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HoverState {
    target: Option<usize>,
    inside: bool,
    leave_seen: bool,
    /// 当前这次"在窗内"是否已经登记过 `TrackMouseEvent(TME_LEAVE)`。
    /// 与 `leave_seen` 分开：前者防重复登记，后者记录"离开事件已到达"。
    tracked: bool,
}

impl HoverState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn target(&self) -> Option<usize> {
        self.target
    }

    pub fn inside(&self) -> bool {
        self.inside
    }

    /// 是否还需要向系统登记 `TrackMouseEvent(TME_LEAVE)`。
    ///
    /// 进入窗口后为 true（待登记），`mark_tracked()` 后置 false；
    /// 收到 `WM_MOUSELEAVE` 后回到窗外，下次进入会重新变 true。
    pub fn wants_track_leave(&self) -> bool {
        self.inside && !self.tracked
    }

    /// 指针移动：返回 `Some(新目标)` 表示悬停目标变了（含变成 `None`），
    /// 返回 `None` 表示没变化。`inside_panel` 是"在面板矩形内（含非槽位区）"。
    ///
    /// - 进入面板（`inside_panel = true`）或压中某个槽位：`inside = true`，
    ///   `wants_track_leave()` 变 true，等待上层登记 `TrackMouseEvent`；
    /// - 既不在面板内也不压中槽位：立刻清空 `target`、`inside = false`，
    ///   不等 `WM_MOUSELEAVE`。
    pub fn on_move(
        &mut self,
        px: i32,
        py: i32,
        origin: (i32, i32),
        slots: &[Slot],
        inside_panel: bool,
    ) -> Option<Option<usize>> {
        let new_target = slot_at(px, py, origin, slots);
        let new_inside = inside_panel || new_target.is_some();

        if !new_inside {
            // 移出所有槽位且不在面板内：立刻清空，不依赖离开消息。
            let had_target = self.target.is_some();
            self.target = None;
            self.inside = false;
            self.leave_seen = false;
            self.tracked = false;
            return had_target.then_some(None);
        }

        let old_target = self.target;
        let was_inside = self.inside;
        self.inside = true;
        self.target = new_target;
        if !was_inside {
            // 重新进入：上一次的 TME_LEAVE 登记已失效，需要重新登记。
            self.tracked = false;
            self.leave_seen = false;
        }
        if old_target != new_target {
            Some(new_target)
        } else {
            None
        }
    }

    /// 收到 `WM_MOUSELEAVE`：清空悬停并标记"可重新登记"。
    ///
    /// 原本有悬停目标返回 `Some(None)`，原本没有返回 `None`；
    /// 幂等：重复调用第二次起返回 `None`。
    pub fn on_leave(&mut self) -> Option<Option<usize>> {
        let had_target = self.target.is_some();
        self.target = None;
        self.inside = false;
        self.leave_seen = true;
        self.tracked = false;
        had_target.then_some(None)
    }

    /// 登记完 `TrackMouseEvent` 后调用，避免重复登记。
    pub fn mark_tracked(&mut self) {
        self.leave_seen = false;
        self.tracked = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一行 4 个并排槽位：每个 40×40，y=20，面板矩形 (0,0,160,60)。
    fn fixtures() -> (Vec<Slot>, Slot) {
        let slots = (0..4).map(|i| Slot::new(i * 40, 20, 40, 40)).collect();
        let panel = Slot::new(0, 0, 160, 60);
        (slots, panel)
    }

    #[test]
    fn dip_px_96_dpi_往返换算() {
        assert_eq!(dip_to_px(24.0, 96), 24);
        assert_eq!(px_to_dip(24, 96), 24.0);
    }

    #[test]
    fn dip_px_144_dpi_往返换算() {
        // 10 DIP @150% = 15 px；15 px 回到 DIP 正好 10。
        assert_eq!(dip_to_px(10.0, 144), 15);
        assert_eq!(px_to_dip(15, 144), 10.0);
        // 1 DIP @150% = 1.5 px，四舍五入到 2。
        assert_eq!(dip_to_px(1.0, 144), 2);
    }

    #[test]
    fn dpi_传0按96处理不panic() {
        assert_eq!(dip_to_px(12.0, 0), 12);
        assert_eq!(px_to_dip(120, 0), 120.0);
    }

    #[test]
    fn slot_at_右边界下边界为开区间() {
        let slot = Slot::new(10, 20, 30, 40);
        let slots = [slot];
        let origin = (0, 0);
        // 左上角、内部点命中。
        assert_eq!(slot_at(10, 20, origin, &slots), Some(0));
        assert_eq!(slot_at(39, 59, origin, &slots), Some(0));
        // 右边界、下边界、左边界外、上边界外均不命中。
        assert_eq!(slot_at(40, 20, origin, &slots), None);
        assert_eq!(slot_at(10, 60, origin, &slots), None);
        assert_eq!(slot_at(9, 20, origin, &slots), None);
        assert_eq!(slot_at(10, 19, origin, &slots), None);
    }

    #[test]
    fn slot_at_原点偏移命中() {
        let slots = [Slot::new(10, 20, 30, 40)];
        let origin = (100, 50);
        // 屏幕 (110, 70) → 窗口内 (10, 20)，命中。
        assert_eq!(slot_at(110, 70, origin, &slots), Some(0));
        // 屏幕原点 (100, 50) → 窗口内 (0, 0)，不在槽位内。
        assert_eq!(slot_at(100, 50, origin, &slots), None);
    }

    #[test]
    fn 对角线穿越_槽位3到4到无() {
        // 5 个并排槽位，面板宽 200，便于跑出 3 → 4 → None 序列。
        let slots: Vec<Slot> = (0..5).map(|i| Slot::new(i * 40, 20, 40, 40)).collect();
        let panel = Slot::new(0, 0, 200, 60);
        let origin = (0, 0);
        let mut state = HoverState::new();

        // 进入槽位 3。
        let ev = state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        assert_eq!(ev, Some(Some(3)));
        // 滑到槽位 4。
        let ev = state.on_move(180, 30, origin, &slots, panel.contains(180, 30));
        assert_eq!(ev, Some(Some(4)));
        // 移出面板到窗外。
        let ev = state.on_move(300, 30, origin, &slots, panel.contains(300, 30));
        assert_eq!(ev, Some(None));
        assert_eq!(state.target(), None);
        assert!(!state.inside());
    }

    #[test]
    fn 同位置重复移动不产生事件() {
        let (slots, panel) = fixtures();
        let origin = (0, 0);
        let mut state = HoverState::new();

        let ev = state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        assert_eq!(ev, Some(Some(3)));
        // 同位置再来一次：目标没变，返回 None。
        let ev = state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        assert_eq!(ev, None);
        assert_eq!(state.target(), Some(3));
    }

    #[test]
    fn 移出面板立刻返回无目标() {
        let (slots, panel) = fixtures();
        let origin = (0, 0);
        let mut state = HoverState::new();

        state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        // 从槽位直接移出面板：立刻 Some(None)，inside=false，不等 WM_MOUSELEAVE。
        let ev = state.on_move(300, 300, origin, &slots, panel.contains(300, 300));
        assert_eq!(ev, Some(None));
        assert!(!state.inside());
        assert_eq!(state.target(), None);

        // 从窗外进入面板空白处（面板内、槽位外）：目标本来就是 None，不产生事件，但 inside=true。
        let ev = state.on_move(20, 10, origin, &slots, panel.contains(20, 10));
        assert_eq!(ev, None);
        assert!(state.inside());
        // 再移出：目标仍为 None，不重复发事件。
        let ev = state.on_move(300, 300, origin, &slots, panel.contains(300, 300));
        assert_eq!(ev, None);
        assert!(!state.inside());
    }

    #[test]
    fn on_leave_幂等() {
        let (slots, panel) = fixtures();
        let origin = (0, 0);
        let mut state = HoverState::new();

        state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        // 第一次离开：原本有目标 → Some(None)。
        assert_eq!(state.on_leave(), Some(None));
        assert!(!state.inside());
        assert_eq!(state.target(), None);
        // 重复离开：原本没有目标 → None。
        assert_eq!(state.on_leave(), None);
        assert_eq!(state.on_leave(), None);
    }

    #[test]
    fn wants_track_leave_生命周期() {
        let (slots, panel) = fixtures();
        let origin = (0, 0);
        let mut state = HoverState::new();

        // 初始：窗外，不需要登记。
        assert!(!state.wants_track_leave());
        // 进入面板：待登记 → true。
        state.on_move(140, 30, origin, &slots, panel.contains(140, 30));
        assert!(state.wants_track_leave());
        // 登记完成：不再重复登记 → false。
        state.mark_tracked();
        assert!(!state.wants_track_leave());
        // 收到离开消息：窗外，仍为 false。
        state.on_leave();
        assert!(!state.wants_track_leave());
        // 再次进入：登记已失效，重新需要登记 → true。
        state.on_move(60, 30, origin, &slots, panel.contains(60, 30));
        assert!(state.wants_track_leave());
    }

    #[test]
    fn target与inside一致性断言() {
        let (slots, panel) = fixtures();
        let origin = (0, 0);
        let mut state = HoverState::new();

        let moves = [
            (140, 30, panel.contains(140, 30)),
            (180, 30, panel.contains(180, 30)),
            (20, 50, panel.contains(20, 50)),
            (300, 300, panel.contains(300, 300)),
            (60, 30, panel.contains(60, 30)),
        ];
        for (x, y, inside_panel) in moves {
            state.on_move(x, y, origin, &slots, inside_panel);
            // 不变量：有悬停目标 ⟹ 指针在窗内。
            assert!(state.target().is_some() || !state.inside());
            assert!(!(state.target().is_some() && !state.inside()));
        }
        state.on_leave();
        assert!(!state.inside());
        assert_eq!(state.target(), None);
    }
}
