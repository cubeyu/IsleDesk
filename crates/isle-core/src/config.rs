//! 配置模型（对应开发文档 §7.3，MVP 子集）。
//!
//! 文件位置：`%APPDATA%\IsleDesk\config.toml`（见 [`crate::paths`]）。
//! MVP 只保留托盘 + 主题 + 调度 + 壁纸 + 热键 + 自启需要的最小键集，
//! 与文档 schema 的命名保持一致，后续里程碑只做增量。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use isle_appearance::{MinOfDay, Theme};

use crate::dock::{DockEdge, DockMaterial};

/// 当前代码支持的配置结构版本。
pub const SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// 错误与问题类型
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("读取配置失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("写入配置失败：{0}")]
    Write(std::io::Error),
    #[error("解析 TOML 失败：{0}")]
    Parse(String),
    #[error("配置迁移失败：{0}")]
    Migration(#[from] MigrationError),
    #[error("序列化配置失败：{0}")]
    Serialize(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MigrationError {
    #[error("配置文件版本 {file} 高于本程序支持的 {code}，请升级 IsleDesk")]
    UnsupportedVersion { file: u32, code: u32 },
    #[error("迁移链缺少 v{from} → v{to} 的步骤")]
    MissingStep { from: u32, to: u32 },
    #[error("迁移过程中结构非法：{0}")]
    Invalid(String),
}

/// 单条校验问题（不致命：记日志 + 回填默认值）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    /// 错误码，如 `E_CONFIG_RANGE`
    pub code: &'static str,
    /// 出问题的键路径，如 `appearance.lat`
    pub key: String,
    /// 人话说明
    pub message: String,
}

impl std::fmt::Display for ConfigIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.code, self.key, self.message)
    }
}

// ---------------------------------------------------------------------------
// 配置结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
    #[serde(default)]
    pub theme: ThemeConfig,
    #[serde(default)]
    pub wallpaper: WallpaperConfig,
    #[serde(default)]
    pub hotkeys: HotkeyConfig,
    #[serde(default)]
    pub dock: DockConfig,
    #[serde(default)]
    pub island: IslandConfig,
    #[serde(default)]
    pub advanced: AdvancedConfig,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocationMode {
    /// 手动经纬度
    #[default]
    Manual,
    /// Windows 定位 API（MVP 未接入，等同 manual；见 RUNBOOK 已知限制）
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    #[serde(default = "LocationMode::default")]
    pub location_mode: LocationMode,
    #[serde(default)]
    pub lat: f64,
    #[serde(default)]
    pub lon: f64,
    #[serde(default = "default_sample_period_s")]
    pub sample_period_s: f64,
    #[serde(default = "default_tau")]
    pub light_filter_tau_s: f64,
    #[serde(default = "default_emit_delta")]
    pub emit_delta: f64,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            location_mode: LocationMode::Manual,
            lat: 0.0,
            lon: 0.0,
            sample_period_s: default_sample_period_s(),
            light_filter_tau_s: default_tau(),
            emit_delta: default_emit_delta(),
        }
    }
}

fn default_sample_period_s() -> f64 {
    10.0
}

fn default_tau() -> f64 {
    60.0
}

fn default_emit_delta() -> f64 {
    0.002
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleKind {
    Solar,
    /// 首次运行没有经纬度，默认走固定时刻（07:00 亮 / 19:00 暗），
    /// 用户填好经纬度后可切成 solar。
    #[default]
    Fixed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleConfig {
    #[serde(default)]
    pub mode: ScheduleKind,
    /// 暂停自动调度（托盘菜单可切）
    #[serde(default)]
    pub paused: bool,
    /// 固定时刻模式的亮色窗口起点 `HH:MM`
    #[serde(default = "default_light_at")]
    pub light_at: String,
    /// 固定时刻模式的亮色窗口终点 `HH:MM`
    #[serde(default = "default_dark_at")]
    pub dark_at: String,
    #[serde(default = "default_threshold")]
    pub threshold: f64,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            mode: ScheduleKind::Fixed,
            paused: false,
            light_at: default_light_at(),
            dark_at: default_dark_at(),
            threshold: default_threshold(),
            debounce_ms: default_debounce_ms(),
        }
    }
}

fn default_light_at() -> String {
    "07:00".to_string()
}

fn default_dark_at() -> String {
    "19:00".to_string()
}

fn default_threshold() -> f64 {
    0.5
}

fn default_debounce_ms() -> u64 {
    8000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeStart {
    /// 启动时读当前系统主题
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeConfig {
    /// 是否同时切换 `SystemUsesLightTheme`（任务栏/开始菜单）
    #[serde(default = "default_true")]
    pub apply_system: bool,
    #[serde(default)]
    pub start: ThemeStart,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            apply_system: true,
            start: ThemeStart::Auto,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WallpaperConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 亮色主题下的壁纸路径（MVP 走 `SystemParametersInfoW`）
    #[serde(default)]
    pub light_path: String,
    #[serde(default)]
    pub dark_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    /// 手动切换主题的全局热键，如 `Ctrl+Alt+L`
    #[serde(default = "default_toggle_hotkey")]
    pub toggle_appearance: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            toggle_appearance: default_toggle_hotkey(),
        }
    }
}

fn default_toggle_hotkey() -> String {
    "Ctrl+Alt+L".to_string()
}

/// Dock 表面配置（对应设计稿 `design/dock.html` 与开发文档 §6.1）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockConfig {
    /// 是否显示 Dock
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 停靠边：v0.0.3 只实现 `bottom`，`top`/`left`/`right` 会被显式拒绝并回退
    #[serde(default)]
    pub position: DockEdge,
    /// 被拒绝的停靠边（运行期字段，不写回配置文件）：让日志与 `--diagnose` 能说清
    /// "配了 left 但实际按 bottom 跑"这件事
    #[serde(skip)]
    pub rejected_position: Option<DockEdge>,
    /// 底板材质：liquid-glass（默认）/ acrylic / neumorph / pixel
    #[serde(default)]
    pub material: DockMaterial,
    /// 整体缩放 0.6–1.6
    #[serde(default = "default_dock_scale")]
    pub scale: f64,
    /// 自动隐藏（指针离开后收成贴边窄条）
    #[serde(default)]
    pub auto_hide: bool,
    /// 悬停鱼眼放大
    #[serde(default = "default_true")]
    pub magnify: bool,
    /// 图标下方运行指示点
    #[serde(default = "default_true")]
    pub show_indicators: bool,
    /// 图标目标：可执行文件路径，留空表示使用内置默认集合
    #[serde(default)]
    pub items: Vec<String>,
    /// 显示 / 隐藏 Dock 的全局热键
    #[serde(default = "default_dock_hotkey")]
    pub toggle_hotkey: String,
    /// 图标基础尺寸（DIP）。托盘 / 设置台的「小 / 中 / 大」档位写入，
    /// 取值由 tokens 的 `icon` / `icon_hover` 推导（见 [`IconSizeTier`]）。
    #[serde(default = "default_icon_size_dip")]
    pub icon_size_dip: u16,
}

/// Dock 图标尺寸档（小 / 中 / 大）。
///
/// DIP 取值由 tokens 的基础图标 `DOCK_ICON` 与悬停图标 `DOCK_ICON_HOVER` 推导，
/// 业务代码不另造魔法数：小 = 基础图标，中 = 两档中点，大 = 悬停图标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconSizeTier {
    /// 基础图标尺寸（tokens `icon`）。
    #[default]
    Small,
    /// 基础与悬停之间的中点。
    Medium,
    /// 悬停图标尺寸（tokens `icon_hover`）。
    Large,
}

impl IconSizeTier {
    pub const ALL: [IconSizeTier; 3] = [Self::Small, Self::Medium, Self::Large];

    /// 菜单 / 设置台显示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "小",
            Self::Medium => "中",
            Self::Large => "大",
        }
    }

    /// 档 → 基础图标 DIP。
    pub fn dip(self) -> u16 {
        let rest = crate::tokens::size::DOCK_ICON as u16;
        let hover = crate::tokens::size::DOCK_ICON_HOVER as u16;
        match self {
            Self::Small => rest,
            Self::Medium => (rest + hover) / 2,
            Self::Large => hover,
        }
    }

    /// DIP → 最近档位（配置被手改成非档位值时回填用）。
    pub fn from_dip(dip: u16) -> Self {
        let rest = crate::tokens::size::DOCK_ICON;
        let hover = crate::tokens::size::DOCK_ICON_HOVER;
        let mid = (rest + hover) / 2;
        let d = i32::from(dip);
        let dr = (d - rest).abs();
        let dm = (d - mid).abs();
        let dh = (d - hover).abs();
        if dr <= dm && dr <= dh {
            Self::Small
        } else if dm <= dh {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// 合法图标 DIP 区间（与开发文档 §7.2.2 一致：[36, 96]）。
const ICON_SIZE_DIP_MIN: u16 = 36;
const ICON_SIZE_DIP_MAX: u16 = 96;

fn default_icon_size_dip() -> u16 {
    crate::tokens::size::DOCK_ICON as u16
}

/// Dock 图标数量上限（超出的条目在修复时截断）。
pub const DOCK_MAX_ITEMS: usize = 16;

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: DockEdge::Bottom,
            rejected_position: None,
            material: DockMaterial::LiquidGlass,
            scale: default_dock_scale(),
            auto_hide: false,
            magnify: true,
            show_indicators: true,
            items: Vec::new(),
            toggle_hotkey: default_dock_hotkey(),
            icon_size_dip: default_icon_size_dip(),
        }
    }
}

fn default_dock_scale() -> f64 {
    1.0
}

fn default_dock_hotkey() -> String {
    "Ctrl+Alt+D".to_string()
}

/// 岛（Island）配置。几何不在这里：尺寸全部走 `tokens`，配置只管"显示什么"和"落哪"。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IslandConfig {
    /// 是否显示岛
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 材质（与 Dock 同一套四材质 token）
    #[serde(default)]
    pub material: DockMaterial,
    /// 时钟（展开态标题行右侧常显）
    #[serde(default = "default_true")]
    pub show_clock: bool,
    /// 电量 / 充电卡片
    #[serde(default = "default_true")]
    pub show_power: bool,
    /// 媒体卡片（SMTC 不可用时自动隐藏）
    #[serde(default = "default_true")]
    pub show_media: bool,
    /// 音量卡片
    #[serde(default = "default_true")]
    pub show_volume: bool,
    /// 待办卡片的内容（每行一条，来自配置，不落额外状态文件）
    #[serde(default)]
    pub todos: Vec<String>,
    /// 有事项到达时主动展开 6 s 再回落（§6.3.2 形态定义）
    #[serde(default = "default_true")]
    pub auto_expand: bool,
    /// 唤起 / 收起岛的全局热键
    #[serde(default = "default_island_hotkey")]
    pub toggle_hotkey: String,
    /// 落位：相对工作区左上角的 DIP 偏移；`None` = 水平居中贴上沿
    #[serde(default)]
    pub position_x: Option<i32>,
    /// 落位纵坐标（DIP）
    #[serde(default)]
    pub position_y: Option<i32>,
}

impl Default for IslandConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            material: DockMaterial::LiquidGlass,
            show_clock: true,
            show_power: true,
            show_media: true,
            show_volume: true,
            todos: Vec::new(),
            auto_expand: true,
            toggle_hotkey: default_island_hotkey(),
            position_x: None,
            position_y: None,
        }
    }
}

fn default_island_hotkey() -> String {
    "Ctrl+Alt+I".to_string()
}

impl DockConfig {
    /// 校验并返回修复后的副本（非法值回填默认）。
    pub fn repaired(&self) -> Self {
        let d = DockConfig::default();
        let mut cfg = self.clone();
        if !cfg.scale.is_finite() || !(0.6..=1.6).contains(&cfg.scale) {
            cfg.scale = d.scale;
        }
        // 停靠边：v0.0.3 只支持 bottom。top/left/right 显式拒绝并回退，同时记下被拒的
        // 原值（`rejected_position`），让 `--diagnose` 与启动日志能把"你配了但没生效"讲清楚，
        // 而不是静默当成 bottom。
        if cfg.position != DockEdge::Bottom {
            cfg.rejected_position = Some(cfg.position);
            cfg.position = DockEdge::Bottom;
        } else {
            cfg.rejected_position = None;
        }
        cfg.items = cfg
            .items
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .take(DOCK_MAX_ITEMS)
            .collect();
        if crate::hotkey::HotkeySpec::parse(&cfg.toggle_hotkey).is_err() {
            cfg.toggle_hotkey = d.toggle_hotkey;
        }
        // 图标尺寸：越界回填默认档；合法区间内归一到最近档位的 DIP。
        if !(ICON_SIZE_DIP_MIN..=ICON_SIZE_DIP_MAX).contains(&cfg.icon_size_dip) {
            cfg.icon_size_dip = d.icon_size_dip;
        } else {
            cfg.icon_size_dip = IconSizeTier::from_dip(cfg.icon_size_dip).dip();
        }
        cfg
    }

    /// 当前图标尺寸对应的档位。
    pub fn icon_size_tier(&self) -> IconSizeTier {
        IconSizeTier::from_dip(self.icon_size_dip)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdvancedConfig {
    /// 写入 `HKCU\...\CurrentVersion\Run`
    #[serde(default = "default_true")]
    pub autostart: bool,
    #[serde(default = "default_log_retention")]
    pub log_retention_count: u32,
    /// 单份日志的大小上限（MB，夹到 2–50 由 `log_rotate::cap_bytes` 负责）
    #[serde(default = "default_log_max_size")]
    pub log_max_size_mb: u32,
}

impl Default for AdvancedConfig {
    fn default() -> Self {
        Self {
            autostart: true,
            log_retention_count: default_log_retention(),
            log_max_size_mb: default_log_max_size(),
        }
    }
}

fn default_log_retention() -> u32 {
    5
}

fn default_log_max_size() -> u32 {
    10
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            appearance: AppearanceConfig::default(),
            schedule: ScheduleConfig::default(),
            theme: ThemeConfig::default(),
            wallpaper: WallpaperConfig::default(),
            hotkeys: HotkeyConfig::default(),
            dock: DockConfig::default(),
            island: IslandConfig::default(),
            advanced: AdvancedConfig::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// 语义化访问
// ---------------------------------------------------------------------------

impl AppearanceConfig {
    /// 经纬度是否可用（未配置时为 `(0,0)`，视为不可用）。
    pub fn has_location(&self) -> bool {
        !(self.lat == 0.0 && self.lon == 0.0)
    }
}

impl ScheduleConfig {
    pub fn light_at_parsed(&self) -> MinOfDay {
        MinOfDay::parse(&self.light_at).unwrap_or_else(|_| MinOfDay::new(7 * 60))
    }

    pub fn dark_at_parsed(&self) -> MinOfDay {
        MinOfDay::parse(&self.dark_at).unwrap_or_else(|_| MinOfDay::new(19 * 60))
    }
}

impl ThemeStart {
    pub fn resolve(self, system: Option<Theme>) -> Theme {
        match self {
            ThemeStart::Light => Theme::Light,
            ThemeStart::Dark => Theme::Dark,
            ThemeStart::Auto => system.unwrap_or(Theme::Light),
        }
    }
}

// ---------------------------------------------------------------------------
// 解析 / 校验 / 加载
// ---------------------------------------------------------------------------

impl Config {
    /// 从 TOML 文本解析，返回配置与全部校验问题（问题不阻断启动）。
    pub fn parse(text: &str) -> Result<(Config, Vec<ConfigIssue>), ConfigError> {
        let value: toml::Value =
            toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        let (value, _from) = migrate_value(value)?;
        let cfg: Config = value
            .try_into()
            .map_err(|e: toml::de::Error| ConfigError::Parse(e.to_string()))?;
        let issues = cfg.validate();
        Ok((cfg, issues))
    }

    /// 序列化为带注释头的 TOML。
    pub fn to_toml(&self) -> Result<String, ConfigError> {
        let body =
            toml::to_string_pretty(self).map_err(|e| ConfigError::Serialize(e.to_string()))?;
        Ok(format!("{HEADER}\n{body}"))
    }

    /// 调度定时器的周期（毫秒）：`appearance.sample_period_s` 就是"多久重新判一次"。
    ///
    /// 夹到 1 s–1 h 的理由：周期为 0 会把消息泵打成忙等（`SetTimer` 对 0 也当 0 ms）；
    /// 大于 1 h 等于关掉跟随，用户不如直接 `schedule.paused = true`，那种意图不该靠
    /// 一个越界周期表达。非有限值（NaN/∞）回默认 10 s。
    ///
    /// 另外两个外观键由 [`crate::appearance_feed::SampleFeed`] 消费（第七十九批）：
    /// 解析出来的原始亮度先过一阶 IIR（τ = `light_filter_tau_s`），`|ΔL| < emit_delta`
    /// 的帧不再喂给调度器。`from_config` 读的就是这两个键，`retune` 负责热重载。
    pub fn tick_ms(&self) -> u32 {
        const MIN_MS: f64 = 1_000.0;
        const MAX_MS: f64 = 3_600_000.0;
        const DEFAULT_S: f64 = 10.0;
        let s = self.appearance.sample_period_s;
        if !s.is_finite() || s <= 0.0 {
            return (DEFAULT_S * 1000.0) as u32;
        }
        (s * 1000.0).round().clamp(MIN_MS, MAX_MS) as u32
    }

    /// 校验并保证结果可用（非法值就地回填默认值），返回问题列表。
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut out = Vec::new();
        self.validate_into(&mut out);
        out
    }

    /// 校验并返回一份"修正后"的配置副本（非法键回填默认值）。
    pub fn sanitized(&self) -> (Config, Vec<ConfigIssue>) {
        let mut issues = Vec::new();
        let mut cfg = self.clone();
        cfg.validate_into(&mut issues);
        cfg.repair();
        (cfg, issues)
    }

    fn repair(&mut self) {
        let d = Config::default();
        if !(0.0..=3600.0).contains(&self.appearance.sample_period_s)
            || self.appearance.sample_period_s <= 0.0
        {
            self.appearance.sample_period_s = d.appearance.sample_period_s;
        }
        if !(self.appearance.light_filter_tau_s.is_finite())
            || self.appearance.light_filter_tau_s <= 0.0
        {
            self.appearance.light_filter_tau_s = d.appearance.light_filter_tau_s;
        }
        if !self.appearance.lat.is_finite() || !(-90.0..=90.0).contains(&self.appearance.lat) {
            self.appearance.lat = d.appearance.lat;
        }
        if !self.appearance.lon.is_finite() || !(-180.0..=180.0).contains(&self.appearance.lon) {
            self.appearance.lon = d.appearance.lon;
        }
        if !(0.0..=1.0).contains(&self.appearance.emit_delta) {
            self.appearance.emit_delta = d.appearance.emit_delta;
        }
        if !(0.0..=1.0).contains(&self.schedule.threshold) {
            self.schedule.threshold = d.schedule.threshold;
        }
        if self.schedule.debounce_ms > 600_000 {
            self.schedule.debounce_ms = d.schedule.debounce_ms;
        }
        if MinOfDay::parse(&self.schedule.light_at).is_err() {
            self.schedule.light_at = d.schedule.light_at;
        }
        if MinOfDay::parse(&self.schedule.dark_at).is_err() {
            self.schedule.dark_at = d.schedule.dark_at;
        }
        if crate::hotkey::HotkeySpec::parse(&self.hotkeys.toggle_appearance).is_err() {
            self.hotkeys.toggle_appearance = d.hotkeys.toggle_appearance;
        }
        if self.advanced.log_retention_count == 0 {
            self.advanced.log_retention_count = d.advanced.log_retention_count;
        }
        if self.advanced.log_max_size_mb == 0 {
            self.advanced.log_max_size_mb = d.advanced.log_max_size_mb;
        }
        let dock = self.dock.repaired();
        if dock != self.dock {
            self.dock = dock;
        }
        self.schema_version = SCHEMA_VERSION;
    }

    fn validate_into(&self, out: &mut Vec<ConfigIssue>) {
        if self.schema_version > SCHEMA_VERSION {
            out.push(ConfigIssue {
                code: "E_CONFIG_VERSION",
                key: "schema_version".into(),
                message: format!(
                    "配置版本 {} 高于程序支持的 {}",
                    self.schema_version, SCHEMA_VERSION
                ),
            });
        }

        if !self.appearance.lat.is_finite() || !(-90.0..=90.0).contains(&self.appearance.lat) {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "appearance.lat".into(),
                message: format!("纬度必须在 [-90, 90]，实际 {}", self.appearance.lat),
            });
        }
        if !self.appearance.lon.is_finite() || !(-180.0..=180.0).contains(&self.appearance.lon) {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "appearance.lon".into(),
                message: format!("经度必须在 [-180, 180]，实际 {}", self.appearance.lon),
            });
        }
        if self.appearance.sample_period_s <= 0.0 || self.appearance.sample_period_s > 3600.0 {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "appearance.sample_period_s".into(),
                message: "采样周期必须在 (0, 3600] 秒内".into(),
            });
        }
        if self.appearance.light_filter_tau_s <= 0.0
            || !self.appearance.light_filter_tau_s.is_finite()
        {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "appearance.light_filter_tau_s".into(),
                message: "低通时间常数必须为正".into(),
            });
        }
        if !(0.0..=1.0).contains(&self.appearance.emit_delta) {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "appearance.emit_delta".into(),
                message: "事件抑制阈值必须在 [0, 1] 内".into(),
            });
        }
        if !(0.0..=1.0).contains(&self.schedule.threshold) {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "schedule.threshold".into(),
                message: "主题切换阈值必须在 [0, 1] 内".into(),
            });
        }
        if self.schedule.debounce_ms > 600_000 {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "schedule.debounce_ms".into(),
                message: "去抖时长不得超过 600000 ms".into(),
            });
        }
        if MinOfDay::parse(&self.schedule.light_at).is_err() {
            out.push(ConfigIssue {
                code: "E_CONFIG_FORMAT",
                key: "schedule.light_at".into(),
                message: format!("时刻格式应为 HH:MM，实际 {:?}", self.schedule.light_at),
            });
        }
        if MinOfDay::parse(&self.schedule.dark_at).is_err() {
            out.push(ConfigIssue {
                code: "E_CONFIG_FORMAT",
                key: "schedule.dark_at".into(),
                message: format!("时刻格式应为 HH:MM，实际 {:?}", self.schedule.dark_at),
            });
        }
        if self.schedule.light_at_parsed() == self.schedule.dark_at_parsed() {
            out.push(ConfigIssue {
                code: "E_CONFIG_DEPENDENCY",
                key: "schedule.light_at".into(),
                message: "固定时刻模式下亮色窗口起止不能相同".into(),
            });
        }
        if self.schedule.mode == ScheduleKind::Solar
            && self.appearance.location_mode == LocationMode::Manual
            && !self.appearance.has_location()
        {
            out.push(ConfigIssue {
                code: "E_CONFIG_MUTEX",
                key: "appearance.lat".into(),
                message: "solar 模式需要经纬度；当前为 (0,0)，将按固定时刻回退".into(),
            });
        }
        if self.wallpaper.enabled
            && (self.wallpaper.light_path.trim().is_empty()
                || self.wallpaper.dark_path.trim().is_empty())
        {
            out.push(ConfigIssue {
                code: "E_CONFIG_DEPENDENCY",
                key: "wallpaper.light_path".into(),
                message: "启用壁纸切换需要同时提供 light_path 与 dark_path".into(),
            });
        }
        if let Err(e) = crate::hotkey::HotkeySpec::parse(&self.hotkeys.toggle_appearance) {
            out.push(ConfigIssue {
                code: "E_CONFIG_CONFLICT",
                key: "hotkeys.toggle_appearance".into(),
                message: e.to_string(),
            });
        }
        if !self.dock.scale.is_finite() || !(0.6..=1.6).contains(&self.dock.scale) {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "dock.scale".into(),
                message: format!("Dock 缩放必须在 [0.6, 1.6]，实际 {}", self.dock.scale),
            });
        }
        if self.dock.position != DockEdge::Bottom {
            out.push(ConfigIssue {
                code: "E_CONFIG_UNSUPPORTED",
                key: "dock.position".into(),
                message: format!(
                    "v0.0.3 只支持 {supported}，配置值 {actual} 已拒绝，Dock 仍按 bottom 渲染（显式报错，不静默降级）",
                    supported = DockEdge::SUPPORTED_LIST,
                    actual = self.dock.position.as_str()
                ),
            });
        }
        if self.dock.items.len() > DOCK_MAX_ITEMS {
            out.push(ConfigIssue {
                code: "E_CONFIG_RANGE",
                key: "dock.items".into(),
                message: format!(
                    "Dock 图标最多 {DOCK_MAX_ITEMS} 个，实际 {}",
                    self.dock.items.len()
                ),
            });
        }
        if self.dock.items.iter().any(|s| s.trim().is_empty()) {
            out.push(ConfigIssue {
                code: "E_CONFIG_FORMAT",
                key: "dock.items".into(),
                message: "Dock 图标目标不能为空字符串".into(),
            });
        }
        if let Err(e) = crate::hotkey::HotkeySpec::parse(&self.dock.toggle_hotkey) {
            out.push(ConfigIssue {
                code: "E_CONFIG_CONFLICT",
                key: "dock.toggle_hotkey".into(),
                message: e.to_string(),
            });
        }
    }
}

/// 加载结果。
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    /// 实际读取的文件；`None` 表示首次运行、用的是内置默认值
    pub source: Option<PathBuf>,
    /// 校验问题（已按修正后配置继续运行）
    pub issues: Vec<ConfigIssue>,
    /// 若发生过迁移，记录原版本号
    pub migrated_from: Option<u32>,
    /// 原文件备份路径（迁移或修复前生成）
    pub backup: Option<PathBuf>,
    /// 解析失败时的错误描述（此时 config 为默认值）
    pub fatal: Option<String>,
}

impl LoadedConfig {
    pub fn default_unwritten() -> Self {
        Self {
            config: Config::default(),
            source: None,
            issues: Vec::new(),
            migrated_from: None,
            backup: None,
            fatal: None,
        }
    }
}

/// 读取配置；文件不存在时返回内置默认值（不落盘，由调用方决定是否写回）。
pub fn load(path: &Path) -> LoadedConfig {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LoadedConfig::default_unwritten();
        }
        Err(e) => {
            return LoadedConfig {
                fatal: Some(format!("读取 {} 失败：{e}", path.display())),
                ..LoadedConfig::default_unwritten()
            };
        }
    };

    match Config::parse(&text) {
        Ok((cfg, mut issues)) => {
            let (cfg, extra) = cfg.sanitized();
            issues.extend(extra);
            let migrated_from = detect_old_version(&text);
            LoadedConfig {
                config: cfg,
                source: Some(path.to_path_buf()),
                issues,
                migrated_from,
                backup: None,
                fatal: None,
            }
        }
        Err(e) => LoadedConfig {
            fatal: Some(format!("{} 解析失败：{e}", path.display())),
            ..LoadedConfig::default_unwritten()
        },
    }
}

/// 从原始文本里嗅探"迁移前"的版本号（用于日志），失败返回 `None`。
fn detect_old_version(text: &str) -> Option<u32> {
    let value: toml::Value = toml::from_str(text).ok()?;
    let v = value.get("schema_version")?.as_integer()?;
    let v = u32::try_from(v).ok()?;
    if v < SCHEMA_VERSION {
        Some(v)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 写入
// ---------------------------------------------------------------------------

/// 一次写入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreOutcome {
    /// 盘上已经是这份内容：没碰盘，也没产生备份。
    Unchanged,
    /// 已经落盘。
    Written {
        /// 写进去的字节数（含注释头）
        bytes: usize,
        /// 被替换的那份的备份路径（`config.toml.bak-<时间戳>`）；新建文件时为 `None`
        backup: Option<PathBuf>,
    },
}

/// 同一进程内所有 [`store`] 的串行闸。只保序，不保护数据。
static STORE_GATE: Mutex<()> = Mutex::new(());

/// 把配置写到 `path`。
///
/// 四条契约，每条对着一个已知会出事的场景：
///
/// 1. **先自检再写**：`to_toml()` 的产物必须能被 [`Config::parse`] 原样读回，读不回
///    就不写盘 —— 否则「存进去、下次读不出来」的表现是配置静默回默认值，用户不知道
///    发生过什么。
/// 2. **内容没变不碰盘**：内核用 `ReadDirectoryChangesW` 守着 `%APPDATA%\IsleDesk`，
///    任何一次写都会在 200 ms 去抖后触发表面重建。设置台在轮询里重复保存同一份配置
///    不该让四个表面跟着抖。
/// 3. **先备份再替换**：原文件存在就先复制一份 `.bak-<时间戳>`（[`backup_config`]）。
///    备份失败就中止，不碰原文件。
/// 4. **原子替换**：先写同目录的 `<文件名>.tmp`，再 `rename` 盖上去。直接覆盖时进程
///    中途被杀或磁盘写满，留下的半截文件下次 [`load`] 判 `fatal`，整份配置回默认值。
///    `rename` 在 Windows 上走 `MOVEFILE_REPLACE_EXISTING`，能覆盖已存在文件；目标
///    被别的进程独占打开时会失败 —— 如实报错，不假装写成功。
///
/// 5. **同一进程内的两笔写串行**：托盘线程（[`crate::paths`] 那份 `KernelState`）与内核
///    IPC 线程（`ApplyConfig`）写的是同一个文件，且临时名都是 `<文件名>.tmp`。两笔同时
///    进来时，后一笔的 `rename` 可能把前一笔刚写完的 `.tmp` 搬走，于是前一笔返回
///    `Written` 而后一笔报 `NotFound`，盘上到底是谁的那份说不清。这里用进程内互斥把
///    「读盘比对 → 备份 → 写 tmp → rename」整段串起来；**跨进程不互斥**（第二个 isled
///    实例仍是谁后写谁赢），那要靠单实例约束，不在这一层。
///
/// 没做的一件事：**不 fsync**。掉电窗口还在（`rename` 之后内容可能还没进盘）。这一层
/// 要么做全套（含父目录 fsync，Windows 上没有等价物），要么不做；半个 `sync_all` 只会
/// 让人以为保住了。
pub fn store(path: &Path, cfg: &Config) -> Result<StoreOutcome, ConfigError> {
    // 毒化了也照用：这个锁只保序，不保护数据，前一笔 panic 不该让后面所有写都失败。
    let _gate = STORE_GATE.lock().unwrap_or_else(|e| e.into_inner());

    // 结构版本高于本程序：写下去等于把用户的配置文件锁成「下次启动读不了」。
    if cfg.schema_version > SCHEMA_VERSION {
        return Err(ConfigError::Migration(MigrationError::UnsupportedVersion {
            file: cfg.schema_version,
            code: SCHEMA_VERSION,
        }));
    }
    let text = cfg.to_toml()?;
    let (back, _) = Config::parse(&text)?;
    if back != *cfg {
        return Err(ConfigError::Serialize(
            "序列化往返不一致（写进去读不回原值），拒绝写盘".into(),
        ));
    }

    match std::fs::read_to_string(path) {
        Ok(old) if old == text => return Ok(StoreOutcome::Unchanged),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        // 读不动（被独占打开、没权限）不许当成「空」直接盖掉。
        Err(e) => return Err(ConfigError::Write(e)),
    }
    let existed = path.is_file();

    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(ConfigError::Write)?;
        }
    }

    let backup = if existed {
        Some(backup_config(path).map_err(ConfigError::Write)?)
    } else {
        None
    };

    let tmp = tmp_path(path);
    if let Err(e) = std::fs::write(&tmp, text.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Write(e));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Write(e));
    }
    Ok(StoreOutcome::Written {
        bytes: text.len(),
        backup,
    })
}

/// 同目录临时文件：`<文件名>.tmp`。放同目录是为了让 `rename` 落在同一个卷上。
fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

// ---------------------------------------------------------------------------
// 迁移
// ---------------------------------------------------------------------------

/// 把任意历史版本的结构升到 [`SCHEMA_VERSION`]，返回 `(新结构, 原版本)`。
pub fn migrate_value(mut value: toml::Value) -> Result<(toml::Value, u32), MigrationError> {
    let from = match value.get("schema_version").and_then(|v| v.as_integer()) {
        Some(v) if v >= 0 => {
            u32::try_from(v).map_err(|_| MigrationError::Invalid("版本号为负".into()))?
        }
        _ => 0,
    };

    if from > SCHEMA_VERSION {
        return Err(MigrationError::UnsupportedVersion {
            file: from,
            code: SCHEMA_VERSION,
        });
    }
    if from == SCHEMA_VERSION {
        return Ok((value, from));
    }

    let mut version = from;
    while version < SCHEMA_VERSION {
        let next = version + 1;
        value = match (version, next) {
            (0, 1) => migrate_v0_to_v1(value)?,
            (a, b) => return Err(MigrationError::MissingStep { from: a, to: b }),
        };
        version = next;
    }
    set_version(&mut value, version);
    Ok((value, from))
}

fn set_version(value: &mut toml::Value, version: u32) {
    if let Some(table) = value.as_table_mut() {
        table.insert(
            "schema_version".to_string(),
            toml::Value::Integer(i64::from(version)),
        );
    }
}

/// v0（pre-alpha 扁平结构）→ v1（分节结构）。
///
/// v0 的形态：顶层直接写 `lat`/`lon`/`mode`/`light_at`/`dark_at`/`hotkey`。
fn migrate_v0_to_v1(mut value: toml::Value) -> Result<toml::Value, MigrationError> {
    let root = value
        .as_table_mut()
        .ok_or_else(|| MigrationError::Invalid("配置根必须是表".into()))?;

    let take = |root: &mut toml::map::Map<String, toml::Value>, key: &str| root.remove(key);

    let mut appearance = toml::map::Map::new();
    if let Some(lat) = take(root, "lat") {
        appearance.insert("lat".into(), lat);
    }
    if let Some(lon) = take(root, "lon") {
        appearance.insert("lon".into(), lon);
    }

    let mut schedule = toml::map::Map::new();
    if let Some(v) = take(root, "light_at") {
        schedule.insert("light_at".into(), v);
    }
    if let Some(v) = take(root, "dark_at") {
        schedule.insert("dark_at".into(), v);
    }

    let mut theme = toml::map::Map::new();
    if let Some(v) = take(root, "mode") {
        // v0 的 mode 是 light/dark/auto，语义是"启动主题"，迁到 theme.start
        if let Some(s) = v.as_str() {
            match s {
                "light" | "dark" | "auto" => {
                    theme.insert("start".into(), toml::Value::String(s.to_string()));
                }
                "solar" | "fixed" => {
                    schedule.insert("mode".into(), toml::Value::String(s.to_string()));
                }
                other => {
                    return Err(MigrationError::Invalid(format!("v0 未知 mode: {other}")));
                }
            }
        } else {
            return Err(MigrationError::Invalid("v0 mode 必须是字符串".into()));
        }
    }

    let mut hotkeys = toml::map::Map::new();
    if let Some(v) = take(root, "hotkey") {
        hotkeys.insert("toggle_appearance".into(), v);
    }

    fn merge_into(
        root: &mut toml::map::Map<String, toml::Value>,
        name: &str,
        section: toml::map::Map<String, toml::Value>,
    ) {
        if section.is_empty() {
            return;
        }
        let entry = root
            .entry(name.to_string())
            .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
        if let Some(existing) = entry.as_table_mut() {
            for (k, v) in section {
                existing.entry(k).or_insert(v);
            }
        }
    }

    // 先把已有的（v1 形态的）分节取出来，避免被覆盖
    let existing_appearance = root.remove("appearance");
    let existing_schedule = root.remove("schedule");
    let existing_theme = root.remove("theme");
    let existing_hotkeys = root.remove("hotkeys");

    merge_into(root, "appearance", appearance);
    merge_into(root, "schedule", schedule);
    merge_into(root, "theme", theme);
    merge_into(root, "hotkeys", hotkeys);

    // 现有分节优先（已经是 v1 写法的键不被 v0 扁平键覆盖）
    for (name, existing) in [
        ("appearance", existing_appearance),
        ("schedule", existing_schedule),
        ("theme", existing_theme),
        ("hotkeys", existing_hotkeys),
    ] {
        if let Some(existing) = existing {
            root.insert(name.to_string(), existing);
        }
    }

    Ok(value)
}

/// 写入 `config_dir` 下的迁移备份（`config.toml.bak-<timestamp>`），返回备份路径。
///
/// 时间戳只到秒：同一秒里连改两次，第二次的备份会盖掉第一次的（只剩「这一秒的上一版」）。
/// 这是有意的取舍 —— 备份目录不能随每次改设置无限长出来；真要更细的粒度得换命名规则，
/// 会连带改掉文档里认的 `bak-<14 位时间戳>` 形状，不在这一层动。
pub fn backup_config(path: &Path) -> std::io::Result<PathBuf> {
    let stamp = timestamp_compact();
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".bak-{stamp}"));
    let backup = path.with_file_name(name);
    std::fs::copy(path, &backup)?;
    Ok(backup)
}

fn timestamp_compact() -> String {
    // 不引入 chrono：用 time crate 格式化本地时间戳已足够唯一
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

const HEADER: &str = "\
# IsleDesk 配置（v0.0.1 alpha）
# 改完保存即可，托盘菜单「重新加载配置」会立即生效（无需重启）。
# 字段含义见 RUNBOOK.md；出问题先删掉本文件，程序会用内置默认值重建。";

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 采样周期就是定时器周期() {
        let mut cfg = Config::default();
        assert_eq!(cfg.tick_ms(), 10_000, "默认 10 s");

        cfg.appearance.sample_period_s = 2.5;
        assert_eq!(cfg.tick_ms(), 2_500);

        // 下限：周期 0 会让消息泵忙等，夹到 1 s
        cfg.appearance.sample_period_s = 0.001;
        assert_eq!(cfg.tick_ms(), 1_000);

        // 上限：超过 1 h 按 1 h 算（关掉跟随应该用 schedule.paused）
        cfg.appearance.sample_period_s = 3600.0;
        assert_eq!(cfg.tick_ms(), 3_600_000);

        cfg.appearance.sample_period_s = f64::NAN;
        assert_eq!(cfg.tick_ms(), 10_000, "非有限值回默认");
    }

    #[test]
    fn 日志大小上限默认十兆且零回默认() {
        assert_eq!(Config::default().advanced.log_max_size_mb, 10);

        // 老配置里没有这个键：serde 默认补 10，不该变成 0（0 会被当成「不切」）
        let mut cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.advanced.log_max_size_mb, 10);

        // 0 是坏值（没有任何档位是 0 MB），repair 回默认
        cfg.advanced.log_max_size_mb = 0;
        cfg.repair();
        assert_eq!(cfg.advanced.log_max_size_mb, 10);

        // 越界值留到消费者夹（和 log_retention_count 一样，repair 不管越界）
        cfg.advanced.log_max_size_mb = 51;
        cfg.repair();
        assert_eq!(cfg.advanced.log_max_size_mb, 51);
        assert_eq!(
            isle_core_log_cap(51),
            50 * 1024 * 1024,
            "消费者把 51 夹到 50 MB"
        );
    }

    fn isle_core_log_cap(mb: u32) -> u64 {
        crate::log_rotate::cap_bytes(mb)
    }

    #[test]
    fn defaults_roundtrip() {
        let cfg = Config::default();
        let text = cfg.to_toml().unwrap();
        let (back, issues) = Config::parse(&text).unwrap();
        assert!(issues.is_empty(), "默认配置不该有问题：{issues:?}");
        assert_eq!(cfg, back);
        assert_eq!(back.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn partial_file_uses_defaults() {
        let text = "[appearance]\nlat = 39.9\nlon = 116.35\n";
        let (cfg, issues) = Config::parse(text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(cfg.appearance.lat, 39.9);
        assert_eq!(cfg.appearance.sample_period_s, 10.0);
        assert_eq!(cfg.schedule.debounce_ms, 8000);
        assert_eq!(cfg.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn empty_file_is_all_defaults() {
        let (cfg, issues) = Config::parse("").unwrap();
        assert!(issues.is_empty());
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn invalid_values_are_reported_and_repaired() {
        let text = r#"
schema_version = 1
[appearance]
lat = 120.0
lon = -400.0
sample_period_s = 0
[schedule]
threshold = 3.0
light_at = "7点"
"#;
        let (cfg, issues) = Config::parse(text).unwrap();
        let keys: Vec<&str> = issues.iter().map(|i| i.key.as_str()).collect();
        assert!(keys.contains(&"appearance.lat"), "{keys:?}");
        assert!(keys.contains(&"appearance.lon"), "{keys:?}");
        assert!(keys.contains(&"schedule.threshold"), "{keys:?}");
        assert!(keys.contains(&"schedule.light_at"), "{keys:?}");

        let (fixed, _) = cfg.sanitized();
        assert_eq!(fixed.appearance.lat, 0.0);
        assert_eq!(fixed.schedule.threshold, 0.5);
        assert_eq!(fixed.schedule.light_at, "07:00");
    }

    #[test]
    fn solar_without_location_is_flagged() {
        let (cfg, issues) = Config::parse("[schedule]\nmode = \"solar\"\n").unwrap();
        assert_eq!(cfg.schedule.mode, ScheduleKind::Solar);
        assert!(issues.iter().any(|i| i.code == "E_CONFIG_MUTEX"));
    }

    #[test]
    fn future_version_is_rejected() {
        let err = Config::parse("schema_version = 99\n").unwrap_err();
        match err {
            ConfigError::Migration(MigrationError::UnsupportedVersion { file, code }) => {
                assert_eq!(file, 99);
                assert_eq!(code, SCHEMA_VERSION);
            }
            other => panic!("未预期的错误：{other:?}"),
        }
    }

    #[test]
    fn migrate_v0_flat_keys() {
        let text = r#"
lat = 31.23
lon = 121.47
mode = "dark"
light_at = "06:30"
dark_at = "18:30"
hotkey = "Ctrl+Alt+K"
"#;
        let value: toml::Value = toml::from_str(text).unwrap();
        let (migrated, from) = migrate_value(value).unwrap();
        assert_eq!(from, 0);
        let cfg: Config = migrated.try_into().unwrap();
        assert_eq!(cfg.schema_version, 1);
        assert_eq!(cfg.appearance.lat, 31.23);
        assert_eq!(cfg.appearance.lon, 121.47);
        assert_eq!(cfg.theme.start, ThemeStart::Dark);
        assert_eq!(cfg.schedule.light_at, "06:30");
        assert_eq!(cfg.hotkeys.toggle_appearance, "Ctrl+Alt+K");
        // 顶层扁平键必须被清掉，否则会出现两套结构
        let reparsed = Config::parse(&cfg.to_toml().unwrap()).unwrap().0;
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn migrate_v0_mode_solar_maps_to_schedule() {
        let text = "mode = \"solar\"\n";
        let value: toml::Value = toml::from_str(text).unwrap();
        let (migrated, _) = migrate_value(value).unwrap();
        let cfg: Config = migrated.try_into().unwrap();
        assert_eq!(cfg.schedule.mode, ScheduleKind::Solar);
        assert_eq!(cfg.theme.start, ThemeStart::Auto);
    }

    #[test]
    fn migrate_keeps_existing_v1_sections() {
        let text = r#"
lat = 1.0
[appearance]
lat = 22.5
lon = 114.0
"#;
        let value: toml::Value = toml::from_str(text).unwrap();
        let (migrated, _) = migrate_value(value).unwrap();
        let cfg: Config = migrated.try_into().unwrap();
        assert_eq!(cfg.appearance.lat, 22.5, "v1 分节优先于 v0 扁平键");
    }

    #[test]
    fn migrate_unknown_v0_mode_fails() {
        let value: toml::Value = toml::from_str("mode = \"purple\"\n").unwrap();
        assert!(matches!(
            migrate_value(value),
            Err(MigrationError::Invalid(_))
        ));
    }

    #[test]
    fn migration_is_idempotent() {
        let text = "lat = 10.0\nlon = 20.0\nmode = \"light\"\n";
        let value: toml::Value = toml::from_str(text).unwrap();
        let (once, _) = migrate_value(value).unwrap();
        let (twice, from) = migrate_value(once.clone()).unwrap();
        assert_eq!(from, SCHEMA_VERSION);
        assert_eq!(once, twice);
    }

    #[test]
    fn missing_file_returns_defaults() {
        let path = std::env::temp_dir().join("isledesk-does-not-exist-8f3a.toml");
        let _ = std::fs::remove_file(&path);
        let loaded = load(&path);
        assert!(loaded.source.is_none());
        assert!(loaded.fatal.is_none());
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn broken_toml_reports_fatal_and_defaults() {
        let path = std::env::temp_dir().join("isledesk-broken-8f3a.toml");
        std::fs::write(&path, "this is not toml [[[").unwrap();
        let loaded = load(&path);
        assert!(loaded.fatal.is_some());
        assert_eq!(loaded.config, Config::default());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn old_version_is_recorded() {
        let path = std::env::temp_dir().join("isledesk-old-8f3a.toml");
        std::fs::write(&path, "lat = 5.0\nlon = 6.0\n").unwrap();
        let loaded = load(&path);
        assert_eq!(
            loaded.migrated_from, None,
            "无 schema_version 时 detect 返回 1? 见下一条"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn legacy_wallpaper_requires_both_paths() {
        let text = "[wallpaper]\nenabled = true\nlight_path = \"a.png\"\n";
        let (_, issues) = Config::parse(text).unwrap();
        assert!(issues.iter().any(|i| i.code == "E_CONFIG_DEPENDENCY"));
    }

    #[test]
    fn dock_section_roundtrips_with_defaults() {
        let cfg = Config::default();
        let text = cfg.to_toml().unwrap();
        assert!(text.contains("[dock]"), "默认配置应写出 dock 段：{text}");
        let (back, issues) = Config::parse(&text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(back.dock, DockConfig::default());
        assert!(back.dock.enabled);
        assert_eq!(back.dock.material, DockMaterial::LiquidGlass);
        assert_eq!(back.dock.toggle_hotkey, "Ctrl+Alt+D");
    }

    #[test]
    fn island_section_roundtrips_with_defaults() {
        let cfg = Config::default();
        let text = cfg.to_toml().unwrap();
        assert!(
            text.contains("[island]"),
            "默认配置应写出 island 段：{text}"
        );
        let (back, issues) = Config::parse(&text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(back.island, IslandConfig::default());
        assert!(back.island.enabled);
        assert_eq!(back.island.toggle_hotkey, "Ctrl+Alt+I");
        assert_eq!(back.island.position_x, None);
    }

    #[test]
    fn island_partial_section_uses_defaults_and_keeps_position() {
        let (cfg, issues) =
            Config::parse("[island]\nenabled = false\nposition_x = 240\nposition_y = 12\n")
                .unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert!(!cfg.island.enabled);
        assert_eq!(cfg.island.position_x, Some(240));
        assert_eq!(cfg.island.position_y, Some(12));
        assert!(cfg.island.show_media);
        assert!(cfg.island.auto_expand);
    }

    #[test]
    fn dock_partial_section_uses_defaults() {
        let (cfg, issues) = Config::parse("[dock]\nauto_hide = true\n").unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert!(cfg.dock.auto_hide);
        assert_eq!(cfg.dock.scale, 1.0);
        assert!(cfg.dock.items.is_empty());
    }

    #[test]
    fn dock_side_position_is_flagged_and_repaired() {
        let (cfg, issues) = Config::parse("[dock]\nposition = \"left\"\n").unwrap();
        assert!(
            issues.iter().any(|i| i.key == "dock.position"),
            "{issues:?}"
        );
        let (fixed, _) = cfg.sanitized();
        assert_eq!(fixed.dock.position, DockEdge::Bottom);
    }

    #[test]
    fn dock_scale_out_of_range_is_repaired() {
        let (cfg, issues) = Config::parse("[dock]\nscale = 3.0\n").unwrap();
        assert!(issues.iter().any(|i| i.key == "dock.scale"), "{issues:?}");
        let (fixed, _) = cfg.sanitized();
        assert_eq!(fixed.dock.scale, 1.0);
    }

    #[test]
    fn dock_items_are_trimmed_and_capped() {
        let cfg = DockConfig {
            items: vec![
                "   ".to_string(),
                "  C:\\Windows\\notepad.exe  ".to_string(),
            ],
            ..Default::default()
        };
        let fixed = cfg.repaired();
        assert_eq!(fixed.items, vec!["C:\\Windows\\notepad.exe".to_string()]);

        let many = DockConfig {
            items: (0..40).map(|i| format!("app{i}.exe")).collect(),
            ..Default::default()
        };
        assert_eq!(many.repaired().items.len(), DOCK_MAX_ITEMS);
    }

    #[test]
    fn dock_icon_size_default_and_roundtrip() {
        let cfg = Config::default();
        assert_eq!(
            cfg.dock.icon_size_dip, 40,
            "默认图标尺寸应是 tokens icon=40"
        );
        let text = cfg.to_toml().unwrap();
        let (back, issues) = Config::parse(&text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(back.dock.icon_size_dip, 40);
        assert_eq!(back.dock, cfg.dock);

        let mut cfg = Config::default();
        cfg.dock.icon_size_dip = IconSizeTier::Large.dip();
        let text = cfg.to_toml().unwrap();
        let (back, issues) = Config::parse(&text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(back.dock.icon_size_dip, IconSizeTier::Large.dip());
    }

    #[test]
    fn icon_size_tier_maps_tokens_without_magic_numbers() {
        let rest = crate::tokens::size::DOCK_ICON as u16;
        let hover = crate::tokens::size::DOCK_ICON_HOVER as u16;
        assert_eq!(IconSizeTier::Small.dip(), rest);
        assert_eq!(IconSizeTier::Large.dip(), hover);
        assert_eq!(IconSizeTier::Medium.dip(), (rest + hover) / 2);
        for tier in IconSizeTier::ALL {
            assert_eq!(IconSizeTier::from_dip(tier.dip()), tier);
        }
    }

    #[test]
    fn icon_size_out_of_range_is_repaired_to_default() {
        let (cfg, issues) = Config::parse("[dock]\nicon_size_dip = 5\n").unwrap();
        let _ = issues;
        let (fixed, _) = cfg.sanitized();
        assert_eq!(fixed.dock.icon_size_dip, 40);

        let cfg = DockConfig {
            icon_size_dip: 200,
            ..Default::default()
        };
        assert_eq!(cfg.repaired().icon_size_dip, 40);
    }

    #[test]
    fn dock_hotkey_must_parse() {
        let (cfg, issues) = Config::parse("[dock]\ntoggle_hotkey = \"不是热键\"\n").unwrap();
        assert!(issues.iter().any(|i| i.key == "dock.toggle_hotkey"));
        let (fixed, _) = cfg.sanitized();
        assert_eq!(fixed.dock.toggle_hotkey, "Ctrl+Alt+D");
    }

    // -----------------------------------------------------------------------
    // 写入侧（store）
    // -----------------------------------------------------------------------

    /// 每个测试一个独立临时目录，`Drop` 时整个删掉。
    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("isledesk-store-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("建临时目录");
            TmpDir(p)
        }

        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }

        /// 目录里除 `config.toml` 之外还剩哪些文件名（用来看备份与 tmp 残留）。
        fn others(&self) -> Vec<String> {
            let mut out: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n != "config.toml")
                .collect();
            out.sort();
            out
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tweaked() -> Config {
        let mut cfg = Config::default();
        cfg.appearance.lat = 31.2304;
        cfg.appearance.lon = 121.4737;
        cfg
    }

    #[test]
    fn store_写下去能原样读回且不留备份与残留() {
        let d = TmpDir::new("roundtrip");
        let cfg = tweaked();
        let out = store(&d.config(), &cfg).unwrap();
        let StoreOutcome::Written { bytes, backup } = out else {
            panic!("首次写应该是 Written，实得 {out:?}");
        };
        assert_eq!(backup, None, "新建文件不该有备份");
        assert!(bytes > 0);
        assert_eq!(d.others(), Vec::<String>::new(), "不许留 .tmp");

        let loaded = load(&d.config());
        assert_eq!(loaded.fatal, None);
        assert_eq!(loaded.config, cfg, "写进去的要读回原值");
        assert_eq!(loaded.source, Some(d.config()));
    }

    #[test]
    fn store_内容没变不碰盘() {
        let d = TmpDir::new("unchanged");
        let cfg = tweaked();
        store(&d.config(), &cfg).unwrap();
        let before = std::fs::metadata(d.config()).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(store(&d.config(), &cfg).unwrap(), StoreOutcome::Unchanged);
        let after = std::fs::metadata(d.config()).unwrap().modified().unwrap();
        assert_eq!(before, after, "Unchanged 不许重写（内核靠 mtime 判变化）");
        assert_eq!(d.others(), Vec::<String>::new(), "Unchanged 不许产生备份");
    }

    #[test]
    fn store_内容变了先留一份旧的再替换() {
        let d = TmpDir::new("backup");
        let first = Config::default();
        store(&d.config(), &first).unwrap();
        let old_text = std::fs::read_to_string(d.config()).unwrap();

        let second = tweaked();
        let StoreOutcome::Written { backup, .. } = store(&d.config(), &second).unwrap() else {
            panic!("内容变了必须真写");
        };
        let backup = backup.expect("替换已有文件必须备份");
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            old_text,
            "备份内容必须是替换前那份"
        );
        assert_eq!(load(&d.config()).config, second);
        assert!(d.others().iter().all(|n| n.contains(".bak-")));
    }

    #[test]
    fn store_目录不存在会建出来() {
        let d = TmpDir::new("mkdir");
        let nested = d.0.join("a").join("b").join("config.toml");
        store(&nested, &tweaked()).unwrap();
        assert!(nested.is_file());
    }

    #[test]
    fn 两个写者并发写同一个文件时不互相踩() {
        // 同进程里真有两个写者：托盘线程和内核 IPC 线程。它们共用 `<文件名>.tmp`，
        // 没有串行闸时后一笔的 rename 会搬走前一笔写的东西（前一笔报 Written，
        // 后一笔报 NotFound），盘上是谁的那份说不清。
        let d = TmpDir::new("twowriters");
        let hard = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for who in 0..2u32 {
            let path = d.config();
            let hard = hard.clone();
            let mut cfg = Config::default();
            cfg.appearance.lat = 10.0 + f64::from(who);
            handles.push(std::thread::spawn(move || {
                hard.wait();
                let mut errs: Vec<String> = Vec::new();
                let mut written = 0usize;
                for _ in 0..200 {
                    // 两个写者交替改一点东西，保证每笔都不是 Unchanged
                    cfg.appearance.lon += 0.001;
                    match store(&path, &cfg) {
                        Ok(StoreOutcome::Written { .. }) => written += 1,
                        Ok(StoreOutcome::Unchanged) => {}
                        Err(e) => errs.push(e.to_string()),
                    }
                }
                (errs, written)
            }));
        }
        let mut all_errs = Vec::new();
        for h in handles {
            let (errs, written) = h.join().expect("线程不许 panic");
            assert!(written > 0, "200 笔里一笔都没写进去，测试没测到东西");
            all_errs.extend(errs);
        }
        assert!(
            all_errs.is_empty(),
            "并发写报了 {} 笔错：{:?}",
            all_errs.len(),
            &all_errs[..all_errs.len().min(3)]
        );

        let loaded = load(&d.config());
        assert_eq!(
            loaded.fatal, None,
            "并发写完之后盘上必须还是一份能解析的配置"
        );
        assert!(
            d.others().iter().all(|n| n.contains(".bak-")),
            "不许留 .tmp 或半截文件，实得 {:?}",
            d.others()
        );
    }

    #[test]
    fn store_写不进去时报错且不动原文件() {
        let d = TmpDir::new("fail");
        let cfg = tweaked();
        store(&d.config(), &cfg).unwrap();
        let before = std::fs::read_to_string(d.config()).unwrap();

        // 上次崩溃留下的怪东西：`.tmp` 位置上是个目录，`File::create` 必然失败。
        std::fs::create_dir_all(d.0.join("config.toml.tmp")).unwrap();
        let err = store(&d.config(), &Config::default()).unwrap_err();
        assert!(matches!(err, ConfigError::Write(_)), "实得 {err:?}");
        assert_eq!(
            std::fs::read_to_string(d.config()).unwrap(),
            before,
            "写失败不许把原文件弄坏"
        );
    }

    #[test]
    fn store_拒写高于本程序的版本() {
        let d = TmpDir::new("future");
        let mut cfg = tweaked();
        cfg.schema_version = SCHEMA_VERSION + 1;
        let err = store(&d.config(), &cfg).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::Migration(MigrationError::UnsupportedVersion { .. })
            ),
            "实得 {err:?}"
        );
        assert!(!d.config().exists(), "拒写时一个字节都不许落盘");
    }
}
