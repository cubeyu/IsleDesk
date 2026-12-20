//! IsleDesk 的 Win32 薄封装。
//!
//! 约定（**所有模块共用，改动需同步 README**）：
//! - 句柄统一以 `isize` 出现在本 crate 的公开 API 上，内部再转 `HWND`/`HKEY`。
//!   这样上层（`bins/isled`）不需要 import `windows-sys`。
//! - 所有错误统一 [`WinError`]（`op` + Win32 错误码），不 panic。
//! - 每个函数只做一件事，不做重试、不做日志（日志在上层）。
//! - 本 crate 仅 Windows 编译；非 Windows 平台整体为空 crate，保证 `cargo test` 跨平台可跑。

#![cfg(windows)]

pub mod apps;
pub mod autostart;
pub mod clock;
pub mod error;
pub mod glass;
pub mod hotkey;
pub mod iconcache;
pub mod input;
pub mod instance;
pub mod media;
pub mod pipe;
pub mod pipe_async;
pub mod pipe_driver;
pub mod registry;
pub mod settings_link;
pub mod surface;
pub mod sysctl;
pub mod sysstat;
pub mod text;
pub mod vblank;
pub mod wallpaper;

pub use error::WinError;

/// 原始句柄类型（`HWND` 以 `isize` 传递，避免上层依赖 windows-sys）。
pub type RawHandle = isize;

pub mod appbar;
pub mod appicons;
pub mod taskbar;
pub mod thumbnail;
pub mod wincap;
