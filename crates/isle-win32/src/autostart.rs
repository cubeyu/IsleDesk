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

/// 开启 / 关闭自启。
pub fn set_enabled(enabled: bool, exe: &Path) -> Result<(), WinError> {
    if enabled {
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
