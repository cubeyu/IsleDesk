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

//! ## 4. 采样节拍 [`Sampler::tick`]
//!
//! `cpu_percent` 只算「两个样本之间」，谁管「该隔多久采一次」是 [`Sampler`] 的事。
//! 节拍给早了算出来的是噪声，节拍被重复触发时**基线不许被推着走**。
//!
//! | 情况 | 返回 | 基线 |
//! |---|---|---|
//! | 首采（还没有基线） | `None` | 记下本次样本 |
//! | `now − last < interval / 2`（抖动期重复采样） | `None` | **不动** |
//! | `Δtotal == 0`（同一对计数器 / 计数器没走） | `None` | **不动** |
//! | `now` 倒退（时钟回拨） | `None` | 用本次样本重建 |
//! | 正常 | `Some(percent)` | 换成本次样本 |
//!
//! 「首采返回 `None` 而不是 `0.0`」是这一节的重点：把「第一次」当成「空闲」，
//! 顶栏就会在启动后第一个节拍写一个 `0%`，而那是假的 —— 没有前值就只是没有读数。
//! 「`Δtotal == 0` 不动基线」同理：此时换基线，下一次的窗口会从一个错的起点算起，
//! 读数会长时间偏低，而且**测不出来**（数值仍然落在 `0.0..=100.0` 里）。
//!
//! ## 5. 蓝牙探针 → 四态 [`Bluetooth::from_probe`]
//!
//! [`bluetooth_from`] 要三个布尔/可选值，那是「已知有没有硬件、开没开」时的口径；
//! 真去问 Windows 时先拿到的是 [`RadioProbe`] —— 枚举到收音机没有、连了几台，
//! 而**「开没开」这个信息老 API 给不出来**（见下）。
//!
//! | 探针结果 | 四态 | 屏上一字 |
//! |---|---|---|
//! | [`RadioProbe::NoRadio`] | [`Bluetooth::Absent`] | 不画 |
//! | [`RadioProbe::Radio { connected: Some(0) }`] | [`Bluetooth::On { connected: 0 }`] | `开` |
//! | [`RadioProbe::Radio { connected: Some(n) }`]，`n > 0` | [`Bluetooth::On { connected: n }`] | `n` |
//! | [`RadioProbe::Radio { connected: None }`] | [`Bluetooth::Unknown`] | `—`（枚举失败，不猜 0） |
//!
//! **`NoRadio` 映射 `Absent` 而不是 `Off`**，这是本模块仅有的一处「宁可少画」的取舍：
//! `BluetoothFindFirstRadio` 在**蓝牙被关掉时同样枚举不到收音机**（关掉的 radio 不出现在
//! 枚举里），仅凭它分不出「这台机器没有蓝牙硬件」和「有硬件但关着」。映射 `Off` 等于
//! 在屏上写「我们知道它关着」—— 而并不真的知道，那是假话；映射 `Absent` 是不画这一枚，
//! 少画不会说错话。要做对得换 `Windows.Devices.Radios` 的 `Radio.State`（WinRT 异步接口，
//! 属于另一批的事），本层不做。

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

/// 蓝牙探针的原始结果 —— 「枚举到收音机了吗、连了几台」。
///
/// 为什么不是三个入参而是枚举：「没枚举到收音机」与「枚举到但数不出设备数」在
/// 老 API 上是两条完全不同的路径，混成 `(found, connected)` 两个字段会让人以为
/// 可以出现 `found == false && connected == Some(2)` 这种组合。判据表见模块文档第 5 节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioProbe {
    /// `BluetoothFindFirstRadio` 没枚举到收音机。**注意**：蓝牙关着时也走这条（见模块文档第 5 节）。
    NoRadio,
    /// 枚举到了收音机；`connected` 是已连接设备数，`None` = 设备枚举失败。
    Radio {
        /// 已连接设备数。`None` = 枚举失败，**不是** 0 台。
        connected: Option<u32>,
    },
}

impl Bluetooth {
    /// 把探针结果落成四态。判据表见模块文档第 5 节。
    ///
    /// `NoRadio → Absent`：老 API 分不出「没硬件」和「关着」，宁可少画一枚，也不在屏上
    /// 写一个我们并不知道的「关」。
    pub fn from_probe(probe: RadioProbe) -> Self {
        match probe {
            RadioProbe::NoRadio => Self::Absent,
            RadioProbe::Radio { connected: Some(0) } => Self::On { connected: 0 },
            RadioProbe::Radio { connected: Some(n) } => Self::On { connected: n },
            RadioProbe::Radio { connected: None } => Self::Unknown,
        }
    }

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
    let didle = cur.idle.saturating_sub(prev.idle);
    let total = delta_total(prev, cur);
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

/// 两个样本之间「内核 + 用户」走了多少（饱和减法，计数器回绕塌成 0）。
///
/// 只有 `cpu_percent` 与 [`Sampler`] 用：前者拿它当分母，后者拿它判「计数器到底有没有走」。
fn delta_total(prev: CpuTimes, cur: CpuTimes) -> u64 {
    let dk = cur.kernel.saturating_sub(prev.kernel);
    let du = cur.user.saturating_sub(prev.user);
    dk.saturating_add(du)
}

/// CPU 占用采样器：管「两次采样隔多久」与「基线该不该换」。
///
/// [`cpu_percent`] 是纯算术，谁隔多久调它没人管；这个结构体把那件事定死。
/// 判据表见模块文档第 4 节。
///
/// 用法（驱动由调用方负责 —— 本结构体**不**起线程、**不**读时钟，时刻一律从入参进来，
/// 所以 Linux 上能逐毫秒单测）：
///
/// ```ignore
/// let mut sampler = Sampler::new(1000);
/// // 每个节拍（比如 1 s 的定时器）里：
/// if let Some(pct) = sampler.tick(now_ms, read_cpu_times()?) {
///     // pct 才是可信读数；None 表示「这一拍没有读数」，不是 0%
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Sampler {
    interval_ms: u64,
    last: Option<(u64, CpuTimes)>,
}

impl Sampler {
    /// `interval_ms` 是**目标**采样间隔；`0` 合法（每拍都算），不做断言。
    pub fn new(interval_ms: u64) -> Self {
        Self {
            interval_ms,
            last: None,
        }
    }

    /// 目标采样间隔（毫秒）。
    pub fn interval_ms(&self) -> u64 {
        self.interval_ms
    }

    /// 有没有基线（首采之后为 `true`）。
    pub fn has_baseline(&self) -> bool {
        self.last.is_some()
    }

    /// 喂一个新样本：够久了就给 `Some(percent)`，否则 `None`（并把该不该换基线判完）。
    ///
    /// 五条判据见模块文档第 4 节；这里特别说明两条容易写错的：
    ///
    /// - 抖动期（`now − last < interval / 2`）与「计数器没走」（`Δtotal == 0`）**都不换基线**，
    ///   否则窗口会被压到几毫秒、或者从一个错的起点起算；
    /// - 时钟回拨时**重建**基线（不是丢掉基线）：丢掉会让采样器一直停在「首采」状态，
    ///   而重建至少下一拍就能自愈。
    ///
    /// 还有一条边界：`cpu_percent` 因为「空闲比总时间还多」给 `None` 时，本方法**仍然换基线** ——
    /// 那一拍的时间确实过去了，留着旧基线只会让窗口越拉越长。
    pub fn tick(&mut self, now_ms: u64, times: CpuTimes) -> Option<f64> {
        let Some((last_ms, last_times)) = self.last else {
            self.last = Some((now_ms, times));
            return None;
        };
        // 时钟回拨：重建基线，这一拍没有读数
        if now_ms < last_ms {
            self.last = Some((now_ms, times));
            return None;
        }
        // 抖动期重复采样：不动基线
        if now_ms - last_ms < self.interval_ms / 2 {
            return None;
        }
        // 计数器没走（同一对样本 / 计数没变）：不动基线
        if delta_total(last_times, times) == 0 {
            return None;
        }
        let pct = cpu_percent(last_times, times);
        self.last = Some((now_ms, times));
        pct
    }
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

/// 物理显示器句柄表的缓存状态（**纯逻辑，不含句柄**）。
///
/// 顶栏一秒一拍读亮度，而 `GetPhysicalMonitorsFromHMONITOR` + `DestroyPhysicalMonitor`
/// 这一对是 DXVA2 的**枚举**路径：每次都要重新问系统「这块屏背后有几块物理显示器」、
/// 再把句柄逐个归还。取数层因此把句柄表缓存起来 —— 只有状态为脏时才重枚举，
/// 干净时每拍只发一个 `GetMonitorBrightness`。
///
/// 状态转移放在 `isle-core` 而不是取数层，是因为**取数层整体 `#![cfg(windows)]`**：
/// 放那边在 Linux 上一条测试都编不出来。句柄表本身在
/// `isle_win32::sysctl::BrightnessReader` 里。
///
/// 三态而不是一个 `bool dirty`：`Stale { handles }` 记住失效前的句柄数，日志里才能写出
/// 「从 3 块变 1 块」这种事实，而不是只有一句「重新枚举了」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableState {
    /// 还没枚举过
    Unloaded,
    /// 表可用，`handles` 是表里句柄数（**至少 1**，见 [`TableState::loaded`]）
    Loaded { handles: usize },
    /// 需要重枚举；`handles` 是失效前表里的句柄数
    Stale { handles: usize },
}

impl TableState {
    /// 初始态：未加载。
    pub fn new() -> Self {
        Self::Unloaded
    }

    /// 下一拍要不要重新枚举。
    pub fn dirty(&self) -> bool {
        !matches!(self, Self::Loaded { .. })
    }

    /// 枚举结束后的状态。
    ///
    /// **`handles == 0` 不算新鲜**：一块物理显示器都没拿到，说明这一轮枚举没有结果；
    /// 落 `Loaded { handles: 0 }` 会让状态永远干净、之后再也不重枚举，顶栏就永久停在
    /// 那个 `None` 上。落 `Stale { handles: 0 }` 才对 —— 下一拍再试（与没有缓存时的
    /// 频率同级，不会因为加了缓存反而更差）。
    pub fn loaded(self, handles: usize) -> Self {
        if handles == 0 {
            Self::Stale { handles: 0 }
        } else {
            Self::Loaded { handles }
        }
    }

    /// 失效（`WM_DISPLAYCHANGE` / 句柄已归还）。未加载时失效仍是未加载 —— 没有表可脏。
    pub fn invalidate(self) -> Self {
        match self {
            Self::Unloaded => Self::Unloaded,
            Self::Loaded { handles } | Self::Stale { handles } => Self::Stale { handles },
        }
    }

    /// 表里句柄数（未加载为 0）。只给日志用。
    pub fn handles(&self) -> usize {
        match self {
            Self::Unloaded => 0,
            Self::Loaded { handles } | Self::Stale { handles } => *handles,
        }
    }
}

impl Default for TableState {
    fn default() -> Self {
        Self::new()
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
    fn 探针没收音机就不画() {
        let b = Bluetooth::from_probe(RadioProbe::NoRadio);
        // 老 API 分不出「没硬件」与「关着」：只能不画，不能写「关」
        assert_eq!(
            b,
            Bluetooth::Absent,
            "没有收音机必须落 Absent —— 分不出没硬件与关着时不许声称「关」"
        );
        assert!(!b.draws(), "Absent 不该占一枚的位置");
        assert_eq!(b.text(), "—");
        assert_ne!(b, Bluetooth::Off, "不许把「不知道」写成「关」");
    }

    #[test]
    fn 探针零台是开着() {
        let b = Bluetooth::from_probe(RadioProbe::Radio { connected: Some(0) });
        assert_eq!(
            b,
            Bluetooth::On { connected: 0 },
            "枚举成功、0 台已连 = 开着没连设备"
        );
        assert_eq!(b.text(), "开");
        assert!(b.draws());
    }

    #[test]
    fn 探针数得出几台() {
        for n in [1u32, 2, 3, 64] {
            let b = Bluetooth::from_probe(RadioProbe::Radio { connected: Some(n) });
            assert_eq!(b, Bluetooth::On { connected: n }, "{n} 台必须原样报出");
            assert_eq!(b.text(), n.to_string());
        }
    }

    #[test]
    fn 探针数不出是未知() {
        let b = Bluetooth::from_probe(RadioProbe::Radio { connected: None });
        assert_eq!(
            b,
            Bluetooth::Unknown,
            "设备枚举失败给 Unknown —— 不许猜 0 台"
        );
        assert_ne!(b, Bluetooth::On { connected: 0 });
        assert_ne!(b, Bluetooth::Absent, "枚举到收音机就该画这一枚");
        assert!(b.draws());
        assert_eq!(b.text(), "—");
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
    // ---- 采样节拍 ----

    fn close(a: Option<f64>, b: f64) -> bool {
        matches!(a, Some(x) if (x - b).abs() < 1e-9)
    }

    #[test]
    fn 采样首采不算数() {
        let mut s = Sampler::new(500);
        assert_eq!(s.interval_ms(), 500);
        assert!(!s.has_baseline());
        // 首采：没有前值 ⇒ 没有读数。**不许**返回 0.0 假装空闲
        assert_eq!(s.tick(0, cpu(100, 200, 100)), None);
        assert!(s.has_baseline());
        // 首采之后紧跟着再采（抖动期）仍然没有读数
        assert_eq!(s.tick(10, cpu(120, 240, 120)), None);
    }

    #[test]
    fn 抖动期重复采样不动基线() {
        let mut s = Sampler::new(500);
        assert_eq!(s.tick(0, cpu(100, 200, 100)), None);
        // interval/2 = 250，200 ms 这一拍落在抖动期
        assert_eq!(s.tick(200, cpu(160, 260, 140)), None);
        // 500 ms 这一拍才出读数，且窗口是 0..500（若基线被 200 那拍推走，会算出 80.0）
        let pct = s.tick(500, cpu(200, 400, 200));
        assert!(close(pct, 200.0 / 300.0 * 100.0), "实得 {pct:?}");
        assert!(!close(pct, 80.0));
    }

    #[test]
    fn 计数器没走就不换基线() {
        let mut s = Sampler::new(500);
        let a = cpu(100, 200, 100);
        assert_eq!(s.tick(0, a), None);
        // 同一对计数器（Δtotal == 0）：没有读数，也不许把基线时间推到 600
        assert_eq!(s.tick(600, a), None);
        // 700 这一拍距基线 700 ms ⇒ 够久，必须出读数；若基线被推到 600 就只有 100 ms，会被抖动期挡掉
        let pct = s.tick(700, cpu(300, 600, 300));
        assert!(
            close(pct, 400.0 / 600.0 * 100.0),
            "实得 {pct:?} —— 基线被 600 那一拍推走了（700-600=100 < 250 落进抖动期）"
        );
    }

    #[test]
    fn 正常间隔给读数() {
        let mut s = Sampler::new(1000);
        assert_eq!(s.tick(0, cpu(100, 100, 100)), None);
        let pct = s.tick(1000, cpu(200, 200, 200));
        assert!(close(pct, 50.0), "实得 {pct:?}");
        // 换基线后下一窗独立计算
        let pct2 = s.tick(2000, cpu(300, 300, 300));
        assert!(close(pct2, 50.0), "实得 {pct2:?}");
    }

    #[test]
    fn 时钟回拨重建基线() {
        let mut s = Sampler::new(500);
        assert_eq!(s.tick(1000, cpu(100, 200, 100)), None);
        // 时钟倒退：没有读数，但基线要用这一拍重建（不是丢掉基线）
        assert_eq!(s.tick(500, cpu(150, 300, 150)), None);
        assert!(s.has_baseline());
        // 900 - 500 = 400 ≥ 250 ⇒ 出读数，窗口是 500..900
        let pct = s.tick(900, cpu(200, 400, 200));
        assert!(close(pct, 100.0 / 150.0 * 100.0), "实得 {pct:?}");
    }

    #[test]
    fn 间隔为零每拍都算() {
        let mut s = Sampler::new(0);
        assert_eq!(s.tick(0, cpu(100, 100, 100)), None);
        // interval/2 == 0 ⇒ 没有抖动期；同一毫秒再喂也能算
        let pct = s.tick(0, cpu(200, 200, 200));
        assert!(close(pct, 50.0), "实得 {pct:?}");
    }

    #[test]
    fn 空闲多于总时间给_none_但换基线() {
        let mut s = Sampler::new(500);
        assert_eq!(s.tick(0, cpu(100, 200, 100)), None);
        // idle 增量 400 > kernel+user 增量 200 ⇒ cpu_percent 给 None
        assert_eq!(s.tick(500, cpu(500, 250, 250)), None);
        // 基线已被这一拍替换：从 500 起算 busy == 0 ⇒ Some(0.0)
        let pct = s.tick(1000, cpu(600, 300, 300));
        assert!(close(pct, 0.0), "实得 {pct:?}");
    }
    #[test]
    fn 句柄表新状态是未加载且脏() {
        let st = TableState::new();
        assert_eq!(st, TableState::Unloaded);
        assert!(st.dirty());
        assert_eq!(st.handles(), 0);
        assert_eq!(TableState::default(), TableState::Unloaded);
    }

    #[test]
    fn 装载之后不脏且句柄数对得上() {
        let st = TableState::new().loaded(1);
        assert_eq!(st, TableState::Loaded { handles: 1 });
        assert!(!st.dirty());
        assert_eq!(st.handles(), 1);
    }

    #[test]
    fn 装载零个句柄不算新鲜() {
        // 枚举没结果：必须留在脏态，否则下一拍不会再试，屏上永久 `—`
        let st = TableState::new().loaded(0);
        assert_eq!(st, TableState::Stale { handles: 0 });
        assert!(st.dirty());
    }

    #[test]
    fn 失效后变脏且记住失效前的句柄数() {
        let st = TableState::new().loaded(3).invalidate();
        assert_eq!(st, TableState::Stale { handles: 3 });
        assert!(st.dirty());
        assert_eq!(st.handles(), 3);
    }

    #[test]
    fn 连续失效是幂等的() {
        let once = TableState::new().loaded(2).invalidate();
        assert_eq!(once.invalidate(), once);
        assert!(once.invalidate().dirty());
    }

    #[test]
    fn 未加载时失效仍是未加载() {
        assert_eq!(TableState::Unloaded.invalidate(), TableState::Unloaded);
    }

    #[test]
    fn 重新装载回到干净态() {
        let st = TableState::new().loaded(4).invalidate().loaded(1);
        assert_eq!(st, TableState::Loaded { handles: 1 });
        assert!(!st.dirty());
    }
}
