//! 桌面行为：内核窗口、消息泵、调度接线、热键、重载。
//!
//! 托盘图标与菜单迁到 [`crate::tray`]，原生设置台在 [`crate::settings`]；本模块只保留
//! 内核运行态、消息泵、调度 / 主题 / 热键 / 自启接线。
//!
//! 防御式约定：任何 Win32 返回 `0`/`FALSE` 的调用都走错误分支并写日志，
//! 运行路径上不使用 `unwrap()`/`expect()`，无托盘 / 无 explorer / 热键被占用 /
//! 配置损坏四种情况都降级继续跑，不崩。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::tray;
use crate::Args;

use isle_appearance::{Decision, Theme, ThemeScheduler};
use isle_core::appearance_feed::SampleFeed;
use isle_core::config::LoadedConfig;
use isle_core::{Config, HotkeySpec};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostQuitMessage,
    RegisterClassW, SendMessageW, SetTimer, TranslateMessage, CW_USEDEFAULT, MSG, WM_COPYDATA,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};

use isle_win32::autostart;
use isle_win32::clock;
use isle_win32::hotkey;
use isle_win32::instance;
use isle_win32::registry;
use isle_win32::wallpaper;

/// 全局热键 ID（主题切换）。
const HOTKEY_ID: i32 = 1;
/// 全局热键 ID（显示 / 隐藏 Dock）。
const HOTKEY_DOCK_ID: i32 = 2;
/// 全局热键 ID（灵动岛显示/隐藏）。
const HOTKEY_ISLAND_ID: i32 = 3;
/// `WM_COPYDATA` 的 `dwData` 标签：外部进程推一条岛通知。
const COPYDATA_ISLAND_NOTE: usize = 0x4953_4C31; // "ISL1"
/// 调度定时器 ID。
const TIMER_ID: usize = 1;

/// 单实例竞态修复：拿不到锁后最多等待 3 s，每 100 ms 重试一次。
const SINGLE_INSTANCE_WAIT: Duration = Duration::from_secs(3);
const SINGLE_INSTANCE_RETRY: Duration = Duration::from_millis(100);

/// 内核运行态，挂在主消息线程上。
pub(crate) struct KernelState {
    pub(crate) config: Config,
    pub(crate) scheduler: ThemeScheduler,
    /// 原始亮度 →（低通 + 抑制）→ 调度器。参数来自 `appearance.light_filter_tau_s`
    /// / `appearance.emit_delta`，`on_reload` 用 `retune` 热改。
    pub(crate) feed: SampleFeed,
    pub(crate) hwnd: isize,
    pub(crate) tray_active: bool,
    pub(crate) hicon: isize,
    /// 图标是否为本进程创建（`IDI_APPLICATION` 为系统共享图标，不能销毁）。
    pub(crate) icon_owned: bool,
    pub(crate) hotkey_registered: bool,
    pub(crate) dock_hotkey_registered: bool,
    pub(crate) island_hotkey_registered: bool,
    pub(crate) verbose: bool,
    pub(crate) config_path: PathBuf,
}

static STATE: OnceLock<Mutex<KernelState>> = OnceLock::new();

pub(crate) fn state_lock() -> Option<MutexGuard<'static, KernelState>> {
    STATE.get()?.lock().ok()
}

// ---------------------------------------------------------------------------
// 命令行分发
// ---------------------------------------------------------------------------

/// `--diagnose` 的 Dock 几何：v0.0.3 应用内 Dock 的几何在 `crate::dock_geom`（bin 私有），
/// 自检 crate 不再持有第二套 Dock 尺寸，所以在这里算好交给它。
fn dock_diag(cfg: &isle_core::config::Config) -> Option<isle_selftest::DockDiag> {
    if !cfg.dock.enabled {
        return None;
    }
    let si = isle_win32::apps::screen_info(0);
    let count = if cfg.dock.items.is_empty() {
        6
    } else {
        cfg.dock.items.len()
    };
    let m = crate::dock_geom::Metrics::for_dpi(si.dpi, cfg.dock.material, cfg.dock.scale);
    let layout = crate::dock_geom::Layout::compute(count, &m, None);
    let (win_w, win_h) = layout.window_size(&m);
    let bottom = si.bottom_limit();
    let (wx, wy, ww, _) = si.work;
    let work = isle_core::dock::Rect::new(wx, wy, ww, (bottom - wy).max(1));
    let (dx, dy) = crate::dock_geom::place(work, win_w, win_h, &m, cfg.dock.position);
    Some(isle_selftest::DockDiag {
        rect: (dx, dy, win_w, win_h),
        panel_h: m.thickness,
        count,
    })
}

/// 命令行分发。返回进程退出码。
pub fn dispatch(args: &Args, config_path: &Path) -> Result<i32, Box<dyn std::error::Error>> {
    // 先声明 DPI 感知，再创建任何窗口：否则 125%/150% 下整个 Dock 会被系统拉伸。
    let dpi_mode = isle_win32::apps::enable_dpi_awareness();
    if args.verbose {
        eprintln!("[dpi] 感知级别：{dpi_mode}");
    }
    if args.selftest {
        let opts = isle_selftest::Options {
            no_tray: args.no_tray,
            verbose: args.verbose,
        };
        let mut report = isle_selftest::run(config_path, &opts);
        if !args.no_tray {
            report.checks.push(tray::tray_probe());
        }
        report.print(args.verbose);
        return Ok(if report.passed() {
            crate::exit_code::OK
        } else {
            crate::exit_code::SELFTEST_FAILED
        });
    }

    if args.diagnose {
        let loaded = isle_core::config::load(config_path);
        print!(
            "{}",
            isle_selftest::diagnose(config_path, dock_diag(&loaded.config))
        );
        return Ok(crate::exit_code::OK);
    }

    if args.quit {
        return match isle_win32::instance::request_quit_running() {
            Ok(()) => {
                println!("已请求运行中的 IsleDesk 退出。");
                Ok(crate::exit_code::OK)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(crate::exit_code::RUNTIME)
            }
        };
    }

    if args.reload {
        return match isle_win32::instance::request_reload() {
            Ok(()) => {
                println!("已请求运行中的 IsleDesk 重新加载配置。");
                Ok(crate::exit_code::OK)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(crate::exit_code::RUNTIME)
            }
        };
    }

    if let Some(path) = args.dump_media.as_deref() {
        return dump_media(path);
    }

    if let Some(path) = args.dump_readout.as_deref() {
        return dump_readout(path);
    }

    if let Some(text) = args.island_notify.as_deref() {
        return match send_island_note(text) {
            Ok(()) => {
                println!("已推送岛通知：{text}");
                Ok(crate::exit_code::OK)
            }
            Err(e) => {
                eprintln!("{e}");
                Ok(crate::exit_code::RUNTIME)
            }
        };
    }

    run_kernel(config_path, args.no_tray, args.verbose)
}

// ---------------------------------------------------------------------------
// 日志
// ---------------------------------------------------------------------------

/// 拍一份系统侧快照（`--dump-media <路径>`）。
///
/// 为什么要有它：A–D ① 判的是「岛画的两行」对「系统说在放什么」。后者原先只能现场读 GSMTC，
/// 于是整条 ① 的判定被钉在 Windows 桌面上。这一行把系统侧那一刻的值落成文本，判定就能
/// 在任意机器上重算（`verify-rig check m --media-log … --media-system …`）。
///
/// 时钟与岛写 `ISLED_MEDIA_LOG` 用的是同一个 `GetTickCount64`，两边的 `t=` 可以直接相减 ——
/// 换一个时钟就得补偿开机时长。
///
/// 不建窗口、不碰配置、不写注册表：读完一行业务值就退出。
fn dump_media(path: &Path) -> Result<i32, Box<dyn std::error::Error>> {
    let Some(np) = isle_win32::media::snapshot() else {
        eprintln!("GSMTC 这次没有会话说得出在放什么 —— 先放一首歌再拍");
        return Ok(crate::exit_code::RUNTIME);
    };
    let opt = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    let snap = isle_core::system_media::Snapshot::new(
        isle_win32::glass::monotonic_ms(),
        isle_core::media::Playback::from_status(np.status),
        isle_core::media::Track {
            title: np.title.clone(),
            artist: opt(&np.artist),
            album: opt(&np.album),
        },
        np.position,
        np.duration,
    );
    isle_core::system_media::append(path, &snap)?;
    print!("{}", isle_core::system_media::line(&snap));
    println!("已写入 {}", path.display());
    Ok(crate::exit_code::OK)
}

/// 拍一份系统侧读数快照（`--dump-readout <路径>`，A–D ④ 的离线判读口）。
///
/// 与 `dump_media` 同一个理由换一个判据：④ 判的是「顶栏画的三枚 + 内存」对「系统读数」。
/// 系统那一侧原先只能现场读（电源 / Core Audio / 网卡 / 内存），于是整条 ④ 被钉在桌面；
/// 这一行把那一刻的值落成文本，判定就能在任意机器上重算
/// （`verify-rig check d --readout … --readout-system …`）。
///
/// 取的四个入口与顶栏自己取数的那几个是同一批（`sysstat` / `sysctl`），所以这份快照与屏上
/// 那一行是同一个口径。时钟同样是 `GetTickCount64`（`monotonic_ms`），两边的 `t=` 能直接相减。
///
/// 不建窗口、不碰配置、不写注册表：读完就退出。
fn dump_readout(path: &Path) -> Result<i32, Box<dyn std::error::Error>> {
    let power = isle_core::system_readout::Power::from_status(
        isle_win32::sysstat::power_reading().as_ref(),
    );
    let wifi =
        isle_core::system_readout::Wifi::from_probe(isle_win32::sysstat::wireless_adapters());
    let mem = isle_win32::sysctl::read_memory()
        .and_then(|(avail, total)| isle_core::sysctl::mem_percent(avail, total));
    let snap = isle_core::system_readout::Snapshot::new(
        isle_win32::glass::monotonic_ms(),
        power,
        isle_win32::sysstat::volume_percent(),
        wifi,
        mem,
    );
    isle_core::system_readout::append(path, &snap)?;
    print!("{}", isle_core::system_readout::line(&snap));
    println!("已写入 {}", path.display());
    Ok(crate::exit_code::OK)
}

/// 把一段文本作为岛通知投给运行中的实例（`--island-notify`）。
///
/// 走 `WM_COPYDATA`：跨进程只能这样递字符串，指针在消息处理期间有效。
fn send_island_note(text: &str) -> Result<(), String> {
    let target = instance::find_window().ok_or_else(|| {
        "没有正在运行的 IsleDesk 实例（灵动岛跟着内核进程活，先启动 isled.exe）".to_string()
    })?;
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let payload = COPYDATASTRUCT {
        dwData: COPYDATA_ISLAND_NOTE,
        cbData: (units.len() * std::mem::size_of::<u16>()) as u32,
        lpData: units.as_mut_ptr() as *mut core::ffi::c_void,
    };
    let accepted = unsafe {
        SendMessageW(
            target as HWND,
            WM_COPYDATA,
            0,
            &payload as *const COPYDATASTRUCT as LPARAM,
        )
    };
    if accepted == 0 {
        Err("内核实例拒收了这次岛通知（岛可能未启用）".to_string())
    } else {
        Ok(())
    }
}

/// 写一行日志到 `%APPDATA%\IsleDesk\isled.log`；任何 IO 失败都静默。
/// `verbose` 为真时同时打印到 stdout。
/// 本次运行的日志策略：份数与单份上限。
///
/// 两个键的生效方式都是「重启内核」，所以只在启动时从配置读一次；
/// 运行中改配置不影响本次运行（下一轮重读），和文档表一致。
/// `CAP == 0` 表示策略还没读进来（配置加载前的早期日志），此时不按大小切。
static LOG_KEEP: AtomicU32 = AtomicU32::new(isle_core::log_rotate::MIN_KEEP);
static LOG_CAP: AtomicU64 = AtomicU64::new(0);

/// 启动时按 `advanced.log_retention_count` / `log_max_size_mb` 落定策略并轮转上一份日志。
///
/// 失败只写警告：日志轮转是维护动作，不能把产品挡在启动之外。
fn rotate_logs(cfg: &Config, verbose: bool) {
    use std::sync::atomic::Ordering::Relaxed;

    let keep = cfg.advanced.log_retention_count;
    let cap = isle_core::log_rotate::cap_bytes(cfg.advanced.log_max_size_mb);
    LOG_KEEP.store(keep, Relaxed);
    LOG_CAP.store(cap, Relaxed);
    log(
        "info",
        &format!(
            "日志策略：保留 {keep} 份、单份上限 {} MB",
            cap / (1024 * 1024)
        ),
        verbose,
    );

    let path = isle_core::paths::log_path();
    match isle_core::log_rotate::rotate(&path, keep) {
        Ok(None) => {}
        Ok(Some(r)) => log(
            "info",
            &format!(
                "日志保留 {} 份，上一次的日志已排成 {}（挪 {} 个，删 {} 个）",
                r.keep,
                isle_core::log_rotate::numbered(&path, 1).display(),
                r.moved,
                r.dropped
            ),
            verbose,
        ),
        Err(e) => log("warn", &format!("日志轮转失败：{e}"), verbose),
    }
}

fn log(level: &str, msg: &str, verbose: bool) {
    use std::io::Write;

    use std::sync::atomic::Ordering::Relaxed;

    let path = isle_core::paths::log_path();
    if let Some(parent) = path.parent() {
        let _ = isle_core::paths::ensure_dir(parent);
    }

    // 单份写满了就先切：这一步失败也照常往下写，宁可文件偏大不许日志断掉。
    let cap = LOG_CAP.load(Relaxed);
    if cap > 0 {
        let _ = isle_core::log_rotate::rotate_if_large(&path, LOG_KEEP.load(Relaxed), cap);
    }

    let now = clock::now_unix();
    let offset = clock::local_offset_minutes();
    let base = isle_core::preview::format_local(now, offset); // YYYY-MM-DD HH:MM
    let secs = (now + i64::from(offset) * 60).rem_euclid(60);
    let line = format!("{base}:{secs:02} [{level}] {msg}\n");

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
    if verbose {
        print!("{line}");
    }
}

/// 给 `dock` / `tray` / `settings` 模块用的日志入口：**必须写进 `isled.log`**，不能只进 stderr。
pub(crate) fn log_event(level: &str, msg: &str) {
    log(level, msg, false);
}

/// 当前调度主题（设置台落盘后重绘用）。
pub(crate) fn current_theme() -> Theme {
    state_lock()
        .map(|st| st.scheduler.applied())
        .unwrap_or(Theme::Dark)
}

// ---------------------------------------------------------------------------
// 内核入口
// ---------------------------------------------------------------------------

/// 给 `dock` 模块用的日志入口：**必须写进 `isled.log`**，不能只进 stderr。
/// 面向最终用户的产品里，stderr 是黑洞——用户看不到 `[dock] ...`，出问题只能靠猜。
fn run_kernel(
    config_path: &Path,
    no_tray: bool,
    verbose: bool,
) -> Result<i32, Box<dyn std::error::Error>> {
    // 1. 单实例（带 3 s 重试窗口，避免"并发双启动双双退出"）。
    let _guard = match acquire_or_wait() {
        Ok(guard) => guard,
        Err(()) => {
            println!("已有实例在运行，用 --quit 让它退出");
            return Ok(crate::exit_code::ALREADY_RUNNING);
        }
    };

    // 2. 加载配置（fatal / issues 都不阻断启动，默认值继续跑）。
    let loaded = isle_core::config::load(config_path);
    let initial = loaded.config.theme.start.resolve(registry::system_theme());
    // 2.5 日志轮转（`advanced.log_retention_count` 的消费者）。
    // 必须在本次第一条日志落盘之前：轮转把上一次的 isled.log 排成 .1/.2…，
    // 晚一步就会把这次刚写进去的行一起搬走。
    rotate_logs(&loaded.config, verbose);
    report_config(&loaded, verbose);

    // 首次运行：把内置默认值落盘（走 `config::store`，父目录由它建）。
    if loaded.source.is_none() {
        if let Err(e) = isle_core::config::store(config_path, &loaded.config) {
            log("warn", &format!("写入默认配置失败：{e}"), verbose);
        }
    }

    let mut scheduler = ThemeScheduler::new(
        initial,
        loaded.config.schedule.threshold,
        loaded.config.schedule.debounce_ms,
    );
    scheduler.set_paused(loaded.config.schedule.paused);
    let feed = SampleFeed::from_config(&loaded.config);

    // 3. 注册窗口类并创建隐藏顶层窗口（不 ShowWindow，以便接收托盘 / 热键 / 设置变更消息）。
    let hwnd = match create_kernel_window() {
        Some(hwnd) => hwnd,
        None => {
            log("error", "创建内核窗口失败，无法进入消息泵", verbose);
            return Ok(crate::exit_code::RUNTIME);
        }
    };

    let state = KernelState {
        config: loaded.config.clone(),
        scheduler,
        feed,
        hwnd: hwnd as isize,
        tray_active: false,
        hicon: 0,
        icon_owned: false,
        hotkey_registered: false,
        dock_hotkey_registered: false,
        island_hotkey_registered: false,
        verbose,
        config_path: config_path.to_path_buf(),
    };
    STATE
        .set(Mutex::new(state))
        .map_err(|_| "内核状态初始化失败")?;

    // 4. 托盘（建不出来只写日志，继续跑）。
    if no_tray {
        log("info", "按 --no-tray 跳过托盘图标", verbose);
    } else {
        match tray::setup(hwnd) {
            Ok((hicon, owned)) => {
                if let Some(mut st) = state_lock() {
                    st.tray_active = true;
                    st.hicon = hicon;
                    st.icon_owned = owned;
                }
            }
            Err(e) => log("warn", &format!("tray unavailable: {e}"), verbose),
        }
    }

    // 5. 全局热键（被占用只写日志，继续跑）。
    register_hotkeys(hwnd, &loaded.config);

    // 5.5 Dock 表面（建不出来只写日志，内核继续跑）。
    if loaded.config.dock.enabled {
        match crate::dock::create(&loaded.config, hwnd as isize, initial, verbose) {
            Ok(()) => log("info", "Dock 已启动", verbose),
            Err(e) => log("warn", &format!("Dock 创建失败：{e}"), verbose),
        }
    } else {
        log("info", "配置里 dock.enabled = false，不创建 Dock", verbose);
    }

    // 5.6 灵动岛表面（同样：建不出来只写日志）。
    if loaded.config.island.enabled {
        match crate::island::create(&loaded.config, hwnd as isize, initial, verbose) {
            Ok(()) => log("info", "灵动岛已启动", verbose),
            Err(e) => log("warn", &format!("灵动岛创建失败：{e}"), verbose),
        }
    } else {
        log(
            "info",
            "配置里 island.enabled = false，不创建灵动岛",
            verbose,
        );
    }

    // 6. 开机自启。
    sync_autostart(&loaded.config, verbose);

    // 7. 调度定时器。
    // 周期来自 `appearance.sample_period_s`（`Config::tick_ms` 夹到 1 s–1 h），
    // 以前写死 10 s：设置里改采样周期对产品毫无影响。
    let tick_ms = loaded.config.tick_ms();
    let timer = unsafe { SetTimer(hwnd, TIMER_ID, tick_ms, None) };
    if timer == 0 {
        log("warn", "调度定时器创建失败（SetTimer 返回 0）", verbose);
    } else {
        log(
            "info",
            &format!(
                "调度周期 {tick_ms} ms（appearance.sample_period_s={}）",
                loaded.config.appearance.sample_period_s
            ),
            verbose,
        );
    }

    // 启动时把当前调度主题落到注册表，保证注册表与调度状态一致。
    if let Some(st) = state_lock() {
        apply_theme_safe(&st.config, st.scheduler.applied(), st.verbose);
    }

    // 8. 消息泵。
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        let ret = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if ret <= 0 {
            break; // 0 = WM_QUIT；-1 = 出错，按退出处理
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    teardown(hwnd);
    Ok(crate::exit_code::OK)
}

/// 单实例 acquire：拿不到锁后在 3 s 窗口内每 100 ms 重试；
/// 期间对端退出（互斥体释放）就自己接管继续启动；若对端窗口已出现则放弃退出；
/// 3 s 后仍无窗口也放弃退出。保证"并发双启动后至少有一个活着且有 Dock 窗口"。
fn acquire_or_wait() -> Result<instance::InstanceGuard, ()> {
    let deadline = Instant::now() + SINGLE_INSTANCE_WAIT;
    loop {
        match instance::acquire() {
            Ok(guard) => return Ok(guard),
            Err(instance::AlreadyRunning) => {
                // 对端已经把内核窗口建出来了：确实已有实例在跑，不再抢。
                if instance::find_window().is_some() {
                    return Err(());
                }
                if Instant::now() >= deadline {
                    return Err(());
                }
                std::thread::sleep(SINGLE_INSTANCE_RETRY);
            }
        }
    }
}

/// 汇总配置问题到日志（不阻断）；有问题时另打一行摘要到 stderr。
fn report_config(loaded: &LoadedConfig, verbose: bool) {
    for issue in &loaded.issues {
        log("warn", &issue.to_string(), verbose);
    }
    if let Some(fatal) = &loaded.fatal {
        log("error", fatal, verbose);
    }
    if loaded.fatal.is_some() || !loaded.issues.is_empty() {
        eprintln!(
            "配置存在 {} 个问题（{} 致命），已按修正后默认值继续运行，详见日志。",
            loaded.issues.len(),
            loaded.fatal.is_some()
        );
    }
}

// ---------------------------------------------------------------------------
// 窗口与消息泵
// ---------------------------------------------------------------------------

/// 注册内核窗口类并创建隐藏窗口；失败返回 `None`。
fn create_kernel_window() -> Option<HWND> {
    let class_w: Vec<u16> = instance::WINDOW_CLASS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let title_w: Vec<u16> = instance::WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(kernel_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };

    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        log(
            "error",
            &format!("RegisterClassW 失败（Win32 错误 {}）", last_error()),
            false,
        );
        return None;
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            title_w.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            0,
            32,
            32,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        log(
            "error",
            &format!("CreateWindowExW 失败（Win32 错误 {}）", last_error()),
            false,
        );
        return None;
    }
    Some(hwnd)
}

/// 内核窗口过程。
unsafe extern "system" fn kernel_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DESTROY | instance::WM_ISLEDESK_QUIT => {
            PostQuitMessage(0);
            0
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_DOCK_ID {
                crate::dock::toggle();
            } else if wparam as i32 == HOTKEY_ISLAND_ID {
                crate::island::toggle();
            } else {
                on_hotkey();
            }
            0
        }
        WM_COPYDATA => {
            // 外部进程推一条岛通知：`lparam` 指向 `COPYDATASTRUCT`。
            let cds = unsafe { &*(lparam as *const COPYDATASTRUCT) };
            if cds.dwData == COPYDATA_ISLAND_NOTE && !cds.lpData.is_null() && cds.cbData >= 2 {
                let len = (cds.cbData as usize) / 2;
                let units = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, len) };
                let text = String::from_utf16_lossy(units);
                crate::island::push_note("通知", &text);
                1
            } else {
                0
            }
        }
        WM_TIMER => {
            on_tick();
            0
        }
        instance::WM_ISLEDESK_RELOAD => {
            on_reload(hwnd);
            0
        }
        tray::WM_ISLEDESK_OPEN_SETTINGS => {
            crate::settings::open_settings(hwnd);
            0
        }
        WM_RBUTTONUP => {
            tray::show_menu(hwnd);
            0
        }
        WM_LBUTTONDBLCLK => {
            if let Some(st) = state_lock() {
                tray::open_config(&st.config_path);
            }
            0
        }
        tray::WM_ISLEDESK_TRAY => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_RBUTTONUP => tray::show_menu(hwnd),
                WM_LBUTTONDBLCLK => {
                    if let Some(st) = state_lock() {
                        tray::open_config(&st.config_path);
                    }
                }
                _ => {}
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 退出清理：销毁 Dock → 注销热键 → 删托盘 → 销毁窗口。
///
/// 每一步都打点：`--quit` 是异步的（另一条消息诱发），真出问题时
/// 只能靠这串日志判断卡在哪一步。`tools/qa/dock-smoke.ps1` 会逐条校验这些行。
fn teardown(hwnd: HWND) {
    log("info", "[quit] 0/5 开始退出清理", false);
    crate::dock::destroy();
    crate::island::destroy();
    let (tray_active, hicon, owned) = match state_lock() {
        Some(mut st) => {
            if st.hotkey_registered {
                hotkey::unregister(st.hwnd, HOTKEY_ID);
                st.hotkey_registered = false;
                log("info", "[quit] 5/5 外观热键已注销", false);
            }
            if st.dock_hotkey_registered {
                hotkey::unregister(st.hwnd, HOTKEY_DOCK_ID);
                st.dock_hotkey_registered = false;
                log("info", "[quit] 5/5 Dock 热键已注销", false);
            }
            if st.island_hotkey_registered {
                hotkey::unregister(st.hwnd, HOTKEY_ISLAND_ID);
                st.island_hotkey_registered = false;
                log("info", "[quit] 5/5 岛热键已注销", false);
            }
            (st.tray_active, st.hicon, st.icon_owned)
        }
        None => (false, 0, false),
    };
    tray::teardown(hwnd, tray_active, hicon, owned);
    if tray_active {
        log("info", "[quit] 5/5 托盘图标已删除", false);
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    log("info", "[quit] 内核窗口已销毁，退出", false);
}

// ---------------------------------------------------------------------------
// 调度 / 热键 / 自启 / 重载
// ---------------------------------------------------------------------------

/// 定时器 tick：采样亮度 → 喂调度器 → 需要切换时落注册表 + 壁纸。
fn on_tick() {
    let Some(mut st) = state_lock() else { return };
    let now = clock::now_unix();
    let offset = clock::local_offset_minutes();

    let snap = match isle_core::preview::luminance_at(&st.config, now, offset) {
        Some(snap) => snap,
        None => {
            log("warn", "亮度不可计算（缺经纬度），本次跳过", st.verbose);
            return;
        }
    };

    // 原始亮度先过低通 + 抑制：这一拍被抑制（|ΔL| < emit_delta）就不判主题。
    let Some(luminance) = st.feed.feed(snap.luminance, now as u64 * 1000) else {
        return;
    };
    let decision: Decision = st.scheduler.on_sample(luminance, now * 1000);
    if let Some(theme) = decision.switch_to {
        apply_theme_safe(&st.config, theme, st.verbose);
        apply_wallpaper(&st.config, theme, st.verbose);
        tray::update_tooltip(st.hwnd as HWND, theme);
        drop(st);
        crate::dock::set_theme(theme);
    }
}

/// 热键：手动翻转一次主题并落地。
fn on_hotkey() {
    let Some(mut st) = state_lock() else { return };
    let now_ms = clock::now_unix() * 1000;
    let theme = st.scheduler.toggle_manual(now_ms);
    apply_theme_safe(&st.config, theme, st.verbose);
    apply_wallpaper(&st.config, theme, st.verbose);
    tray::update_tooltip(st.hwnd as HWND, theme);
    log("info", &format!("热键切换到 {theme}"), st.verbose);
    drop(st);
    crate::dock::set_theme(theme);
}

/// 应用主题（失败只写日志）。
fn apply_theme_safe(cfg: &Config, theme: Theme, verbose: bool) {
    if let Err(e) = registry::apply_theme(theme, cfg.theme.apply_system) {
        log("warn", &format!("应用主题 {theme} 失败：{e}"), verbose);
    }
}

/// 按主题切壁纸（未启用 / 路径为空则跳过；失败只写日志）。
fn apply_wallpaper(cfg: &Config, theme: Theme, verbose: bool) {
    if !cfg.wallpaper.enabled {
        return;
    }
    let raw = match theme {
        Theme::Light => &cfg.wallpaper.light_path,
        Theme::Dark => &cfg.wallpaper.dark_path,
    };
    if raw.trim().is_empty() {
        return;
    }
    if let Err(e) = wallpaper::set_wallpaper(Path::new(raw)) {
        log("warn", &format!("设置壁纸失败：{e}"), verbose);
    }
}

/// 注册全局热键：主题切换 + Dock 显示/隐藏（解析失败 / 被占用都只写日志）。
fn register_hotkeys(hwnd: HWND, cfg: &Config) {
    let verbose = state_lock().map(|st| st.verbose).unwrap_or(false);

    match HotkeySpec::parse(&cfg.hotkeys.toggle_appearance) {
        Ok(spec) => match hotkey::register(hwnd as isize, HOTKEY_ID, &spec) {
            Ok(()) => {
                if let Some(mut st) = state_lock() {
                    st.hotkey_registered = true;
                }
            }
            Err(e) => log(
                "warn",
                &format!("热键 {spec} 注册失败（被占用）：{e}"),
                verbose,
            ),
        },
        Err(e) => log("warn", &format!("热键解析失败：{e}"), verbose),
    }

    if cfg.dock.enabled {
        match HotkeySpec::parse(&cfg.dock.toggle_hotkey) {
            Ok(spec) => match hotkey::register(hwnd as isize, HOTKEY_DOCK_ID, &spec) {
                Ok(()) => {
                    if let Some(mut st) = state_lock() {
                        st.dock_hotkey_registered = true;
                    }
                }
                Err(e) => log(
                    "warn",
                    &format!("Dock 热键 {spec} 注册失败（被占用）：{e}"),
                    verbose,
                ),
            },
            Err(e) => log("warn", &format!("Dock 热键解析失败：{e}"), verbose),
        }
    }

    if cfg.island.enabled {
        match HotkeySpec::parse(&cfg.island.toggle_hotkey) {
            Ok(spec) => match hotkey::register(hwnd as isize, HOTKEY_ISLAND_ID, &spec) {
                Ok(()) => {
                    if let Some(mut st) = state_lock() {
                        st.island_hotkey_registered = true;
                    }
                }
                Err(e) => log(
                    "warn",
                    &format!("岛热键 {spec} 注册失败（被占用）：{e}"),
                    verbose,
                ),
            },
            Err(e) => log("warn", &format!("岛热键解析失败：{e}"), verbose),
        }
    }
}

/// 注销两条全局热键。
fn unregister_hotkeys(st: &mut KernelState) {
    if st.hotkey_registered {
        hotkey::unregister(st.hwnd, HOTKEY_ID);
        st.hotkey_registered = false;
    }
    if st.dock_hotkey_registered {
        hotkey::unregister(st.hwnd, HOTKEY_DOCK_ID);
        st.dock_hotkey_registered = false;
    }
    if st.island_hotkey_registered {
        hotkey::unregister(st.hwnd, HOTKEY_ISLAND_ID);
        st.island_hotkey_registered = false;
    }
}

/// 按配置同步开机自启。
fn sync_autostart(cfg: &Config, verbose: bool) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            log("warn", &format!("获取当前 exe 路径失败：{e}"), verbose);
            return;
        }
    };
    if let Err(e) = autostart::set_enabled(cfg.advanced.autostart, &exe) {
        log("warn", &format!("自启设置失败：{e}"), verbose);
    }
}

/// 重载配置：重读 → 刷新阈值 / 去抖 / 暂停 → 重注册热键 → 同步自启 → 补一次采样。
fn on_reload(hwnd: HWND) {
    let config_path = match state_lock() {
        Some(st) => st.config_path.clone(),
        None => return,
    };
    let loaded = isle_core::config::load(&config_path);
    report_config(&loaded, true);

    {
        let Some(mut st) = state_lock() else { return };
        st.config = loaded.config.clone();
        st.scheduler.set_threshold(loaded.config.schedule.threshold);
        st.scheduler
            .set_debounce_ms(loaded.config.schedule.debounce_ms);
        st.scheduler.set_paused(loaded.config.schedule.paused);
        if st.feed.retune(
            loaded.config.appearance.light_filter_tau_s,
            loaded.config.appearance.emit_delta,
        ) {
            log(
                "info",
                &format!("亮度滤波参数改为 {}", st.feed.summary()),
                true,
            );
        }
        unregister_hotkeys(&mut st);
        let theme = st.scheduler.applied();
        drop(st);
        crate::dock::apply(&loaded.config, theme);
        crate::island::apply(&loaded.config, theme);
    }

    register_hotkeys(hwnd, &loaded.config);
    sync_autostart(&loaded.config, true);
    // 采样周期也热生效：同一个 TIMER_ID 再 SetTimer 一次就是改周期（不会起第二个定时器）。
    let tick_ms = loaded.config.tick_ms();
    if unsafe { SetTimer(hwnd, TIMER_ID, tick_ms, None) } == 0 {
        log("warn", "重载后改调度周期失败（SetTimer 返回 0）", true);
    } else {
        log("info", &format!("调度周期改为 {tick_ms} ms"), true);
    }
    on_tick();
    log("info", "配置已重新加载", true);
}

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/// 取最近一次 Win32 错误码（拿不到时为 0）。
fn last_error() -> u32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(0)
        .unsigned_abs()
}
