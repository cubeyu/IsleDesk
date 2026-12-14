//! 注册表读写 + 系统主题广播。
//!
//! 主题键：`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`
//! 主题值：`AppsUseLightTheme`、`SystemUsesLightTheme`（DWORD，1=亮，0=暗）
//! 自启键：`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`

use isle_appearance::Theme;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::error::WinError;

pub const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_APPS: &str = "AppsUseLightTheme";
pub const VALUE_SYSTEM: &str = "SystemUsesLightTheme";

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_key(subkey: &str, access: u32) -> Result<HKEY, WinError> {
    let path = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, access, &mut key) };
    if rc != ERROR_SUCCESS {
        return Err(WinError::new("RegOpenKeyExW", rc));
    }
    Ok(key)
}

fn create_key(subkey: &str) -> Result<HKEY, WinError> {
    let path = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    let mut disposition: u32 = 0;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            &mut disposition,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(WinError::new("RegCreateKeyExW", rc));
    }
    Ok(key)
}

/// 读 DWORD；不存在或类型不符返回 `None`。
pub fn read_dword_in(subkey: &str, value: &str) -> Option<u32> {
    let key = open_key(subkey, KEY_READ).ok()?;
    let name = wide(value);
    let mut data: u32 = 0;
    let mut len: u32 = std::mem::size_of::<u32>() as u32;
    let mut ty: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            &mut data as *mut u32 as *mut u8,
            &mut len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if rc == ERROR_SUCCESS && ty == REG_DWORD {
        Some(data)
    } else {
        None
    }
}

/// 写 DWORD（键不存在时创建）。
pub fn write_dword_in(subkey: &str, value: &str, data: u32) -> Result<(), WinError> {
    let key = create_key(subkey)?;
    let name = wide(value);
    let rc = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_DWORD,
            &data as *const u32 as *const u8,
            std::mem::size_of::<u32>() as u32,
        )
    };
    unsafe {
        RegCloseKey(key);
    };
    if rc != ERROR_SUCCESS {
        return Err(WinError::new("RegSetValueExW", rc));
    }
    Ok(())
}

/// 读字符串（REG_SZ / REG_EXPAND_SZ）。
pub fn read_string_in(subkey: &str, value: &str) -> Option<String> {
    let key = open_key(subkey, KEY_READ).ok()?;
    let name = wide(value);
    let mut buf = vec![0u16; 512];
    let mut len: u32 = (buf.len() * 2) as u32;
    let mut ty: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr() as *mut u8,
            &mut len,
        )
    };
    unsafe {
        RegCloseKey(key);
    };
    if rc != ERROR_SUCCESS || (ty != REG_SZ && ty != 2) {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let end = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// 写字符串。
pub fn write_string_in(subkey: &str, value: &str, data: &str) -> Result<(), WinError> {
    let key = create_key(subkey)?;
    let name = wide(value);
    let bytes: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
    let rc = unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            bytes.as_ptr() as *const u8,
            (bytes.len() * 2) as u32,
        )
    };
    unsafe {
        RegCloseKey(key);
    };
    if rc != ERROR_SUCCESS {
        return Err(WinError::new("RegSetValueExW", rc));
    }
    Ok(())
}

/// 删除值；本来不存在也算成功。
pub fn delete_value_in(subkey: &str, value: &str) -> Result<(), WinError> {
    let key = open_key(subkey, KEY_SET_VALUE)?;
    let name = wide(value);
    let rc = unsafe { RegDeleteValueW(key, name.as_ptr()) };
    unsafe {
        RegCloseKey(key);
    };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(WinError::new("RegDeleteValueW", rc))
    }
}

/// 广播 `WM_SETTINGCHANGE("ImmersiveColorSet")`，让资源管理器重读主题。
/// 广播失败不算错误（无交互桌面时可能超时）。
pub fn broadcast_setting_change() {
    let param = wide("ImmersiveColorSet");
    let mut result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            param.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1000,
            &mut result,
        );
    }
}

pub fn read_dword(value: &str) -> Option<u32> {
    read_dword_in(PERSONALIZE_KEY, value)
}

pub fn write_dword(value: &str, data: u32) -> Result<(), WinError> {
    write_dword_in(PERSONALIZE_KEY, value, data)
}

pub fn delete_value(value: &str) -> Result<(), WinError> {
    delete_value_in(PERSONALIZE_KEY, value)
}

/// 读当前应用主题。
pub fn system_theme() -> Option<Theme> {
    let apps = read_dword(VALUE_APPS)?;
    Some(if apps == 1 { Theme::Light } else { Theme::Dark })
}

/// 应用主题：写两个值 + 广播。`apply_system=false` 时只改应用主题。
pub fn apply_theme(theme: Theme, apply_system: bool) -> Result<(), WinError> {
    let light = u32::from(matches!(theme, Theme::Light));
    write_dword(VALUE_APPS, light)?;
    if apply_system {
        write_dword(VALUE_SYSTEM, light)?;
    }
    broadcast_setting_change();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_is_nul_terminated() {
        assert_eq!(wide("ab"), vec![b'a' as u16, b'b' as u16, 0]);
    }
}
