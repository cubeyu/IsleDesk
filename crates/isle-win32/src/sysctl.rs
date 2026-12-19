//! 系统监控取数：CPU 时间、内存、屏亮度、蓝牙。
//!
//! 三条纪律（与 [`crate::sysstat`] 同一套）：
//!
//! 1. **一次调用、一个结果**：四个函数各调一次（蓝牙是「枚举一轮」）就返回，不起线程、
//!    不缓存、不自己定节拍 —— 节拍是 [`isle_core::sysctl::Sampler`] 的事，驱动（定时器）
//!    在调用方。蓝牙枚举可能耗时（几十毫秒到上百毫秒，取决于适配器与已连设备数），
//!    **调用方必须在 worker 线程调**，本模块不建线程；
//! 2. **读不到就是读不到**：失败一律 `None` / [`Brightness { percent: None }`] /
//!    [`isle_core::sysctl::Bluetooth::Unknown`]，不给默认值。内存读失败给 `0` 会让顶栏写
//!    「100% 占用」，那和第九批「插着电显示电池供电」是同一类假数字；
//! 3. **不吞错误码**：`GetSystemTimes` / `GlobalMemoryStatusEx` 返回 0 时立刻取
//!    `GetLastError()` 的原文，经 [`last_error`] 交给上层；判据写在本文件与
//!    `docs/进度.md`，不在代码里翻译成「失败」两个字。
//!
//! 本模块只放 Win32 调用与「原始值 → 口径类型的入参」这一层换算；占比怎么算、
//! 越界怎么判、探针怎么落四态一律在 `isle-core::sysctl`（Linux 上可单测）。**本文件在云主机上
//! 只做到 `cargo check --target x86_64-pc-windows-msvc` 过类型检查，行为未验。**

use isle_core::sysctl::{Bluetooth, Brightness, CpuTimes, RadioProbe};
use windows_sys::Win32::Devices::Bluetooth::{
    BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
    BluetoothFindNextDevice, BluetoothFindRadioClose, BLUETOOTH_DEVICE_INFO,
    BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS, HBLUETOOTH_DEVICE_FIND,
    HBLUETOOTH_RADIO_FIND,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_NO_MORE_ITEMS, FILETIME, HANDLE, POINT,
};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
// `GetSystemTimes` 在 Threading 模块里（不在 SystemInformation），feature 已随既有依赖打开
use windows_sys::Win32::System::Threading::GetSystemTimes;

/// 取 CPU 的三个累加计数（`GetSystemTimes`），原样搬进
/// [`isle_core::sysctl::CpuTimes`]。
///
/// 失败（返回 0）→ `None`，错误码留在 [`last_error`] 里。
pub fn read_cpu_times() -> Option<CpuTimes> {
    let mut idle: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0;
    if !ok {
        return None;
    }
    Some(CpuTimes {
        idle: filetime_to_u64(idle),
        kernel: filetime_to_u64(kernel),
        user: filetime_to_u64(user),
    })
}

/// 取物理内存的 `(可用字节, 总字节)`（`GlobalMemoryStatusEx`）。
///
/// `dwLength` 必须先填结构体大小，否则 API 直接返回 0（`ERROR_INVALID_PARAMETER`）——
/// 这一步填错是这段代码最常见的坑，所以结构体用 `zeroed()` 之后**只**改 `dwLength`。
///
/// 失败（返回 0）→ `None`，错误码留在 [`last_error`] 里；**不许**退回 `(0, 0)`。
pub fn read_memory() -> Option<(u64, u64)> {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    if !ok {
        return None;
    }
    Some((status.ullAvailPhys, status.ullTotalPhys))
}

/// 取主显示器亮度（DDC/CI 的 `GetMonitorBrightness`）。
///
/// 只看**主显示器**（`MonitorFromPoint((0,0), MONITOR_DEFAULTTOPRIMARY)`）的第一块物理显示器：
/// 读不到就 `None`，不去遍历别的显示器取最大值 —— 那会把「副屏 80%」当成「屏亮度 80%」写进顶栏。
/// 台式外接屏通常不支持 DDC/CI，返回 `None` 是正常结果，不是错误。
///
/// 换算：`percent = round((cur − min) / (max − min) × 100)`，`max == min`（除零）与越界都按读不到处理。
/// 具体档位（五档）与文本在 `isle_core::sysctl::Brightness`，这里只给百分比。
pub fn read_brightness() -> Brightness {
    match brightness_percent() {
        Some(p) => Brightness::new(Some(p)),
        None => Brightness::new(None),
    }
}

/// 上层在 [`read_cpu_times`] / [`read_memory`] / [`read_brightness`] / [`read_bluetooth`]
/// 返回失败之后**紧接着**调用本函数取 `GetLastError()` 原文。
///
/// 为什么是「紧接着」：`GetLastError` 是线程局部状态，任何中间 Win32 调用都可能把它覆盖掉；
/// 本模块不缓存它（三条纪律第 1 条：不存全局状态），所以只能在失败后立刻读。
/// 错误码不翻译、不改写，交给上层日志按原文记（与第十批 `Failed { stage, hr }` 同一口径）。
pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// `FILETIME` → `u64`（100 ns 计数）。两个 `u32` 拼回去，**不做任何单位换算**。
fn filetime_to_u64(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// DDC/CI 取主显示器亮度百分比。任何一步失败都 `None`。
fn brightness_percent() -> Option<u8> {
    // 主显示器（左上角那个点落在哪块屏上，就是哪块屏）
    let point = POINT { x: 0, y: 0 };
    let monitor: HMONITOR = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) };
    if monitor.is_null() {
        return None;
    }
    // 只取第一块物理显示器；最多 4 块是为了给多口显卡留余量，多出来的手柄照样销毁
    const MAX: usize = 4;
    let mut count: u32 = 0;
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) } == 0 || count == 0 {
        return None;
    }
    let want = count.min(MAX as u32);
    let mut list: [PhysicalMonitor; MAX] = [PhysicalMonitor::EMPTY; MAX];
    if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, want, list.as_mut_ptr()) } == 0 {
        return None;
    }
    let percent = brightness_of(&list[0]);
    // 拿到几个就销毁几个（这个手柄是系统分配的资源，不销毁就泄漏）
    for item in list.iter().take(want as usize) {
        unsafe { DestroyPhysicalMonitor(item.handle) };
    }
    percent
}

/// 单块物理显示器的亮度百分比；`GetMonitorBrightness` 失败 / `max == min` / 越界 → `None`。
fn brightness_of(monitor: &PhysicalMonitor) -> Option<u8> {
    let mut min: u32 = 0;
    let mut cur: u32 = 0;
    let mut max: u32 = 0;
    if unsafe { GetMonitorBrightness(monitor.handle, &mut min, &mut cur, &mut max) } == 0 {
        return None;
    }
    if max <= min || cur < min || cur > max {
        return None;
    }
    let span = u64::from(max - min);
    let off = u64::from(cur - min);
    let percent = (off * 200 + span) / (span * 2); // 四舍五入到整数百分比
    u8::try_from(percent).ok().filter(|p| *p <= 100)
}

// ---- 手写 FFI：物理显示器三件套 ----
//
// 为什么不从 `windows` / `windows-sys` 里取：`GetMonitorBrightness` /
// `GetPhysicalMonitorsFromHMONITOR` / `DestroyPhysicalMonitor` 在 windows-sys 的
// `Win32_Devices_Display` 里，但那三个函数要连带打开一整个 devices-display 的 feature
// 面（含一大批与本项目无关的绑定），而本项目只用这三条 + 一个结构体。
// 手写四条 `extern "system"` 声明 + 一个 `#[repr(C)]` 结构体更小、也更明确它们来自 `dxva2`。
// **不引第三方 crate。**

/// `PHYSICAL_MONITOR`（`LowLevelMonitorConfigurationAPI.h`）：一个手柄 + 128 个 `u16` 的描述串。
#[repr(C)]
struct PhysicalMonitor {
    handle: isize,
    description: [u16; 128],
}

impl PhysicalMonitor {
    const EMPTY: Self = Self {
        handle: 0,
        description: [0; 128],
    };
}

#[link(name = "dxva2")]
extern "system" {
    fn GetNumberOfPhysicalMonitorsFromHMONITOR(monitor: HMONITOR, count: *mut u32) -> i32;
    fn GetPhysicalMonitorsFromHMONITOR(
        monitor: HMONITOR,
        count: u32,
        list: *mut PhysicalMonitor,
    ) -> i32;
    fn DestroyPhysicalMonitor(handle: isize) -> i32;
    fn GetMonitorBrightness(handle: isize, min: *mut u32, cur: *mut u32, max: *mut u32) -> i32;
}

// ---- 蓝牙：枚举收音机 + 数已连设备 ----
//
// 用的是老 API（`BluetoothFindFirstRadio` / `BluetoothFindFirstDevice`），不是 WinRT 的
// `Windows.Devices.Radios`：老 API 是同步 C 接口、没有 COM 初始化与异步等待，与本 crate
// 其余取数的形状一致。代价写在 [`read_bluetooth`] 的文档里：**它分不出「没硬件」和「关着」**。

/// 已连设备计数的**防御性上限**（不是业务限制）：正常桌面不会连 64 台蓝牙设备；
/// 到 64 就停并把 64 报出去，防的是异常环境下枚举不收敛。
const MAX_CONNECTED: u32 = 64;

/// 取蓝牙状态（收音机在不在 + 已连设备数），落成 [`Bluetooth`] 四态。
///
/// **判据**：
///
/// - `BluetoothFindFirstRadio` 返回空 → [`RadioProbe::NoRadio`] → `Absent`。
///   注意这条**含 `ERROR_NO_MORE_ITEMS`（259）**：枚举不到收音机时 API 就是以这个错误码
///   失败，而「蓝牙被关掉」时同样枚举不到 —— 老 API 分不出「没硬件」与「关着」，
///   所以只能不画（取舍的理由在 `isle_core::sysctl` 模块文档第 5 节）。
/// - 收音机在，`BluetoothFindFirstDevice` 用 `fReturnConnected = TRUE`
///   （其余三路 `fReturnAuthenticated` / `fReturnRemembered` / `fReturnUnknown` 全 `FALSE`，
///   `fIssueInquiry = FALSE` 不做空中查询）→ 逐台 `BluetoothFindNextDevice` 计数。
///   首台就返回空且 `GetLastError() == ERROR_NO_MORE_ITEMS` → `Some(0)`（枚举成功、一台没连）；
///   **其它**错误码 → `None`（→ `Unknown`，不猜 0）；中途任何一次失败同样 `None`。
///
/// **句柄**：`BluetoothFindFirstRadio` / `BluetoothFindFirstDevice` 返回的查找句柄用 RAII
/// （[`Radio`] / [`DeviceFind`] 的 `Drop`）关掉，收音机句柄还要 `CloseHandle`；不靠「每条
/// 返回路径记得关」—— 这类函数早退分支多，漏一个就是句柄泄漏。
///
/// **调用方必须在 worker 线程调**：枚举耗时（不做空中查询时会短很多，但仍可能几十毫秒），
/// 本函数不建线程、不缓存、不自己定节拍。**云主机上只做到类型检查，一个真机设备都没枚举过。**
pub fn read_bluetooth() -> Bluetooth {
    let Some(radio) = open_radio() else {
        return Bluetooth::from_probe(RadioProbe::NoRadio);
    };
    let connected = count_connected(&radio);
    Bluetooth::from_probe(RadioProbe::Radio { connected })
}

/// 收音机查找句柄 + 收音机句柄。两个都是系统资源，`Drop` 里各关一次。
struct Radio {
    find: HBLUETOOTH_RADIO_FIND,
    handle: HANDLE,
}

impl Drop for Radio {
    fn drop(&mut self) {
        unsafe {
            BluetoothFindRadioClose(self.find);
            CloseHandle(self.handle);
        }
    }
}

/// 设备查找句柄。同样靠 `Drop` 关，早退不用记。
struct DeviceFind(HBLUETOOTH_DEVICE_FIND);

impl Drop for DeviceFind {
    fn drop(&mut self) {
        unsafe {
            BluetoothFindDeviceClose(self.0);
        }
    }
}

/// 打开第一个收音机。空句柄（含 `ERROR_NO_MORE_ITEMS`）→ `None`。
fn open_radio() -> Option<Radio> {
    let params = BLUETOOTH_FIND_RADIO_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
    };
    let mut handle: HANDLE = std::ptr::null_mut();
    let find = unsafe { BluetoothFindFirstRadio(&params, &mut handle) };
    if find.is_null() {
        return None;
    }
    Some(Radio { find, handle })
}

/// 数这台收音机上**已连接**的设备。`None` = 枚举失败（不是 0 台）。
fn count_connected(radio: &Radio) -> Option<u32> {
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
        fReturnAuthenticated: 0,
        fReturnRemembered: 0,
        fReturnUnknown: 0,
        // 只要已连的设备：其余三路全关，空中查询也不做（只认系统已知的连接）
        fReturnConnected: 1,
        fIssueInquiry: 0,
        cTimeoutMultiplier: 1,
        hRadio: radio.handle,
    };
    let mut info = BLUETOOTH_DEVICE_INFO {
        dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let find = unsafe { BluetoothFindFirstDevice(&params, &mut info) };
    if find.is_null() {
        // 一台没连是正常结果（`ERROR_NO_MORE_ITEMS`），别的错误码才算失败
        return if unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS {
            Some(0)
        } else {
            None
        };
    }
    let guard = DeviceFind(find);
    let mut count: u32 = 1;
    while count < MAX_CONNECTED {
        let mut next = BLUETOOTH_DEVICE_INFO {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        if unsafe { BluetoothFindNextDevice(guard.0, &mut next) } == 0 {
            return if unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS {
                Some(count)
            } else {
                None
            };
        }
        count += 1;
    }
    // 到上限就停：把上限值报出去，不假装「正好 64 台」
    Some(count)
}
