//! 统一错误类型：`op` 说明是哪一步失败，`code` 是 Win32 错误码。

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinError {
    pub op: &'static str,
    pub code: u32,
}

impl WinError {
    pub fn new(op: &'static str, code: u32) -> Self {
        Self { op, code }
    }

    /// 取最近一次系统调用的错误码。
    pub fn last(op: &'static str) -> Self {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(0)
            .unsigned_abs();
        Self { op, code }
    }

    /// 显式失败（调用本身返回 FALSE 但 `GetLastError` 可能为 0）。
    pub fn failed(op: &'static str) -> Self {
        Self::last(op)
    }

    /// 参数/环境不支持（不是系统错误，用于降级路径）。
    pub fn unsupported(op: &'static str) -> Self {
        Self { op, code: 0 }
    }
}

impl fmt::Display for WinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.code == 0 {
            write!(f, "{} 不可用/不受支持", self.op)
        } else {
            write!(f, "{} 失败（Win32 错误 {}）", self.op, self.code)
        }
    }
}

impl std::error::Error for WinError {}
