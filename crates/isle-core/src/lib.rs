//! IsleDesk 内核核心（纯逻辑部分）。
//!
//! 这里只放可以在任意平台单测的东西：配置模型、迁移、校验、路径推导、热键解析。
//! 任何 Win32 调用都在 `isle-win32`，任何桌面行为都在 `bins/isled`。

#![forbid(unsafe_code)]

pub mod config;
pub mod dock;
pub mod hotkey;
pub mod paths;
pub mod preview;

pub use config::{Config, ConfigError, ConfigIssue, LoadedConfig, MigrationError, SCHEMA_VERSION};
pub use hotkey::{HotkeyError, HotkeyKey, HotkeySpec};
pub use preview::{effective_mode, luminance_at, next_switch, SwitchPoint};
