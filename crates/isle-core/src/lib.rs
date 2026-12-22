//! IsleDesk 内核核心（纯逻辑部分）。
//!
//! 这里只放可以在任意平台单测的东西：配置模型、迁移、校验、路径推导、热键解析。
//! 任何 Win32 调用都在 `isle-win32`，任何桌面行为都在 `bins/isled`。

#![forbid(unsafe_code)]

pub mod anim;
pub mod api;
pub mod appearance_feed;
pub mod bar_widgets;
pub mod components;
pub mod config;
pub mod dock;
pub mod glass;
pub mod hotkey;
pub mod hover_log;
pub mod input;
pub mod ipc_driver;
pub mod ipc_host;
pub mod island;
pub mod island_content;
pub mod island_hover;
pub mod layout;
pub mod log_rotate;
pub mod media;
pub mod media_log;
pub mod paint;
pub mod paths;
pub mod pipe_io;
pub mod pix;
pub mod present_log;
pub mod preview;
pub mod readout;
pub mod respond;
pub mod respond_live;
pub mod settings_client;
pub mod status;
pub mod surface;
pub mod sysctl;
pub mod system_media;
pub mod system_readout;
pub mod textfit;
/// 设计底座：尺寸 / 色板 / 材质 / 动效 / 亮度曲线的唯一入口。
/// 由 `tools/gen_tokens.py` 从 `design/tokens.json` 生成，不要手改。
pub mod tokens;
pub mod transport_log;

pub use bar_widgets::{
    frozen_buttons, hit_rects, layout as bar_widgets_layout,
    layout_with as bar_widgets_layout_with, system_widgets, system_widgets_ext, BarWidgets,
    DroppedWidget, Hit, PlacedWidget, SystemTexts, Widget, WidgetRules, ID_POWER, ID_VOLUME,
    ID_WIFI,
};
pub use components::{Components, ComponentsError, LoadOutcome, Surface, SurfaceToggle};
pub use config::{Config, ConfigError, ConfigIssue, LoadedConfig, MigrationError, SCHEMA_VERSION};
pub use hotkey::{HotkeyError, HotkeyKey, HotkeySpec};
pub use island::{Action, Form, Island, Item, Kind, Origin};
pub use island_content::{
    capsule_layout, expanded_layout, text_width_px, CapsuleLayout, ExpandedLayout,
};
pub use island_hover::{expand_progress, width_px, IslandHover};
pub use layout::{available_band, reflow, stage_shift, Band, Baseline, Placement, Rect, Size};
pub use media::{
    elapsed_text, media_hit, media_layout, progress_fill, ratio, track_rows, track_view,
    track_view_with, Glyph, MediaHit, MediaLayout, MediaWatch, Playback, Track, TrackRows,
    TrackView, PLACEHOLDER_IDLE, PLACEHOLDER_TITLE,
};
pub use preview::{effective_mode, luminance_at, next_switch, SwitchPoint};
pub use status::{
    percent_from_scalar, power_from_system, power_view, ChangeWatch, Power, PowerRaw, PowerView,
    Volume, Wifi,
};
pub use surface::{kind_of, Appearance};
pub use sysctl::{
    bluetooth_from, cpu_percent, mem_percent, rate_text, Bluetooth, Brightness, CpuTimes, Sampler,
};
pub use textfit::{
    estimate_width_px, fit, fit_px, fit_with, format_bytes, format_duration, format_percent, Bin,
    Estimate, Fitted, Measurer,
};
