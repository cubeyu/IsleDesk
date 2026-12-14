//! IsleDesk 设置台 · Rust 侧骨架（`isle-settings`）
//!
//! 本章对应开发文档 §7.5（IPC 客户端）、§7.7（命令白名单）。
//! **当前状态：仅结构与签名占位，不实现产品逻辑。**
//! - 命名管道协议、信封 magic/version/seq/type/len/crc32、限流 200 条/s 见 §5.6；
//! - 重连退避 200 ms → 1 s → 5 s 封顶、请求超时 2 s 见 §7.5.1；
//! - 错误码表见 §7.5.3；校验规则与逐键错误见 §7.3.4。
//!
//! 云端无 Windows / WebView2，本 crate 不参与编译验证；命令体在 M6 接入内核管道前
//! 保持 `skeleton` 占位返回。

use serde::{Deserialize, Serialize};
use std::time::Duration;

// ---------------------------------------------------------------------------
// §7.5.1 连接与重连：阶梯退避 200 ms → 1 s → 5 s，封顶 5 s；成功连接后重置。
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct Backoff {
    steps: [Duration; 3],
    idx: usize,
}

impl Default for Backoff {
    fn default() -> Self {
        Self {
            steps: [
                Duration::from_millis(200),
                Duration::from_secs(1),
                Duration::from_secs(5),
            ],
            idx: 0,
        }
    }
}

impl Backoff {
    /// 返回下一档退避时长；末档封顶 5 s。
    pub fn next(&mut self) -> Duration {
        let d = self.steps[self.idx];
        if self.idx < self.steps.len() - 1 {
            self.idx += 1;
        }
        d
    }

    /// 连接成功后重置回退序列。
    pub fn reset(&mut self) {
        self.idx = 0;
    }
}

// ---------------------------------------------------------------------------
// §7.5.3 错误码（客户端侧回显用；数值与命名管道信封 payload 对齐）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, thiserror::Error)]
pub enum IpcError {
    #[error("E_OK")]
    Ok,
    #[error("E_BAD_MAGIC 信封 magic 不符")]
    BadMagic,
    #[error("E_VERSION_MISMATCH 协议版本不兼容")]
    VersionMismatch,
    #[error("E_CRC 信封 crc32 校验失败")]
    Crc,
    #[error("E_RATE_LIMITED 超过每秒 200 条限流")]
    RateLimited,
    #[error("E_TIMEOUT 请求 2 s 超时")]
    Timeout,
    #[error("E_UNKNOWN_MESSAGE 未知消息类型")]
    UnknownMessage,
    #[error("E_CONFIG_INVALID 配置解析失败")]
    ConfigInvalid,
    #[error("E_CONFIG_RANGE 取值越界")]
    ConfigRange,
    #[error("E_CONFIG_MUTEX 条件互斥不成立")]
    ConfigMutex,
    #[error("E_CONFIG_DEPENDENCY 依赖项缺失或不满足")]
    ConfigDependency,
    #[error("E_CONFIG_TYPE 类型不符")]
    ConfigType,
    #[error("E_CONFIG_CONFLICT 热键 / 席位冲突")]
    ConfigConflict,
    #[error("E_ALREADY_BOUND 热键已被占用")]
    AlreadyBound,
    #[error("E_PIPE_DISCONNECTED 管道断开")]
    PipeDisconnected,
    #[error("E_INTERNAL 内核内部错误")]
    Internal,
}

// ---------------------------------------------------------------------------
// §7.5.1 IPC 客户端结构（骨架签名）
// 管道名：`\\.\pipe\isledesk-<sid>-v1`（§5.6.1）；一对一连接，设置台为客户端。
// ---------------------------------------------------------------------------

pub struct IpcClient {
    pipe_name: String,
    seq: u32,
    request_timeout: Duration,
    backoff: Backoff,
}

impl IpcClient {
    /// 启动时按管道名连接；内核未起则进入重连循环（退避见 §7.5.1）。
    pub fn connect(pipe_name: &str) -> Result<Self, IpcError> {
        // TODO(骨架)：命名管道连接、同用户 SID + 完整性级别鉴权（§5.6.5）在此落地。
        Err(IpcError::PipeDisconnected)
    }

    /// 请求-响应：单次请求等待 2 s；超时返回 `E_TIMEOUT`，可重试一次。
    pub fn request<T>(&mut self, envelope: &[u8]) -> Result<T, IpcError>
    where
        T: serde::de::DeserializeOwned,
    {
        // TODO(骨架)：序列化信封 → 写管道 → 等响应 → crc32 校验 → 反序列化。
        let _ = envelope;
        Err(IpcError::Internal)
    }

    /// 事件订阅：订阅清单本地缓存；管道断开重连后自动恢复（§7.5.1）。
    pub fn subscribe(&mut self, event: EventKind) -> Result<(), IpcError> {
        // TODO(骨架)：内核主动推送 `SurfaceHealthChanged` / `AppearanceLuminance` /
        // `HotkeyConflict` / `KernelDead`（§7.5.2）。
        let _ = event;
        Err(IpcError::Internal)
    }
}

/// §7.5.2 事件类别（内核 → 设置台推送）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum EventKind {
    SurfaceHealthChanged,
    AppearanceLuminance,
    HotkeyConflict,
    KernelDead,
}

// ---------------------------------------------------------------------------
// 命令入参 / 出参占位（与前端 bridge.js 的 `window.isleBridge` 一一对应）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConfigPatch {
    /// 草稿配置片段，键为 §7.2 各表「对应内核 key」。
    pub values: serde_json::Value,
    /// `dry_run` 时只进内存态，不落壁纸 / 主题 / 色温（§7.4.1）。
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SetConfigResult {
    /// 接受 / 部分接受 / 拒绝。
    pub accepted: bool,
    /// 需重启内核后生效的键列表。
    pub restart_keys: Vec<String>,
    /// 逐键拒绝原因（错误码见 §7.5.3）。
    pub rejected: Vec<RejectedKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RejectedKey {
    pub key: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HealthSnapshot {
    pub kernel_online: bool,
    pub schema_version: u32,
    pub kernel_version: String,
    pub webview2: String,
    pub surfaces: Vec<serde_json::Value>,
}

// ---------------------------------------------------------------------------
// Tauri command 签名（§7.7 白名单；其余 command 默认拒绝）
// 命令体均为骨架占位：接入 IpcClient 后在此转发到命名管道。
// ---------------------------------------------------------------------------

fn skeleton<T: Default>() -> Result<T, String> {
    Err("E_INTERNAL: isle-settings 骨架命令，IPC 通道尚未接入（§7.5）".to_string())
}

#[tauri::command]
pub fn ipc_get_config() -> Result<serde_json::Value, String> {
    skeleton()
}

#[tauri::command]
pub fn ipc_set_config(patch: ConfigPatch) -> Result<SetConfigResult, String> {
    let _ = patch;
    skeleton()
}

#[tauri::command]
pub fn ipc_preview(patch: ConfigPatch) -> Result<serde_json::Value, String> {
    let _ = patch;
    skeleton()
}

#[tauri::command]
pub fn ipc_list_surfaces() -> Result<Vec<serde_json::Value>, String> {
    skeleton()
}

#[tauri::command]
pub fn ipc_get_health(surface_id: Option<String>) -> Result<HealthSnapshot, String> {
    let _ = surface_id;
    skeleton()
}

#[tauri::command]
pub fn ipc_register_hotkey(binding: serde_json::Value) -> Result<serde_json::Value, String> {
    let _ = binding;
    skeleton()
}

#[tauri::command]
pub fn ipc_diag_dump(scope: serde_json::Value) -> Result<String, String> {
    let _ = scope;
    skeleton()
}

#[tauri::command]
pub fn ipc_restart_kernel(reason: String) -> Result<(), String> {
    let _ = reason;
    skeleton()
}

#[tauri::command]
pub fn settings_open_logs() -> Result<(), String> {
    skeleton()
}

#[tauri::command]
pub fn settings_reset_config() -> Result<serde_json::Value, String> {
    skeleton()
}

#[tauri::command]
pub fn settings_export_diag() -> Result<String, String> {
    skeleton()
}

/// Tauri 应用装配入口。
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            ipc_get_config,
            ipc_set_config,
            ipc_preview,
            ipc_list_surfaces,
            ipc_get_health,
            ipc_register_hotkey,
            ipc_diag_dump,
            ipc_restart_kernel,
            settings_open_logs,
            settings_reset_config,
            settings_export_diag,
        ])
        .run(tauri::generate_context!())
        .expect("isle-settings 启动失败（骨架阶段）");
}
