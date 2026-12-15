//! Dock 图标点击行为：**真的把程序拉起来**，或把已运行窗口切到前台。
//!
//! 规则（MVP，不含启动参数与"多实例合并"）：
//! 1. 该 exe 已有可见窗口 → 最小化就 `SW_RESTORE`，然后 `SetForegroundWindow` 切前台；
//! 2. 没有可见窗口 → `ShellExecuteW("open", exe)` 拉起（不继承控制台，不弹 cmd 黑窗）；
//! 3. 两者都失败 → 返回错误字符串，由 Dock 记日志（不 panic、不弹框）。

use std::path::Path;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOWNORMAL,
};

use isle_win32::apps as winapps;

/// Dock 里的一个应用条目（最小信息：显示名 + 可执行文件路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    /// 显示名（托盘 / 提示用）。
    pub name: String,
    /// 可执行文件绝对路径（也允许是 dll 之外的任意 shell 可执行目标）。
    pub exe: String,
}

impl AppEntry {
    /// 便捷构造。
    pub fn new(name: impl Into<String>, exe: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            exe: exe.into(),
        }
    }
}

/// 点击结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// 已有窗口，已切到前台（附句柄）。
    Focused(isize),
    /// 没有窗口，已新拉起进程。
    Launched,
}

/// 点 Dock 图标：有窗口就切前台，没窗口就拉起。
pub fn launch(app: &AppEntry) -> Result<LaunchOutcome, String> {
    if let Some(hwnd) = find_running_window(&app.exe) {
        if unsafe { IsIconic(hwnd as HWND) } != 0 {
            unsafe { ShowWindow(hwnd as HWND, SW_RESTORE) };
        }
        let ok = unsafe { SetForegroundWindow(hwnd as HWND) };
        if ok != 0 {
            return Ok(LaunchOutcome::Focused(hwnd));
        }
        // 前台锁被别的进程占着：退一次"先激活再置前"，仍失败就报错（不静默装作成功）。
        unsafe {
            ShowWindow(hwnd as HWND, SW_SHOWNORMAL);
            SetForegroundWindow(hwnd as HWND);
            if SetForegroundWindow(hwnd as HWND) != 0 {
                return Ok(LaunchOutcome::Focused(hwnd));
            }
        }
        return Err(format!(
            "{} 的窗口 {} 存在但无法切到前台（前台锁被其他进程占用）",
            app.name, hwnd
        ));
    }

    launch_new(&app.exe).map(|_| LaunchOutcome::Launched)
}

/// 找一个"还在且可见"的窗口（句柄约定与 `isle_win32` 一致：`isize`）。
fn find_running_window(exe: &str) -> Option<isize> {
    winapps::windows_for_target(exe)
        .into_iter()
        .find(|&hwnd| winapps::window_is_alive_visible(hwnd))
}

/// 用 `ShellExecuteW` 拉起可执行文件；工作目录取 exe 所在目录。
///
/// `ShellExecuteW` 走 shell，不会给子进程挂一个可见控制台（不像 `cmd /c start`），
/// 也不受调用方 stdout 句柄影响。
fn launch_new(exe: &str) -> Result<(), String> {
    let path = Path::new(exe);
    if !path.exists() {
        return Err(format!("可执行文件不存在：{exe}"));
    }
    let file = wide(exe);
    let verb = wide("open");
    let cwd = path
        .parent()
        .map(|p| wide(&p.to_string_lossy()))
        .unwrap_or_else(|| wide(""));

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            cwd.as_ptr(),
            SW_SHOWNORMAL,
        )
    } as isize;

    // ShellExecuteW 返回值 > 32 才算成功。
    if result > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW 失败（返回码 {result}）：{exe}"))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自测：对 notepad.exe 点一次（真拉起 / 真切前台），打印结果。
    ///
    /// 运行：`cargo +stable-x86_64-pc-windows-gnu test -p isled apps -- --nocapture`
    #[test]
    fn launch_notepad_prints_outcome() {
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let app = AppEntry::new("记事本", format!(r"{win}\System32\notepad.exe"));
        let first = launch(&app);
        println!("launch(notepad) 第一次 -> {first:?}");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let second = launch(&app);
        println!("launch(notepad) 第二次 -> {second:?}");
        assert!(first.is_ok(), "第一次拉起必须成功");
        assert!(
            matches!(second, Ok(LaunchOutcome::Focused(_))),
            "第二次应命中去重后的前台切换"
        );
    }
}