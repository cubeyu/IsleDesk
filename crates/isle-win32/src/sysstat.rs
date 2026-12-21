//! 系统状态读数：电量 / 交流供电、系统主音量。
//!
//! 三条纪律：
//!
//! 1. 读不到就 `None` / 空读数，不拿假数据糊上去（§6.3.5）；
//! 2. Win32 结构体字段**原样**交给 `isle_core::status` 解读 —— 「255 算未知」「101–254 封顶
//!    到 100」「`ACLineStatus` 既非 0 也非 1 算未知」这些规则只写一份，能在 Linux 上单测；
//! 3. Core Audio 端点对象**缓存**：`GetDefaultAudioEndpoint` + `Activate` 是一次几十毫秒的
//!    COM 往返，按 400 ms 轮询读数的窗口不能每次都重建它。

use isle_core::status::{power_from_system, Power, PowerRaw, Volume, Wifi};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// 供电状态：真取一次 `GetSystemPowerStatus`，三个字节字段原样交给
/// [`power_from_system`] 解读。`None` = 连结构体都没读到。
pub fn power_reading() -> Option<Power> {
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    power_from_system(
        ok,
        PowerRaw {
            acline_status: status.ACLineStatus,
            battery_flag: status.BatteryFlag,
            battery_life_percent: status.BatteryLifePercent,
        },
    )
}

/// Wi-Fi 的连接三态：枚举网络适配器，找 `IF_TYPE_IEEE80211` 的无线网卡，看它 up 不 up。
///
/// 判据只有链路层（`OperStatus == IfOperStatusUp`）：表示网卡关联上了介质，
/// **不代表 internet 可达**（那要看默认路由 / DNS，本模块不管，顶栏也不写）。
///
/// 枚举失败、没有无线网卡 → [`Wifi::Unknown`]（界面写 `—`）：台式机不该在顶栏上喊「断网」，
/// 也不想为此多一条「怎么知道有没有网卡」的分支 —— 三态的映射只在
/// [`isle_core::status::Wifi::from_adapter`] 一处。
pub fn wifi_reading() -> Wifi {
    match wireless_adapters() {
        Some((found, up)) => Wifi::from_adapter(found, up),
        None => Wifi::Unknown,
    }
}

/// `GetAdaptersAddresses` 两趟调用（第一趟只为拿所需字节数）。返回「有没有无线网卡 / 有没有一块是 up 的」。
///
/// 公开它的理由只有一个：`Wifi::Unknown` 把「一块无线网卡都没有」和「枚举失败」并成了同一个
/// 显示态（顶栏两种都画 `—`），而 A–D ④ 的判据要求分开 —— 「只有有线」的机器画 `—` 对、
/// 画「断」错，枚举失败时则不该下结论。`isled.exe --dump-readout` 用这个入口落那一行。
pub fn wireless_adapters() -> Option<(bool, bool)> {
    const AF_UNSPEC: u32 = 0;
    // 只关心 IfType / OperStatus，四类地址全部跳过（不解析地址 = 不需要 WinSock 结构体内容）
    const FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x8;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    /// 上限 1 MiB：真机上适配器表只有几 KiB，越界说明 API 行为异常，别在这里死循环。
    const MAX_BUF: u32 = 1 << 20;

    let mut size: u32 = 16 * 1024;
    // `IP_ADAPTER_ADDRESSES_LH` 要 8 字节对齐，`Vec<u64>` 的分配天然满足；用 `Vec<u8>`
    // 只是「碰巧对齐」，换 allocator 就可能 UB。
    let mut buf: Vec<u64>;
    loop {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                FLAGS,
                core::ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        if rc == 0 {
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW && size > 0 && size <= MAX_BUF {
            continue;
        }
        return None;
    }

    let mut found = false;
    let mut up = false;
    let mut p = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !p.is_null() {
        let a = unsafe { &*p };
        if a.IfType == IF_TYPE_IEEE80211 {
            found = true;
            if a.OperStatus == IfOperStatusUp {
                up = true;
            }
        }
        p = a.Next;
    }
    Some((found, up))
}

/// 旧签名：电量百分比 + 是否接着交流电。台式机 / 没有电池 / 读不到时 `None`。
///
/// 保留它是为了让应用内岛（`bins/isled`）继续按「有电池才出一张卡」工作；
/// 表面岛一律走 [`power_reading`] + [`isle_core::status::power_view`]，那才拿得到
/// 「没有电池但接着电源」这一态。
pub fn power() -> Option<(u8, bool)> {
    let reading = power_reading()?;
    Some((reading.percent?, reading.ac.unwrap_or(false)))
}

/// 系统主音量（0–100）。用 Core Audio 的端点音量，不用 `waveOutGetVolume`
/// （后者在新系统上对映射器常年返回满值，读数不可信）。
pub fn volume_percent() -> Option<u8> {
    unsafe {
        let volume = activate_endpoint()?;
        let scalar = volume.GetMasterVolumeLevelScalar().ok()?;
        if !scalar.is_finite() {
            return None;
        }
        Some((scalar.clamp(0.0, 1.0) * 100.0).round() as u8)
    }
}

/// 系统主音量是否静音。
pub fn muted() -> Option<bool> {
    unsafe {
        let volume = activate_endpoint()?;
        volume.GetMute().ok().map(|m| m.as_bool())
    }
}

/// 取默认播放设备的主音量接口（每次调用都重建，**只给一次性读法用**；
/// 轮询请用 [`VolumeMeter`]）。
unsafe fn activate_endpoint() -> Option<IAudioEndpointVolume> {
    // 已经在 MTA 里时返回 S_FALSE / RPC_E_CHANGED_MODE，两种情况都不影响下面的调用。
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
    device.Activate(CLSCTX_ALL, None).ok()
}

/// 缓存端点的音量读数器：第二轮之后的读数只走 `IAudioEndpointVolume` 的三个方法，
/// 不再碰设备枚举。
///
/// 端点会失效（换默认设备、拔耳机、音频服务重启）：任何一次取值失败就把端点丢掉，
/// 下一次 [`read`](Self::read) 重新枚举 —— 失败一次不该让音量永久停在 `—`。
///
/// 内部持有 COM 接口（`*mut c_void`，不是 `Send`）：在哪个线程建就在哪个线程用。
/// 岛是消息泵单线程窗口，正好；跨线程共享请各自建一个。
#[derive(Default)]
pub struct VolumeMeter {
    endpoint: Option<IAudioEndpointVolume>,
}

impl VolumeMeter {
    pub const fn new() -> Self {
        Self { endpoint: None }
    }

    fn endpoint(&mut self) -> Option<IAudioEndpointVolume> {
        if let Some(v) = self.endpoint.clone() {
            return Some(v);
        }
        let v = unsafe { activate_endpoint()? };
        self.endpoint = Some(v.clone());
        Some(v)
    }

    /// 读一次主音量 + 静音。读不到给 `Volume::new(None, None)`（界面写 `—`，不猜值）。
    pub fn read(&mut self) -> Volume {
        let Some(volume) = self.endpoint() else {
            return Volume::new(None, None);
        };
        let scalar = match unsafe { volume.GetMasterVolumeLevelScalar() } {
            Ok(s) if s.is_finite() => s,
            // 端点已失效（设备被拔 / 服务重启）：丢缓存，下次重新枚举。
            _ => {
                self.endpoint = None;
                return Volume::new(None, None);
            }
        };
        let muted = unsafe { volume.GetMute() }.ok().map(|m| m.as_bool());
        Volume::new(Some(scalar), muted)
    }

    /// 主动让端点失效（例如收到设备变更通知）。
    pub fn invalidate(&mut self) {
        self.endpoint = None;
    }
}
