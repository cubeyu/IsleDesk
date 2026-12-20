//! `verify-rig` —— 把 A–D 四条实机验收固化成程序：**取证在 Win32，判定是纯函数**。
//!
//! ⚠️ 这个二进制会在用户桌面上抓窗口帧、发悬停消息、读系统读数。**没有用户明确批准的隔离
//! 桌面，一次都不许跑**（入口在 `main.rs`，没有批准开关直接退 3）。红线常量
//! `AUTOSTART_WRITE_ALLOWED` / `OVERLAY_ALLOWED` 在本 crate 里既不读也不写，原样不动。
//!
//! 分层：
//! - [`judge`]：纯函数判定 + 阈值常量。**Linux 上可单测**，也是本 crate 唯一能自证的部分。
//! - [`media`]：A–D ① 的对账（两行曲目 / 状态词 / 进度比）。同样是纯函数，期望值取自
//!   `isle_core::media` 里产品画字用的那一份 `track_view`，不另写一套降级规则。
//! - `evidence`（`#[cfg(windows)]`）：只取证、不判定 —— 抓帧、枚举窗口、发消息、读系统数。
//!
//! `isle-core` 是本 crate 的**跨平台**依赖（第二十一批起）：读数行的解与三枚文本的类型都在
//! 那边，判定复用同一份解析器；`isle-win32` 仍只在 Windows 上用。

pub mod judge;
pub mod media;

#[cfg(windows)]
pub mod evidence;

pub use media::{
    media_log_verdict, media_verdict, parse_state, ratio_pct_verdict, side_of_line, state_word,
    text_matches, MediaSide, SystemMedia, MEDIA_MAX_AGE_MS, MEDIA_TEXT_MAX_PX, RATIO_TOLERANCE_PP,
};

pub use judge::{
    activity_verdict, all_of, battery_verdict, collapse_verdict, expand_verdict, frame_active,
    frame_delta, grid_changed_cells, grid_means, icon_verdict, icon_verdict_from_pixels,
    mem_verdict, pearson, pid_diff, readout_verdict, screen_percent, screen_wifi,
    thumbnail_verdict, volume_verdict, wifi_verdict, NewPids, ScreenSide, ScreenWifi,
    SystemBattery, SystemSide, Verdict, WifiLink, ACTIVE_CHANGED_PX, ACTIVE_MAX_DELTA,
    BATTERY_TOLERANCE_PP, HOVER_COLLAPSE_BUDGET_MS, HOVER_EXPAND_BUDGET_MS, ICON_MIN_R,
    MEM_TOLERANCE_PP, READOUT_MAX_AGE_MS, THUMB_CELL_MIN_DELTA, THUMB_COLS, THUMB_MIN_DIFFERING,
    THUMB_ROWS, VOLUME_TOLERANCE_PP,
};
