//! IsleDesk 内核核心（纯逻辑部分）。
//!
//! 这里只放可以在任意平台单测的东西：配置模型、迁移、校验、路径推导、热键解析。
//! 任何 Win32 调用都在 `isle-win32`，任何桌面行为都在 `bins/isled`。

#![forbid(unsafe_code)]

pub mod config;
pub mod dock;
pub mod genie;
pub mod glass;
pub mod hotkey;
pub mod input;
pub mod island;
pub mod paths;
pub mod paint;
pub mod preview;
pub mod stage;
pub mod surface;
/// 任务栏接管账本与守护心跳（纯逻辑，无 Win32）。
pub mod takeover;
/// 设计底座：尺寸 / 色板 / 材质 / 动效 / 亮度曲线的唯一入口。
/// 由 `tools/gen_tokens.py` 从 `design/tokens.json` 生成，不要手改。
pub mod tokens;

pub use config::{Config, ConfigError, ConfigIssue, LoadedConfig, MigrationError, SCHEMA_VERSION};
pub use hotkey::{HotkeyError, HotkeyKey, HotkeySpec};
pub use preview::{effective_mode, luminance_at, next_switch, SwitchPoint};
pub use surface::{kind_of, Appearance};
