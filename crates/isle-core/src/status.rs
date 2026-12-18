//! 岛内容的数据口径：电量三态、音量读数，以及「值真的变了才重绘」的判定。
//!
//! 这一层只做纯逻辑，不碰 Win32、不碰 DIB、不碰窗口：
//!
//! - `GetSystemPowerStatus` 的字段解读（`BatteryLifePercent == 255` = 没有电池 /
//!   `ACLineStatus` 0/1/其它 → 否/是/未知 / `BatteryFlag & 0x08` = 正在充电）全在
//!   [`power_from_system`]，Win32 侧只剩「取结构体 → 填 [`PowerRaw`] → 调这里」；
//! - 标量音量 → 百分比只走 [`percent_from_scalar`]，夹取与四舍五入只有这一份；
//! - 重绘判定（[`ChangeWatch`]）比的是**屏上画出来的东西**，不是原始读数：系统把音量标量
//!   抖动 1e-7，屏上那个数字没变就不该重绘。
//!
//! 读不到就是读不到：这里一律给 `None` / [`PowerView::Unreadable`]，由界面显示 `—` 并记
//! 日志，绝不拿 100% 或满格电池顶上。

/// `SYSTEM_POWER_STATUS` 里我们用到的那三个字节字段，**原样**搬过来、不做任何解读。
///
/// 字段名与含义照 Win32 结构体，但取值不做预处理 —— 解读全在 [`power_from_system`]，
/// 于是「255 是什么意思」这类判断在 Linux 上也能单测，Windows 回来只需接线。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerRaw {
    /// `ACLineStatus`：0 = 未接外接电源，1 = 接了，255 = 未知（其它值同样按未知处理）。
    pub acline_status: u8,
    /// `BatteryFlag`：第 3 位（`0x08`）= 正在充电。
    pub battery_flag: u8,
    /// `BatteryLifePercent`：0–100，255 = 未知 / 没有电池。
    pub battery_life_percent: u8,
}

/// `BatteryFlag` 里的「正在充电」位（`BATTERY_FLAG_CHARGING`）。
pub const BATTERY_FLAG_CHARGING: u8 = 0x08;

/// 读到的电量状态。字段为 `None` 表示「系统这次没给出可信值」，不是「0」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    /// 电量百分比。`None`：没有电池，或系统给的 255（未知）。
    pub percent: Option<u8>,
    /// 是否接着外接电源。`None`：`ACLineStatus` 既不是 0 也不是 1。
    pub ac: Option<bool>,
    /// 是否正在充电（`BatteryFlag & 0x08`）。
    pub charging: bool,
}

/// `GetSystemPowerStatus` 的结果 → [`Power`]。`ok = false`（API 调用失败）给 `None`。
///
/// 三态判据（这是本模块唯一一处解读 Win32 字段的地方）：
///
/// | 原始值 | 结果 |
/// | --- | --- |
/// | `ok == false` | `None`（读不到，整块按不可读处理） |
/// | `battery_life_percent == 255` | `percent: None`（台式机 / 没有电池 / 未知都走这里） |
/// | `battery_life_percent` 0–100 | `percent: Some(值)` |
/// | `battery_life_percent` 101–254 | `Some(100)`（结构体契约外，宁可封顶也不画出界） |
/// | `acline_status` 0 / 1 / 其它 | `ac: Some(false)` / `Some(true)` / `None` |
/// | `battery_flag & 0x08` | `charging: true`，否则 `false` |
pub fn power_from_system(ok: bool, raw: PowerRaw) -> Option<Power> {
    if !ok {
        return None;
    }
    Some(Power {
        percent: match raw.battery_life_percent {
            255 => None,
            p => Some(p.min(100)),
        },
        ac: match raw.acline_status {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        charging: raw.battery_flag & BATTERY_FLAG_CHARGING != 0,
    })
}

/// 界面上的电量三态：有电池 / 没电池 / 读不到。
///
/// 三态的差别不只是文字：没电池时**不画电池图形**（画一个满格的假电池是最容易骗过自己的
/// 做法），读不到时同样不画，只有有电池时才有填充比例。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerView {
    /// 有电池：百分比 + 是否充电 + 是否接着外接电源。
    ///
    /// `ac` 必须跟进来：`BatteryFlag` 只说明「在不在充电」，说明不了「插没插电」——
    /// 插着电但没在充（电池满了 / 厂商的电量保护）时 `charging == false`，
    /// 只看充电位就会把插电写成「电池供电」。
    Battery {
        percent: u8,
        charging: bool,
        ac: Option<bool>,
    },
    /// 没有电池（台式机 / `BatteryLifePercent == 255`），只剩外接电源状态。
    NoBattery { ac: Option<bool> },
    /// 连结构体都没读到。
    Unreadable,
}

impl PowerView {
    /// 主读数（展开态）：`82%` / `—`。
    pub fn value(&self) -> String {
        match self {
            Self::Battery { percent, .. } => format!("{percent}%"),
            Self::NoBattery { .. } | Self::Unreadable => "—".to_string(),
        }
    }

    /// 收起态读数：不带 `%`（192 px 胶囊放不下 `82%` + `40%` 两组，单位靠图标）。
    pub fn value_compact(&self) -> String {
        match self {
            Self::Battery { percent, .. } => format!("{percent}"),
            Self::NoBattery { .. } | Self::Unreadable => "—".to_string(),
        }
    }

    /// 状态词（展开态小字）：`充电中` / `外接电源` / `电池供电` / `未接电源` / `电源未知`。
    ///
    /// 有电池时也按 `ac` 分档，顺序是「先看充电、再看插没插电」：正在充电时「充电中」比
    /// 「外接电源」信息多；插着电没在充写「外接电源」；拔了电写「电池供电」；读不到写「电源未知」。
    pub fn state(&self) -> &'static str {
        match self {
            Self::Battery { charging: true, .. } => "充电中",
            Self::Battery { ac: Some(true), .. } => "外接电源",
            Self::Battery {
                ac: Some(false), ..
            } => "电池供电",
            Self::Battery { ac: None, .. } => "电源未知",
            Self::NoBattery { ac: Some(true) } => "外接电源",
            Self::NoBattery { ac: Some(false) } => "未接电源",
            Self::NoBattery { ac: None } | Self::Unreadable => "电源未知",
        }
    }

    /// 固定小字标签。
    pub fn label(&self) -> &'static str {
        "电量"
    }

    /// 电池填充比例（0.0–1.0）。没电池 / 读不到给 `None` —— 调用方据此决定不画电池。
    pub fn fill_ratio(&self) -> Option<f32> {
        match self {
            Self::Battery { percent, .. } => Some(*percent as f32 / 100.0),
            Self::NoBattery { .. } | Self::Unreadable => None,
        }
    }

    /// 是否有电量百分比（决定画不画电池图形）。
    pub fn percent(&self) -> Option<u8> {
        match self {
            Self::Battery { percent, .. } => Some(*percent),
            Self::NoBattery { .. } | Self::Unreadable => None,
        }
    }

    /// 是否正在充电（决定画不画闪电）。
    pub fn charging(&self) -> bool {
        matches!(self, Self::Battery { charging: true, .. })
    }

    /// 外接电源状态。有电池时也照实返回（状态词与重绘判定都要它）。
    pub fn ac(&self) -> Option<bool> {
        match self {
            Self::Battery { ac, .. } | Self::NoBattery { ac } => *ac,
            Self::Unreadable => None,
        }
    }
}

/// 把读到的 [`Power`] 映射成界面三态。
pub fn power_view(power: Option<Power>) -> PowerView {
    match power {
        None => PowerView::Unreadable,
        Some(p) => match p.percent {
            Some(percent) => PowerView::Battery {
                percent,
                charging: p.charging,
                ac: p.ac,
            },
            None => PowerView::NoBattery { ac: p.ac },
        },
    }
}

/// 音量：标量（0.0–1.0）与静音标志，两者都可能读不到。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Volume {
    /// 主音量标量。`None` = 读不到。
    pub scalar: Option<f32>,
    /// 是否静音。`None` = 读不到。
    pub muted: Option<bool>,
}

impl Volume {
    pub const fn new(scalar: Option<f32>, muted: Option<bool>) -> Self {
        Self { scalar, muted }
    }

    /// 取整后的百分比。读不到给 `None`。
    ///
    /// 这是**唯一**一处把标量变成界面数字的地方：重绘判定、文本、填充都看它，
    /// 于是 1e-7 级别的抖动天然被四舍五入吃掉。
    pub fn percent(&self) -> Option<u8> {
        self.scalar.and_then(percent_from_scalar)
    }

    /// 是否静音。读不到按「没静音」算（宁可显示音量，也不假装静音）。
    pub fn is_muted(&self) -> bool {
        self.muted == Some(true)
    }

    /// 主读数（展开态）：`静音` / `82%` / `—`。
    pub fn value(&self) -> String {
        if self.is_muted() {
            return "静音".to_string();
        }
        match self.percent() {
            Some(p) => format!("{p}%"),
            None => "—".to_string(),
        }
    }

    /// 收起态读数：静音时也只剩 `—`（没有位置再写「静音」两个字）。
    pub fn value_compact(&self) -> String {
        if self.is_muted() {
            return "—".to_string();
        }
        match self.percent() {
            Some(p) => format!("{p}"),
            None => "—".to_string(),
        }
    }

    /// 固定小字标签（静音时读数位置已经写了「静音」，标签不变）。
    pub fn label(&self) -> &'static str {
        "音量"
    }
}

/// Wi-Fi 的连接三态：连上 / 有网卡但没连上 / 连网卡都没找到。
///
/// 只有两态是不够的：台式机（没有无线网卡）和「无线网卡被禁用」在屏上都不是「断网」，
/// 前者应该什么都不说（`—`），后者才是「断」。所以这里要三态，[`Wifi::from_adapter`]
/// 是唯一映射点 —— Win32 侧只负责回答「有没有无线网卡、它 up 不 up」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wifi {
    /// 有一块 `IF_TYPE_IEEE80211` 网卡且 `OperStatus == IfOperStatusUp`。
    Connected,
    /// 有无线网卡，但没有一块是 up 的（关掉了 / 没关联上 AP）。
    Disconnected,
    /// 一块无线网卡都没有，或者枚举本身失败 —— 界面写 `—`，不猜。
    Unknown,
}

impl Wifi {
    /// 把「有没有无线网卡 + 它 up 不 up」映射成三态。`None` = 枚举失败 / 没网卡。
    ///
    /// 判据是链路层：`OperStatus == IfOperStatusUp` 表示网卡关联上了介质，
    /// **不代表 internet 可达**（那要看有没有默认路由 / DNS，本模块不管）。
    pub fn from_adapter(found: bool, up: bool) -> Self {
        match (found, up) {
            (true, true) => Self::Connected,
            (true, false) => Self::Disconnected,
            (false, _) => Self::Unknown,
        }
    }

    /// 顶栏读数（一个汉字，给 782 px 的挂件带用）：`连` / `断` / `—`。
    pub fn text(&self) -> &'static str {
        match self {
            Self::Connected => "连",
            Self::Disconnected => "断",
            Self::Unknown => "—",
        }
    }

    /// 固定小字标签（日志、将来展开态用）。
    pub fn label(&self) -> &'static str {
        "Wi-Fi"
    }
}

/// 标量音量 → 百分比：夹到 `0.0..=1.0` 后四舍五入。`NaN` / `±∞` 给 `None`。
pub fn percent_from_scalar(scalar: f32) -> Option<u8> {
    if !scalar.is_finite() {
        return None;
    }
    let pct = (scalar.clamp(0.0, 1.0) * 100.0).round();
    Some(pct as u8)
}

/// 「值真的变了才重绘」的判定。
///
/// 比的是**屏上画出来的内容**（读数 + 状态词 + 充电闪电 / 读数 + 静音），不是原始读数：
///
/// - 音量：取整后的百分比 + 是否静音。系统把标量抖 1e-7，百分比不变 → 不重绘；
/// - 电量：百分比 + 是否充电 + 是否接着外接电源。`ac` **始终**参与比较：同一百分比下插拔电源，
///   状态词会从「电池供电」变成「外接电源」（或反过来），屏上确实变了。
///
/// 第一次调用恒返回 `true`：屏上还什么都没有，得先画一帧。
#[derive(Clone, Copy, Debug, Default)]
pub struct ChangeWatch {
    power: Option<(Option<u8>, bool, Option<bool>)>,
    volume: Option<(Option<u8>, bool)>,
}

impl ChangeWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// 电量显示值变了吗（顺带把新值记下）。
    pub fn power_changed(&mut self, view: PowerView) -> bool {
        // 三项都进键。外接电源不是「只在没电池时才有意义」—— 插着电没在充的时候，
        // 有电池的那一支状态词同样由它决定（见 `PowerView::state`）。
        let now = (view.percent(), view.charging(), view.ac());
        if self.power == Some(now) {
            return false;
        }
        self.power = Some(now);
        true
    }

    /// 音量显示值变了吗（顺带把新值记下）。
    ///
    /// 静音时读数位置写的是「静音」，百分比根本不上屏 —— 所以静音状态下动标量不算变化。
    pub fn volume_changed(&mut self, vol: Volume) -> bool {
        let muted = vol.is_muted();
        let percent = if muted { None } else { vol.percent() };
        let now = (percent, muted);
        if self.volume == Some(now) {
            return false;
        }
        self.volume = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(acline: u8, flag: u8, life: u8) -> PowerRaw {
        PowerRaw {
            acline_status: acline,
            battery_flag: flag,
            battery_life_percent: life,
        }
    }

    /// 测试默认写「拔着电的笔记本」：`ac = Some(false)`。要插电的那个用例自己写全字段。
    fn battery(percent: u8, charging: bool) -> PowerView {
        PowerView::Battery {
            percent,
            charging,
            ac: Some(false),
        }
    }

    #[test]
    fn api_失败给_none() {
        assert_eq!(power_from_system(false, raw(1, 0, 82)), None);
        assert_eq!(power_view(None), PowerView::Unreadable);
        assert_eq!(PowerView::Unreadable.value(), "—");
        assert_eq!(PowerView::Unreadable.state(), "电源未知");
        assert_eq!(PowerView::Unreadable.fill_ratio(), None);
    }

    #[test]
    fn 台式机_255_就是没有电池() {
        // 本机（台式机）真实读数：ACLineStatus=1、BatteryFlag=0x80、BatteryLifePercent=255。
        let p = power_from_system(true, raw(1, 0x80, 255)).unwrap();
        assert_eq!(p.percent, None);
        assert_eq!(p.ac, Some(true));
        assert!(!p.charging);
        let v = power_view(Some(p));
        assert_eq!(v, PowerView::NoBattery { ac: Some(true) });
        assert_eq!(v.value(), "—");
        assert_eq!(v.value_compact(), "—");
        assert_eq!(v.state(), "外接电源");
        // 没有电池时绝不画满格假电池：
        assert_eq!(v.fill_ratio(), None);
        assert_eq!(v.percent(), None);
    }

    #[test]
    fn acline_三态() {
        assert_eq!(
            power_from_system(true, raw(0, 0, 50)).unwrap().ac,
            Some(false)
        );
        assert_eq!(
            power_from_system(true, raw(1, 0, 50)).unwrap().ac,
            Some(true)
        );
        assert_eq!(power_from_system(true, raw(255, 0, 50)).unwrap().ac, None);
        // 结构体契约外的一律按未知
        assert_eq!(power_from_system(true, raw(2, 0, 50)).unwrap().ac, None);
        // 没电池时屏上写的是外接电源状态，三种都要能区分
        let np = |ac| power_view(power_from_system(true, raw(ac, 0, 255)));
        assert_eq!(np(1).state(), "外接电源");
        assert_eq!(np(0).state(), "未接电源");
        assert_eq!(np(255).state(), "电源未知");
        assert_eq!(np(0).value(), "—");
    }

    #[test]
    fn 充电位是第八位() {
        // 0x08 = BATTERY_FLAG_CHARGING；0x80 = BATTERY_FLAG_NO_BATTERY，不参与判充电。
        assert!(power_from_system(true, raw(1, 0x08, 60)).unwrap().charging);
        assert!(power_from_system(true, raw(1, 0x09, 60)).unwrap().charging);
        assert!(!power_from_system(true, raw(1, 0x80, 60)).unwrap().charging);
        assert!(!power_from_system(true, raw(1, 0x00, 60)).unwrap().charging);
        assert_eq!(
            power_view(power_from_system(true, raw(1, 0x08, 60))),
            PowerView::Battery {
                percent: 60,
                charging: true,
                ac: Some(true),
            }
        );
        assert_eq!(
            power_view(power_from_system(true, raw(1, 0x08, 60))).state(),
            "充电中"
        );
        // 这一条原来写「电池供电」—— 那正是实机上那个 bug 的翻版：`ACLineStatus = 1`
        // 是插着电，`BatteryFlag` 没有充电位只说明没在充（电池满了 / 电量保护），不是拔了电。
        assert_eq!(
            power_view(power_from_system(true, raw(1, 0x00, 60))).state(),
            "外接电源"
        );
    }

    #[test]
    fn 有电池时状态词看外接电源() {
        // 实机读数（笔记本，插着电）：ACLineStatus=1 BatteryFlag=0 LifePercent=61。
        // 插着电、没在充 —— 状态词必须写「外接电源」，不许写「电池供电」。
        let plugged = power_view(power_from_system(true, raw(1, 0x00, 61)));
        assert_eq!(plugged.state(), "外接电源");
        assert_eq!(plugged.ac(), Some(true));
        assert_eq!(plugged.percent(), Some(61));
        assert_eq!(plugged.value(), "61%");
        assert!(!plugged.charging());
        // 同一块电池，拔掉电源
        let discharging = power_view(power_from_system(true, raw(0, 0x00, 61)));
        assert_eq!(discharging.state(), "电池供电");
        assert_eq!(discharging.ac(), Some(false));
        // ACLineStatus 既不是 0 也不是 1：不知道就说不知道
        let unknown = power_view(power_from_system(true, raw(255, 0x00, 61)));
        assert_eq!(unknown.state(), "电源未知");
        assert_eq!(unknown.ac(), None);
        // 正在充电：「充电中」比「外接电源」信息多，优先
        let charging = power_view(power_from_system(true, raw(1, 0x08, 61)));
        assert_eq!(charging.state(), "充电中");
        assert_eq!(charging.ac(), Some(true));
        assert!(charging.charging());
    }

    #[test]
    fn 电量比较也要看外接电源() {
        // 同一百分比、同一充电位，只翻插拔：状态词从「电池供电」变「外接电源」，屏上确实变了。
        let mut w = ChangeWatch::new();
        let unplugged = PowerView::Battery {
            percent: 61,
            charging: false,
            ac: Some(false),
        };
        let plugged = PowerView::Battery {
            percent: 61,
            charging: false,
            ac: Some(true),
        };
        assert!(w.power_changed(unplugged));
        assert!(!w.power_changed(unplugged));
        assert!(w.power_changed(plugged), "插拔电源必须重画");
        assert!(!w.power_changed(plugged));
        assert!(w.power_changed(unplugged), "拔回去也必须重画");
        // `ac` 读不到也算一次变化（词会变成「电源未知」）
        let unknown = PowerView::Battery {
            percent: 61,
            charging: false,
            ac: None,
        };
        assert!(w.power_changed(unknown));
        assert!(!w.power_changed(unknown));
    }

    #[test]
    fn 百分比与填充() {
        let v = power_view(power_from_system(true, raw(0, 0, 82)));
        assert_eq!(v.value(), "82%");
        assert_eq!(v.value_compact(), "82");
        assert_eq!(v.percent(), Some(82));
        assert_eq!(v.fill_ratio(), Some(0.82));
        assert_eq!(v.label(), "电量");
        // 契约外的大值封顶，不画出界
        assert_eq!(
            power_view(power_from_system(true, raw(0, 0, 200))).percent(),
            Some(100)
        );
        assert_eq!(
            power_view(power_from_system(true, raw(0, 0, 0))).fill_ratio(),
            Some(0.0)
        );
    }

    #[test]
    fn 标量取整与夹取() {
        assert_eq!(percent_from_scalar(0.0), Some(0));
        assert_eq!(percent_from_scalar(0.375), Some(38));
        assert_eq!(percent_from_scalar(0.374), Some(37));
        assert_eq!(percent_from_scalar(0.5), Some(50));
        assert_eq!(percent_from_scalar(0.994), Some(99));
        assert_eq!(percent_from_scalar(0.996), Some(100));
        assert_eq!(percent_from_scalar(1.0), Some(100));
        assert_eq!(percent_from_scalar(1.7), Some(100));
        assert_eq!(percent_from_scalar(-0.4), Some(0));
        assert_eq!(percent_from_scalar(f32::NAN), None);
        assert_eq!(percent_from_scalar(f32::INFINITY), None);
        assert_eq!(percent_from_scalar(f32::NEG_INFINITY), None);
    }

    #[test]
    fn 音量三态() {
        let v = Volume::new(Some(0.82), Some(false));
        assert_eq!(v.value(), "82%");
        assert_eq!(v.value_compact(), "82");
        assert_eq!(v.label(), "音量");

        let m = Volume::new(Some(0.82), Some(true));
        assert_eq!(m.value(), "静音");
        // 收起态没有位置写「静音」两个字
        assert_eq!(m.value_compact(), "—");
        assert_eq!(m.label(), "音量");

        let u = Volume::new(None, None);
        assert_eq!(u.value(), "—");
        assert_eq!(u.value_compact(), "—");
        assert_eq!(u.percent(), None);
        assert!(!u.is_muted());
    }

    #[test]
    fn 音量抖动不触发重绘() {
        let mut w = ChangeWatch::new();
        // 第一帧：屏上还什么都没有
        assert!(w.volume_changed(Volume::new(Some(0.40), Some(false))));
        // 同值
        assert!(!w.volume_changed(Volume::new(Some(0.40), Some(false))));
        // 1e-7 级抖动：百分比还是 40，不该重绘
        assert!(!w.volume_changed(Volume::new(Some(0.400_000_1), Some(false))));
        assert!(!w.volume_changed(Volume::new(Some(0.399_999_9), Some(false))));
        // 真的变了（40% → 39%）
        assert!(w.volume_changed(Volume::new(Some(0.386), Some(false))));
        assert!(!w.volume_changed(Volume::new(Some(0.386), Some(false))));
        // 静音开关变了
        assert!(w.volume_changed(Volume::new(Some(0.386), Some(true))));
        assert!(!w.volume_changed(Volume::new(Some(0.386), Some(true))));
        // 静音状态下再动标量：屏上还是「静音」，不重绘
        assert!(!w.volume_changed(Volume::new(Some(0.5), Some(true))));
    }

    #[test]
    fn 电量三态触发重绘() {
        let mut w = ChangeWatch::new();
        assert!(w.power_changed(battery(82, false)));
        assert!(!w.power_changed(battery(82, false)));
        // 百分比变了
        assert!(w.power_changed(battery(81, false)));
        // 充电位变了（屏上多一个闪电 + 状态词变「充电中」）
        assert!(w.power_changed(battery(81, true)));
        assert!(!w.power_changed(battery(81, true)));
        // 没电池时屏上写「外接电源 / 未接电源」，这个变化必须触发
        let mut w3 = ChangeWatch::new();
        assert!(w3.power_changed(PowerView::NoBattery { ac: Some(true) }));
        assert!(!w3.power_changed(PowerView::NoBattery { ac: Some(true) }));
        assert!(w3.power_changed(PowerView::NoBattery { ac: Some(false) }));
        // 从有电池掉到读不到
        assert!(w3.power_changed(battery(50, false)));
        assert!(w3.power_changed(PowerView::Unreadable));
        assert!(!w3.power_changed(PowerView::Unreadable));
    }

    #[test]
    fn wifi_三态只有一处映射() {
        // 有网卡且 up → 连；有网卡没 up → 断；没有网卡 → —（台式机不该显示「断」）
        assert_eq!(Wifi::from_adapter(true, true), Wifi::Connected);
        assert_eq!(Wifi::from_adapter(true, false), Wifi::Disconnected);
        assert_eq!(Wifi::from_adapter(false, false), Wifi::Unknown);
        assert_eq!(
            Wifi::from_adapter(false, true),
            Wifi::Unknown,
            "没网卡时 up 位无意义"
        );
        assert_eq!(Wifi::Connected.text(), "连");
        assert_eq!(Wifi::Disconnected.text(), "断");
        assert_eq!(Wifi::Unknown.text(), "—");
        // 三个读数互不相同（降级值不许和真值撞车）
        let all = [Wifi::Connected, Wifi::Disconnected, Wifi::Unknown];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.text(), b.text());
            }
        }
        assert_eq!(Wifi::Unknown.label(), "Wi-Fi");
    }
}
