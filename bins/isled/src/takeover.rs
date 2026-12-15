//! 任务栏接管接线（ADR-012 D1 降级版：直接 `SW_HIDE`）。
//!
//! v0.0.5 起只做三件事，不再做边缘仲裁：
//! 1. **启动**：Dock（与岛）画出来 → 首帧像素落屏确认 → `ShowWindow(Shell_TrayWnd, SW_HIDE)`；
//! 2. **退出 / 崩溃**：自己的进程没了必须立刻 `SW_SHOW` 回去（守护进程 `isled-guard` 兜底）；
//! 3. **explorer 重启**：监听 `TaskbarCreated` 广播 → 重新探针 → 再次隐藏。
//!
//! 已删除：`ABM_NEW` / `ABM_QUERYPOS` / `ABM_SETPOS` 让位协商、AppBar 身份记账、
//! 账本里的 `hidden` / `pre_hide_rect` / hwnd 变更分支、屏外移位后复核再 hide 的两段式。
//!
//! ## 硬禁止（不许回潮）
//! 不写注册表、不改 `HideIcons` / 任何 explorer 状态位、不注入 explorer、
//! 不改用户"任务栏自动隐藏"设置。`TaskbarCreated` 走 `RegisterWindowMessageW` 动态 id。
//!
//! 账本 `takeover.json` 仍保留但只记还原必需项（原矩形 / ex_style / z_above）：
//! 它是"进程整个消失后守护进程也能把任务栏放回原处"的唯一依据。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use isle_core::config::Config;
use isle_core::takeover::{
    self, heartbeat_path, ledger_path, probe, restore_cmd_path, Ledger, LedgerError, Probe,
    RectI32, HEARTBEAT_FILE_NAME,
};
use isle_win32::apps;
use isle_win32::taskbar::{self, TaskbarSnapshot};

use windows_sys::Win32::Foundation::RECT;

/// 等 Dock 首帧落屏上限（毫秒）；超时即放弃接管、任务栏保持可见。
const FIRST_FRAME_TIMEOUT_MS: u64 = 20_000;
/// 首帧确认后再等几帧，避免"画了一帧就崩"的情况把任务栏藏了。
const SETTLE_MS: u64 = 300;
/// 自检轮询间隔。
const POLL_MS: u64 = 100;

struct TakeoverState {
    /// 本次启动是否已把任务栏藏起来。
    active: bool,
    /// 藏起来时的快照（还原用）。
    snapshot: Option<TaskbarSnapshot>,
    /// `TaskbarCreated` 动态消息号（0 = 尚未注册）。
    created_msg: u32,
    heartbeat_handle: Option<JoinHandle<()>>,
    heartbeat_stop: Arc<AtomicBool>,
    conceal_handle: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

static STATE: OnceLock<Mutex<TakeoverState>> = OnceLock::new();

fn state() -> &'static Mutex<TakeoverState> {
    STATE.get_or_init(|| {
        Mutex::new(TakeoverState {
            active: false,
            snapshot: None,
            created_msg: 0,
            heartbeat_handle: None,
            heartbeat_stop: Arc::new(AtomicBool::new(false)),
            conceal_handle: None,
            stop: Arc::new(AtomicBool::new(false)),
        })
    })
}

fn log(level: &str, msg: &str) {
    crate::app::log_event(level, msg);
}

/// 是否允许接管：环境变量 `ISLEDESK_NO_TAKEOVER=1` 或配置 `[shell] takeover = false` 关闭；
/// 旧配置缺键 = 默认开启（向后兼容）。
pub fn takeover_enabled(cfg: &Config) -> bool {
    if !cfg.shell.takeover {
        return false;
    }
    !matches!(
        std::env::var("ISLEDESK_NO_TAKEOVER"),
        Ok(v) if v == "1" || v.eq_ignore_ascii_case("true")
    )
}

/// 无头 / 虚拟显示宽容：CI runner 是 1024×768 虚拟显示，不能动 runner 的任务栏。
fn headless_display() -> bool {
    let (_, _, w, h) = apps::screen_info(0).monitor;
    w <= 1280 && h <= 800
}

/// 启动入口：开关关闭 / 无头环境 / 任何失败都保持"任务栏可见"，不留半接管。
pub fn maybe_start(cfg: &Config) {
    if !takeover_enabled(cfg) {
        log(
            "info",
            "接管已关闭（ISLEDESK_NO_TAKEOVER=1 或 takeover=false），任务栏保持原样",
        );
        return;
    }
    if headless_display() {
        log(
            "info",
            "检测到虚拟 / 无头显示，跳过任务栏接管（不动 runner 任务栏）",
        );
        return;
    }
    if let Err(e) = start() {
        log("warn", &format!("接管未完成，任务栏保持可见：{e}"));
    }
}

/// 接管序列：清理旧账本 → 捕获快照 → 落账本 → 起心跳 → 等首帧 → hide。
fn start() -> Result<(), String> {
    // 1. 旧账本：任务栏已经可见就只清账本；不可见说明上次没还原，先还原回来再重新接管。
    if let Ok(ledger) = Ledger::load(&ledger_path()) {
        let visible = taskbar::find()
            .map(taskbar::probe_visible_on_screen)
            .unwrap_or(false);
        match probe(Some(&ledger), visible) {
            Probe::StaleLedger | Probe::NothingToDo => {
                let _ = Ledger::clear(&ledger_path());
                log("info", "旧账本已过期（任务栏在屏上），清理后重新接管");
            }
            Probe::NeedsRestore => {
                log(
                    "warn",
                    "发现未清账本（上次未正常退出），先把原生任务栏还原回来",
                );
                restore_taskbar(&ledger);
                let _ = Ledger::clear(&ledger_path());
            }
        }
    }

    // 2. 找任务栏；找不到（explorer 未就绪）不硬接管。
    let hwnd = taskbar::find()
        .ok_or_else(|| "找不到 Shell_TrayWnd（explorer 未就绪），跳过接管".to_string())?;
    let snapshot = taskbar::capture(hwnd)
        .ok_or_else(|| "捕获任务栏快照失败（GetWindowRect / GWL_EXSTYLE 读不到）".to_string())?;

    // 3. 落账本（守护进程唯一的还原依据）+ 手动还原脚本 + 心跳。
    let ledger = build_ledger(hwnd, &snapshot);
    if let Err(e) = ledger.atomic_save(&ledger_path()) {
        return Err(format!("账本落盘失败，拒绝隐藏任务栏：{e}"));
    }
    write_restore_cmd();
    start_heartbeat();

    // 4. 等 Dock 首帧像素落屏后才 hide（没画出来就藏任务栏 = 用户桌面裸奔）。
    spawn_conceal_worker(hwnd, snapshot);

    if let Ok(mut st) = state().lock() {
        st.created_msg = taskbar::taskbar_created_message();
    }
    log(
        "info",
        &format!(
            "接管序列就绪：hwnd={}，原矩形 ({},{})-({},{})；待 Dock 首帧像素落屏后隐藏任务栏",
            hwnd, snapshot.rect.left, snapshot.rect.top, snapshot.rect.right, snapshot.rect.bottom
        ),
    );
    Ok(())
}

fn build_ledger(hwnd: isize, snapshot: &TaskbarSnapshot) -> Ledger {
    Ledger::new(
        hwnd as i64,
        RectI32 {
            x: snapshot.rect.left,
            y: snapshot.rect.top,
            w: snapshot.rect.right - snapshot.rect.left,
            h: snapshot.rect.bottom - snapshot.rect.top,
        },
        snapshot.ex_style,
        snapshot.z_above as i64,
        isle_win32::clock::now_unix(),
        restore_cmd_path().to_string_lossy().to_string(),
    )
}

/// 延迟隐藏线程：首帧像素确认 → 稳定几百毫秒 → `SW_HIDE` → 复核。
fn spawn_conceal_worker(hwnd: isize, snapshot: TaskbarSnapshot) {
    let stop = state()
        .lock()
        .map(|st| st.stop.clone())
        .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)));

    let handle = std::thread::spawn(move || {
        if !wait_first_frame(&stop) {
            log(
                "warn",
                "Dock 首帧自检未通过（或进程正在退出），任务栏保持可见，不隐藏",
            );
            return;
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }

        // 账本已在 hide 之前落盘（start() 第 3 步），这里只负责藏 + 复核。
        let hidden = taskbar::hide(hwnd);
        let still_visible = taskbar::probe_visible_on_screen(hwnd);
        if still_visible {
            log(
                "warn",
                &format!("SW_HIDE 未生效（ShowWindow 返回 {hidden}），任务栏仍可见"),
            );
            return;
        }
        if let Ok(mut st) = state().lock() {
            st.active = true;
            st.snapshot = Some(snapshot);
        }
        log(
            "info",
            &format!(
                "原生任务栏已隐藏：hwnd={}，SW_HIDE={hidden}（账本已落盘）",
                hwnd
            ),
        );
    });

    if let Ok(mut st) = state().lock() {
        st.conceal_handle = Some(handle);
    }
}

/// 等 Dock 首帧真正落屏（像素判据）并稳定 [`SETTLE_MS`]。
fn wait_first_frame(stop: &Arc<AtomicBool>) -> bool {
    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if crate::dock::present_count() > 0 && dock_pixel_ready() {
            break;
        }
        if started.elapsed().as_millis() >= FIRST_FRAME_TIMEOUT_MS as u128 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }

    let settle = Instant::now();
    while settle.elapsed().as_millis() < SETTLE_MS as u128 {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if crate::dock::present_count() == 0 || !dock_pixel_ready() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }
    crate::dock::present_count() > 0 && dock_pixel_ready()
}

/// 像素自检：抓 Dock 窗口区域，中心与四角有色差即判定面板真的画出了内容（不是空桌面）。
fn dock_pixel_ready() -> bool {
    let Some((x, y, w, h)) = crate::dock::window_rect() else {
        return false;
    };
    if w <= 4 || h <= 4 {
        return false;
    }
    let Some(px) = apps::capture_screen(x, y, w, h) else {
        return false;
    };
    let at = |fx: f32, fy: f32| -> u32 {
        let ix = ((w - 1) as f32 * fx).clamp(0.0, w as f32 - 1.0) as usize;
        let iy = ((h - 1) as f32 * fy).clamp(0.0, h as f32 - 1.0) as usize;
        px[iy * w as usize + ix]
    };
    let corner = [
        at(0.05, 0.05),
        at(0.95, 0.05),
        at(0.05, 0.95),
        at(0.95, 0.95),
    ];
    let center = at(0.5, 0.5);
    let diff = |a: u32, b: u32| -> i32 {
        let ch = |c: u32, sh: u32| ((c >> sh) & 0xff) as i32;
        (ch(a, 0) - ch(b, 0)).abs() + (ch(a, 8) - ch(b, 8)).abs() + (ch(a, 16) - ch(b, 16)).abs()
    };
    corner.iter().any(|&c| diff(center, c) > 24) || corner.windows(2).any(|p| diff(p[0], p[1]) > 12)
}

/// `TaskbarCreated` 动态消息号（内核窗口过程据此分发重接管）。
pub fn created_message() -> u32 {
    state().lock().map(|st| st.created_msg).unwrap_or(0)
}

/// explorer 重启重建任务栏后重新隐藏：按新窗口重新记账；失败就让它可见，
/// 绝不出现"两边都没有"的黑洞态。
pub fn on_taskbar_created() {
    log("info", "收到 TaskbarCreated，准备重新隐藏任务栏");

    let hwnd = match taskbar::find() {
        Some(h) => h,
        None => {
            log("warn", "TaskbarCreated 后仍找不到 Shell_TrayWnd，保持现状");
            return;
        }
    };

    let visible_before = taskbar::probe_visible_on_screen(hwnd);
    log(
        "info",
        &format!(
            "新 Shell_TrayWnd hwnd={}，当前{}；重新接管",
            hwnd,
            if visible_before {
                "可见"
            } else {
                "不可见（系统已自带隐藏）"
            }
        ),
    );

    let Some(snapshot) = taskbar::capture(hwnd) else {
        log("warn", "重接管：捕获快照失败，任务栏保持系统默认状态");
        return;
    };
    let _ = Ledger::clear(&ledger_path());
    let ledger = build_ledger(hwnd, &snapshot);
    if let Err(e) = ledger.atomic_save(&ledger_path()) {
        log("warn", &format!("重接管账本落盘失败：{e}"));
        return;
    }
    spawn_conceal_worker(hwnd, snapshot);
}

/// 退出清理：停线程 → 删心跳 → `SW_SHOW` 回原矩形 → 清账本。
pub fn shutdown() {
    let mut st = match state().lock() {
        Ok(s) => s,
        Err(_) => return,
    };

    st.stop.store(true, Ordering::SeqCst);
    if let Some(handle) = st.conceal_handle.take() {
        let _ = handle.join();
    }
    st.heartbeat_stop.store(true, Ordering::SeqCst);
    if let Some(handle) = st.heartbeat_handle.take() {
        let _ = handle.join();
    }
    let _ = std::fs::remove_file(heartbeat_path());

    // 按账本（有则用快照，无则贴屏幕底边默认位）把任务栏放回来：先 SW_SHOW 再复位矩形。
    let snapshot = st.snapshot.take().or_else(|| {
        Ledger::load(&ledger_path())
            .ok()
            .map(|l| snapshot_from_ledger(&l))
    });
    match taskbar::find() {
        Some(hwnd) => {
            if taskbar::restore(hwnd, snapshot.as_ref()) {
                log("info", "[quit] 原生任务栏已恢复显示");
            } else if taskbar::probe_visible_on_screen(hwnd) {
                log(
                    "info",
                    "[quit] 任务栏已可见（SetWindowPos 返回 FALSE，位置已就位）",
                );
            } else {
                log("warn", "[quit] 任务栏恢复失败：仍不可见");
            }
        }
        None => log("warn", "[quit] 退出时找不到 Shell_TrayWnd，跳过恢复"),
    }

    if Ledger::clear(&ledger_path()).is_ok() {
        log("info", "[quit] 接管账本已清除");
    }
    st.active = false;
}

/// 账本 → 快照（还原用；句柄以当前找到的为准，别拿旧句柄操作）。
fn snapshot_from_ledger(ledger: &Ledger) -> TaskbarSnapshot {
    TaskbarSnapshot::new(
        ledger.taskbar_hwnd as isize,
        RECT {
            left: ledger.original_rect.x,
            top: ledger.original_rect.y,
            right: ledger.original_rect.x + ledger.original_rect.w,
            bottom: ledger.original_rect.y + ledger.original_rect.h,
        },
        ledger.original_ex_style,
        ledger.z_above as isize,
    )
}

/// 按账本还原任务栏（启动回退用）。
fn restore_taskbar(ledger: &Ledger) {
    let Some(hwnd) = taskbar::find() else {
        log("warn", "还原时找不到 Shell_TrayWnd，账本保留待守护处理");
        return;
    };
    let snapshot = snapshot_from_ledger(ledger);
    if taskbar::restore(hwnd, Some(&snapshot)) {
        log("info", "原生任务栏已按账本还原（先 SW_SHOW 再复位矩形）");
    } else if taskbar::probe_visible_on_screen(hwnd) {
        log("warn", "任务栏 SetWindowPos 返回 FALSE，但窗口已在屏上可见");
    } else {
        log(
            "error",
            "任务栏还原失败：SetWindowPos 返回 FALSE 且仍不可见",
        );
    }
}

/// 起心跳线程：每约 500 ms 把 unix_ms 写进 `isled.heartbeat`。
fn start_heartbeat() {
    let stop = Arc::new(AtomicBool::new(false));
    let handle = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let interval = Duration::from_millis(takeover::BEAT_MS);
            while !stop.load(Ordering::SeqCst) {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let _ = std::fs::write(heartbeat_path(), now.to_string());
                std::thread::sleep(interval);
            }
        })
    };
    if let Ok(mut st) = state().lock() {
        st.heartbeat_stop = stop;
        st.heartbeat_handle = Some(handle);
    }
}

/// 生成 `restore-taskbar.cmd`：双击即调 `isled-guard.exe --restore-only`。
fn write_restore_cmd() {
    let guard_exe = match std::env::current_exe() {
        Ok(mut exe) => {
            exe.set_file_name("isled-guard.exe");
            exe
        }
        Err(_) => PathBuf::from("isled-guard.exe"),
    };
    let cmd = format!(
        "@echo off\r\nrem IsleDesk 手动还原原生任务栏（ADR-012 D2）\r\npowershell -NoProfile -Command \"& '{guard}' --restore-only\"\r\n",
        guard = guard_exe.display()
    );
    let _ = std::fs::write(restore_cmd_path(), cmd);
}

// ---------------------------------------------------------------------------
// --diagnose 附加段（只读系统状态，不改任何东西）
// ---------------------------------------------------------------------------

/// 诊断文本：账本路径与内容、`Shell_TrayWnd` 当前矩形 / `IsWindowVisible`、心跳状态。
pub fn diagnose_lines() -> String {
    let mut out = String::new();
    let path = ledger_path();
    out.push_str(&format!("接管账本路径: {}\n", path.display()));

    match Ledger::load(&path) {
        Ok(l) => {
            out.push_str(&format!(
                "账本存在: 是（schema={}, hwnd={}）\n",
                l.schema, l.taskbar_hwnd
            ));
            out.push_str(&format!(
                "账本原矩形: ({},{}) {}x{}，ex_style={:#010x}，z_above={}\n",
                l.original_rect.x,
                l.original_rect.y,
                l.original_rect.w,
                l.original_rect.h,
                l.original_ex_style,
                l.z_above
            ));
            out.push_str(&format!(
                "账本保存时间: {}，还原脚本: {}\n",
                l.saved_at_unix, l.restore_cmd
            ));
        }
        Err(LedgerError::Io(_)) => out.push_str("账本存在: 否（当前未接管任务栏）\n"),
        Err(e) => out.push_str(&format!("账本存在: 读取异常 {e}\n")),
    }

    match taskbar::find() {
        Some(hwnd) => {
            let visible = taskbar::probe_visible_on_screen(hwnd);
            let is_visible = taskbar::is_window_visible(hwnd);
            match taskbar::current_rect(hwnd) {
                Some(rc) => out.push_str(&format!(
                    "Shell_TrayWnd: hwnd={}，当前矩形 ({},{})-({},{})，IsWindowVisible={}，屏上可见={}\n",
                    hwnd, rc.left, rc.top, rc.right, rc.bottom, is_visible, visible
                )),
                None => out.push_str(&format!(
                    "Shell_TrayWnd: hwnd={}，矩形读取失败，IsWindowVisible={}\n",
                    hwnd, is_visible
                )),
            }
        }
        None => out.push_str("Shell_TrayWnd: 未找到\n"),
    }

    match std::fs::read_to_string(heartbeat_path()) {
        Ok(text) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            match text.trim().parse::<i64>() {
                Ok(ms) => out.push_str(&format!(
                    "心跳文件: {HEARTBEAT_FILE_NAME}，最后心跳 {} ms 前\n",
                    (now - ms).max(0)
                )),
                Err(_) => out.push_str(&format!("心跳文件: 内容脏数据（{text:?}）\n")),
            }
        }
        Err(_) => out.push_str(&format!("心跳文件: 不存在（{HEARTBEAT_FILE_NAME}）\n")),
    }

    out
}
