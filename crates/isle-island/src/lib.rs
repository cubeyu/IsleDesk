//! 灵动岛表面：**一个独立的分层窗口**，不是一个画在全屏图上的圆角矩形。
//!
//! 为什么必须是独立窗口（架构红线，别滑回去）：v0.0.5 把 Dock / 岛 / 顶栏 / 台前调度
//! 全画进一张 `WS_EX_TRANSPARENT` 全屏图，结果没有窗口句柄 → 没有命中测试（鼠标移过去
//! 岛不理人）→ 没有独立玻璃（后景进不来）→ 只能靠定时器轮转姿态冒充"动画"，
//! 和 Dock 是同一种死法。
//!
//! 本模块的做法：
//! - 类名 `IsleDeskIslandSurface`，独立 `WS_POPUP`；扩展样式
//!   `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`
//! - 几何与动画参数**全部来自 `isle_core::tokens` 与 `island::Metrics`**：
//!   收起 128 DIP（192 px）/ 展开 320 DIP（480 px）/ 高 48 DIP（72 px）/ 圆角 24 DIP（36 px），
//!   水平居中于屏幕（2560 宽时展开态左边界正好 1040、中心 1280）
//! - 宽度由**展开进度**推：`Enter/Leave/Tick` 交给 `isle_core::island_hover` 状态机，
//!   状态机说「何时醒来 / 该展开还是收起」，这里按 `expand_progress` 在
//!   192 → 480 px 之间插值（`ISLAND_EXPAND_MS` = 340 ms，ease-out，端点严格到位）。
//!   窗口侧不再自己判悬停、不再有两条互相 `KillTimer` 的定时器
//! - 悬停进入 / 离开的延迟（`ISLAND_HOVER_DELAY_MS` / `ISLAND_LEAVE_DELAY_MS`）由状态机
//!   统一取 `tokens`，本文件不写字面量
//! - 背景是**采集桌面再合成**的玻璃（`apps::capture_screen` → `isle_core::glass::render_plate`），
//!   不是壁纸模糊、不是纯色块；采样只在窗口**不可见**时做（给自己一帧全透明），
//!   因此不需要 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`——那个 API 会把窗口
//!   从截图/录屏里整块抹掉，验收取不到证据
//! - `WM_PAINT` 一律交 `DefWindowProcW`（本窗口只用 `UpdateLayeredWindow` 出画；
//!   自己处理 WM_PAINT 会变成 7 秒 4.7 万次重绘、CPU 50%+ 的那个坑）
//!
//! 关于 `WS_EX_NOREDIRECTIONBITMAP`：M3 之前的注释写过"它要求由 DirectComposition
//! 提供内容，和 `UpdateLayeredWindow` 不共存"——这条结论**已被 M4 实测推翻**。本机
//! （Win11 26200 级）设了该位之后窗口 rect / 可见性 / `WindowFromPoint` / 画面全正常
//! （对照截图 `review/m4/A-noredir-crop.png` ↔ `B-ulw-crop.png`，岛内 y=40 平均亮度
//! 都是 80.56）。本版**保留**该位，与 Dock / 顶栏 / 舞台三个表面的扩展样式对齐。

#![cfg(windows)]

use core::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowRect, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    SetTimer, ShowWindow, TrackPopupMenu, TranslateMessage, MSG, SM_CXSCREEN, SW_SHOWNOACTIVATE,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_DESTROY, WM_DISPLAYCHANGE, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use isle_core::dock::Rect;
use isle_core::glass::{PanelSpec, Params, Plate, Sample};
use isle_core::hover_log;
use isle_core::island::Metrics;
use isle_core::island_content;
use isle_core::island_hover::{self, Action as HoverAction, Event as HoverEvent, IslandHover};
use isle_core::media::{self, MediaWatch, Playback, Track, TrackView};
use isle_core::media_log;
use isle_core::paint::{Canvas, Rgba};
use isle_core::status::{power_view, ChangeWatch, PowerView, Volume};
use isle_core::textfit::Measurer;
use isle_core::tokens::{motion, size, MaterialKind};

/// 顶层窗口类名（验收脚本按这个名字找窗口）。
pub const CLASS_NAME: &str = "IsleDeskIslandSurface";

// ---- 窗口消息 / 定时器 id ----
/// 后景可能变了（本模块自己投递，不在这里抓屏）。
const WM_ISLAND_BACKDROP: u32 = WM_APP + 0x61;
/// 媒体线程读回了一份新快照（后台线程投递，只当「该比一次了」的提醒）。
const WM_ISLAND_MEDIA: u32 = WM_APP + 0x62;
/// 状态机排给我们的那次唤醒（`Action::Wake`）。只此一条悬停/离开定时器——
/// 谁先到期由状态机按绝对时刻决定，不再由两条定时器互相 `KillTimer` 抢。
const TIMER_WAKE: usize = 1;
const TIMER_FRAME: usize = 3;
const TIMER_POLL: usize = 4;
const TIMER_DEBOUNCE: usize = 5;

/// 帧定时器周期（ms）：动画期间催一帧。宽度是 `now` 的解析函数，
/// 所以这里只是采样密度，改动它不会改变到位时刻（弹簧时代 8 ms 帧 + 480 Hz 子步，
/// 掉帧会拖长总时长；现在不会）。`tokens::motion::ISLAND_STEP_HZ` 因此不再驱动岛窗，
/// 只留作设计侧的定步长基准。
const FRAME_MS: u32 = 8;
/// 后景签名轮询：只比前台窗口句柄 + 矩形，**不抓屏**（抓屏在去抖定时器里做）。
const POLL_MS: u32 = 400;
const DEBOUNCE_MS: u32 = 200;
const MIN_RESAMPLE_GAP_MS: u64 = 300;
/// 媒体线程的读数周期（ms）：与 `POLL_MS` 同量级，避免「读得比看得还勤」。
const MEDIA_POLL_MS: u64 = 400;

/// 玻璃折射取样外扩（像素）：取 `tokens::size::DOCK_SHADOW_MARGIN`（12 DIP → 18 px）。
fn sample_band(dpi: u32) -> i32 {
    ((size::DOCK_SHADOW_MARGIN as f64) * f64::from(dpi) / 96.0).round() as i32
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

/// 把岛**自己看见**的指针进出落一行见证（`ISLED_HOVER_LOG` 未设就什么都不做）。
///
/// 位置只有两处：窗口过程里 `hovering` 由假变真那一刻、`WM_MOUSELEAVE` 到达那一刻。见证的
/// 全部价值在于它是「岛看见的」，所以不放到采集器侧按坐标猜。写盘失败不改窗口行为 ——
/// 缺见证时判定层（`verify_rig::timing` 的 sweep / blip）会判未核实，而不会误判通过。
fn witness(what: hover_log::Witness) {
    if let Some(path) = hover_log::log_path() {
        let _ = hover_log::append(&path, hover_log::Line::new(now_ms(), what));
    }
}

fn wide(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}

/// 鼠标消息 lParam 里的客户区坐标（低 16 位 x、高 16 位 y，各自按有符号 16 位解释）。
/// **不读 `GetCursorPos`**：本机有别的进程在抢鼠标，读全局指针会把"别人挪的位置"当成用户位置。
fn get_x_lparam(l: LPARAM) -> i32 {
    (l as u32 & 0xFFFF) as u16 as i16 as i32
}

fn get_y_lparam(l: LPARAM) -> i32 {
    ((l as u32 >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// `TrackMouseEvent`：只要 `WM_MOUSELEAVE` 一件事，为一个函数开 feature 门不划算，这里直接声明。
#[repr(C)]
struct TrackMouseEventIn {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: HWND,
    dw_hover_time: u32,
}

const TME_LEAVE: u32 = 0x0000_0002;

#[link(name = "user32")]
extern "system" {
    fn TrackMouseEvent(lpevent: *mut TrackMouseEventIn) -> i32;
}

fn track_leave(hwnd: HWND) -> bool {
    let mut t = TrackMouseEventIn {
        cb_size: std::mem::size_of::<TrackMouseEventIn>() as u32,
        dw_flags: TME_LEAVE,
        hwnd_track: hwnd,
        dw_hover_time: 0,
    };
    unsafe { TrackMouseEvent(&mut t) != 0 }
}

// ---------------------------------------------------------------------------
// 媒体（正在播放）：后台线程读数，UI 线程只做「排布 + 落字」
// ---------------------------------------------------------------------------
//
// 为什么不在 UI 线程读：`isle_win32::media::snapshot()` / `control()` 是 WinRT 调用，内部是
// **有界阻塞等待**（最长 400 ms）。放在消息泵线程上，指针一进岛、动画刚开始，一次读数就能把
// 340 ms 的展开动画卡成幻灯片 —— 帧定时器排不上队。
//
// 所以分工是：后台线程每 `MEDIA_POLL_MS` 读一次快照，顺带把排队的传输指令发出去，把
// `Option<NowPlaying>` 放进共享槽再 `PostMessage(WM_ISLAND_MEDIA)` 提一句；UI 线程收到提醒
// （或既有 400 ms 轮询到期）才用 `MediaWatch` 比一次「屏上会不会变」，变了才重画。
//
// 真度量只能在 UI 线程做：`GdiMeasurer` 持有 HDC 与缓存的 HFONT（`*mut c_void`，不是 `Send`），
// 跨线程用就是未定义行为。所以后台线程只搬原始数据，截断留在 UI 线程的 `Media::sync` 里。

/// 后台线程与 UI 线程共享的三样东西。
struct MediaShared {
    /// 最近一次快照（后台线程写、UI 线程读）
    latest: Mutex<Option<isle_win32::media::NowPlaying>>,
    /// 待发出的传输指令（UI 线程压、后台线程取）
    pending: Mutex<Vec<isle_win32::media::Transport>>,
    /// 后台线程读了几轮（诊断：确认它是活的，不是只在启动时读了一次）
    reads: AtomicU32,
}

/// 把这一手记进 `ISLED_TRANSPORT_LOG`（变量未设 → 不记）。写失败吞掉：验收靠日志，
/// 但不该让只读目录把媒体线程弄崩。
fn log_transport(cmd: isle_win32::media::Transport, outcome: isle_core::media::TransportOutcome) {
    let Some(path) = isle_core::transport_log::log_path() else {
        return;
    };
    let (result, hr) = isle_core::transport_log::from_outcome(outcome);
    let line = isle_core::transport_log::Line::new(cmd.into(), result, hr);
    let _ = isle_core::transport_log::append(&path, now_ms(), &line);
}

fn spawn_media_worker(hwnd_key: isize, shared: Arc<MediaShared>, stop: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new()
        .name("isle-island-media".to_string())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Ok(mut q) = shared.pending.lock() {
                    for cmd in std::mem::take(&mut *q) {
                        // 日志按结论分级：接受 / 拒绝 / 失败(0x…) / 未完成 / 没有会话。
                        // 「会话接受」只说明请求送到了并获准，播放器是否真动仍是实机事（验收 B）。
                        let outcome = isle_win32::media::control(cmd);
                        println!("岛: 媒体指令 {cmd:?} → {}", outcome.describe());
                        // 落盘「有日志」那一半（A–D ②）：哪一手、什么时候发的、会话怎么答的。
                        // 播放器是否真动**不在这里**证明 —— 那要看 media_log 点前点后两行。
                        log_transport(cmd, outcome);
                    }
                }
                let snap = isle_win32::media::snapshot();
                if let Ok(mut slot) = shared.latest.lock() {
                    *slot = snap;
                }
                shared.reads.fetch_add(1, Ordering::Relaxed);
                // 窗口已经没了也不打紧：PostMessageW 只返回 0，不 panic。
                unsafe {
                    PostMessageW(hwnd_key as *mut c_void, WM_ISLAND_MEDIA, 0, 0);
                }
                std::thread::sleep(Duration::from_millis(MEDIA_POLL_MS));
            }
        });
    if let Err(e) = spawned {
        eprintln!("岛: 媒体线程起不来（{e}）→ 媒体态不可用，电量 / 音量照常");
    }
}

/// 岛上的媒体态：快照 → 视图 → 「屏上会不会变」。
struct Media {
    shared: Arc<MediaShared>,
    stop: Arc<AtomicBool>,
    watch: MediaWatch,
    /// 屏上要显示的媒体视图；`None` = 这一帧不显示媒体态（退回电量 / 音量）
    view: Option<TrackView>,
    /// 进度比；`None` = 不画条（直播流 / 时长未知 / 无媒体态）
    ratio: Option<f32>,
    /// 上次真度量的入参：只有它变了才重新截断（GDI 调用能省则省，但绝不拿估算凑）
    key: Option<(String, String, Playback, i32, u32)>,
    /// 屏上因为媒体变过几次（诊断）
    updates: u32,
    /// 为什么没显示媒体态（诊断行照实写，不写「大概」）
    why_off: &'static str,
    /// 上一次落盘的媒体读数键；`None` = 上一轮没显示媒体态（或还没写过）
    logged: Option<(String, Option<String>, Playback, Option<u8>)>,
    /// 上一次落盘的时刻（毫秒），心跳用
    log_ms: u64,
}

impl Media {
    fn new(hwnd: HWND) -> Self {
        let shared = Arc::new(MediaShared {
            latest: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            reads: AtomicU32::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        spawn_media_worker(hwnd as isize, Arc::clone(&shared), Arc::clone(&stop));
        Self {
            shared,
            stop,
            watch: MediaWatch::default(),
            view: None,
            ratio: None,
            key: None,
            updates: 0,
            why_off: "还没读到快照",
            logged: None,
            log_ms: 0,
        }
    }

    fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// 把一条播放控制排进队列（**不在这里调 WinRT**：那是会阻塞的调用，UI 线程不碰）。
    fn enqueue(&self, cmd: isle_win32::media::Transport) {
        if let Ok(mut q) = self.shared.pending.lock() {
            q.push(cmd);
        }
    }

    /// 比一次「屏上会不会变」。`true` 时调用方重画一帧（只重画，不重采玻璃 —— 换歌与桌面无关）。
    ///
    /// 三态与降级：
    /// - 有会话且 `Playing` / `Paused` → 媒体态；没度量器或排不下就不显示（`why_off` 记原因）；
    /// - 会话在但 `Stopped` / `Closed`、或根本没有会话 → 退回电量 / 音量；
    /// - `snapshot()` 里的旧元数据一律不显示（停止不放旧标题，是 `isle_core::media` 的既有规矩）。
    fn sync(
        &mut self,
        dpi: u32,
        w_expanded: i32,
        h: i32,
        measurer: Option<&isle_win32::text::GdiMeasurer>,
    ) -> bool {
        let snap = self.shared.latest.lock().ok().and_then(|g| g.clone());
        // 先记下「有没有会话」：下面 `snap` 的字段被搬进 `Track`，就不能再 `is_some()`。
        let had_session = snap.is_some();
        let (playback, track, position, duration) = match snap {
            Some(np) => (
                Playback::from_status(np.status),
                Track {
                    title: np.title,
                    artist: nonblank(np.artist),
                    album: nonblank(np.album),
                },
                np.position,
                np.duration,
            ),
            None => (Playback::Closed, Track::default(), 0.0, 0.0),
        };
        // 没在播时 `ratio` 一定是 `None`：屏上没有条，位置也不该进重绘键。
        let ratio = if playback.has_track() {
            media::ratio(position, duration)
        } else {
            None
        };

        let mut display: Option<TrackView> = None;
        if playback.has_track() {
            // 文本宽度上限按**最宽**形态算：媒体态只在宽度到满时显示（见 `paint`），
            // 动画中途不换形态，所以不按中间宽度重量。
            let text_w = media::media_layout(w_expanded, h, dpi, ratio).map_or(0, |l| l.text.w);
            match (measurer, text_w > 0) {
                (Some(m), true) => {
                    let key = (
                        track.title.clone(),
                        track.artist.clone().unwrap_or_default(),
                        playback,
                        text_w,
                        dpi,
                    );
                    if self.key.as_ref() != Some(&key) {
                        self.key = Some(key);
                        // 媒体视图的唯一产生处：真度量交给 `textfit` 截断
                        self.view = Some(media::track_view_with(&track, playback, text_w, dpi, m));
                    }
                    display = self.view.clone();
                    self.why_off = "";
                }
                (None, _) => {
                    self.view = None;
                    self.key = None;
                    self.why_off = "没有 GDI 度量器 → 媒体态关闭（不拿估算冒充真值）";
                }
                (_, false) => {
                    self.view = None;
                    self.key = None;
                    self.why_off = "展开态排不出媒体布局 → 媒体态关闭";
                }
            }
        } else {
            self.view = None;
            self.key = None;
            self.why_off = if had_session {
                "会话在但没在播（停止 / 关闭）→ 退回电量音量"
            } else {
                "没有媒体会话 → 退回电量音量"
            };
        }

        // ①的对账只认「产品说它画了什么」：真画出来时把这两行原样落一行（未设变量就不写）
        self.log_drawn(display.as_ref(), playback, ratio);

        // 喂给 `MediaWatch` 的视图：显示中就比显示的那个；不显示时用「未在播放」视图占位
        // （只为键稳定 —— 它不会上屏；停止态里位置在 `changed_with` 里也不参与比较）。
        let probe = match &display {
            Some(v) => v.clone(),
            None => media::track_view(&Track::default(), playback, w_expanded.max(1), dpi),
        };
        let changed = self.watch.changed_with(&probe, position, ratio.is_some());
        self.ratio = ratio;
        if changed {
            self.updates = self.updates.saturating_add(1);
        }
        changed
    }

    /// 把**刚画出来的**媒体两行记一行（`ISLED_MEDIA_LOG`）。
    ///
    /// 只在真画出来时写：岛没进媒体态时它画的是电量 / 音量，没有「媒体两行」可交代 ——
    /// 缺行本身就是「没验」，不能被读成「空 == 空」。
    ///
    /// 内容不变不写（暂停一小时的同一行不必刷上千遍），但每 `media_log::HEARTBEAT_MS` 至少写
    /// 一条，让「最后一行有多旧」能当活性判据用。
    fn log_drawn(&mut self, view: Option<&TrackView>, playback: Playback, ratio: Option<f32>) {
        let Some(v) = view else {
            // 退回电量 / 音量：清键，等下一次真显示时立刻写一条
            self.logged = None;
            self.log_ms = 0;
            return;
        };
        let pct = ratio.map(|r| (r * 100.0).round().clamp(0.0, 100.0) as u8);
        let line = media_log::Line::new(v.line1.clone(), v.line2.clone(), playback, pct);
        let now = now_ms();
        let key = line.key();
        let changed = self.logged.as_ref() != Some(&key);
        let heartbeat = now.saturating_sub(self.log_ms) >= media_log::HEARTBEAT_MS;
        if !changed && !heartbeat {
            return;
        }
        if let Some(path) = media_log::log_path() {
            // 写不动就算了：验收靠日志，不该让一个只读目录把岛画崩
            let _ = media_log::append(&path, now, &line);
        }
        self.logged = Some(key);
        self.log_ms = now;
    }

    /// 诊断一行：现在是什么形态、为什么、读了几轮。
    fn describe(&self) -> String {
        let reads = self.shared.reads.load(Ordering::Relaxed);
        match &self.view {
            Some(v) => format!(
                "媒体 曲目=\"{}\" 副=\"{}\" 行数={} 进度={} / 变化 {} 次 / 读 {} 轮",
                v.line1,
                v.line2.as_deref().unwrap_or("—"),
                v.rows,
                match self.ratio {
                    Some(r) => format!("{:.0}%", r * 100.0),
                    None => "不画条（直播流 / 时长未知）".to_string(),
                },
                self.updates,
                reads
            ),
            None => format!(
                "媒体 未显示：{} / 变化 {} 次 / 读 {} 轮",
                self.why_off, self.updates, reads
            ),
        }
    }
}

/// `String` 的空 / 全空白一律当「没有」（与 `isle_core::media` 的口径一致）。
fn nonblank(s: String) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------

struct IslandState {
    hwnd: HWND,
    /// 物理像素度量：`w_capsule=192`、`w_expanded=480`、`height=72`、`radius_capsule=36`
    metrics: Metrics,
    /// 最宽缓冲（480×72），每帧只换 `psize`/`pptSrc`，不重建 DIB
    dib: isle_win32::surface::Dib,
    plate: Option<Plate>,
    glass_ok: bool,
    band: i32,
    /// 展开 / 收起状态机：何时醒来、该展开还是收起，全在 `isle_core::island_hover` 里，
    /// 逐毫秒可断言；这里只按它给的进度算宽度。
    hover: IslandHover,
    /// 左键切换：固定展开（离开也不收）
    pinned: bool,
    /// 指针此刻在不在岛体里（窗口侧的事实，与状态机各记一份：固定展开时会给状态机
    /// 喂 `Leave` 之后立刻 `force` 回展开，状态机那份会短暂为 false）
    hovering: bool,
    animating: bool,
    anim_target_ms: u64,
    anim_reason: &'static str,
    screen_w: i32,
    origin_y: i32,
    last_resample_ms: u64,
    resample_count: u32,
    last_backdrop_sig: (isize, i32, i32, i32, i32),
    tracking_leave: bool,
    click_count: u32,
    hover_count: u32,
    leave_count: u32,
    expand_ms: u64,
    collapse_ms: u64,
    present_errs: u32,
    /// 电量 / 音量读数（+ 变才重绘的判定 + 缓存的音频端点）
    content: Content,
    /// 媒体态（后台线程读数 + 变才重绘的判定）
    media: Media,
}

impl IslandState {
    /// 当前宽度：展开进度在收起 / 展开两端之间插值（端点由 `Metrics` 给，不是字面量）。
    ///
    /// 进度取的是**状态机此刻的值**，不是缓存的上一帧宽度——同一时刻重画多少次、
    /// 帧落在哪一毫秒，宽度都一样（不会因为掉帧走得慢、也不会因为多画一帧走得快）。
    fn width(&self) -> i32 {
        island_hover::width_px(
            self.hover.progress(now_ms() as i64),
            self.metrics.w_capsule,
            self.metrics.w_expanded,
        )
    }

    fn height(&self) -> i32 {
        self.metrics.height
    }

    /// 目标宽：展开或固定展开 → 480，否则 192。只用于日志与命中判断。
    fn target_w(&self) -> i32 {
        if self.hover.expanded() || self.pinned {
            self.metrics.w_expanded
        } else {
            self.metrics.w_capsule
        }
    }

    /// 窗口左上角：水平居中、顶边 `metrics.top_margin`（屏比岛窄时贴左，不出负 x）。
    fn origin(&self) -> (i32, i32) {
        let w = self.width();
        ((self.screen_w - w).max(0) / 2, self.origin_y)
    }

    /// 采一次桌面并合成玻璃板（覆盖最宽形态 + 折射外扩）。
    fn capture_plate(&self) -> Option<Plate> {
        let band = self.band;
        let w = self.metrics.w_expanded;
        let h = self.metrics.height;
        let x = ((self.screen_w - w).max(0) / 2 - band).max(0);
        let y = self.origin_y - band;
        let sw = w + 2 * band;
        let sh = h + 2 * band;
        let bgra = isle_win32::apps::capture_screen(x, y, sw, sh)?;
        if bgra.len() != (sw * sh) as usize {
            return None;
        }
        let sample = Sample::new(sw, sh, bgra, now_ms());
        let params = Params::resolve(MaterialKind::LiquidGlass, false, self.metrics.dpi, None);
        let spec = PanelSpec {
            inset: band,
            // `radius_dip` 是 DIP 不是像素：`metrics` 里是 DPI 换算后的像素，这里除回 DPI。
            radius_dip: ((self.metrics.radius_capsule as f64) * 96.0 / f64::from(self.metrics.dpi))
                .round() as i32,
        };
        isle_core::glass::render_plate(&sample, &params, &spec)
    }

    /// 重画并提交。玻璃板按**最宽**形态采，这里按当前宽度居中裁切再重裁圆角。
    fn paint(&mut self) {
        let w = self.width();
        let h = self.height();
        let radius = self.metrics.radius_capsule;
        let (ox, oy) = self.origin();
        let dw = self.dib.width();
        let painted_glass = {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
            let mut ok = false;
            if let Some(plate) = self.plate.as_ref() {
                if plate.h == h && plate.w >= w {
                    let src_x = (plate.w - w) / 2;
                    for y in 0..h {
                        let src_row = (y * plate.w + src_x) as usize;
                        let dst_row = (y * dw) as usize;
                        px[dst_row..dst_row + w as usize]
                            .copy_from_slice(&plate.bgra[src_row..src_row + w as usize]);
                    }
                    ok = true;
                }
            }
            ok
        };

        let pad = self.metrics.pad_capsule.max(6);
        let pinned = self.pinned;
        let capsule_w = self.metrics.w_capsule;
        let expanded_w = self.metrics.w_expanded;
        let dh = self.dib.height();
        // 形态：展开态分两支 —— 有在播曲目走媒体态，否则还是电量 / 音量。
        //
        // 媒体态只在**宽度到满**时显示：动画中途（192→480）保持读数那套，免得半宽排一次
        // 媒体布局、到满再排一次，字和按钮在动画里跳一下。
        let form_expanded = self.hover.expanded() || self.pinned;
        let media_on = form_expanded && w >= expanded_w && self.media.view.is_some();
        {
            let px = self.dib.pixels();
            // 裁四角：玻璃板是按**最宽**形态合成的，按当前宽度居中裁出来的左右边是平口，
            // 必须按圆角把四角抹成透明，否则胶囊是"方头"的。
            let body = Rect::new(0, 0, w, h);
            if painted_glass {
                let r = radius as f32;
                for y in 0..h {
                    for x in 0..w {
                        if isle_core::paint::sdf_round_rect(x as f32 + 0.5, y as f32 + 0.5, body, r)
                            > 0.5
                        {
                            px[(y * dw + x) as usize] = 0;
                        }
                    }
                }
            }
            let mut cv = Canvas { px, w: dw, h: dh };
            let body = Rect::new(0, 0, w, h);
            if !painted_glass {
                // 采样失败：半透明深色圆角板（明确是降级，不冒充玻璃；诊断行会写"采样失败"）。
                cv.round_rect(body, radius, Rgba::black(0.72));
            }
            // 内描边：让胶囊有边界，别糊成一团。
            cv.stroke_round_rect(body, radius, 1, Rgba::white(0.10));
            // 状态点：固定展开 = 更亮更大。这是**可观察**的点击结果（不是只打日志）。
            let dot_r = (pad as f32 / 3.0).max(2.0);
            let dot_a = if pinned { 0.95 } else { 0.45 };
            cv.circle(
                w as f32 - pad as f32 - dot_r,
                h as f32 / 2.0,
                dot_r,
                Rgba::white(dot_a),
            );
            // 左侧三条"呼吸条"：随展开进度变宽变亮（用宽度说话，不是写死几像素的假高亮）。
            // 媒体态不画：那块地方这一帧归传输按钮（⏮ ▶ ⏭），两套装饰叠在一起就是糊。
            if !media_on {
                let grow = (w - capsule_w) as f32 / (expanded_w - capsule_w).max(1) as f32;
                for i in 0..3 {
                    let bw = 6.0 + 18.0 * grow;
                    let bh = 3.0;
                    let bx = pad as f32 + 4.0;
                    let by = h as f32 / 2.0 - 7.0 + (i as f32) * 7.0;
                    cv.round_rect(
                        Rect::new(bx as i32, by as i32, bw as i32, bh as i32),
                        2,
                        Rgba::white(0.28 + 0.5 * grow),
                    );
                }
            }
        }

        // 内容：字压在玻璃与装饰之上。矩形全部由 `isle_core` 算（读数在 `island_content`、
        // 媒体在 `media`），这里只决定「用哪套布局 + 字号/对齐/透明度」。
        let media_paint = if media_on {
            self.media.view.as_ref().map(|v| (v, self.media.ratio))
        } else {
            None
        };
        self.content.paint(
            &mut self.dib,
            w,
            h,
            self.metrics.dpi,
            form_expanded,
            media_paint,
        );

        let err = isle_win32::surface::present_rect(
            self.hwnd as isize,
            &self.dib,
            ox,
            oy,
            isle_win32::surface::SrcRect { x: 0, y: 0, w, h },
        );
        if let Err(e) = err {
            // 出画失败只有第一次值得喊（每帧喊会刷屏），但绝不许静默——静默会让
            // "看得见窗口却什么都没有"变成查不出来的悬案。
            if self.present_errs == 0 {
                println!("岛: present_rect 失败（宽 {w}px 高 {h}px）：{e}");
            }
            self.present_errs = self.present_errs.saturating_add(1);
        }
    }

    /// 窗口**不可见**时的首帧：采玻璃 + 出画。
    fn first_paint(&mut self) {
        self.plate = self.capture_plate();
        self.glass_ok = self.plate.is_some();
        self.last_resample_ms = now_ms();
        self.paint();
    }

    /// 窗口**已经可见**时重采一帧：先交一帧全透明把自己从抓屏里摘掉，再抓、再画回来。
    fn resample_visible(&mut self) {
        let t0 = now_ms();
        if t0.saturating_sub(self.last_resample_ms) < MIN_RESAMPLE_GAP_MS {
            return;
        }
        let w = self.width();
        let h = self.height();
        let (ox, oy) = self.origin();
        {
            let px = self.dib.pixels();
            for p in px.iter_mut() {
                *p = 0;
            }
        }
        let _ = isle_win32::surface::present_rect(
            self.hwnd as isize,
            &self.dib,
            ox,
            oy,
            isle_win32::surface::SrcRect { x: 0, y: 0, w, h },
        );
        self.plate = self.capture_plate();
        self.glass_ok = self.plate.is_some();
        let t1 = now_ms();
        self.paint();
        let t2 = now_ms();
        self.resample_count += 1;
        self.last_resample_ms = t2;
        println!(
            "岛: 重采样 #{} 宽={}px 透明帧+抓屏+合成 {}ms 重画 {}ms（玻璃={}）",
            self.resample_count,
            w,
            t1 - t0,
            t2 - t1,
            if self.glass_ok {
                "采样成功"
            } else {
                "采样失败，保留上一帧"
            }
        );
    }

    /// 比一次媒体态（`TIMER_POLL` 与 `WM_ISLAND_MEDIA` 都走这里）。
    ///
    /// 借用关系：`Content` 的 `GdiMeasurer` 是只读借出，`media` 是可变借入 —— 两个不同字段，
    /// 所以能同时借。
    fn sync_media(&mut self, dpi: u32) -> bool {
        let measurer = self.content.measurer.as_ref();
        self.media
            .sync(dpi, self.metrics.w_expanded, self.metrics.height, measurer)
    }

    /// 推进一帧：把 `Tick` 喂给状态机，重画，返回「是否已静止（帧定时器该停了）」。
    ///
    /// 帧定时器只是采样器：宽度由 `now` 算出，掉一帧只是少画一帧，不会走得慢
    /// （弹簧那套按 `dt` 累积子步，掉帧就会拖长总时长——这是换成解析曲线的直接原因）。
    fn step_frame(&mut self, now: i64) -> bool {
        if let HoverAction::BeginExpand | HoverAction::BeginCollapse =
            self.hover.on_event(now, HoverEvent::Tick)
        {
            // 帧与唤醒撞在同一毫秒：状态机在这里顺手起了新的一段，动画起点跟着改。
            self.anim_target_ms = now as u64;
            self.anim_reason = if self.hover.expanded() {
                "展开"
            } else {
                "收回"
            };
        }
        self.paint();
        self.hover.at_rest(now)
    }
}

// ---------------------------------------------------------------------------
// 内容读数（电量 / 音量）
// ---------------------------------------------------------------------------
//
// 这一层只做**接线**：哪来的数据、什么时候重画、字落在哪个矩形里。
// 三件事都不在这里发明：
// - 数值怎么读（`GetSystemPowerStatus` / `IAudioEndpointVolume`）在 `isle_win32::sysstat`；
// - 怎么解读、怎么变文本（`255` = 没电池、静音时写「静音」）在 `isle_core::status`；
// - 每个元素落在哪（电池、正极、文本盒、喇叭）在 `isle_core::island_content`。

/// 一组读数在屏上的两种写法 + 量出来的宽。
///
/// 宽只量一次：`paint()` 连弹簧的每一帧都要排布（480 Hz 子步里有帧定时器），
/// 不能每帧都去问 GDI 一遍。
struct Reading {
    /// 收起态读数（不带 `%`：`82`）。
    compact: String,
    /// 展开态读数（带 `%` / `静音` / `—`）。
    full: String,
    /// 固定标签（`电量` / `音量`）。
    label: &'static str,
    compact_w: i32,
    full_w: i32,
    label_w: i32,
}

impl Reading {
    fn empty() -> Self {
        Self {
            compact: String::new(),
            full: String::new(),
            label: "",
            compact_w: 0,
            full_w: 0,
            label_w: 0,
        }
    }

    /// 量宽。有 GDI 度量器就用**真度量**（`textfit::Measurer`），没有就退回 `textfit` 的估算
    /// （`island_content::text_width_px`）——两条路背后都是 `isle_core::textfit` 那一份，
    /// 这里不许再写第三套字符宽度表。
    fn new(
        measurer: Option<&isle_win32::text::GdiMeasurer>,
        compact: String,
        full: String,
        label: &'static str,
        value_font: i32,
        label_font: i32,
    ) -> Self {
        let measure = |text: &str, font_px: i32| -> i32 {
            match measurer {
                Some(m) => m.width_px(text, font_px),
                None => island_content::text_width_px(text, font_px),
            }
        };
        Self {
            compact_w: measure(&compact, value_font),
            full_w: measure(&full, value_font),
            label_w: measure(label, label_font),
            compact,
            full,
            label,
        }
    }
}

/// 岛上的两组读数 + 「屏上的字真的变了才重绘」的判定 + 缓存的音频端点。
struct Content {
    power: PowerView,
    volume: Volume,
    watch: ChangeWatch,
    /// 缓存 `IAudioEndpointVolume`：第二轮读数起不再枚举设备（见 `sysstat::VolumeMeter`）。
    meter: isle_win32::sysstat::VolumeMeter,
    /// GDI 真度量器。建不出来（缺资源）时为 `None`，宽度退回估算，读数照常显示。
    measurer: Option<isle_win32::text::GdiMeasurer>,
    /// 宽度是按这个 DPI 量的：换 DPI 要重量（字号随 DPI 变）。
    dpi: u32,
    power_r: Reading,
    volume_r: Reading,
    /// 因为读数变化重画过几次（诊断行用：实机核对时能确认数据是活的、不是常量）。
    updates: u32,
}

impl Content {
    fn new() -> Self {
        Self {
            power: PowerView::Unreadable,
            volume: Volume::new(None, None),
            watch: ChangeWatch::new(),
            meter: isle_win32::sysstat::VolumeMeter::new(),
            measurer: isle_win32::text::GdiMeasurer::new(),
            dpi: 0,
            power_r: Reading::empty(),
            volume_r: Reading::empty(),
            updates: 0,
        }
    }

    /// 读一次系统状态、重量宽度。返回「屏上的字变了没有」——`true` 时调用方重画一帧
    /// （只重画，不重采玻璃：读数变化和桌面背景无关）。
    fn sync(&mut self, dpi: u32) -> bool {
        let power = power_view(isle_win32::sysstat::power_reading());
        let volume = self.meter.read();
        // 用 `|` 而不是 `||`：两条都要喂给 `ChangeWatch`，短路会让音量那条漏记一次。
        let changed = self.watch.power_changed(power) | self.watch.volume_changed(volume);
        self.power = power;
        self.volume = volume;
        if changed || self.dpi != dpi {
            self.dpi = dpi;
            let value_font = island_content::px(size::ISLAND_VALUE_FONT, dpi);
            let label_font = island_content::px(size::ISLAND_LABEL_FONT, dpi);
            let measurer = self.measurer.as_ref();
            self.power_r = Reading::new(
                measurer,
                power.value_compact(),
                power.value(),
                power.label(),
                value_font,
                label_font,
            );
            self.volume_r = Reading::new(
                measurer,
                volume.value_compact(),
                volume.value(),
                volume.label(),
                value_font,
                label_font,
            );
        }
        if changed {
            self.updates = self.updates.saturating_add(1);
        }
        changed
    }

    /// 诊断一行：两条链路的当前读数（读不到就照实写 `—`）。
    fn describe(&self) -> String {
        format!(
            "电量 {}（{}） / 音量 {}{} / 重画 {} 次",
            self.power_r.full,
            self.power.state(),
            self.volume_r.full,
            if self.volume.is_muted() {
                "（静音）"
            } else {
                ""
            },
            self.updates
        )
    }

    /// 把内容画进 `dib`（`w × h` 就是当前胶囊，坐标系与布局函数一致）。
    ///
    /// 展开态分两支：`media` 给了视图就走媒体态（两行曲目 + 进度条 + 三枚传输按钮），
    /// 排不下或者没在播就还是电量 / 音量那一套 —— **两套矩形互斥**，不会同一帧各画一半。
    ///
    /// 电量 / 音量这一支仍然**只画文本**：电池壳轮廓、正极凸台、填充比例、充电闪电、喇叭锥面、
    /// 静音打叉的造型留到本机开机那轮对着截图调。布局里给它们留的矩形（`battery` /
    /// `battery_tip` / `speaker`）现在先空着，**不画替代品冒充**。
    fn paint(
        &self,
        dib: &mut isle_win32::surface::Dib,
        w: i32,
        h: i32,
        dpi: u32,
        expanded: bool,
        media: Option<(&TrackView, Option<f32>)>,
    ) {
        if expanded {
            // 媒体态优先：有曲目、有真度量、排得下 —— 三条同时成立才换形态
            if let Some((view, ratio)) = media {
                if let Some(l) = media::media_layout(w, h, dpi, ratio) {
                    paint_media(dib, &l, view, ratio);
                    return;
                }
            }
            let layout = island_content::expanded_layout(
                w,
                h,
                dpi,
                self.power_r.label_w,
                self.power_r.full_w,
                self.volume_r.label_w,
                self.volume_r.full_w,
            );
            if let Some(l) = layout {
                draw_right(dib, l.power_value, &self.power_r.full, l.value_font, 0.94);
                draw_left(dib, l.power_label, self.power_r.label, l.label_font, 0.62);
                draw_right(dib, l.volume_value, &self.volume_r.full, l.value_font, 0.94);
                draw_left(dib, l.volume_label, self.volume_r.label, l.label_font, 0.62);
                return;
            }
            // 弹簧还没把胶囊推到展开宽度：这一帧退回收起态排布，别让字整块消失。
        }
        if let Some(c) = island_content::capsule_layout(
            w,
            h,
            dpi,
            self.power_r.compact_w,
            self.volume_r.compact_w,
        ) {
            draw_right(dib, c.power_text, &self.power_r.compact, c.value_font, 0.94);
            draw_right(
                dib,
                c.volume_text,
                &self.volume_r.compact,
                c.value_font,
                0.94,
            );
        }
    }
}

/// 读数右对齐（数字列靠图形的边对齐，位数变化时列不左右摇）。
///
/// 这里的 `Rect` 是 `isle_core::layout::Rect`（布局单元的矩形），不是本文件上半部分用的
/// `isle_core::dock::Rect`（弹簧 / 窗口矩形）：两套各有历史，别合并。
fn draw_right(
    dib: &mut isle_win32::surface::Dib,
    r: isle_core::layout::Rect,
    text: &str,
    font_px: i32,
    alpha: f32,
) {
    isle_win32::text::draw_text(
        dib,
        text,
        r.x,
        r.y,
        r.w,
        r.h,
        &isle_win32::text::TextStyle {
            font_px,
            rgb: (255, 255, 255),
            alpha,
            align: isle_win32::text::TextAlign::Right,
            cjk: isle_win32::text::is_wide_text(text),
        },
    );
}

/// 标签左对齐。
fn draw_left(
    dib: &mut isle_win32::surface::Dib,
    r: isle_core::layout::Rect,
    text: &str,
    font_px: i32,
    alpha: f32,
) {
    isle_win32::text::draw_text(
        dib,
        text,
        r.x,
        r.y,
        r.w,
        r.h,
        &isle_win32::text::TextStyle {
            font_px,
            rgb: (255, 255, 255),
            alpha,
            align: isle_win32::text::TextAlign::Left,
            cjk: isle_win32::text::is_wide_text(text),
        },
    );
}

// ---------------------------------------------------------------------------
// 媒体态的绘制（形状 + 两行文本 + 进度条）
// ---------------------------------------------------------------------------

/// 媒体态落字与图形。
///
/// 三枚按钮的形状用 `isle_core::paint` 的既有图元（`triangle` / `round_rect`）—— 它们本来就是
/// 为播放控件写的；进度条直接用 `progress_bar`（轨道 + 已播段，四舍五入口径在 paint 里）。
///
/// **三角的角度、竖条粗细、进度条圆角属于造型轮**：这里先保证「看得见、点得中、尺寸全按布局走」。
/// 绘制只在 `media_layout` 给出的矩形里动，不另算坐标。
fn paint_media(
    dib: &mut isle_win32::surface::Dib,
    l: &media::MediaLayout,
    view: &TrackView,
    ratio: Option<f32>,
) {
    let dw = dib.width();
    let dh = dib.height();
    {
        let px = dib.pixels();
        let mut cv = Canvas { px, w: dw, h: dh };
        let ink = Rgba::white(0.92);
        // 上一首：左边一条竖杠 + 左向三角；下一首镜像；播放 / 暂停按字形
        transport_prev(&mut cv, l.prev, ink);
        match view.glyph {
            media::Glyph::Triangle => transport_play(&mut cv, l.toggle, ink),
            // 暂停与「没有控件」在媒体态里都画成双竖条：媒体态本身就意味着有曲目，
            // 而 `Glyph::None` 到不了这里（没在播时媒体态整体不存在）。
            _ => transport_pause(&mut cv, l.toggle, ink),
        }
        transport_next(&mut cv, l.next, ink);
        if let (Some(track), Some(k)) = (l.progress, ratio) {
            cv.progress_bar(cv_rect(track), k, Rgba::white(0.18), Rgba::white(0.88));
        }
    }
    if let Some(rows) = l.rows(view.rows) {
        draw_left(dib, rows.line1, &view.line1, rows.title_font, 0.96);
        if let (Some(r), Some(t)) = (rows.line2, view.line2.as_deref()) {
            draw_left(dib, r, t, rows.sub_font, 0.66);
        }
    }
}

/// 媒体布局用的是 `layout::Rect`，绘制图元要 `dock::Rect` —— 同一个结构、两个模块下的
/// 同名类型（历史原因），这里只做字段搬运，不做任何换算。
fn cv_rect(r: isle_core::layout::Rect) -> Rect {
    Rect::new(r.x, r.y, r.w, r.h)
}

/// 三角的三个顶点：`dir > 0` 右向、否则左向；盒子四边各留 1/4 的空气。
fn triangle_in(cv: &mut Canvas, r: isle_core::layout::Rect, dir: i32, c: Rgba) {
    let inset = (r.h / 4).max(2) as f32;
    let (top, bot) = (r.y as f32 + inset, r.y as f32 + r.h as f32 - inset);
    let (x0, x1) = (r.x as f32 + inset, r.x as f32 + r.w as f32 - inset);
    let cy = r.y as f32 + r.h as f32 / 2.0;
    if dir > 0 {
        cv.triangle((x0, top), (x0, bot), (x1, cy), c);
    } else {
        cv.triangle((x1, top), (x1, bot), (x0, cy), c);
    }
}

/// 播放：一个右向三角（居中略偏右，视觉重心才是正的）。
fn transport_play(cv: &mut Canvas, r: isle_core::layout::Rect, c: Rgba) {
    let inset = (r.w / 6).max(2);
    triangle_in(
        cv,
        isle_core::layout::Rect::new(r.x + inset, r.y, r.w - inset, r.h),
        1,
        c,
    );
}

/// 暂停：两条竖杠。
fn transport_pause(cv: &mut Canvas, r: isle_core::layout::Rect, c: Rgba) {
    let bar_w = (r.w / 5).max(2);
    let bar_h = (r.h / 2).max(4);
    let y = r.y + (r.h - bar_h) / 2;
    let gap = (r.w / 5).max(2);
    let cx = r.x + r.w / 2;
    cv.round_rect(
        cv_rect(isle_core::layout::Rect::new(
            cx - gap - bar_w,
            y,
            bar_w,
            bar_h,
        )),
        1,
        c,
    );
    cv.round_rect(
        cv_rect(isle_core::layout::Rect::new(
            cx + gap - bar_w,
            y,
            bar_w,
            bar_h,
        )),
        1,
        c,
    );
}

/// 上一首：`|◀`。
fn transport_prev(cv: &mut Canvas, r: isle_core::layout::Rect, c: Rgba) {
    let bar_w = (r.w / 8).max(2);
    let bar_h = (r.h / 2).max(4);
    let y = r.y + (r.h - bar_h) / 2;
    let bar = isle_core::layout::Rect::new(r.x + 2, y, bar_w, bar_h);
    cv.round_rect(cv_rect(bar), 1, c);
    let left = r.x + 2 + bar_w + 1;
    triangle_in(
        cv,
        isle_core::layout::Rect::new(left, r.y, r.x + r.w - left, r.h),
        -1,
        c,
    );
}

/// 下一首：`▶|`。
fn transport_next(cv: &mut Canvas, r: isle_core::layout::Rect, c: Rgba) {
    let bar_w = (r.w / 8).max(2);
    let bar_h = (r.h / 2).max(4);
    let y = r.y + (r.h - bar_h) / 2;
    let bar_x = r.x + r.w - 2 - bar_w;
    triangle_in(
        cv,
        isle_core::layout::Rect::new(r.x, r.y, bar_x - r.x - 1, r.h),
        1,
        c,
    );
    cv.round_rect(
        cv_rect(isle_core::layout::Rect::new(bar_x, y, bar_w, bar_h)),
        1,
        c,
    );
}

// ---------------------------------------------------------------------------
// 后景签名（只比句柄 + 矩形，不抓屏）
// ---------------------------------------------------------------------------

fn backdrop_sig() -> (isize, i32, i32, i32, i32) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return (0, 0, 0, 0, 0);
        }
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(fg, &mut r) == 0 {
            return (fg as isize, 0, 0, 0, 0);
        }
        (
            fg as isize,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
        )
    }
}

fn schedule_resample(hwnd: HWND) {
    unsafe {
        SetTimer(hwnd, TIMER_DEBOUNCE, DEBOUNCE_MS, None);
    }
}

// ---------------------------------------------------------------------------
// 消息处理
// ---------------------------------------------------------------------------

static mut STATE: *mut IslandState = core::ptr::null_mut();

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_ptr = STATE;
    match msg {
        WM_MOUSEMOVE => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            if !st.tracking_leave {
                st.tracking_leave = track_leave(hwnd);
            }
            let (lx, ly) = (get_x_lparam(lparam), get_y_lparam(lparam));
            let inside = lx >= 0 && ly >= 0 && lx < st.width() && ly < st.height();
            if inside && !st.hovering {
                st.hovering = true;
                st.hover_count += 1;
                // 「进来之后多久展开」由状态机按 tokens 的悬停延迟决定，
                // 这里只把发生的事喂进去，再照它给的 `Wake` 设一个定时器。
                let action = st.hover.on_event(now_ms() as i64, HoverEvent::Enter);
                println!(
                    "岛: 指针进入 ({lx}, {ly}) 宽={}px → {:?}",
                    st.width(),
                    action
                );
                witness(hover_log::Witness::Enter);
                apply_action(hwnd, action);
            }
            0
        }
        WM_MOUSELEAVE => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            st.tracking_leave = false;
            st.hovering = false;
            st.leave_count += 1;
            let now = now_ms() as i64;
            let mut action = st.hover.on_event(now, HoverEvent::Leave);
            if st.pinned {
                // 固定展开：离开不影响形态。把刚排上的「待收起」立刻撤掉。
                action = st.hover.force(now, true);
            }
            println!(
                "岛: 指针离开 宽={}px（固定展开={}）→ {:?}",
                st.width(),
                st.pinned,
                action
            );
            witness(hover_log::Witness::Leave);
            apply_action(hwnd, action);
            0
        }
        WM_LBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            let (lx, ly) = (get_x_lparam(lparam), get_y_lparam(lparam));
            if lx >= 0 && ly >= 0 && lx < st.width() && ly < st.height() {
                st.click_count += 1;
                // 媒体态：三枚传输按钮先吃点击（命中就不切「固定展开」——
                // 想固定展开点岛体空白处，别按到播放键上）。
                if st.media.view.is_some() && st.width() >= st.metrics.w_expanded {
                    let layout = media::media_layout(
                        st.width(),
                        st.height(),
                        st.metrics.dpi,
                        st.media.ratio,
                    );
                    if let Some(hit) = media::media_hit(layout.as_ref(), lx, ly) {
                        let (name, cmd) = match hit {
                            media::MediaHit::Prev => {
                                ("上一首", isle_win32::media::Transport::Previous)
                            }
                            media::MediaHit::Toggle => {
                                ("播放/暂停", isle_win32::media::Transport::TogglePlayPause)
                            }
                            media::MediaHit::Next => ("下一首", isle_win32::media::Transport::Next),
                        };
                        st.media.enqueue(cmd);
                        println!(
                            "岛: 左键 #{} 命中媒体「{name}」({lx}, {ly}) → 已排队 {cmd:?}（跨线程发送；会话是否真接受 → 实机待验）",
                            st.click_count
                        );
                        return 0;
                    }
                }
                let was = st.hover.expanded();
                st.pinned = !st.pinned;
                // 点一下 = 切换"固定展开"；不固定时是否展开完全由指针在不在于决定。
                let now = now_ms() as i64;
                let action = st.hover.force(now, st.pinned || st.hovering);
                println!(
                    "岛: 左键 #{} 命中岛体 ({lx}, {ly}) → 固定展开={} 展开={}→{} 宽={}px 目标={}px → {:?}",
                    st.click_count,
                    st.pinned,
                    was,
                    st.hover.expanded(),
                    st.width(),
                    st.target_w(),
                    action
                );
                apply_action(hwnd, action);
            } else {
                println!("岛: 左键落在岛外 ({lx}, {ly})");
            }
            0
        }
        WM_RBUTTONUP => {
            if st_ptr.is_null() {
                return 0;
            }
            let menu = unsafe { CreatePopupMenu() };
            if !menu.is_null() {
                let text = wide("退出 IsleDesk 岛");
                unsafe {
                    AppendMenuW(menu, 0, 1, text.as_ptr());
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    // NOACTIVATE 窗口要先拿前台，否则菜单点外面不消失。
                    SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        pt.x,
                        pt.y,
                        0,
                        hwnd,
                        core::ptr::null(),
                    );
                    DestroyMenu(menu);
                    if cmd == 1 {
                        let (own, kernel) = isle_win32::instance::request_quit(hwnd as isize);
                        println!(
                            "岛: 菜单「退出」→ PostMessage WM_ISLEDESK_QUIT（自己={own} 内核={kernel}）"
                        );
                    }
                }
            }
            0
        }
        isle_win32::instance::WM_ISLEDESK_QUIT => {
            unsafe {
                if !st_ptr.is_null() {
                    let st = &*st_ptr;
                    println!(
                        "岛: 收到 WM_ISLEDESK_QUIT → DestroyWindow（统计 悬停进入 {} 次 / 离开 {} 次 / 点击 {} 次 / 展开 {}ms / 收回 {}ms / 重采样 {} 次 / 读数重画 {} 次 / 媒体重画 {} 次 / 动画中={}）",
                        st.hover_count,
                        st.leave_count,
                        st.click_count,
                        st.expand_ms,
                        st.collapse_ms,
                        st.resample_count,
                        st.content.updates,
                        st.media.updates,
                        st.animating
                    );
                }
                DestroyWindow(hwnd);
            }
            0
        }
        // 本窗口只用 UpdateLayeredWindow 出画；WM_PAINT 必须交回默认处理。
        WM_PAINT => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            schedule_resample(hwnd);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ISLAND_BACKDROP => {
            schedule_resample(hwnd);
            0
        }
        WM_ISLAND_MEDIA => {
            if st_ptr.is_null() {
                return 0;
            }
            let st = &mut *st_ptr;
            // 后台线程刚放下一份快照：比一次「屏上会不会变」，变了才重画（不重采玻璃）。
            let dpi = st.metrics.dpi;
            if st.sync_media(dpi) {
                st.paint();
            }
            0
        }
        WM_TIMER => {
            if st_ptr.is_null() {
                return 0;
            }
            match wparam {
                TIMER_WAKE => unsafe {
                    KillTimer(hwnd, TIMER_WAKE);
                    let st = &mut *st_ptr;
                    let action = st.hover.on_event(now_ms() as i64, HoverEvent::Tick);
                    println!(
                        "岛: 唤醒到期（进入 {} / 离开 {}）→ {:?} 宽={}px",
                        st.hover_count,
                        st.leave_count,
                        action,
                        st.width()
                    );
                    match action {
                        // 早到的 Tick：状态机不肯提前动作，待办还在 → 把定时器补回去，
                        // 保证「有待办就一定有定时器在跑」这条不变式。
                        HoverAction::None => {
                            if let Some(when) = st.hover.wake_at() {
                                apply_action(hwnd, HoverAction::Wake(when));
                            }
                        }
                        _ => apply_action(hwnd, action),
                    }
                    0
                },
                TIMER_FRAME => unsafe {
                    KillTimer(hwnd, TIMER_FRAME);
                    let st = &mut *st_ptr;
                    let now = now_ms() as i64;
                    if st.step_frame(now) {
                        st.animating = false;
                        let elapsed = now_ms().saturating_sub(st.anim_target_ms);
                        if st.hover.expanded() {
                            st.expand_ms = elapsed;
                        } else {
                            st.collapse_ms = elapsed;
                        }
                        println!(
                            "岛: {} 到位 宽={}px 用时 {}ms（ease-out 标称 {}ms / {}）",
                            st.anim_reason,
                            st.width(),
                            elapsed,
                            motion::ISLAND_EXPAND_MS,
                            if st.glass_ok {
                                "玻璃=真"
                            } else {
                                "玻璃=降级"
                            }
                        );
                    } else {
                        SetTimer(hwnd, TIMER_FRAME, FRAME_MS, None);
                    }
                    0
                },
                TIMER_POLL => unsafe {
                    let st = &mut *st_ptr;
                    let sig = backdrop_sig();
                    if sig != st.last_backdrop_sig {
                        st.last_backdrop_sig = sig;
                        schedule_resample(hwnd);
                    }
                    // 系统读数（电量 / 音量）与媒体：只有屏上真的变了才重画一帧；
                    // 玻璃板不重采（读数 / 换歌与桌面背景无关）。用 `|` 而不是 `||`：
                    // 两条都要跑，短路会让媒体那条漏记一次（`MediaWatch` 的键就停在上一次）。
                    let dpi = st.metrics.dpi;
                    let media_changed = st.sync_media(dpi);
                    if st.content.sync(dpi) | media_changed {
                        st.paint();
                    }
                    KillTimer(hwnd, TIMER_POLL);
                    SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
                    0
                },
                TIMER_DEBOUNCE => unsafe {
                    KillTimer(hwnd, TIMER_DEBOUNCE);
                    let st = &mut *st_ptr;
                    st.resample_visible();
                    st.last_backdrop_sig = backdrop_sig();
                    0
                },
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_WAKE);
                KillTimer(hwnd, TIMER_FRAME);
                KillTimer(hwnd, TIMER_POLL);
                KillTimer(hwnd, TIMER_DEBOUNCE);
                if !st_ptr.is_null() {
                    // 让后台线程下一轮自己退出（它的 WinRT 调用可能正在等，最多等 400 ms；
                    // 进程随后就退，不 join 免得拖慢关窗）。
                    (*st_ptr).media.shutdown();
                    drop(Box::from_raw(st_ptr));
                }
                STATE = core::ptr::null_mut();
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 执行状态机给的动作：该醒就设一个唤醒定时器，该动就起帧定时器。
///
/// 只有这一个地方设定时器 —— 「谁先到期」由状态机按绝对时刻算，不再由两条定时器
/// 互相 `KillTimer` 抢先后（那套在指针快速进出时会出现「已到期又被打断」的闪烁）。
unsafe fn apply_action(hwnd: HWND, action: HoverAction) {
    let st = &mut *STATE;
    match action {
        HoverAction::None => {}
        HoverAction::Wake(when) => {
            // `SetTimer` 只认相对毫秒、`u32`；夹到 1 ms 起：0 会让系统按默认周期来。
            let delay = (when - now_ms() as i64).clamp(1, 60_000) as u32;
            SetTimer(hwnd, TIMER_WAKE, delay, None);
        }
        HoverAction::BeginExpand | HoverAction::BeginCollapse => {
            st.animating = true;
            st.anim_target_ms = now_ms();
            st.anim_reason = if matches!(action, HoverAction::BeginExpand) {
                "展开"
            } else {
                "收回"
            };
            SetTimer(hwnd, TIMER_FRAME, FRAME_MS, None);
        }
    }
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

/// 创建岛独立窗口、采玻璃、出首帧，然后自己跑消息泵。
/// 规范几何（收起态，物理像素）：`isled-kernel` 算重排基准用。
/// 用同一套 `Metrics`，不复制公式。
pub fn nominal_rect(screen_w: i32, dpi: u32) -> (i32, i32, i32, i32) {
    let m = Metrics::for_dpi(dpi);
    // 屏比胶囊还窄（拆屏/竖屏）时宽度收到屏宽、原点贴左：不出负坐标、不出负宽度。
    let w = m.w_capsule.min(screen_w.max(1));
    ((screen_w - w).max(0) / 2, m.top_margin, w, m.height)
}

pub fn run() -> i32 {
    isle_win32::apps::enable_dpi_awareness();
    let hinstance = unsafe { GetModuleHandleW(core::ptr::null_mut()) };
    let class = wide(CLASS_NAME);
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
    if unsafe { RegisterClassW(&wc) } == 0 {
        // 同进程内热重建（停线程再起）第二次起会走到这里：类已经注册过（1410）。
        // 类注册是进程级的、线程退出不会撤销它，所以"已存在"该复用，不是失败。
        const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
        let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            eprintln!("岛: RegisterClassW 失败（类 {CLASS_NAME}）err={err}");
            return 1;
        }
        println!("岛: 类 {CLASS_NAME} 已注册→复用（热重建）");
    }

    // 扩展样式按 M4 要求带 `WS_EX_NOREDIRECTIONBITMAP`(0x00200000)。
    // 之前 Dock 的注释里写过"它和 `UpdateLayeredWindow` 不共存"——本机（Win11 26200 级）
    // 实测是**可以共存**的：设了该位之后窗口 rect / 可见性 / `WindowFromPoint` / 画面
    // 全正常（对照截图 review/m4/A-noredir-crop.png ↔ B-ulw-crop.png，岛内 y=40
    // 平均亮度都是 80.56）。所以这里按 M4 要求保留该位，不再沿用旧结论。
    const WS_EX_NOREDIRECTIONBITMAP: u32 = 0x0020_0000;
    let ex = WS_EX_LAYERED
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | WS_EX_TOPMOST
        | WS_EX_NOREDIRECTIONBITMAP;
    let title = wide("IsleDesk Island");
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
        eprintln!("岛: CreateWindowExW 失败");
        return 1;
    }

    let dpi = isle_win32::apps::window_dpi(hwnd as isize);
    let metrics = Metrics::for_dpi(dpi);
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let band = sample_band(dpi);

    let Some(dib) = isle_win32::surface::Dib::new(metrics.w_expanded, metrics.height) else {
        eprintln!("岛: DIB 创建失败");
        return 1;
    };

    let mut state = Box::new(IslandState {
        hwnd,
        metrics,
        dib,
        plate: None,
        glass_ok: false,
        band,
        hover: IslandHover::new(),
        pinned: false,
        hovering: false,
        animating: false,
        anim_target_ms: 0,
        anim_reason: "静止",
        screen_w,
        origin_y: metrics.top_margin,
        last_resample_ms: 0,
        resample_count: 0,
        last_backdrop_sig: (0, 0, 0, 0, 0),
        tracking_leave: false,
        click_count: 0,
        hover_count: 0,
        leave_count: 0,
        expand_ms: 0,
        collapse_ms: 0,
        present_errs: 0,
        content: Content::new(),
        media: Media::new(hwnd),
    });
    unsafe {
        STATE = &mut *state as *mut IslandState;
    }

    // 首帧之前先读一次系统状态：第一帧就带真读数，不是先画 `—` 再补。
    state.content.sync(dpi);
    // 媒体那一路要等后台线程读第一轮（快照槽里一开始是空的 = 「没有会话」），
    // 这里只是把「还没到」这件事记进诊断，媒体态会在 `WM_ISLAND_MEDIA` 到达后自己上屏。
    state.sync_media(dpi);

    // 首帧在窗口不可见时采（所以玻璃里不会出现自己）。
    state.first_paint();
    let (ox, oy) = state.origin();
    println!(
        "岛: 窗口 0x{:X} 类={} 缓冲 {}×{} 收起 {}×{} 展开 {}×{} @ ({}, {}) dpi={} 圆角 {}px 顶边 {}px 居中中心 x={}",
        hwnd as usize,
        CLASS_NAME,
        state.dib.width(),
        state.dib.height(),
        metrics.w_capsule,
        metrics.height,
        metrics.w_expanded,
        metrics.height,
        ox,
        oy,
        dpi,
        metrics.radius_capsule,
        metrics.top_margin,
        screen_w / 2
    );
    println!(
        "岛: 读数 {}（真度量={}）",
        state.content.describe(),
        if state.content.measurer.is_some() {
            "GDI"
        } else {
            "不可用→估算"
        }
    );
    println!(
        "岛: 媒体 {}（后台线程每 {}ms 读一次 GSMTC，UI 线程不阻塞；重绘闸 = TIMER_POLL {}ms + WM_ISLAND_MEDIA，键 = 两行文字 + 播放状态 + 整秒位置；没在播 → 退回电量音量）",
        state.media.describe(),
        MEDIA_POLL_MS,
        POLL_MS
    );
    println!(
        "岛: 曲线=ease-out 标称展开 {}ms（{}→{}px 由 expand_progress 插值）悬停延迟 {}ms 离开延迟 {}ms 帧 {}ms 玻璃={}",
        motion::ISLAND_EXPAND_MS,
        metrics.w_capsule,
        metrics.w_expanded,
        motion::ISLAND_HOVER_DELAY_MS,
        motion::ISLAND_LEAVE_DELAY_MS,
        FRAME_MS,
        if state.glass_ok {
            "采样成功"
        } else {
            "采样失败→降级深色板"
        }
    );

    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    state.paint();
    state.last_backdrop_sig = backdrop_sig();
    unsafe {
        SetTimer(hwnd, TIMER_POLL, POLL_MS, None);
    }
    println!(
        "岛: 后景轮询 {}ms（只比前台窗口句柄+矩形，不抓屏）/ 去抖 {}ms / 最小间隔 {}ms / WM_PAINT→DefWindowProcW",
        POLL_MS, DEBOUNCE_MS, MIN_RESAMPLE_GAP_MS
    );

    // 进消息泵前把 `state` 的所有权交给 `WM_DESTROY`（那边是 `drop(Box::from_raw(..))`）。
    // 不 forget 的话，`state` 在 run() 结尾会再 free 一次 —— 堆损坏（0xC0000374），
    // 单表面 exe 只在退进程那一瞬间踩到，一进程多表面时会把整个宿主带走。
    core::mem::forget(state);

    unsafe {
        let mut msg: MSG = core::mem::zeroed();
        while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STATE = core::ptr::null_mut();
    }
    0
}

/// 窗口是否在（诊断用）。
pub fn is_open() -> bool {
    unsafe { !STATE.is_null() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> Metrics {
        Metrics::for_dpi(144)
    }

    #[test]
    fn 度量与令牌一致() {
        let m = metrics();
        assert_eq!(m.w_capsule, 192, "收起 = 128 DIP × 1.5");
        assert_eq!(m.w_expanded, 480, "展开 = 320 DIP × 1.5");
        assert_eq!(m.height, 72, "高 = 48 DIP × 1.5");
        assert_eq!(m.radius_capsule, 36, "圆角 = 24 DIP × 1.5");
    }

    #[test]
    fn 居中时展开态左边界是一零四零() {
        // 2560 宽屏幕上：展开 480 → x = 1040；收起 192 → x = 1184，两者中心都是 1280。
        let m = metrics();
        let screen = 2560;
        assert_eq!((screen - m.w_expanded) / 2, 1040);
        assert_eq!((screen - m.w_capsule) / 2, 1184);
        assert_eq!((screen - m.w_expanded) / 2 + m.w_expanded / 2, screen / 2);
    }

    #[test]
    fn 曲线在标称时长内长到四百八() {
        // 192 → 480 由 `island_hover::expand_progress` 推动：`ISLAND_EXPAND_MS` 那一帧
        // 必须正好 480，中途不许越界、不许回退。冻结几何（192/480）在这里被钉一次。
        let m = metrics();
        let dur = i64::from(motion::ISLAND_EXPAND_MS);
        assert_eq!(island_hover::width_px(0.0, m.w_capsule, m.w_expanded), 192);
        let mut last = 192;
        for t in 0..=dur {
            let w =
                island_hover::width_px(island_hover::expand_progress(t), m.w_capsule, m.w_expanded);
            assert!((192..=480).contains(&w), "t={t} 宽 {w} 越界");
            assert!(w >= last, "t={t} 宽度回退 {last} → {w}");
            last = w;
        }
        assert_eq!(last, 480, "{dur} ms 必须正好 480");
        assert_eq!(island_hover::expand_progress(dur + 1), 1.0);
    }
}

#[cfg(test)]
mod dpi_matrix {
    use super::*;

    /// 冻结分辨率：收起态 192×72 @ (1184, 12)，与 M5 真机实测一致。
    #[test]
    fn 冻结几何_2560x1440_144dpi() {
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        let m = Metrics::for_dpi(144);
        assert_eq!(m.w_expanded, 480);
        assert_eq!((2560 - m.w_expanded) / 2, 1040, "展开态仍居中");
    }

    /// 四档 DPI：宽度与顶边距按比例。
    #[test]
    fn 四档_dpi_宽度与顶边距() {
        assert_eq!(nominal_rect(2560, 96), (1216, 8, 128, 48));
        assert_eq!(nominal_rect(2560, 120), (1200, 10, 160, 60));
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        assert_eq!(nominal_rect(2560, 192), (1152, 16, 256, 96));
    }

    /// 四种屏：稳定水平居中，y 只跟 DPI 走。
    #[test]
    fn 四种屏_144dpi_居中() {
        assert_eq!(nominal_rect(1920, 144), (864, 12, 192, 72));
        assert_eq!(nominal_rect(2560, 144), (1184, 12, 192, 72));
        assert_eq!(nominal_rect(3440, 144), (1624, 12, 192, 72));
        assert_eq!(nominal_rect(3840, 144), (1824, 12, 192, 72));
    }

    /// 屏比胶囊还窄：宽度收到屏宽、原点归零，不出负数。
    #[test]
    fn 窄屏夹取() {
        assert_eq!(nominal_rect(200, 144), (4, 12, 192, 72));
        assert_eq!(nominal_rect(100, 144), (0, 12, 100, 72));
        assert_eq!(nominal_rect(100, 192), (0, 16, 100, 96));
        for sw in [1920_i32, 640, 320, 100, 40] {
            for dpi in [96_u32, 120, 144, 192] {
                let (x, y, w, h) = nominal_rect(sw, dpi);
                assert!(x >= 0 && y >= 0, "原点为负 sw={sw} dpi={dpi}");
                assert!(w > 0 && h > 0, "尺寸非正 sw={sw} dpi={dpi}");
                assert!(x + w <= sw.max(w), "越界 sw={sw} dpi={dpi}");
            }
        }
    }
}
