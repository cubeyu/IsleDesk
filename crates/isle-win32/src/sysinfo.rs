//! 顶栏要显示的系统真实状态：电量 / 音量 / WiFi / CPU / 内存 / 前台窗口标题。
//!
//! 全部走系统 API（`GetSystemPowerStatus`、Core Audio、WLAN API、`GetSystemTimes`、
//! `GlobalMemoryStatusEx`、`GetForegroundWindow`），**没有任何写死的假数据**。
//! 任何一项取不到就返回 `None`，由上层决定显示占位文案，不猜、不编。

use std::sync::Mutex;
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::NetworkManagement::WiFi::{
    wlan_interface_state_connected, wlan_intf_opcode_current_connection, WlanCloseHandle,
    WlanEnumInterfaces, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST,
};
use windows_sys::Win32::System::Power::GetSystemPowerStatus;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextW,
};

/// 一次快照：顶栏一屏需要的全部字段。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// 电量百分比（0–100）；台式机无电池时为 `None`。
    pub battery_percent: Option<u8>,
    /// 是否在充电 / 接交流电。
    pub charging: bool,
    /// 系统音量 0–100；取不到为 `None`。
    pub volume: Option<u8>,
    /// 是否静音。
    pub muted: bool,
    /// WiFi 是否已连接。
    pub wifi_connected: bool,
    /// 已连接 WiFi 的 SSID（未连接为 `None`）。
    pub wifi_ssid: Option<String>,
    /// CPU 占用百分比（0–100，两次采样差值）。
    pub cpu_percent: Option<f32>,
    /// 已用内存（字节）。
    pub mem_used_bytes: u64,
    /// 内存总量（字节）。
    pub mem_total_bytes: u64,
    /// 当前前台窗口标题（空标题 → `None`）。
    pub foreground_title: Option<String>,
}

impl Snapshot {
    /// 一行紧凑文本，供日志 / 自测打印。
    pub fn summary(&self) -> String {
        let battery = match self.battery_percent {
            Some(p) => format!("battery {p}% charging={}", self.charging),
            None => "battery none".to_string(),
        };
        let vol = match self.volume {
            Some(v) => format!("vol {v} muted={}", self.muted),
            None => "vol n/a".to_string(),
        };
        let wifi = match (&self.wifi_ssid, self.wifi_connected) {
            (Some(s), _) => format!("wifi {s}"),
            (None, true) => "wifi connected(ssid n/a)".to_string(),
            (None, false) => "wifi off".to_string(),
        };
        let cpu = match self.cpu_percent {
            Some(c) => format!("cpu {c:.0}%"),
            None => "cpu n/a".to_string(),
        };
        let mem = format!(
            "mem {:.1}/{:.1}GB",
            self.mem_used_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
            self.mem_total_bytes as f64 / 1024.0 / 1024.0 / 1024.0
        );
        let title = match &self.foreground_title {
            Some(t) => format!("title {t}"),
            None => "title none".to_string(),
        };
        format!("{battery} {vol} {wifi} {cpu} {mem} {title}")
    }
}

// CPU 需要两次采样：第一次调用在函数内做 150 ms 采样，之后每次用上次的差值。
struct CpuSample {
    idle: u64,
    kernel: u64,
    user: u64,
    at: Instant,
    last_percent: Option<f32>,
}

static CPU: Mutex<Option<CpuSample>> = Mutex::new(None);

/// 取一次系统快照。CPU 首次调用内部采样约 150 ms，之后用增量。
pub fn snapshot() -> Snapshot {
    let (battery_percent, charging) = battery();
    let (volume, muted) = audio_volume();
    let (wifi_connected, wifi_ssid) = wifi();
    let cpu_percent = cpu_percent();
    let (mem_used_bytes, mem_total_bytes) = memory();
    let foreground_title = foreground_title();

    Snapshot {
        battery_percent,
        charging,
        volume,
        muted,
        wifi_connected,
        wifi_ssid,
        cpu_percent,
        mem_used_bytes,
        mem_total_bytes,
        foreground_title,
    }
}

/// 电量与充电状态（`GetSystemPowerStatus`）。
///
/// `BatteryLifePercent == 255` 表示"未知"（台式机常见），此时返回 `None`。
fn battery() -> (Option<u8>, bool) {
    let mut status: windows_sys::Win32::System::Power::SYSTEM_POWER_STATUS =
        unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    if ok == 0 {
        return (None, false);
    }
    let charging = status.ACLineStatus == 1;
    let percent = if status.BatteryLifePercent == 255 {
        None
    } else {
        Some(status.BatteryLifePercent)
    };
    (percent, charging)
}

/// 系统音量与静音（Core Audio `IAudioEndpointVolume`）。取不到返回 `(None, false)`。
fn audio_volume() -> (Option<u8>, bool) {
    imp::audio_volume()
}

/// WiFi 连接态与 SSID（WLAN API）。
fn wifi() -> (bool, Option<String>) {
    let mut handle: windows_sys::Win32::Foundation::HANDLE = std::ptr::null_mut();
    let mut negotiated: u32 = 0;
    let rc = unsafe { WlanOpenHandle(2, std::ptr::null(), &mut negotiated, &mut handle) };
    if rc != 0 {
        return (false, None);
    }

    let mut list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let rc = unsafe { WlanEnumInterfaces(handle, std::ptr::null(), &mut list_ptr) };
    if rc != 0 || list_ptr.is_null() {
        unsafe { WlanCloseHandle(handle, std::ptr::null()) };
        return (false, None);
    }

    let mut connected = false;
    let mut ssid: Option<String> = None;
    unsafe {
        let count = (*list_ptr).dwNumberOfItems as usize;
        let base = (*list_ptr).InterfaceInfo.as_ptr();
        for i in 0..count {
            let info = &*base.add(i);
            let mut data_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
            let mut data_size: u32 = 0;
            let mut opcode_type: i32 = 0;
            let rc = WlanQueryInterface(
                handle,
                &info.InterfaceGuid,
                wlan_intf_opcode_current_connection,
                std::ptr::null(),
                &mut data_size,
                &mut data_ptr,
                &mut opcode_type,
            );
            if rc != 0 || data_ptr.is_null() {
                continue;
            }
            let attrs = &*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES);
            if attrs.isState == wlan_interface_state_connected {
                connected = true;
                let assoc = &attrs.wlanAssociationAttributes;
                let len = assoc.dot11Ssid.uSSIDLength as usize;
                let bytes = &assoc.dot11Ssid.ucSSID[..len.min(32)];
                ssid = Some(String::from_utf8_lossy(bytes).to_string());
                WlanFreeMemory(data_ptr);
                break;
            }
            WlanFreeMemory(data_ptr);
        }
        WlanFreeMemory(list_ptr as *mut core::ffi::c_void);
        WlanCloseHandle(handle, std::ptr::null());
    }

    (connected, ssid)
}

/// CPU 占用：`GetSystemTimes` 两次差值。首次调用内部采样 150 ms。
fn cpu_percent() -> Option<f32> {
    fn read() -> Option<(u64, u64, u64)> {
        let mut idle: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
        let mut user: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        let to_u64 = |ft: windows_sys::Win32::Foundation::FILETIME| -> u64 {
            ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
        };
        Some((to_u64(idle), to_u64(kernel), to_u64(user)))
    }

    let now = read();
    let mut guard = match CPU.lock() {
        Ok(g) => g,
        Err(_) => return None,
    };
    let (idle, kernel, user) = now?;

    let percent_from = |prev: &CpuSample| -> Option<f32> {
        let d_idle = idle.saturating_sub(prev.idle);
        let d_kernel = kernel.saturating_sub(prev.kernel);
        let d_user = user.saturating_sub(prev.user);
        // kernel 时间包含 idle 时间。
        let total = d_kernel + d_user;
        if total == 0 {
            return None;
        }
        let busy = total.saturating_sub(d_idle);
        Some((busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32)
    };

    let percent = match guard.as_ref() {
        Some(prev) if prev.at.elapsed().as_millis() >= 100 => percent_from(prev),
        Some(prev) => prev.last_percent,
        None => {
            // 首次：自己采两次，保证调用方拿到的是真数而不是 None。
            let first = (idle, kernel, user);
            std::thread::sleep(std::time::Duration::from_millis(150));
            let second = read()?;
            let prev = CpuSample {
                idle: first.0,
                kernel: first.1,
                user: first.2,
                at: Instant::now(),
                last_percent: None,
            };
            let p = {
                let d_idle = second.0.saturating_sub(prev.idle);
                let d_total = second.1.saturating_sub(prev.kernel) + second.2.saturating_sub(prev.user);
                if d_total == 0 {
                    None
                } else {
                    Some(
                        (d_total.saturating_sub(d_idle) as f64 / d_total as f64 * 100.0)
                            .clamp(0.0, 100.0) as f32,
                    )
                }
            };
            *guard = Some(CpuSample {
                idle: second.0,
                kernel: second.1,
                user: second.2,
                at: Instant::now(),
                last_percent: p,
            });
            return p;
        }
    };

    *guard = Some(CpuSample {
        idle,
        kernel,
        user,
        at: Instant::now(),
        last_percent: percent,
    });
    percent
}

/// 内存已用 / 总量（`GlobalMemoryStatusEx`）。
fn memory() -> (u64, u64) {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return (0, 0);
    }
    let total = status.ullTotalPhys;
    let avail = status.ullAvailPhys;
    (total.saturating_sub(avail), total)
}

/// 前台窗口标题。
fn foreground_title() -> Option<String> {
    let hwnd: HWND = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buf[..len as usize]);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Core Audio 实现单独放一层：只有它需要 `windows` crate 的 COM 接口。
mod imp {
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};

    /// 读默认播放设备的音量与静音状态；COM 任一步失败返回 `(None, false)`。
    pub fn audio_volume() -> (Option<u8>, bool) {
        unsafe {
            // 已初始化返回 RPC_E_CHANGED_MODE，不影响后续调用。
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(e) => e,
                    Err(_) => return (None, false),
                };
            let device = match enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) {
                Ok(d) => d,
                Err(_) => return (None, false),
            };
            let volume: windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume =
                match device.Activate(CLSCTX_ALL, None) {
                    Ok(v) => v,
                    Err(_) => return (None, false),
                };
            let level = match volume.GetMasterVolumeLevelScalar() {
                Ok(l) => l,
                Err(_) => return (None, false),
            };
            let mute = volume.GetMute().map(|m| m.as_bool()).unwrap_or(false);
            (
                Some((level * 100.0).round().clamp(0.0, 100.0) as u8),
                mute,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自测：打印一行真实快照。
    ///
    /// 运行：`cargo +stable-x86_64-pc-windows-gnu test -p isle-win32 sysinfo -- --nocapture`
    #[test]
    fn snapshot_prints_real_values() {
        let before = snapshot();
        let after = snapshot(); // 第二次走增量，CPU 应更快
        println!("snapshot() -> {}", before.summary());
        println!(
            "battery={:?} charging={} volume={:?} muted={} wifi_connected={} ssid={:?} cpu={:?} mem={}/{} title={:?}",
            before.battery_percent,
            before.charging,
            before.volume,
            before.muted,
            before.wifi_connected,
            before.wifi_ssid,
            before.cpu_percent,
            before.mem_used_bytes,
            before.mem_total_bytes,
            before.foreground_title
        );
        println!("snapshot() 二次采样 cpu={:?}", after.cpu_percent);

        assert!(before.mem_total_bytes > 0, "内存总量必须真取到");
        assert!(before.cpu_percent.is_some(), "CPU 必须真取到");
        if let Some(v) = before.volume {
            assert!(v <= 100);
        }
    }
}