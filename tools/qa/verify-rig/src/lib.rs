//! `verify-rig` —— 把 A–D 四条实机验收固化成程序：**取证在 Win32，判定是纯函数**。
//!
//! ⚠️ 这个二进制会在用户桌面上抓窗口帧、发悬停消息、读系统读数。**没有用户明确批准的隔离
//! 桌面，一次都不许跑**（入口在 `main.rs`，没有批准开关直接退 3）。红线常量
//! `AUTOSTART_WRITE_ALLOWED` / `OVERLAY_ALLOWED` 在本 crate 里既不读也不写，原样不动。
//!
//! 分层：
//! - [`judge`]：纯函数判定 + 阈值常量。**Linux 上可单测**，也是本 crate 唯一能自证的部分。
//! - `evidence`（`#[cfg(windows)]`）：只取证、不判定 —— 抓帧、枚举窗口、发消息、读系统数。

pub mod judge;

#[cfg(windows)]
pub mod evidence;

pub use judge::{
    activity_verdict, collapse_verdict, expand_verdict, frame_active, frame_delta, mem_verdict,
    pid_diff, NewPids, Verdict, ACTIVE_CHANGED_PX, ACTIVE_MAX_DELTA, HOVER_COLLAPSE_BUDGET_MS,
    HOVER_EXPAND_BUDGET_MS, MEM_TOLERANCE_PP,
};
