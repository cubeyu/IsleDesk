//! appearance-core (`isle-appearance`).
//!
//! 纯逻辑 crate：太阳高度角 → 亮度标量 → 调度状态机。
//! 不依赖任何 Win32 API，可在任意平台单测（CI 的 ubuntu job 跑的就是这里）。
//!
//! 口径来源：开发文档 v1.0 §4.2、附录 D。
//! - 采样周期 10 s
//! - 低通 τ = 60 s，一阶 IIR
//! - 事件抑制 |ΔL| < 0.002
//! - 太阳高度角 h ≥ +6° → L = 0；-6° < h < +6° → smoothstep((6-h)/12)；h ≤ -6° → L = 1
//! - 系统主题阈值 0.5，去抖 8000 ms

#![forbid(unsafe_code)]

pub mod luminance;
pub mod scheduler;
pub mod solar;

pub use luminance::{luminance_from_altitude, LowPass, Smoothstep};
pub use scheduler::{Decision, MinOfDay, ScheduleMode, Theme, ThemeScheduler};
pub use solar::{solar_position, SolarPosition};

/// appearance-core 广播的外观事件（§4.2.4 的 MVP 子集）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppearanceEvent {
    /// 低通后的亮度标量，∈ [0.0, 1.0]
    pub luminance: f64,
    /// 太阳高度角，度
    pub altitude_deg: f64,
    /// 太阳方位角，度
    pub azimuth_deg: f64,
    /// 未经低通的原始亮度
    pub raw_luminance: f64,
}

impl AppearanceEvent {
    pub fn new(altitude_deg: f64, azimuth_deg: f64, raw_luminance: f64, luminance: f64) -> Self {
        Self {
            luminance,
            altitude_deg,
            azimuth_deg,
            raw_luminance,
        }
    }
}

/// 时钟源：真实时钟或手动覆盖（时间旅行预览用，MVP 只保留真实时钟）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockSource {
    RealTime,
    Manual,
}
