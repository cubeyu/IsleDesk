//! 看守循环与兜底还原（Windows 实现）。
//!
//! 还原路径只依赖磁盘账本（`takeover.json`）与 Win32 探针，不读主进程内存、不发消息给主进程。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use isle_core::takeover::{
    guard_log_path, heartbeat_path, ledger_path, Heartbeat, HeartbeatState, Ledger, BEAT_MS,
};
use isle_win32::taskbar::{self, TaskbarSnapshot};
use windows_sys::Win32::Foundation::RECT;

/// 看守轮询间隔（毫秒）。心跳判定按 [`BEAT_MS`] 节奏单独计时，避免 250 ms 轮询把
/// miss 计数放大成 250 ms 一次。
const POLL_MS: u64 = 250;

use crate::exit_code::{OK as code_OK, RESTORED as code_RESTORED, RUNTIME as code_RUNTIME};

struct Args {
    /// 主进程可执行路径（缺省取守护进程同目录的 `isled.exe`）。
    exe: Option<PathBuf>,
    /// 不拉子进程，只按心跳 / 账本看守（测试用）。
    no_spawn: bool,
    /// 只做一次兜底还原 + 清账本后退出。
    restore_only: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        exe: None,
        no_spawn: false,
        restore_only: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(raw) = it.next() {
        match raw.as_str() {
            "--no-spawn" => args.no_spawn = true,
            "--restore-only" => args.restore_only = true,
            "--exe" => {
                let path = it.next().ok_or_else(|| "--exe 需要一个路径".to_string())?;
                args.exe = Some(PathBuf::from(path));
            }
            other if other.starts_with("--exe=") => {
                args.exe = Some(PathBuf::from(&other["--exe=".len()..]));
            }
            other => return Err(format!("未知参数：{other}")),
        }
    }
    Ok(args)
}

/// 当前 unix 毫秒。
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 写一行守护日志到 `%APPDATA%\IsleDesk\isled-guard.log`；IO 失败静默。
fn log(level: &str, msg: &str) {
    let path = guard_log_path();
    if let Some(parent) = path.parent() {
        let _ = isle_core::paths::ensure_dir(parent);
    }
    let now = now_ms();
    let line = format!("{now} [{level}] {msg}\n");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

/// 账本 → 任务栏快照（供 `taskbar::restore` 使用）。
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

/// 按账本还原原生任务栏并清账本。返回是否还原成功。
///
/// 兜底覆盖两种句柄失效情形（explorer 重启换了 hwnd）：
/// * 账本记的 hwnd 已不在：以当前找到的 `Shell_TrayWnd` 为准，不碰失效句柄；
/// * 账本说 hidden 但当前窗口不可见：先 `SW_SHOW` 再复位矩形；位置对不上时回落到贴屏幕底边的默认位。
///
/// 找不到 `Shell_TrayWnd` 时只记日志，不 panic、不写注册表、不改任何 explorer 状态位。
fn restore_and_clear() -> bool {
    let path = ledger_path();
    let ledger = Ledger::load(&path).ok();

    let current = taskbar::find();
    let snapshot = ledger.as_ref().map(snapshot_from_ledger);
    let mismatched = current.and_then(|h| {
        ledger
            .as_ref()
            .map(|l| l.taskbar_hwnd != 0 && l.taskbar_hwnd as isize != h)
    });

    let ok = match current {
        Some(hwnd) => {
            if mismatched == Some(true) {
                log(
                    "info",
                    "账本句柄已失效（explorer 重启换了 hwnd），按当前 Shell_TrayWnd 还原",
                );
            }
            let result = taskbar::restore(hwnd, snapshot.as_ref());
            // 复核可见性：restore 内部先 SHOW 再复位；仍不可见再强显一次，不静默失败。
            if !taskbar::is_window_visible(hwnd) {
                let _ = taskbar::show(hwnd);
            }
            let on_screen = taskbar::probe_visible_on_screen(hwnd);
            if result && on_screen {
                log("info", "已按账本还原原生任务栏");
            } else if on_screen {
                log("warn", "taskbar::restore 返回 FALSE，但任务栏已在屏上可见");
            } else {
                log("error", "还原后任务栏仍不可见");
            }
            result && on_screen
        }
        None => {
            log("warn", "找不到 Shell_TrayWnd，无法还原任务栏（账本将清除）");
            false
        }
    };

    if let Err(e) = Ledger::clear(&path) {
        log("warn", &format!("清账本失败：{e}"));
    } else {
        log("info", "账本已清除");
    }
    // 心跳文件随接管状态一起清掉，避免下一次启动读到陈旧心跳。
    let _ = std::fs::remove_file(heartbeat_path());
    ok
}

/// 主入口：返回进程退出码。
pub fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let args = parse_args()?;

    if args.restore_only {
        log("info", "--restore-only：按账本一次性还原");
        restore_and_clear();
        return Ok(code_OK);
    }

    let exe = match args.exe {
        Some(p) => p,
        None => default_child_exe(),
    };
    log(
        "info",
        &format!(
            "守护启动：主进程 {}（no-spawn={}）",
            exe.display(),
            args.no_spawn
        ),
    );

    let mut child = if args.no_spawn {
        None
    } else {
        match std::process::Command::new(&exe).spawn() {
            Ok(child) => {
                log("info", &format!("已拉起主进程 pid={}", child.id()));
                Some(child)
            }
            Err(e) => {
                log("error", &format!("拉起主进程失败：{e}"));
                return Ok(code_RUNTIME);
            }
        }
    };

    let mut hb = Heartbeat::new(now_ms());
    let mut last_eval = Instant::now();

    loop {
        // 1. 子进程退出探测。
        if let Some(child) = child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let exit_code = status.code().unwrap_or(-1);
                    if exit_code == 0 {
                        log("info", "主进程正常退出，守护结束");
                        return Ok(code_OK);
                    }
                    log(
                        "error",
                        &format!("主进程异常退出（code={exit_code}），触发兜底还原"),
                    );
                    restore_and_clear();
                    return Ok(code_RESTORED);
                }
                Ok(None) => {}
                Err(e) => log("warn", &format!("读子进程状态失败：{e}")),
            }
        }

        // 2. 心跳判定：按 BEAT_MS 节奏读心跳文件并喂状态机。
        if last_eval.elapsed() >= Duration::from_millis(BEAT_MS) {
            if let Ok(text) = std::fs::read_to_string(heartbeat_path()) {
                if let Ok(ms) = text.trim().parse::<i64>() {
                    hb.beat(ms as u64);
                }
            }
            if let HeartbeatState::Expired = hb.check(now_ms()) {
                log(
                    "error",
                    &format!("心跳连续 {} 次超时，触发兜底还原", hb.misses()),
                );
                restore_and_clear();
                return Ok(code_RESTORED);
            }
            last_eval = Instant::now();
        }

        std::thread::sleep(Duration::from_millis(POLL_MS));
    }
}

/// 缺省主进程路径：守护进程同目录的 `isled.exe`。
fn default_child_exe() -> PathBuf {
    let mut exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("isled.exe"));
    exe.set_file_name("isled.exe");
    exe
}
