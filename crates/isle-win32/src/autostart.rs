//! 开机自启：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`

use std::path::Path;

use crate::error::WinError;
use crate::registry::{delete_value_in, read_string_in, write_string_in, RUN_KEY};

pub const VALUE_NAME: &str = "IsleDesk";

/// 注册表里该写什么：带引号的绝对路径（路径含空格时不加引号会启动失败）。
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// 读取当前登记的命令行。
pub fn registered_command() -> Option<String> {
    read_string_in(RUN_KEY, VALUE_NAME)
}

/// 是否已登记自启。
pub fn is_enabled() -> bool {
    registered_command().is_some()
}

/// 硬开关：**永久禁止写开机自启注册表**（架构约束，见 ADR-013 与 MVP 硬约束 #3）。
///
/// 用户明确要求"不许写注册表自启，不许改系统设置"。这个 const 是唯一开关，
/// 任何调用方（内核启动、托盘菜单、设置页）都过不去；把它改成 `true` 等于
/// 违反产品约束，code review 直接打回。
pub const AUTOSTART_WRITE_ALLOWED: bool = false;

/// 开启 / 关闭自启。
///
/// 目前**永远不写注册表**：`enabled = true` 只打一行日志并返回 Ok（不报错，
/// 免得调用方以为失败），`enabled = false` 仍然允许删除已有值（清理动作无害，
/// 用于把历史版本留下的条目擦掉）。
pub fn set_enabled(enabled: bool, exe: &Path) -> Result<(), WinError> {
    if enabled {
        if !AUTOSTART_WRITE_ALLOWED {
            // 故意什么都不做：不创建 Run 值、不碰任何系统设置。
            return Ok(());
        }
        write_string_in(RUN_KEY, VALUE_NAME, &command_line(exe))
    } else {
        delete_value_in(RUN_KEY, VALUE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_quoted() {
        let cmd = command_line(Path::new(r"C:\Program Files\IsleDesk\isled.exe"));
        assert_eq!(cmd, "\"C:\\Program Files\\IsleDesk\\isled.exe\"");
        assert!(cmd.starts_with('"') && cmd.ends_with('"'));
    }
}
