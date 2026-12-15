//! 音量读数：系统主音量 + **单进程音量**（每个音频会话自己的那条）。
//!
//! 系统主音量走 `IAudioEndpointVolume`（不要用 `waveOutGetVolume`，新系统上
//! 对映射器常年返回满值）。单进程音量走 `IAudioSessionManager2` 枚举会话，
//! 每个会话 `QueryInterface` 成 `ISimpleAudioVolume` 读 `GetMasterVolume/GetMute`。
//!
//! 这是 MyDockFinder 有、我们之前缺的那一条：指针按住某个 app 的图标时，
//! 岛/卡片可以直接显示"这个 app 现在多大声"，而不是只有全局音量。
//!
//! 约定：读不到就 `None` / 空 `Vec`，不 panic、不重试、不缓存。

use windows::core::Interface;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, AudioSessionStateActive, AudioSessionStateInactive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// 一个音量读数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// 0–100
    pub percent: u8,
    /// 是否静音
    pub mute: bool,
}

impl Level {
    /// 一行文本：`42%` / `42%（静音）`。
    pub fn label(&self) -> String {
        if self.mute {
            format!("{}%（静音）", self.percent)
        } else {
            format!("{}%", self.percent)
        }
    }
}

/// 某个进程（音频会话）的音量。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppLevel {
    pub pid: u32,
    /// 进程名，不含 `.exe`（取不到时为空串）
    pub name: String,
    /// 进程可执行文件全路径（取不到时为空串）
    pub path: String,
    pub level: Level,
    /// 会话状态是否为「正在出声」
    pub active: bool,
}

impl AppLevel {
    /// 一行文本：`Cici Radio 42%`。
    pub fn label(&self) -> String {
        format!("{} {}", self.name, self.level.label())
    }
}

/// 进 MTA（已经在里面时返回 `S_FALSE`，不影响后续调用）。
fn enter_apartment() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn endpoint_volume() -> Option<IAudioEndpointVolume> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()
    }
}

fn session_manager() -> Option<IAudioSessionManager2> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()
    }
}

/// 系统主音量（0–100）+ 静音。
pub fn master() -> Option<Level> {
    enter_apartment();
    unsafe {
        let volume = endpoint_volume()?;
        let scalar = volume.GetMasterVolumeLevelScalar().ok()?;
        if !scalar.is_finite() {
            return None;
        }
        let mute = volume.GetMute().ok().map(|m| m.as_bool()).unwrap_or(false);
        Some(Level {
            percent: (scalar.clamp(0.0, 1.0) * 100.0).round() as u8,
            mute,
        })
    }
}

/// 进程可执行文件全路径；拿不到返回 `None`。
fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT::default(),
            buf.as_mut_ptr(),
            &mut len,
        );
        let _ = CloseHandle(handle);
        if ok == 0 || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// `C:\...\QQMusic.exe` → `QQMusic`。
fn stem_of(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((head, _)) if !head.is_empty() => head.to_string(),
        _ => file.to_string(),
    }
}

/// 枚举所有音频会话（非系统音效）。顺序按枚举器给的顺序。
pub fn app_levels() -> Vec<AppLevel> {
    enter_apartment();
    let mut out = Vec::new();
    unsafe {
        let Some(manager) = session_manager() else {
            return out;
        };
        let Ok(enumerator) = manager.GetSessionEnumerator() else {
            return out;
        };
        let Ok(count) = enumerator.GetCount() else {
            return out;
        };
        for i in 0..count {
            let Ok(control) = enumerator.GetSession(i) else {
                continue;
            };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            // 系统音效（提示音）不算"某个 app 在放东西"。
            if control2.IsSystemSoundsSession() == windows::core::HRESULT(0) {
                continue;
            }
            let Ok(pid) = control2.GetProcessId() else {
                continue;
            };
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let Ok(scalar) = volume.GetMasterVolume() else {
                continue;
            };
            if !scalar.is_finite() {
                continue;
            }
            let mute = volume.GetMute().ok().map(|m| m.as_bool()).unwrap_or(false);
            let state = control2.GetState().unwrap_or(AudioSessionStateInactive);
            let path = process_path(pid).unwrap_or_default();
            out.push(AppLevel {
                pid,
                name: stem_of(&path),
                path,
                level: Level {
                    percent: (scalar.clamp(0.0, 1.0) * 100.0).round() as u8,
                    mute,
                },
                active: state == AudioSessionStateActive,
            });
        }
    }
    out
}

/// 指定进程的音量（同一个进程可能有多个会话时取第一个）。
pub fn app_level(pid: u32) -> Option<Level> {
    app_levels()
        .into_iter()
        .find(|a| a.pid == pid)
        .map(|a| a.level)
}

/// 找出「当前在出声」的那个非系统 app：`(pid, 进程名, exe 全路径)`。
///
/// GSMTC 拿不到元数据时，媒体位用它兜底（只能给出应用身份，见 `media.rs` 顶部说明）。
pub(crate) fn active_render_app() -> Option<(u32, String, String)> {
    let sessions = app_levels();
    let pick = sessions
        .iter()
        .find(|a| a.active && !a.level.mute && a.level.percent > 0)
        .or_else(|| sessions.iter().find(|a| a.active))
        .or_else(|| sessions.first())?;
    let name = if pick.name.is_empty() {
        format!("进程 {}", pick.pid)
    } else {
        pick.name.clone()
    };
    Some((pick.pid, name, pick.path.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自测①：主音量原始读数。
    /// 跑法：`cargo test -p isle-win32 volume_print -- --nocapture`
    #[test]
    fn volume_print() {
        match master() {
            Some(l) => println!("volume {} mute={}", l.percent, l.mute),
            None => println!("master() = None（没有默认渲染端点）"),
        }
    }

    /// 自测②：逐进程音量原始读数。
    #[test]
    fn app_levels_print() {
        let list = app_levels();
        if list.is_empty() {
            println!("app_levels() = 空（本次没有非系统音效会话）");
            return;
        }
        println!("app_levels() = {} 条", list.len());
        for a in &list {
            println!(
                "  pid={} name={:?} volume {} mute={} active={}",
                a.pid, a.name, a.level.percent, a.level.mute, a.active
            );
        }
    }

    /// 自测③：读数区间合法，且静音/百分比自洽。
    #[test]
    fn readings_are_in_range() {
        if let Some(l) = master() {
            assert!(l.percent <= 100);
            println!("主音量 {}（mute={}）在 0–100 内", l.percent, l.mute);
        }
        for a in app_levels() {
            assert!(a.level.percent <= 100);
            if let Some(own) = app_level(a.pid) {
                assert_eq!(own.percent, a.level.percent, "同一进程两次读数应一致");
            }
        }
    }
}
