//! 路径推导。全部走环境变量，避免在纯逻辑 crate 里引入 Win32。

use std::path::PathBuf;

/// 应用数据目录：`%APPDATA%\IsleDesk`（拿不到 APPDATA 时退到临时目录）。
pub fn app_data_dir() -> PathBuf {
    if let Some(base) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(base);
        if !base.as_os_str().is_empty() {
            return base.join("IsleDesk");
        }
    }
    std::env::temp_dir().join("IsleDesk")
}

/// `config.toml` 路径。
pub fn config_path() -> PathBuf {
    app_data_dir().join("config.toml")
}

/// `components.toml` 路径：表面启停开关（ADR-013）。
pub fn components_path() -> PathBuf {
    app_data_dir().join("components.toml")
}

/// 日志文件路径。
pub fn log_path() -> PathBuf {
    app_data_dir().join("isled.log")
}

/// 确保目录存在。
pub fn ensure_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_under_app_data() {
        let dir = app_data_dir();
        assert!(dir.ends_with("IsleDesk"));
        assert!(config_path().ends_with("config.toml"));
        assert!(components_path().ends_with("components.toml"));
        assert_eq!(components_path().parent().unwrap(), dir);
        assert_eq!(config_path().parent().unwrap(), dir);
        assert!(log_path().ends_with("isled.log"));
    }
}
