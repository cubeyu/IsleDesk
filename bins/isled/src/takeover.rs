//! 任务栏接管接线（ADR-012 D1–D4）。
//!
//! 启动序列：找 `Shell_TrayWnd` → 捕获快照 → 探针旧账本 → AppBar 注册
//! （失败则完整回退：还原任务栏 + 清账本 + 记日志，保持旧形态"叠在任务栏之上"，不硬顶）
//! → **先落账本** → 起守护线程：Dock 首帧像素自检通过 → 稳定观察 → 先移位复核，
//! 被吸回才走 `SW_HIDE` 兜底 → 回写账本 hide 字段 → 起心跳线程。
//!
//! ## hide 兜底的钉死顺序（拍板方案，不许回潮）
//! 1. 接管成功且自检通过之后才允许 hide：AppBar 注册成功 → Dock 首帧真正落屏
//!    （像素判据，不是窗口创建）→ 稳定 10 s → 才允许动任务栏；
//! 2. 先移位 → 再复核 → 最后 hide：移位后复核仍被吸回才 `SW_HIDE`，没吸回就不 hide；
//! 3. 任何 hide 之前账本必须已落盘；账本记 `hidden` 与 `pre_hide_rect`；
//!    还原先 `SW_SHOW` 再 `SetWindowPos` 回原矩形；
//! 4. 守护 / 手动兜底都要覆盖"账本说 hidden 但 hwnd 已失效"（explorer 重启换句柄）：
//!    找当前 `Shell_TrayWnd`，不可见先 show，位置不对贴屏幕底边默认位；
//! 5. `--diagnose` 输出 AppBar 结果、账本 `hidden` 字段、原矩形 / 当前矩形 / `IsWindowVisible`。
//!
//! 退出路径（`WM_ISLEDESK_QUIT` / Ctrl-C / 正常 drop）：停守护线程与心跳 →
//! `ABM_REMOVE` → 按账本还原任务栏 → 清账本。
//!
//! ## 硬禁止（与 `isle_win32::taskbar` 一致，不许回潮）
//! 不写注册表、不改 `HideIcons` / 任何 explorer 状态位、不注入 explorer、
//! 不改用户"任务栏自动隐藏"设置。`TaskbarCreated` 走 `RegisterWindowMessageW` 动态 id。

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
use isle_win32::appbar::{self, AppBar};
use isle_win32::apps;
use isle_win32::taskbar::{self, TaskbarSnapshot};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::Shell::ABE_BOTTOM;

/// Dock 首帧落屏后的稳定观察时长（毫秒）：自检通过再允许动任务栏（顺序第 1 条）。
const STABLE_MS: u64 = 10_000;
/// 等待 Dock 首帧落屏上限（毫秒）；超时即放弃接管、完整回退。
const FIRST_FRAME_TIMEOUT_MS: u64 = 30_000;
/// 重接管场景下 Dock 早已在跑，稳定观察缩短到 2 s。
const REGRACE_MS: u64 = 2_000;
/// 自检轮询间隔。
const POLL_MS: u64 = 100;

/// 接管运行态。
///
/// 注意：不把 `AppBar` 句柄对象存进静态状态（其内部 HWND 不是 `Send`/`Sync`），
/// 这里只记"是否已注册 + 注册到哪个窗口"，注销走 [`AppBar::remove_by_handle`]。
struct TakeoverState {
    /// 本次启动是否走了接管路径（启用且 AppBar 已注册 / 账本已落盘）。
    active: bool,
    /// 捕获到的原生任务栏快照（还原用）。
    snapshot: Option<TaskbarSnapshot>,
    /// AppBar 注册到的窗口句柄（0 = 未注册）。
    appbar_hwnd: isize,
    /// 是否已有 AppBar 身份在跑。
    appbar_registered: bool,
    /// `TaskbarCreated` 动态消息号（0 = 尚未注册）。
    created_msg: u32,
    /// 心跳线程句柄与停止标志。
    heartbeat_handle: Option<JoinHandle<()>>,
    heartbeat_stop: Arc<AtomicBool>,
    /// 延迟藏匿守护线程句柄（首帧自检 + 稳定观察之后才动任务栏）。
    conceal_handle: Option<JoinHandle<()>>,
    /// 退出 / 回退共用的停止标志，守护线程每轮询一次检查。
    stop: Arc<AtomicBool>,
}

static STATE: OnceLock<Mutex<TakeoverState>> = OnceLock::new();

fn state() -> &'static Mutex<TakeoverState> {
    STATE.get_or_init(|| {
        Mutex::new(TakeoverState {
            active: false,
            snapshot: None,
            appbar_hwnd: 0,
            appbar_registered: false,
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

/// 启动入口：按开关决定是否接管；任何失败路径都回退到旧形态，不留半接管。
pub fn maybe_start(kernel_hwnd: isize, cfg: &Config) {
    if !takeover_enabled(cfg) {
        log(
            "info",
            "接管已关闭（环境变量 ISLEDESK_NO_TAKEOVER=1 或配置 takeover=false），保持旧形态",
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
    if let Err(e) = start(kernel_hwnd) {
        log("warn", &format!("接管未完成，保持旧形态运行：{e}"));
    }
}

/// 完整接管序列；失败时内部已做完整回退，返回错误供上层记日志。
fn start(kernel_hwnd: isize) -> Result<(), String> {
    // 1. 旧账本探针：任务栏已回到原位 → 清掉旧账本，重新捕获。
    if let Ok(ledger) = Ledger::load(&ledger_path()) {
        let hwnd_now = taskbar::find();
        let visible = hwnd_now
            .map(taskbar::probe_visible_on_screen)
            .unwrap_or(false);
        let matches = hwnd_now
            .map(|h| h as i64 == ledger.taskbar_hwnd)
            .unwrap_or(false);
        match probe(Some(&ledger), visible, matches) {
            Probe::StaleLedger => {
                let _ = Ledger::clear(&ledger_path());
                log("info", "旧账本已过期（任务栏在原位），清理后重新接管");
            }
            Probe::NeedsRestore => {
                // 上次异常退出留下账本：先按账本还原，再重新捕获。
                log("warn", "发现未清账本（上次未正常退出），先还原原生任务栏");
                restore_taskbar(&ledger);
                let _ = Ledger::clear(&ledger_path());
            }
            Probe::NothingToDo => {}
        }
    }

    // 2. 找任务栏；找不到（无 shell）不硬接管。
    let hwnd = match taskbar::find() {
        Some(h) => h,
        None => {
            return Err("找不到 Shell_TrayWnd（explorer 未就绪），跳过接管".into());
        }
    };

    // 3. 捕获原始快照。
    let snapshot = match taskbar::capture(hwnd) {
        Some(s) => s,
        None => return Err("捕获任务栏快照失败（GetWindowRect / GWL_EXSTYLE 读不到）".into()),
    };

    // 4. AppBar 注册：失败必须完整回退，不硬顶半条边。
    let desired = snapshot.rect;
    let appbar = match AppBar::register(kernel_hwnd, ABE_BOTTOM, desired) {
        Ok(ab) => ab,
        Err(e) => {
            // 回退：还原任务栏 + 清账本，保持旧形态叠在任务栏之上。
            taskbar::restore(hwnd, Some(&snapshot));
            let _ = Ledger::clear(&ledger_path());
            return Err(format!("AppBar 注册失败 → 已回退原生任务栏：{e}"));
        }
    };

    // 5. 落账本（先记账再动窗口；此时 hidden=false，尚未藏匿）。
    let ledger = build_ledger(hwnd, &snapshot, Some(&appbar));
    if let Err(e) = ledger.atomic_save(&ledger_path()) {
        log(
            "warn",
            &format!("账本落盘失败：{e}（仍保持接管，守护进程将按缺失账本兜底）"),
        );
    }

    // 6. 写手动还原脚本 + 起心跳线程。
    write_restore_cmd();
    start_heartbeat();

    // 7. 延迟藏匿守护线程：首帧像素自检 → 稳定观察 → 移位复核 → 必要时 hide。
    spawn_conceal_worker(kernel_hwnd, hwnd, snapshot, ledger, STABLE_MS);

    let mut st = state().lock().map_err(|_| "状态锁失败")?;
    st.active = true;
    st.snapshot = Some(snapshot);
    st.appbar_hwnd = kernel_hwnd;
    st.appbar_registered = true;
    st.created_msg = taskbar::taskbar_created_message();

    log(
        "info",
        &format!(
            "任务栏接管序列就绪：hwnd={}，原矩形 ({},{})-({},{})，AppBar 已注册；\
             待 Dock 首帧自检 + 稳定 {}s 后处置任务栏",
            hwnd,
            snapshot.rect.left,
            snapshot.rect.top,
            snapshot.rect.right,
            snapshot.rect.bottom,
            STABLE_MS / 1000
        ),
    );
    Ok(())
}

/// 由快照 + AppBar 身份构造账本（hidden 初始 false，pre_hide_rect 空）。
fn build_ledger(hwnd: isize, snapshot: &TaskbarSnapshot, appbar: Option<&AppBar>) -> Ledger {
    let rect = RectI32 {
        x: snapshot.rect.left,
        y: snapshot.rect.top,
        w: snapshot.rect.right - snapshot.rect.left,
        h: snapshot.rect.bottom - snapshot.rect.top,
    };
    let appbar_record = appbar.map(|ab| isle_core::takeover::AppBarRecord {
        edge: ABE_BOTTOM,
        rect: RectI32 {
            x: ab.rect().left,
            y: ab.rect().top,
            w: ab.rect().right - ab.rect().left,
            h: ab.rect().bottom - ab.rect().top,
        },
        registered: true,
    });
    Ledger::new(
        hwnd as i64,
        rect,
        snapshot.ex_style,
        snapshot.z_above as i64,
        appbar_record,
        isle_win32::clock::now_unix(),
        restore_cmd_path().to_string_lossy().to_string(),
    )
}

/// 启动延迟藏匿线程：自检通过 + 稳定观察结束后才移位 / hide；任一前置不满足就完整回退。
fn spawn_conceal_worker(
    kernel_hwnd: isize,
    hwnd: isize,
    snapshot: TaskbarSnapshot,
    ledger: Ledger,
    grace_ms: u64,
) {
    let stop = state()
        .lock()
        .map(|st| st.stop.clone())
        .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)));

    let handle = std::thread::spawn(move || {
        if stop.load(Ordering::SeqCst) {
            return;
        }

        // 前置 1：Dock 首帧真正落屏（像素判据），不是窗口创建成功。
        if !wait_first_frame(&stop, grace_ms) {
            rollback(
                kernel_hwnd,
                hwnd,
                &snapshot,
                "Dock 首帧自检超时，未处置任务栏，保持旧形态",
            );
            return;
        }

        // 前置 2：先移位 → 复核是否被 explorer 吸回；没吸回就不 hide。
        let pulled_back = taskbar::shift_and_verify(hwnd, &snapshot);
        if !pulled_back {
            log(
                "info",
                "屏外移位站住，未走 SW_HIDE 兜底（任务栏仍在可视区外）",
            );
            if let Ok(mut st) = state().lock() {
                st.snapshot = Some(snapshot);
            }
            return;
        }

        // 前置 3：任何 hide 之前，账本必须先落盘 `hidden: true` + 隐藏前矩形。
        // 落盘失败就**拒绝 hide**——宁可完整回退，也不留一个"藏了但没记账"的状态。
        let pre_hide = taskbar::current_rect(hwnd)
            .map(|r| RectI32 {
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
            })
            .unwrap_or(RectI32 {
                x: snapshot.rect.left,
                y: snapshot.rect.top,
                w: snapshot.rect.right - snapshot.rect.left,
                h: snapshot.rect.bottom - snapshot.rect.top,
            });
        let mut updated = ledger;
        updated.mark_hidden(pre_hide);
        if let Err(e) = updated.atomic_save(&ledger_path()) {
            rollback(
                kernel_hwnd,
                hwnd,
                &snapshot,
                &format!("hide 前账本落盘失败（{e}），拒绝 SW_HIDE 兜底，已完整回退"),
            );
            return;
        }
        log(
            "info",
            &format!(
                "账本已记为 hidden（隐藏前矩形 ({},{}) {}x{}），开始 SW_HIDE 兜底",
                pre_hide.x, pre_hide.y, pre_hide.w, pre_hide.h
            ),
        );

        // 最后一步：hide。仍可见说明连 hide 都没生效 → 完整回退。
        let hidden = taskbar::hide(hwnd);
        if taskbar::probe_visible_on_screen(hwnd) {
            rollback(
                kernel_hwnd,
                hwnd,
                &snapshot,
                "任务栏 hide 后仍可见，藏匿失败，已完整回退",
            );
            return;
        }
        if let Ok(mut st) = state().lock() {
            st.snapshot = Some(snapshot);
        }
        log(
            "info",
            &format!(
                "任务栏处置完成：hwnd={}，移位后被吸回，SW_HIDE 兜底={}",
                hwnd, hidden
            ),
        );
    });

    if let Ok(mut st) = state().lock() {
        st.conceal_handle = Some(handle);
    }
}

/// 等 Dock 首帧像素自检通过，并完成 `grace_ms` 稳定观察；超时 / 退出标志置位返回 false。
fn wait_first_frame(stop: &Arc<AtomicBool>, grace_ms: u64) -> bool {
    let started = Instant::now();
    // 1. 等首帧落屏。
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
    // 2. 稳定观察期：期间界面掉了就重新等首帧。
    let stable = Instant::now();
    while stable.elapsed().as_millis() < grace_ms as u128 {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if crate::dock::present_count() == 0 || !dock_pixel_ready() {
            if !wait_first_frame(stop, grace_ms) {
                return false;
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }
    crate::dock::present_count() > 0 && dock_pixel_ready()
}

/// 像素自检：抓 Dock 窗口区域，中心与四角 / 四角彼此有色差，判定面板真的画出了内容
/// （不是空白桌面）。抓不到画面一律不算通过。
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

/// 完整回退：撤 AppBar 身份 → 还原任务栏 → 清账本 → 状态复位。
fn rollback(kernel_hwnd: isize, hwnd: isize, snapshot: &TaskbarSnapshot, reason: &str) {
    AppBar::remove_by_handle(kernel_hwnd);
    taskbar::restore(hwnd, Some(snapshot));
    let _ = Ledger::clear(&ledger_path());
    let _ = std::fs::remove_file(heartbeat_path());
    if let Ok(mut st) = state().lock() {
        st.active = false;
        st.appbar_registered = false;
        st.snapshot = None;
    }
    log("warn", reason);
}

/// `TaskbarCreated` 动态消息号（内核窗口过程据此分发重接管）。
pub fn created_message() -> u32 {
    state().lock().map(|st| st.created_msg).unwrap_or(0)
}

/// explorer 重启重建任务栏后重接管：句柄变了就作废旧账本条目再记新的；
/// 重接管失败保持"原生任务栏可见"，不许出现两边都没有的黑洞态。
pub fn on_taskbar_created() {
    let st = match state().lock() {
        Ok(s) => s,
        Err(_) => return,
    };
    if !st.active {
        return;
    }
    log("info", "收到 TaskbarCreated，准备重接管任务栏");

    let hwnd = match taskbar::find() {
        Some(h) => h,
        None => {
            log("warn", "TaskbarCreated 后仍找不到 Shell_TrayWnd，保持现状");
            return;
        }
    };
    let snapshot = match taskbar::capture(hwnd) {
        Some(s) => s,
        None => {
            log("warn", "重接管：捕获快照失败，保持原生任务栏可见");
            return;
        }
    };

    // 旧句柄作废：先把旧账本清掉，新快照落新账本。
    let _ = Ledger::clear(&ledger_path());

    let kernel_hwnd = st.appbar_hwnd;
    let ledger = build_ledger(hwnd, &snapshot, None);
    if let Err(e) = ledger.atomic_save(&ledger_path()) {
        log("warn", &format!("重接管账本落盘失败：{e}"));
    }
    drop(st);

    // 重接管时 Dock 早已在跑，稳定观察缩短到 REGRACE_MS；仍走同一套前置自检。
    spawn_conceal_worker(kernel_hwnd, hwnd, snapshot, ledger, REGRACE_MS);
    log("info", &format!("重接管序列就绪：新 hwnd={}", hwnd));
}

/// 退出清理：停守护 / 心跳线程 → 删心跳文件 → AppBar 注销 → 按账本还原任务栏 → 清账本。
pub fn shutdown() {
    let mut st = match state().lock() {
        Ok(s) => s,
        Err(_) => return,
    };

    // 0. 置停止标志并 join 延迟藏匿线程，避免退出后线程还在动窗口。
    st.stop.store(true, Ordering::SeqCst);
    if let Some(handle) = st.conceal_handle.take() {
        let _ = handle.join();
    }

    // 1. 停心跳线程。
    st.heartbeat_stop.store(true, Ordering::SeqCst);
    if let Some(handle) = st.heartbeat_handle.take() {
        let _ = handle.join();
    }
    let _ = std::fs::remove_file(heartbeat_path());

    // 2. AppBar 注销（Drop 同路径兜底，这里显式打点）。
    if st.appbar_registered {
        AppBar::remove_by_handle(st.appbar_hwnd);
        st.appbar_registered = false;
        log("info", "[quit] AppBar 身份已注销");
    }

    // 3. 按账本 / 快照还原任务栏。
    if let Some(snapshot) = st.snapshot.take() {
        if let Some(hwnd) = taskbar::find() {
            if taskbar::restore(hwnd, Some(&snapshot)) {
                log("info", "[quit] 原生任务栏已按账本还原");
            } else {
                log("warn", "[quit] 任务栏还原 SetWindowPos 返回 FALSE");
            }
        } else {
            log("warn", "[quit] 退出时找不到 Shell_TrayWnd，跳过还原");
        }
    }

    // 4. 清账本。
    if let Err(e) = Ledger::clear(&ledger_path()) {
        log("warn", &format!("[quit] 清账本失败：{e}"));
    } else {
        log("info", "[quit] 接管账本已清除");
    }

    st.active = false;
}

/// 按指定账本还原任务栏（守护 / 启动回退共用）。
///
/// 三种情形分开处理，**绝不拿旧句柄操作**：
/// 1. 账本句柄与当前 `Shell_TrayWnd` 一致：直接按账本矩形还原；
/// 2. 句柄已变（explorer 重启重建了任务栏）：旧条目作废 → 重新探针 →
///    任务栏已可见且在原位就只清账本，不额外动窗口；否则按"当前窗口 + 账本矩形"还原；
/// 3. 找不到窗口：只记日志，不 panic、不写注册表。
fn restore_taskbar(ledger: &Ledger) {
    let hwnd = match taskbar::find() {
        Some(h) => h,
        None => {
            log(
                "warn",
                "还原时找不到 Shell_TrayWnd（explorer 未就绪？），账本保留待守护处理",
            );
            return;
        }
    };

    let hwnd_changed = ledger.taskbar_hwnd != 0 && ledger.taskbar_hwnd as isize != hwnd;
    let visible = taskbar::probe_visible_on_screen(hwnd);
    match probe(Some(ledger), visible, !hwnd_changed) {
        Probe::StaleLedger => {
            // 任务栏已在屏上且句柄一致：只需清账本，不必再动窗口。
            let _ = Ledger::clear(&ledger_path());
            log("info", "任务栏已回到原位，账本作废并清除");
            return;
        }
        Probe::NeedsRestore | Probe::NothingToDo => {}
    }

    if hwnd_changed {
        log(
            "info",
            &format!(
                "账本句柄 {} 已失效（explorer 重启换了 hwnd），旧条目作废，按当前 hwnd {} 与账本矩形还原",
                ledger.taskbar_hwnd, hwnd
            ),
        );
    }

    let snapshot = TaskbarSnapshot::new(
        hwnd,
        RECT {
            left: ledger.original_rect.x,
            top: ledger.original_rect.y,
            right: ledger.original_rect.x + ledger.original_rect.w,
            bottom: ledger.original_rect.y + ledger.original_rect.h,
        },
        ledger.original_ex_style,
        ledger.z_above as isize,
    );
    // restore 内部先 ShowWindow(SW_SHOW) 再 SetWindowPos：顺序反了会得到"可见但位置错"的任务栏。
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
        "@echo off\r\nrem IsleDesk 手动还原原生任务栏（由 isled 接管时生成，ADR-012 D3）\r\npowershell -NoProfile -Command \"& '{guard}' --restore-only\"\r\n",
        guard = guard_exe.display()
    );
    let _ = std::fs::write(restore_cmd_path(), cmd);
}

// ---------------------------------------------------------------------------
// --diagnose 附加段（只读系统状态，不改任何东西）
// ---------------------------------------------------------------------------

/// 组装诊断文本：AppBar 注册结果（来自账本）、账本路径与 `hidden` 字段、
/// 任务栏原矩形 / 当前矩形 / `IsWindowVisible`、守护心跳状态。
pub fn diagnose_lines() -> String {
    let mut out = String::new();
    let path = ledger_path();
    out.push_str(&format!("接管账本路径: {}\n", path.display()));

    let ledger = Ledger::load(&path);
    match &ledger {
        Ok(l) => {
            out.push_str(&format!(
                "账本存在: 是（schema={}, hwnd={}, hidden={}）\n",
                l.schema, l.taskbar_hwnd, l.hidden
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
            match l.pre_hide_rect {
                Some(r) => {
                    out.push_str(&format!("隐藏前矩形: ({},{}) {}x{}\n", r.x, r.y, r.w, r.h))
                }
                None => out.push_str("隐藏前矩形: 无（未走 SW_HIDE 兜底）\n"),
            }
            match &l.appbar {
                Some(ab) => out.push_str(&format!(
                    "AppBar 记录: edge={}，registered={}，rect ({},{}) {}x{}\n",
                    ab.edge, ab.registered, ab.rect.x, ab.rect.y, ab.rect.w, ab.rect.h
                )),
                None => out.push_str("AppBar 记录: 无\n"),
            }
            out.push_str(&format!(
                "账本保存时间: {}，还原脚本: {}\n",
                l.saved_at_unix, l.restore_cmd
            ));
            match std::fs::read_to_string(&path) {
                Ok(text) => out.push_str(&format!("账本内容:\n{text}\n")),
                Err(e) => out.push_str(&format!("账本内容读取失败: {e}\n")),
            }
        }
        Err(LedgerError::Io(_)) => out.push_str("账本存在: 否（当前未处于接管态）\n"),
        Err(e) => out.push_str(&format!("账本存在: 读取异常 {e}\n")),
    }

    // 当前任务栏矩形 + 可见性（IsWindowVisible 与屏上交集两个口径都给）。
    match taskbar::find() {
        Some(hwnd) => {
            let visible = taskbar::probe_visible_on_screen(hwnd);
            let is_visible = taskbar::is_window_visible(hwnd);
            if let Some(snap) = taskbar::capture(hwnd) {
                out.push_str(&format!(
                    "Shell_TrayWnd: hwnd={}，当前矩形 ({},{})-({},{})，IsWindowVisible={}，屏上可见={}\n",
                    hwnd, snap.rect.left, snap.rect.top, snap.rect.right, snap.rect.bottom, is_visible, visible
                ));
            } else {
                out.push_str(&format!(
                    "Shell_TrayWnd: hwnd={}，矩形读取失败，IsWindowVisible={}\n",
                    hwnd, is_visible
                ));
            }
        }
        None => out.push_str("Shell_TrayWnd: 未找到\n"),
    }

    // 守护心跳状态。
    match std::fs::read_to_string(heartbeat_path()) {
        Ok(text) => {
            let beat: Option<i64> = text.trim().parse().ok();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            match beat {
                Some(ms) => {
                    let age = (now - ms).max(0);
                    out.push_str(&format!(
                        "心跳文件: {HEARTBEAT_FILE_NAME}，最后心跳 {ms}（{} ms 前）\n",
                        age
                    ));
                }
                None => out.push_str(&format!("心跳文件: 内容脏数据（{text:?}）\n")),
            }
        }
        Err(_) => out.push_str(&format!("心跳文件: 不存在（{HEARTBEAT_FILE_NAME}）\n")),
    }

    // AppBar 工作区自证（§D7 第 1 条）。
    match appbar::query_workarea_rect() {
        Some(rc) => out.push_str(&format!(
            "桌面工作区: ({},{})-({},{})\n",
            rc.left, rc.top, rc.right, rc.bottom
        )),
        None => out.push_str("桌面工作区: SystemParametersInfo 读取失败\n"),
    }

    out
}
