//! 系统状态读数：电量 / 交流供电、系统主音量。
//!
//! 两条链路都是"读得到就给，读不到就 `None`"：岛的对应卡片自己隐藏，
//! 不拿假数据糊上去（§6.3.5）。

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// 供电状态：电量百分比 + 是否接着交流电。台式机 / 读不到时返回 `None`。
pub fn power() -> Option<(u8, bool)> {
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut status) };
    if ok == 0 {
        return None;
    }
    // 255 = 未知（台式机没有电池）
    if status.BatteryLifePercent == 255 {
        return None;
    }
    Some((status.BatteryLifePercent, status.ACLineStatus == 1))
}

/// 系统主音量（0–100）。用 Core Audio 的端点音量，不用 `waveOutGetVolume`
/// （后者在新系统上对映射器常年返回满值，读数不可信）。
pub fn volume_percent() -> Option<u8> {
    unsafe {
        // 已经在 MTA 里时返回 S_FALSE / RPC_E_CHANGED_MODE，两种情况都不影响下面的调用。
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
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
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        volume.GetMute().ok().map(|m| m.as_bool())
    }
}
