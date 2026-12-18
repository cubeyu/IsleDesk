//! 系统控制段的读数口径：蓝牙四态、屏亮度五档、CPU / 内存占用与速率文本。
//!
//! 这一层是**纯逻辑**：一行 Win32 都不碰，Linux 上 `cargo test` 就能把每条判据钉住。
//! 真正取数的 `GetSystemTimes` / `GlobalMemoryStatusEx` / 显示器亮度 /
//! 蓝牙收音机枚举都在 `isle-win32`（接线是下一批的事），那边只负责
//! 「取到原始值 → 填这里的入参 → 调这里」。
//!
//! 口径三条，与 [`crate::status`] 一致：
//!
//! - **读不到就是读不到**：一律 `None` / `Unknown` / `—`，不拿 0、不拿 100 顶上；
//! - **越界不夹取**：算出 >100% 或 <0% 的 CPU 占用直接给 `None` —— 宁可显示 `—`，
//!   也不画一个 100% 的假峰；亮度读数 >100 同样按读不到处理；
//! - **没有硬件就不画**：[`Bluetooth::Absent`] 的语义是「屏上不出现蓝牙」，
//!   不是「灰掉的蓝牙图标假装有硬件」。
//!
//! 与既有模块的边界：电量 / 音量 / Wi-Fi 的口径在 [`crate::status`]（那边一行不动，
//! 本模块不重写也不复制）；[`crate::textfit::format_bytes`] 说的是「文件有多大」，
//! 与这里的「每秒多少」不是一件事（档位、单位都不一样），不要合并。
//!
//! # 判据表
//!
//! ## 1. 蓝牙四态 [`bluetooth_from`]
//!
//! | `found` | `enabled` | `connected` | 结果 | 屏上一字 |
//! |---|---|---|---|---|
//! | `false` | 任意 | 任意 | [`Bluetooth::Absent`] | 不画（`—`） |
//! | `true` | `false` | 任意 | [`Bluetooth::Off`] | `关` |
//! | `true` | `true` | `Some(n)` | [`Bluetooth::On { connected: n }`] | `n` 台则写数字，`n == 0` 写 `开` |
//! | `true` | `true` | `None` | [`Bluetooth::Unknown`] | `—`（枚举失败，不猜 0） |
//!
//! ## 2. 屏亮度五档 [`Brightness::level`]
//!
//! | `percent` | `level()` | 屏上 |
//! |---|---|---|
//! | `Some(0)` | `Some(0)` | `0%` |
//! | `Some(1..=25)` | `Some(1)` | `n%` |
//! | `Some(26..=50)` | `Some(2)` | `n%` |
//! | `Some(51..=75)` | `Some(3)` | `n%` |
//! | `Some(76..=100)` | `Some(4)` | `n%` |
//! | `Some(101..=255)` | `None` | `—`（越界读数，不夹成 100） |
//! | `None` | `None` | `—`（外接屏常常读不到） |
//!
//! ## 3. CPU [`cpu_percent`] / 内存 [`mem_percent`] / 速率 [`rate_text`]
//!
//! | 入参 | 结果 |
//! |---|---|
//! | CPU 两次采样差值 `total == 0`（采样太近 / 计数器回绕） | `None` |
//! | CPU `idle` 增量大于 `kernel + user` 增量（闲置时间比总时间还多） | `None` |
//! | CPU 其余情况 | `Some(busy / total × 100)`，`0.0..=100.0` |
//! | 内存 `total == 0` | `None` |
//! | 内存 `avail > total` | `None` |
//! | 内存其余情况 | `Some((total − avail) / total × 100)` |
//! | 速率 `< 1024` | 整数 `B/s`（`1023 B/s`） |
//! | 速率 `1024..1048575` | 一位小数 `KB/s`（`1.0 KB/s`） |
//! | 速率 `1048576..` | 一位小数 `MB/s`，`≥ 1 GiB/s` 走 `GB/s` |

/// 蓝牙四态。
///
/// 只有三态是不够的：「没有蓝牙硬件」和「有硬件但关着」在屏上是两件事 ——
/// 前者不该出现蓝牙（`Absent`），后者要写「关」（`Off`）。另外「开着但没连设备」
/// 与「开着、连了几台数不出来」也必须分开（`On { 0 }` vs `Unknown`），不能把
/// 枚举失败当成 0 台。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bluetooth {
    /// 没有蓝牙硬件。屏上**不画**蓝牙，写 `—`。
    Absent,
    /// 有硬件，收音机是关的。
    Off,
    /// 有硬件、开着。`connected` 是已连接设备数，**`0` 合法**（开着但没连设备）。
    On {
        /// 已连接设备数。`0` = 开着但一台没连。
        connected: u32,
    },
    /// 有硬件、开着，但设备数枚举失败 —— 不猜 0。
    Unknown,
}

/// 「有没有硬件 / 开没开 / 连了几台」→ 四态。判据表见模块文档第 1 节。
///
/// `connected` 只在 `found && enabled` 时才有意义；前两种情况下传什么都一样。
pub fn bluetooth_from(found: bool, enabled: bool, connected: Option<u32>) -> Bluetooth {
    match (found, enabled, connected) {
        (false, _, _) => Bluetooth::Absent,
        (true, false, _) => Bluetooth::Off,
        (true, true, Some(n)) => Bluetooth::On { connected: n },
        (true, true, None) => Bluetooth::Unknown,
    }
}

impl Bluetooth {
    /// 顶栏读数：`On { 2 }` → `2`、`On { 0 }` → `开`、`Off` → `关`、
    /// `Absent` / `Unknown` → `—`。有设备时是数字，所以返回 `String`。
    pub fn text(&self) -> String {
        match self {
            Self::On { connected: 0 } => "开".to_string(),
            Self::On { connected: n } => n.to_string(),
            Self::Off => "关".to_string(),
            Self::Absent | Self::Unknown => "—".to_string(),
        }
    }

    /// 固定小字标签（与 [`crate::status::Wifi::label`] 同一写法）。
    pub fn label(&self) -> &'static str {
        "蓝牙"
    }

    /// 屏上该不该出现蓝牙。`Absent` 为 `false` —— 没有硬件就不画，不画灰图标。
    pub fn draws(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// 屏亮度读数（显示器背光百分比）。
///
/// **不是** `isle-appearance` 的昼夜亮度曲线，也不是玻璃的 alpha：这里只有
/// 「背光现在百分之几」，来自显示器的亮度接口。字段是 `Option<u8>` 而不是 `u8`，
/// 就是为了让「读不到」在类型上跑不掉 —— 外接屏/部分面板读不到亮度，读不到写 `—`，
/// 不许当 100%。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Brightness {
    /// 背光百分比。`None` = 读不到。
    pub percent: Option<u8>,
}

impl Brightness {
    /// 从原始百分比构造（`None` = 读不到）。
    pub fn new(percent: Option<u8>) -> Self {
        Self { percent }
    }

    /// 五档：`0` / `1..=25` / `26..=50` / `51..=75` / `76..=100` → `0..=4`。
    ///
    /// `None` 与越界读数（`> 100`）都给 `None`：档位是给图标用的，
    /// 拿不准宁可不画，也不夹到最高档。
    pub fn level(&self) -> Option<u8> {
        match self.percent? {
            0 => Some(0),
            1..=25 => Some(1),
            26..=50 => Some(2),
            51..=75 => Some(3),
            76..=100 => Some(4),
            _ => None,
        }
    }

    /// 读数文本：`Some(42)` → `42%`，`None` / 越界 → `—`。
    pub fn text(&self) -> String {
        match self.percent {
            Some(p) if p <= 100 => crate::textfit::format_percent(p),
            _ => "—".to_string(),
        }
    }
}

/// `GetSystemTimes` 的三个累加计数（单位 100 ns），**原样**搬过来、不做任何预处理。
///
/// 字段名照 Win32 结构体：`idle` = 空闲、`kernel` = 内核（含空闲，Windows 的口径）、
/// `user` = 用户。占用的算法在 [`cpu_percent`]，于是「两次采样之间到底忙了多久」
/// 在 Linux 上也能单测。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    /// 空闲时间。
    pub idle: u64,
    /// 内核时间（Windows 口径**包含**空闲）。
    pub kernel: u64,
    /// 用户时间。
    pub user: u64,
}

/// 两次采样 → CPU 占用百分比（`0.0..=100.0`）。
///
/// 口径：`busy = (Δkernel + Δuser) − Δidle`、`total = Δkernel + Δuser`，
/// 结果 `busy / total × 100`。三个增量都用饱和减法，计数器比上次小（回绕 /
/// 采样顺序反了）会塌成 0，`total == 0` 直接给 `None`。
///
/// **越界不夹取**：`idle` 增量比 `kernel + user` 增量还多（部分虚拟化环境下真的会）
/// 时 `busy` 为负，给 `None` —— 屏上写 `—`，不写 `0%`，更不夹成 `100%`。
/// 两次采样太近也是 `None`：那点差值除出来的是噪声，不是读数。
pub fn cpu_percent(prev: CpuTimes, cur: CpuTimes) -> Option<f64> {
    let dk = cur.kernel.saturating_sub(prev.kernel);
    let du = cur.user.saturating_sub(prev.user);
    let didle = cur.idle.saturating_sub(prev.idle);
    let total = dk.saturating_add(du);
    if total == 0 {
        return None;
    }
    let busy = i128::from(total) - i128::from(didle);
    let pct = busy as f64 / total as f64 * 100.0;
    if !(0.0..=100.0).contains(&pct) {
        return None;
    }
    Some(pct)
}

/// 内存占用百分比：`(total − avail) / total × 100`。
///
/// `total == 0`（取数失败）与 `avail > total`（两个计数器不是同一时刻采的）
/// 都给 `None` —— 前者会除零，后者会算出负数，都不许显示成 `0%`。
pub fn mem_percent(avail_bytes: u64, total_bytes: u64) -> Option<f64> {
    if total_bytes == 0 || avail_bytes > total_bytes {
        return None;
    }
    let used = total_bytes - avail_bytes;
    Some(used as f64 / total_bytes as f64 * 100.0)
}

/// 速率文本：1024 进制，`< 1024` 用整数 `B/s`，其余一位小数 `KB/s` / `MB/s` / `GB/s`。
///
/// `1023 → "1023 B/s"`、`1024 → "1.0 KB/s"`、`1048575 → "1024.0 KB/s"`、
/// `1048576 → "1.0 MB/s"`。
///
/// 注意 `1048575` 那条：`1048575 / 1024 = 1023.999`，四舍五入到一位小数就是
/// `1024.0 KB/s` —— **不跳到 `MB/s`**，因为档位看的是原始字节数有没有到 `1048576`。
/// 这是刻意的：让「档位」和「数值」各自可解释，而不是为了好看再补一次进位。
///
/// 没有 TB 档：`≥ 1 TiB/s` 会显示成 `1024.0 GB/s` 以上，网卡到不了那个量级；
/// 真要显示 TB 时另开一段，别在这里加分支猜。
pub fn rate_text(bytes_per_sec: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes_per_sec as f64;
    if bytes_per_sec < 1024 {
        format!("{bytes_per_sec} B/s")
    } else if b < MIB {
        format!("{:.1} KB/s", b / KIB)
    } else if b < GIB {
        format!("{:.1} MB/s", b / MIB)
    } else {
        format!("{:.1} GB/s", b / GIB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(idle: u64, kernel: u64, user: u64) -> CpuTimes {
        CpuTimes { idle, kernel, user }
    }

    #[test]
    fn 蓝牙四态判据逐行() {
        // 没有硬件 → Absent（`enabled` / `connected` 传什么都不改变结论）
        assert_eq!(bluetooth_from(false, false, None), Bluetooth::Absent);
        assert_eq!(bluetooth_from(false, true, Some(2)), Bluetooth::Absent);
        assert_eq!(bluetooth_from(false, false, Some(0)), Bluetooth::Absent);

        // 有硬件、关着 → Off（设备数无意义，不许因为「连过 1 台」就写成 On）
        assert_eq!(bluetooth_from(true, false, Some(1)), Bluetooth::Off);
        assert_eq!(bluetooth_from(true, false, None), Bluetooth::Off);

        // 有硬件、开着、数得出 → On（0 台合法）
        assert_eq!(
            bluetooth_from(true, true, Some(2)),
            Bluetooth::On { connected: 2 }
        );
        assert_eq!(
            bluetooth_from(true, true, Some(0)),
            Bluetooth::On { connected: 0 }
        );

        // 有硬件、开着、数不出 → Unknown（不许猜 0 台）
        assert_eq!(bluetooth_from(true, true, None), Bluetooth::Unknown);
        assert_ne!(
            bluetooth_from(true, true, None),
            Bluetooth::On { connected: 0 }
        );
    }

    #[test]
    fn 蓝牙文本与是否有硬件() {
        assert_eq!(Bluetooth::On { connected: 2 }.text(), "2");
        assert_eq!(Bluetooth::On { connected: 0 }.text(), "开");
        assert_eq!(Bluetooth::Off.text(), "关");
        assert_eq!(Bluetooth::Absent.text(), "—");
        assert_eq!(Bluetooth::Unknown.text(), "—");

        // 「开着没连」与「关着」在屏上必须不一样
        assert_ne!(Bluetooth::On { connected: 0 }.text(), Bluetooth::Off.text());
        // Unknown 与 Absent 同写 `—`，但 Absent 不画、Unknown 要画
        assert_eq!(Bluetooth::Unknown.text(), Bluetooth::Absent.text());
        assert!(Bluetooth::Unknown.draws());
        assert!(!Bluetooth::Absent.draws());
        assert!(Bluetooth::Off.draws());
        assert!(Bluetooth::On { connected: 0 }.draws());

        assert_eq!(Bluetooth::On { connected: 3 }.label(), "蓝牙");
        assert_eq!(Bluetooth::Absent.label(), "蓝牙");
    }

    #[test]
    fn 亮度五档边界逐行() {
        // 0 单独一档：背光关掉不该和 1% 同级
        assert_eq!(Brightness::new(Some(0)).level(), Some(0));
        // 1..=25
        assert_eq!(Brightness::new(Some(1)).level(), Some(1));
        assert_eq!(Brightness::new(Some(25)).level(), Some(1));
        // 26..=50
        assert_eq!(Brightness::new(Some(26)).level(), Some(2));
        assert_eq!(Brightness::new(Some(50)).level(), Some(2));
        // 51..=75
        assert_eq!(Brightness::new(Some(51)).level(), Some(3));
        assert_eq!(Brightness::new(Some(75)).level(), Some(3));
        // 76..=100
        assert_eq!(Brightness::new(Some(76)).level(), Some(4));
        assert_eq!(Brightness::new(Some(100)).level(), Some(4));
        // 越界读数按读不到处理（255 = 取数字段的常见「无效」值），不夹到 4 档
        assert_eq!(Brightness::new(Some(101)).level(), None);
        assert_eq!(Brightness::new(Some(255)).level(), None);
        // 读不到
        assert_eq!(Brightness::new(None).level(), None);
        assert_eq!(Brightness::default().level(), None);
    }

    #[test]
    fn 亮度文本() {
        assert_eq!(Brightness::new(Some(42)).text(), "42%");
        assert_eq!(Brightness::new(Some(0)).text(), "0%");
        assert_eq!(Brightness::new(Some(100)).text(), "100%");
        // 越界与读不到都写 `—`，不写 `255%`
        assert_eq!(Brightness::new(Some(255)).text(), "—");
        assert_eq!(Brightness::new(None).text(), "—");
    }

    #[test]
    fn 亮度档位与文本的降级值互不相同() {
        // 读不到的文本不能和任何一个真读数撞（0% 也是真读数）
        assert_ne!(
            Brightness::new(None).text(),
            Brightness::new(Some(0)).text()
        );
        // 五档的档号必须严格递增
        let levels: Vec<u8> = [0, 1, 25, 26, 50, 51, 75, 76, 100]
            .iter()
            .filter_map(|p| Brightness::new(Some(*p)).level())
            .collect();
        assert_eq!(levels, vec![0, 1, 1, 2, 2, 3, 3, 4, 4]);
    }

    #[test]
    fn cpu_两次采样之商() {
        // 100 个单位里忙 50 → 50%
        assert_eq!(
            cpu_percent(cpu(100, 200, 100), cpu(150, 250, 150)),
            Some(50.0)
        );
        // 空转：idle 增量 = total 增量 → 0%
        assert_eq!(cpu_percent(cpu(0, 0, 0), cpu(100, 100, 0)), Some(0.0));
        // 满负荷：idle 没动 → 100%（这是真读数，不是夹取）
        assert_eq!(cpu_percent(cpu(0, 0, 0), cpu(0, 100, 0)), Some(100.0));
    }

    #[test]
    fn cpu_读不到与越界的四种情况都是_none() {
        // 两次采样完全相同 → total == 0（采样太近）
        assert_eq!(cpu_percent(cpu(500, 900, 400), cpu(500, 900, 400)), None);
        // 全零 → total == 0
        assert_eq!(cpu_percent(cpu(0, 0, 0), cpu(0, 0, 0)), None);
        // 计数器回绕：cur 比 prev 小 → 三个增量都塌成 0 → total == 0
        assert_eq!(cpu_percent(cpu(900, 800, 700), cpu(100, 200, 300)), None);
        // idle 增量大于 kernel + user 增量 → busy 为负 → None（不给 0%，更不夹成 100%）
        assert_eq!(cpu_percent(cpu(0, 0, 0), cpu(1000, 100, 100)), None);
        // 只差一点点也是负：200 总量里 idle 涨了 201
        assert_eq!(cpu_percent(cpu(0, 0, 0), cpu(201, 100, 100)), None);
    }

    #[test]
    fn 内存百分比与两种读不到() {
        assert_eq!(mem_percent(8 << 30, 16 << 30), Some(50.0));
        assert_eq!(mem_percent(0, 16 << 30), Some(100.0));
        assert_eq!(mem_percent(16 << 30, 16 << 30), Some(0.0));
        // total == 0（取数失败）→ None，不是 0%
        assert_eq!(mem_percent(0, 0), None);
        assert_eq!(mem_percent(1024, 0), None);
        // avail > total（两个计数器不是同一时刻的）→ None，不是负数
        assert_eq!(mem_percent(17 << 30, 16 << 30), None);
        assert_eq!(mem_percent(101, 100), None);
    }

    #[test]
    fn 速率四档与边界() {
        assert_eq!(rate_text(0), "0 B/s");
        assert_eq!(rate_text(1023), "1023 B/s");
        assert_eq!(rate_text(1024), "1.0 KB/s");
        // 1048575 还没到 1 MB，四舍五入成 1024.0 KB/s（不跳档，见函数文档）
        assert_eq!(rate_text(1048575), "1024.0 KB/s");
        assert_eq!(rate_text(1048576), "1.0 MB/s");
        // 一位小数
        assert_eq!(rate_text(1536), "1.5 KB/s");
        assert_eq!(rate_text(1_572_864), "1.5 MB/s");
        assert_eq!(rate_text(5_368_709_120), "5.0 GB/s");
        // 边界两侧不能同档
        assert!(rate_text(1023).ends_with(" B/s"));
        assert!(rate_text(1024).ends_with(" KB/s"));
        assert!(rate_text(1048575).ends_with(" KB/s"));
        assert!(rate_text(1048576).ends_with(" MB/s"));
    }
}
