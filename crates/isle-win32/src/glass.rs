//! 玻璃底板的**采集与生命周期**（Win32 侧）。
//!
//! 合成算法在 [`isle_core::glass`]；这里只负责"什么时候采、采哪块、会不会采到自己"。
//!
//! v0.0.3 的 P0：玻璃是**启动瞬间一次的桌面快照**，之后永不更新，Dock 盖到别的
//! 窗口上就露出错层旧壁纸。修法不是"更勤地采"，而是**按需重采 + 年龄上限**：
//!
//! - 触发器：前台窗口切换 / 壁纸变更 / Dock 显示 / 隐藏 / 移动 / 显示器变更 / DPI 变更
//! - 兜底：样本年龄 >= `tokens::glass::SNAPSHOT_MAX_AGE_MS`（2 s）无条件重采
//! - 节流：两次重采间隔 >= `SNAPSHOT_MIN_INTERVAL_MS`，防止事件风暴打满 CPU
//! - 自排除：采前把本窗口排除在捕获之外（`WDA_EXCLUDEFROMCAPTURE`），
//!   拿不到该能力时退回"隐藏 → 等 DWM 合成 → 采 → 显示"
//!
//! 约定与 `surface.rs` 一致：句柄以 `isize` 出现在公开 API 上，失败返回 `None`/`bool`，不 panic。

use isle_core::glass::Sample;
use isle_core::tokens::glass as gt;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SetWindowDisplayAffinity, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE,
};

use crate::apps;

/// 会触发重采的事件（与 `tokens::glass::REFRESH_ON` 同名同序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshTrigger {
    Foreground,
    Wallpaper,
    Show,
    Hide,
    Move,
    Display,
    Dpi,
}

impl RefreshTrigger {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "foreground" => Some(Self::Foreground),
            "wallpaper" => Some(Self::Wallpaper),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            "move" => Some(Self::Move),
            "display" => Some(Self::Display),
            "dpi" => Some(Self::Dpi),
            _ => None,
        }
    }
}

/// 采集区域（屏幕物理像素）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// 外扩一圈（折射要在面板外多采 `band` 像素）。
    pub fn inflate(self, by: i32) -> Self {
        Self {
            x: self.x - by,
            y: self.y - by,
            w: self.w + 2 * by,
            h: self.h + 2 * by,
        }
    }

    fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// 桌面样本缓存。
#[derive(Debug, Default)]
pub struct Backdrop {
    sample: Option<Sample>,
    rect: Option<Rect>,
    dpi: u32,
    last_capture_ms: u64,
    pending: bool,
    /// `true` 表示窗口已成功排除出捕获，重采时无需隐藏窗口（不会闪）。
    excluded: bool,
    /// 采集失败的累计次数，供上层日志判"这台机器采不到"。
    failures: u32,
}

impl Backdrop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&self) -> Option<&Sample> {
        self.sample.as_ref()
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// 事件驱动的"该重采了"标记。反复调用只置一次 pending。
    pub fn mark(&mut self, _trigger: RefreshTrigger) {
        self.pending = true;
    }

    /// 是否必须重采：区域/DPI 变了、样本缺失、已过期、或有 pending 且过了节流间隔。
    ///
    /// 注意顺序：**过期（2 s）优先于节流**——2 s 是硬上限，宁可多采一次也不能让
    /// 用户看到错层旧壁纸；节流只约束事件风暴造成的抖动。
    pub fn needs_capture(&self, now_ms: u64, rect: Rect, dpi: u32) -> bool {
        if rect.is_empty() {
            return false;
        }
        let Some(sample) = self.sample.as_ref() else {
            return true;
        };
        if self.rect != Some(rect) || self.dpi != dpi {
            return true;
        }
        if sample.is_stale(now_ms) {
            return true;
        }
        self.pending && now_ms.saturating_sub(self.last_capture_ms) >= gt::SNAPSHOT_MIN_INTERVAL_MS
    }

    /// 该采就采。采到返回 `true`；`hwnd` 用于自排除/隐藏。
    pub fn sync(&mut self, hwnd: isize, rect: Rect, dpi: u32, now_ms: u64) -> bool {
        if !self.needs_capture(now_ms, rect, dpi) {
            return false;
        }
        if !self.excluded {
            self.excluded = exclude_from_capture(hwnd);
        }
        let sampled = capture_with(rect, |x, y, w, h| {
            capture_region(hwnd, self.excluded, x, y, w, h)
        });
        self.last_capture_ms = now_ms;
        self.pending = false;
        match sampled {
            Some(bgra) => {
                self.sample = Some(Sample::new(rect.w, rect.h, bgra, now_ms));
                self.rect = Some(rect);
                self.dpi = dpi;
                self.failures = 0;
                true
            }
            None => {
                // 采不到就保留旧样本（有总比全透明好），但把 pending 立起来，下一帧再试。
                self.failures = self.failures.saturating_add(1);
                self.pending = true;
                false
            }
        }
    }

    /// 丢掉缓存（DPI/显示器变更、材质切换时用）。
    pub fn invalidate(&mut self) {
        self.sample = None;
        self.rect = None;
        self.pending = true;
    }
}

/// 采一次，隐藏/恢复窗口由这里统一处理，保证"采的时候自己不在画面上"。
fn capture_with<F>(rect: Rect, f: F) -> Option<Vec<u32>>
where
    F: FnOnce(i32, i32, i32, i32) -> Option<Vec<u32>>,
{
    if rect.is_empty() {
        return None;
    }
    f(rect.x, rect.y, rect.w, rect.h)
}

/// 抓一块屏幕区域；`excluded` 为真时窗口自身已被排除出捕获，不需要隐藏。
pub fn capture_region(
    hwnd: isize,
    excluded: bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Option<Vec<u32>> {
    if w <= 0 || h <= 0 {
        return None;
    }
    if excluded {
        return apps::capture_screen(x, y, w, h);
    }
    // 没有 WDA_EXCLUDEFROMCAPTURE（Win10 2004 以前 / 非交互桌面）就退回隐藏窗口：
    // 必须等 DWM 完成一次合成，否则会采到"正在消失"的自己。
    let hwnd = hwnd as HWND;
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
    std::thread::sleep(std::time::Duration::from_millis(gt::DWM_SETTLE_MS));
    let out = apps::capture_screen(x, y, w, h);
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    out
}

/// 把窗口排除出捕获（Win10 2004+ 的 `WDA_EXCLUDEFROMCAPTURE`）。
/// 返回 `true` 表示之后可以直接 BitBlt 而不会采到自己，无需隐藏窗口（不会闪屏）。
pub fn exclude_from_capture(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe { SetWindowDisplayAffinity(hwnd as HWND, WDA_EXCLUDEFROMCAPTURE) != 0 }
}

/// 进程内单调毫秒（快照年龄用，不受系统时间调整影响）。
pub fn monotonic_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// 采集失败的兜底样本：全透明黑。给"完全采不到"的机器留一条能画出玻璃的路。
pub fn blank_sample(w: i32, h: i32, now_ms: u64) -> Sample {
    let len = (w.max(0) as usize) * (h.max(0) as usize);
    Sample::new(w, h, vec![0xFF00_0000u32; len], now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::new(100, 200, 800, 64)
    }

    #[test]
    fn 缺少样本时必须重采() {
        let b = Backdrop::new();
        assert!(b.needs_capture(0, rect(), 96));
    }

    #[test]
    fn 空区域不采() {
        let b = Backdrop::new();
        assert!(!b.needs_capture(0, Rect::new(0, 0, 0, 10), 96));
    }

    #[test]
    fn 过期优先于节流() {
        let mut b = Backdrop::new();
        b.sample = Some(Sample::new(800, 64, vec![0xFF00_0000; 800 * 64], 0));
        b.rect = Some(rect());
        b.dpi = 96;
        b.last_capture_ms = 10;
        // 刚采过（节流窗口内），但已过期 → 必须重采
        assert!(b.needs_capture(gt::SNAPSHOT_MAX_AGE_MS, rect(), 96));
        // 未过期、无 pending → 不采
        assert!(!b.needs_capture(1000, rect(), 96));
    }

    #[test]
    fn 事件标记要过最小间隔() {
        let mut b = Backdrop::new();
        b.sample = Some(Sample::new(800, 64, vec![0xFF00_0000; 800 * 64], 0));
        b.rect = Some(rect());
        b.dpi = 96;
        b.last_capture_ms = 1000;
        b.mark(RefreshTrigger::Foreground);
        assert!(!b.needs_capture(1000 + gt::SNAPSHOT_MIN_INTERVAL_MS - 1, rect(), 96));
        assert!(b.needs_capture(1000 + gt::SNAPSHOT_MIN_INTERVAL_MS, rect(), 96));
    }

    #[test]
    fn 区域与dpi变化都触发重采() {
        let mut b = Backdrop::new();
        b.sample = Some(Sample::new(800, 64, vec![0xFF00_0000; 800 * 64], 0));
        b.rect = Some(rect());
        b.dpi = 96;
        b.last_capture_ms = 0;
        assert!(b.needs_capture(10, Rect::new(100, 200, 801, 64), 96));
        assert!(b.needs_capture(10, rect(), 144));
    }

    #[test]
    fn 触发器名字与令牌表对齐() {
        let names = gt::REFRESH_ON;
        assert_eq!(names.len(), 7);
        for n in names {
            assert!(
                RefreshTrigger::from_name(n).is_some(),
                "tokens 里的触发器名 {n} 在 win32 侧没有对应实现"
            );
        }
        assert_eq!(RefreshTrigger::from_name("不存在"), None);
    }
}
