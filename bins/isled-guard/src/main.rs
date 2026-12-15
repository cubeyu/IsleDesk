//! `isled-guard.exe` 崩溃守护进程（ADR-012 D3）。
//!
//! 独立进程（不是主进程里的一个线程）：拉起 `isled.exe`，按心跳约定监控主进程；
//! 主进程连续超时 / 退出码非 0 / 被杀时，**不依赖主进程任何内存状态**，只按磁盘上的
//! 账本还原原生任务栏并清账本，然后退出。
//!
//! 用法：
//! ```text
//! isled-guard.exe                      # 拉起同目录 isled.exe 并看守
//! isled-guard.exe --exe <path>         # 指定主进程路径
//! isled-guard.exe --no-spawn           # 不拉子进程，只按心跳 / 账本看守（测试用）
//! isled-guard.exe --restore-only        # 只按账本还原 + 清账本 + 退出
//! ```
//!
//! 退出码：0 = 正常守护退出；2 = 因主进程异常已还原原生任务栏。

#[cfg(windows)]
mod guard;

/// 退出码约定（与 `bins/isled` 保持同风格）。
#[allow(dead_code)]
pub(crate) mod exit_code {
    /// 正常结束
    pub const OK: i32 = 0;
    /// 因主进程异常而还原任务栏
    pub const RESTORED: i32 = 2;
    /// 参数 / 运行期错误
    pub const RUNTIME: i32 = 4;
}

fn main() {
    #[cfg(windows)]
    {
        match guard::run() {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("isled-guard 运行失败：{e}");
                std::process::exit(exit_code::RUNTIME);
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = exit_code::OK;
        eprintln!("isled-guard 只支持 Windows。当前平台无法看守主进程。");
        std::process::exit(exit_code::RUNTIME);
    }
}
