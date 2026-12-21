//! 顶栏读数的**系统侧快照**：把「此刻系统说电量 / 音量 / 无线是什么」落成一行。
//!
//! 为什么和 `readout` 分成两个模块：那是**屏上**那一侧（顶栏自己说它画了什么），这是
//! **系统**那一侧（`GetSystemPowerStatus` / Core Audio / `GetAdaptersAddresses` 说实际是什么）。
//! A–D ④ 要的是这两侧在同一时刻对上；只有屏上那份落盘时，判定必须在真机上跑 —— 因为系统
//! 那一半只能现场读。这份行补上的正是这一半：拍一次快照落一行，判定就能在任意机器上
//! （含 Linux CI）重算一遍。
//!
//! 与 `system_media` 同三条口径：
//!
//! 1. **行格式固定、严校验**：五段不多不少、五键各一次；多一个键、少一个键、值不认识 ——
//!    整条作废。宁可判「未核实」，不拿猜出来的值当真。
//! 2. **读不到就是 `?`**：不写 0、不写空。`?` 在判定侧就是「这一路没有可对的值」。
//! 3. **三态各自成词**：`no-battery`（无电池，屏上应画 `—`）不等于 `0`；
//!    `no-adapter`（没有无线网卡，屏上应画 `—`）不等于 `down`。这两条正是 A–D ④
//!    「台式机写 — 而不是断」的落点。

use std::io::Write;
use std::path::Path;

use crate::status::{Power as StatusPower, Wifi as StatusWifi};

/// 「这一路读不到」的占位。
pub const UNKNOWN: &str = "?";

/// 电量那一侧的三态。与判定侧 `SystemBattery` 一一对应：`NoBattery` → 屏上应画 `—`，
/// `Percent` → 屏上应是同一个数（容差 1 pp），`Unknown` → 没有可对的值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    /// 系统没给可用百分比：没有电池，或 `BatteryLifePercent == 255`（未知）。
    NoBattery,
    /// 有电池，0–100。
    Percent(u8),
    /// 这一路读不到（API 调用失败）。
    Unknown,
}

impl Power {
    /// 线上的那个词。
    pub fn word(self) -> String {
        match self {
            Self::NoBattery => "no-battery".to_string(),
            Self::Percent(p) => p.min(100).to_string(),
            Self::Unknown => UNKNOWN.to_string(),
        }
    }

    /// 词 → 三态。只认自己写出去的写法：`NoBattery`、`101`、`+61` 全部作废。
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "no-battery" => Some(Self::NoBattery),
            UNKNOWN => Some(Self::Unknown),
            w => {
                if w.is_empty() || !w.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let v: u8 = w.parse().ok()?;
                (v <= 100).then_some(Self::Percent(v))
            }
        }
    }

    /// `isle_win32::sysstat::power_reading` 的结果 → 三态。
    ///
    /// `None`（连结构体都没读到）是 [`Power::Unknown`]；读到了但 `percent` 是 `None`
    /// （无电池 / 系统报 255）是 [`Power::NoBattery`] —— 这两件事在判定侧结论不同：
    /// 前者没有可对的值，后者要求屏上必须画 `—`。
    pub fn from_status(power: Option<&StatusPower>) -> Self {
        match power {
            None => Self::Unknown,
            Some(p) => match p.percent {
                None => Self::NoBattery,
                Some(v) => Self::Percent(v.min(100)),
            },
        }
    }

    /// 判定用的百分比：只有 [`Power::Percent`] 有。
    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Percent(p) => Some(p),
            Self::NoBattery | Self::Unknown => None,
        }
    }
}

/// 无线那一侧的四态。判定侧只有「没网卡 / down / up」三态，第四态
/// [`Wifi::Unknown`] 表示枚举本身失败 —— 那时连「有没有网卡」都不知道，不能判。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wifi {
    /// 一块 `IF_TYPE_IEEE80211` 网卡都没有 → 屏上应画 `—`
    NoAdapter,
    /// 有无线网卡，但没有一块是 up 的 → 屏上应画「断」
    Down,
    /// 至少一块 up → 屏上应画「连」
    Up,
    /// 枚举失败，不知道有没有网卡
    Unknown,
}

impl Wifi {
    /// 线上的那个词。
    pub fn word(self) -> &'static str {
        match self {
            Self::NoAdapter => "no-adapter",
            Self::Down => "down",
            Self::Up => "up",
            Self::Unknown => UNKNOWN,
        }
    }

    /// 词 → 四态。
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "no-adapter" => Some(Self::NoAdapter),
            "down" => Some(Self::Down),
            "up" => Some(Self::Up),
            UNKNOWN => Some(Self::Unknown),
            _ => None,
        }
    }

    /// 适配器探测结果 → 四态。`None` = 枚举失败；`Some((found, up))` 是
    /// `GetAdaptersAddresses` 里 `IF_TYPE_IEEE80211` 那几块的情况。
    ///
    /// 这个入口比 [`StatusWifi`] 多留了「一个无线网卡都没有」这一态：产品画 `—` 时
    /// 分不清是没网卡还是没读到，而 ④ 的判据恰恰要求分清（台式机画 `—` 对，画「断」错）。
    pub fn from_probe(probe: Option<(bool, bool)>) -> Self {
        match probe {
            None => Self::Unknown,
            Some((true, true)) => Self::Up,
            Some((true, false)) => Self::Down,
            Some((false, _)) => Self::NoAdapter,
        }
    }

    /// 产品那一侧的三态（`isle_core::status::Wifi`）→ 四态。没有网卡与读不到都落在
    /// [`Wifi::Unknown`] —— 产品本来就分不清，这里不替它猜。
    pub fn from_status(wifi: StatusWifi) -> Self {
        match wifi {
            StatusWifi::Connected => Self::Up,
            StatusWifi::Disconnected => Self::Down,
            StatusWifi::Unknown => Self::Unknown,
        }
    }
}

/// 一次系统侧读数快照。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapshot {
    /// 拍这一下的时刻（毫秒）。与 `readout` 那一侧同一时钟源（`GetTickCount64`）。
    pub taken_ms: u64,
    /// 电量
    pub power: Power,
    /// 系统主音量 0–100；`None` = 读不到
    pub volume: Option<u8>,
    /// 无线
    pub wifi: Wifi,
    /// 本机内存占用百分比 0–100，一位小数；`None` = 读不到
    pub mem_percent: Option<f64>,
}

impl Snapshot {
    /// 拼一个快照。音量超过 100 夹到 100；内存里的 `NaN` / 无穷 / 越界一律当读不到，
    /// 有效值只留一位小数 —— 判定侧容差是 3 pp，写 7 位小数只会让两份文件看起来不一样。
    pub fn new(
        taken_ms: u64,
        power: Power,
        volume: Option<u8>,
        wifi: Wifi,
        mem_percent: Option<f64>,
    ) -> Self {
        Self {
            taken_ms,
            power,
            volume: volume.map(|v| v.min(100)),
            wifi,
            mem_percent: mem_percent.and_then(|v| {
                if v.is_finite() && (0.0..=100.0).contains(&v) {
                    Some((v * 10.0).round() / 10.0)
                } else {
                    None
                }
            }),
        }
    }
}

/// 一行文本：
/// `t=<ms>\tpower=<no-battery|0..100|?>\tvolume=<0..100|?>\twifi=<no-adapter|down|up|?>\tmem=<0..100.0|?>`
pub fn line(s: &Snapshot) -> String {
    format!(
        "t={}\tpower={}\tvolume={}\twifi={}\tmem={}\n",
        s.taken_ms,
        s.power.word(),
        match s.volume {
            Some(v) => v.to_string(),
            None => UNKNOWN.to_string(),
        },
        s.wifi.word(),
        match s.mem_percent {
            Some(v) => format!("{v:.1}"),
            None => UNKNOWN.to_string(),
        },
    )
}

/// 解析一行。五键各一次、值不许空 —— 任一不符返回 `None`。
pub fn parse_line(raw: &str) -> Option<Snapshot> {
    let raw = raw.trim_end_matches('\n');
    if raw.is_empty() {
        return None;
    }
    let mut taken_ms: Option<u64> = None;
    let mut power: Option<Power> = None;
    let mut volume: Option<Option<u8>> = None;
    let mut wifi: Option<Wifi> = None;
    let mut mem: Option<Option<f64>> = None;

    for field in raw.split('\t') {
        let (key, value) = field.split_once('=')?;
        if value.is_empty() {
            return None;
        }
        match key {
            "t" => {
                if taken_ms.is_some() {
                    return None;
                }
                taken_ms = Some(value.parse().ok()?);
            }
            "power" => {
                if power.is_some() {
                    return None;
                }
                power = Some(Power::from_word(value)?);
            }
            "volume" => {
                if volume.is_some() {
                    return None;
                }
                volume = Some(percent_word(value)?);
            }
            "wifi" => {
                if wifi.is_some() {
                    return None;
                }
                wifi = Some(Wifi::from_word(value)?);
            }
            "mem" => {
                if mem.is_some() {
                    return None;
                }
                mem = Some(mem_word(value)?);
            }
            _ => return None,
        }
    }

    Some(Snapshot {
        taken_ms: taken_ms?,
        power: power?,
        volume: volume?,
        wifi: wifi?,
        mem_percent: mem?,
    })
}

/// 百分比那几个词：`?` → `None`；0–100 的纯数字 → `Some`。
fn percent_word(value: &str) -> Option<Option<u8>> {
    if value == UNKNOWN {
        return Some(None);
    }
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: u8 = value.parse().ok()?;
    (v <= 100).then_some(Some(v))
}

/// 内存那几个词：`?` → `None`；有限且 0–100 → `Some`。超一位小数的写法照收
/// （写入侧已归一位；读入侧不因位数不同把整条作废）。
fn mem_word(value: &str) -> Option<Option<f64>> {
    if value == UNKNOWN {
        return Some(None);
    }
    let v: f64 = value.parse().ok()?;
    (v.is_finite() && (0.0..=100.0).contains(&v)).then_some(Some(v))
}

/// 整段文件内容里的全部完整行，按文件顺序（坏行、末尾半行一律丢弃）。
pub fn entries(text: &str) -> Vec<Snapshot> {
    text.lines().filter_map(parse_line).collect()
}

/// 整段文件内容里的最后一条完整行。
pub fn last(text: &str) -> Option<Snapshot> {
    entries(text).pop()
}

/// 追加一行（create + append）。父目录不建 —— 路径写错要当场报错，不替它猜。
pub fn append(path: &Path, s: &Snapshot) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line(s).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Snapshot {
        Snapshot::new(1_700, Power::Percent(61), Some(10), Wifi::Up, Some(42.66))
    }

    #[test]
    fn 往返一字不差() {
        let s = sample();
        let back = parse_line(&line(&s)).expect("应可解");
        // 内存写入侧归一位小数
        assert_eq!(
            back,
            Snapshot {
                mem_percent: Some(42.7),
                ..s
            }
        );
    }

    #[test]
    fn 无电池与无网卡各成一词_不写成零() {
        let s = Snapshot::new(9, Power::NoBattery, None, Wifi::NoAdapter, None);
        let l = line(&s);
        assert!(l.contains("power=no-battery"), "{l}");
        assert!(l.contains("wifi=no-adapter"), "{l}");
        assert!(l.contains("volume=?"), "{l}");
        assert!(l.contains("mem=?"), "{l}");
        assert_eq!(parse_line(&l), Some(s));
    }

    #[test]
    fn 电量的零与无电池不是一回事() {
        let zero = Snapshot::new(1, Power::Percent(0), Some(0), Wifi::Down, Some(0.0));
        let none = Snapshot::new(1, Power::NoBattery, None, Wifi::Down, None);
        assert_ne!(line(&zero), line(&none));
        assert_eq!(parse_line(&line(&zero)).unwrap().power, Power::Percent(0));
        assert_eq!(parse_line(&line(&none)).unwrap().power, Power::NoBattery);
    }

    #[test]
    fn 五段少一段多一段都作废() {
        let whole = line(&sample());
        let fields: Vec<&str> = whole.trim_end().split('\t').collect();
        let short = fields[..4].join("\t");
        assert_eq!(parse_line(&short), None);
        let mut long = fields.clone();
        long.push("extra=1");
        assert_eq!(parse_line(&long.join("\t")), None);
    }

    #[test]
    fn 重复键作废() {
        let text = "t=1\tt=2\tpower=61\tvolume=10\twifi=up\tmem=42.7\n";
        assert_eq!(parse_line(text), None);
    }

    #[test]
    fn 值不认识整条作废() {
        for (key, bad) in [
            ("power", "NoBattery"),
            ("power", "101"),
            ("power", "+61"),
            ("volume", "101"),
            ("volume", "1.5"),
            ("wifi", "connected"),
            ("wifi", "连"),
            ("mem", "101"),
            ("mem", "-1"),
            ("mem", "NaN"),
            ("t", "abc"),
        ] {
            let good = [
                ("t", "1"),
                ("power", "61"),
                ("volume", "10"),
                ("wifi", "up"),
                ("mem", "42.7"),
            ];
            let text = good
                .iter()
                .map(|(k, v)| format!("{}={}", k, if *k == key { bad } else { v }))
                .collect::<Vec<_>>()
                .join("\t");
            assert_eq!(parse_line(&text), None, "{key}={bad}");
        }
    }

    #[test]
    fn 产品三态映射不替它猜没网卡() {
        assert_eq!(Wifi::from_status(StatusWifi::Connected), Wifi::Up);
        assert_eq!(Wifi::from_status(StatusWifi::Disconnected), Wifi::Down);
        assert_eq!(Wifi::from_status(StatusWifi::Unknown), Wifi::Unknown);
    }

    #[test]
    fn 适配器探测能分出没网卡() {
        assert_eq!(Wifi::from_probe(Some((true, true))), Wifi::Up);
        assert_eq!(Wifi::from_probe(Some((true, false))), Wifi::Down);
        assert_eq!(Wifi::from_probe(Some((false, false))), Wifi::NoAdapter);
        assert_eq!(Wifi::from_probe(Some((false, true))), Wifi::NoAdapter);
        assert_eq!(Wifi::from_probe(None), Wifi::Unknown);
    }

    #[test]
    fn 电量读不到与无电池分开() {
        assert_eq!(Power::from_status(None), Power::Unknown);
        assert_eq!(
            Power::from_status(Some(&StatusPower {
                percent: None,
                ac: Some(true),
                charging: false,
            })),
            Power::NoBattery
        );
        assert_eq!(
            Power::from_status(Some(&StatusPower {
                percent: Some(61),
                ac: Some(false),
                charging: false,
            })),
            Power::Percent(61)
        );
    }

    #[test]
    fn 写入侧夹住坏数() {
        let s = Snapshot::new(0, Power::Percent(200), Some(150), Wifi::Down, Some(130.0));
        // 200 不在 u8 之外，但构造器不管这个 —— 出词时才归到 100
        assert_eq!(s.power.word(), "100");
        assert_eq!(s.volume, Some(100));
        assert_eq!(s.mem_percent, None, "超 100 的内存当读不到");
        assert_eq!(
            Snapshot::new(0, Power::Unknown, None, Wifi::Up, Some(f64::NAN)).mem_percent,
            None
        );
    }

    #[test]
    fn 末尾半行不算一条() {
        let text = format!("{}{}", line(&sample()), "t=2\tpower=");
        assert_eq!(entries(&text).len(), 1);
    }

    #[test]
    fn 最后一行是最后一条完整行() {
        let mut text = line(&sample());
        let mut second = sample();
        second.taken_ms = 9_999;
        second.wifi = Wifi::Down;
        text.push_str(&line(&second));
        assert_eq!(last(&text).unwrap().taken_ms, 9_999);
        assert_eq!(last(&text).unwrap().wifi, Wifi::Down);
    }

    #[test]
    fn 追加到真文件后能读回() {
        let dir = std::env::temp_dir().join(format!(
            "isle-system-readout-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let path = dir.join("system-readout.log");
        append(&path, &sample()).expect("第一次写");
        let mut second = sample();
        second.taken_ms = 42;
        append(&path, &second).expect("第二次写");
        let text = std::fs::read_to_string(&path).expect("读回");
        assert_eq!(entries(&text).len(), 2);
        assert_eq!(last(&text).unwrap().taken_ms, 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
