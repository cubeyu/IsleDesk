//! Genie 最小化动画播放器（Win32 落地）。
//!
//! 纯逻辑形变模型在 [`isle_core::genie`]（移植自 Muelle，MIT）；本模块只负责真机落地：
//! 抓目标窗口一帧快照 → 分层窗口逐帧 `UpdateLayeredWindow` → 按模型把矩形竖向切成
//! 若干带（≥24 条），每带横向缩放 / 位移向 Dock 槽位收口，最后淡出。
//!
//! 帧节拍沿用 Dock 既有呈现节拍：deadline 推进（`Instant` + 刷新率周期），
//! **不使用 `SetTimer` / `WM_TIMER`**（项目已验证的死路：定时器消息低优先级会被一直推后）。
//!
//! 本模块只读目标窗口的矩形，不改变其窗口状态：不最小化、不改 z 序、不抢焦点。

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use isle_core::dock::ease_out_cubic;
use isle_core::genie::{Edges, Genie, Strip};
use isle_core::tokens;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowPos, ShowWindow,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_SHOWNOACTIVATE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::apps;
use crate::registry::wide;
use crate::surface::{present, Dib};
use crate::RawHandle;

/// 条状带数量下限（任务要求 ≥24 条）。
const MIN_STRIPS: usize = 24;
/// 条状带上限，防止高窗口切出几百条白烧 CPU。
const MAX_STRIPS: usize = 120;
/// 每带源行高（px，上游 `STRIP_ROWS = 3` 的思路）。
const STRIP_ROWS: i32 = 3;
/// 包围盒四周留边（px），避免槽位 / 窗口边缘被裁。
const MARGIN: i32 = 16;

/// 屏幕矩形（边坐标，物理像素）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl AnimRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    fn edges(&self) -> Edges {
        Edges {
            left: self.left as f32,
            top: self.top as f32,
            right: self.right as f32,
            bottom: self.bottom as f32,
        }
    }
}

/// 一次播放的实测结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayResult {
    /// 实际呈现帧数（含首帧与末帧）。
    pub frames: u32,
    /// 从首帧到末帧的实测耗时（ms）。
    pub elapsed_ms: u64,
}

/// 被截取的一帧位图（QA dump 用）：BGRA、行优先、左上起。
#[derive(Clone, Debug)]
pub struct FrameCapture {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// 播放一次 genie 最小化：从 `from` 飞向 `to` 槽位。时长取 `motion.hide_ms`。
///
/// `_target` 仅作对称传参（目标窗口句柄）；本函数**不**改变它的窗口状态。
/// 抓不到快照或建不出分层窗口时返回 `None`。
pub fn play_minimize(_target: RawHandle, from: AnimRect, to: AnimRect) -> Option<PlayResult> {
    play(_target, from, to, tokens::motion::HIDE_MS as u64, None)
}

/// 播放一次 genie 还原：从 `to` 槽位飞回 `from`。时长取 `motion.morph_ms`。
pub fn play_restore(_target: RawHandle, from: AnimRect, to: AnimRect) -> Option<PlayResult> {
    play(_target, from, to, tokens::motion::MORPH_MS as u64, None)
}

/// 播放一次最小化，并把首 / 中 / 末三帧拷进 `record`（供 QA 拼图落盘）。
pub fn play_minimize_recorded(
    _target: RawHandle,
    from: AnimRect,
    to: AnimRect,
    record: &mut Vec<FrameCapture>,
) -> Option<PlayResult> {
    record.clear();
    play(
        _target,
        from,
        to,
        tokens::motion::HIDE_MS as u64,
        Some(record),
    )
}

fn play(
    _target: RawHandle,
    from: AnimRect,
    to: AnimRect,
    duration_ms: u64,
    mut record: Option<&mut Vec<FrameCapture>>,
) -> Option<PlayResult> {
    if from.width() <= 0 || from.height() <= 0 {
        return None;
    }

    // 1. 先抓目标窗口一帧快照（此时分层窗口还没建，快照里不含我们自己的覆盖层）。
    let snap = apps::capture_screen(from.left, from.top, from.width(), from.height())?;
    let src_w = from.width();
    let src_h = from.height();

    // 2. 覆盖 from 与 to 的包围盒，作为分层窗口与 DIB 尺寸。
    let box_left = from.left.min(to.left) - MARGIN;
    let box_top = from.top.min(to.top) - MARGIN;
    let box_right = from.right.max(to.right) + MARGIN;
    let box_bottom = from.bottom.max(to.bottom) + MARGIN;
    let ov_w = box_right - box_left;
    let ov_h = box_bottom - box_top;
    if ov_w <= 0 || ov_h <= 0 {
        return None;
    }

    let hwnd = create_overlay(ov_w, ov_h)?;
    let overlay = Overlay { hwnd };

    let genie = Genie {
        window: from.edges(),
        slot: to.edges(),
    };
    let strip_count = ((src_h / STRIP_ROWS) as usize).clamp(MIN_STRIPS, MAX_STRIPS);
    let mut strips: Vec<Strip> = vec![
        Strip {
            source_top: 0.0,
            source_bottom: 0.0,
            target: None,
        };
        strip_count
    ];

    let mut dib = Dib::new(ov_w, ov_h)?;

    // 3. 帧节拍：按所在屏刷新率推导周期（与 Dock 一致），deadline 推进；落后不补帧。
    let hz = apps::refresh_hz().clamp(50, 360);
    let period = Duration::from_millis(((1000.0 / hz as f64).round() as u64).clamp(2, 20));
    let duration = Duration::from_millis(duration_ms);

    let start = Instant::now();
    let mut frames = 0u32;
    let mut deadline = start;

    loop {
        let elapsed = start.elapsed();
        let t = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
        // 外层 eased 进度复用仓库既有 `ease_out_cubic`；模型内部 bend/slide 曲线随移植带入。
        let eased = ease_out_cubic(t as f64) as f32;
        genie.frame(eased, &mut strips);
        render(&mut dib, &strips, &snap, src_w, src_h, box_left, box_top);
        if let Err(e) = present(overlay.hwnd as RawHandle, &dib, box_left, box_top) {
            eprintln!("genie UpdateLayeredWindow 失败（帧 {frames}）: {e}");
        }

        if let Some(record) = record.as_mut() {
            snapshot_if_needed(record, frames, &mut dib, t);
        }
        frames += 1;

        if t >= 1.0 {
            break;
        }

        deadline += period;
        let now = Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        } else {
            // 落后了就把基准拉回当下，避免补帧雪崩（与 Dock 帧线程同一规则）。
            deadline = now;
        }
    }

    // 末帧清空再撤窗口，避免分层窗口残留一块不透明底。
    dib.clear();
    let _ = present(overlay.hwnd as RawHandle, &dib, box_left, box_top);

    Some(PlayResult {
        frames,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

/// 首帧（0）、中帧（0.5）、末帧（1）各拷一份；重复帧只在跨过阈值时落盘。
fn snapshot_if_needed(record: &mut Vec<FrameCapture>, frame_index: u32, dib: &mut Dib, t: f32) {
    let slot = if t <= 0.01 {
        0
    } else if t >= 0.99 {
        2
    } else if record.len() < 2 {
        1
    } else {
        return;
    };
    // 首 / 末只在对应槽位空着时写；中帧取中段第一次。
    if slot < record.len() && record[slot].w != 0 {
        return;
    }
    let capture = FrameCapture {
        w: dib.width(),
        h: dib.height(),
        px: dib.pixels().to_vec(),
    };
    if slot >= record.len() {
        record.push(capture);
    } else {
        record[slot] = capture;
    }
    let _ = frame_index;
}

/// 把各条带按模型给出的目标矩形，从快照里拉伸采样进覆盖层 DIB。
fn render(
    dib: &mut Dib,
    strips: &[Strip],
    snap: &[u32],
    src_w: i32,
    src_h: i32,
    origin_x: i32,
    origin_y: i32,
) {
    let ov_w = dib.width();
    let ov_h = dib.height();
    dib.clear();
    let px = dib.pixels();

    for strip in strips {
        let Some(target) = strip.target else {
            continue;
        };
        let l = target.left - origin_x as f32;
        let t = target.top - origin_y as f32;
        let r = target.right - origin_x as f32;
        let b = target.bottom - origin_y as f32;
        if r <= l || b <= t {
            continue;
        }

        let src_row0 = (strip.source_top * src_h as f32).floor() as usize;
        let mut src_row1 = (strip.source_bottom * src_h as f32).ceil() as usize;
        if src_row1 <= src_row0 {
            src_row1 = src_row0 + 1;
        }
        let src_row1 = src_row1.min(src_h as usize);

        let out_top = t.max(0.0) as i32;
        let out_bottom = b.min(ov_h as f32) as i32;
        let out_left = l.max(0.0) as i32;
        let out_right = r.min(ov_w as f32) as i32;

        for row in out_top..out_bottom {
            let v = (row as f32 - t) / (b - t);
            let src_row = (src_row0 as f32 + v * (src_row1 - src_row0) as f32).floor() as usize;
            let src_row = src_row.min(src_h as usize - 1);
            for col in out_left..out_right {
                let u = (col as f32 - l) / (r - l);
                let src_col = (u * src_w as f32).floor() as usize;
                let src_col = src_col.min(src_w as usize - 1);
                px[row as usize * ov_w as usize + col as usize] =
                    snap[src_row * src_w as usize + src_col];
            }
        }
    }
}

struct Overlay {
    hwnd: HWND,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn create_overlay(w: i32, h: i32) -> Option<HWND> {
    static CLASS: OnceLock<bool> = OnceLock::new();
    let class = wide("IsleDesk.Genie.Overlay");
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null_mut());
        if instance.is_null() {
            return None;
        }
        let registered = CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(overlay_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            }) != 0
        });
        if !registered {
            return None;
        }

        let title = wide("IsleDesk Genie");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            None
        } else {
            // 分层窗口必须显式 ShowWindow（SW_SHOWNOACTIVATE，不抢焦点），
            // 否则 ULW 提交的位图不会被 DWM 合成到屏幕；置顶保证覆盖在目标窗口之上。
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
            Some(hwnd)
        }
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
