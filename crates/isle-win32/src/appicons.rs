//! 真图标：按应用标识 / 系统 DLL 取预乘 BGRA 位图。
//!
//! 与 [`crate::apps`] 的分工：
//! - `apps` 回答"给一个可执行文件路径，某边长的原生帧"；本模块在其上挂一层
//!   应用清单、DLL 索引提取与用户覆盖位图兜底，向上层暴露稳定的 `key` 接线。
//! - 像素布局与 [`isle_core::paint::Canvas`] 一致：打包 `u32` = `A<<24 | R<<16 | G<<8 | B`，
//!   预乘 alpha；这里不另创一套颜色序。
//!
//! 取图回退链（前一步拿不到才走下一步，全部失败返回 `None`，不 panic）：
//! 1. 系统来源：`Exe` 走路径提取；`Dll` 按 `(dll, index)` 提取；`File` 不提供系统图。
//! 2. 用户覆盖位图：`%APPDATA%\IsleDesk\icons\<key>.bmp`（32bpp BMP，自写最小读取）。
//! 3. 仍无图 → `None`，由调用方画占位。

use std::fs;
use std::path::Path;

use windows_sys::Win32::UI::Shell::ExtractIconExW;
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, PrivateExtractIconsW, HICON};

use crate::apps;

/// 提取边长上限：再大也没有应用会出图，纯粹浪费一次 GDI 调用（与 `apps` 对齐）。
const MAX_PX: i32 = 512;

/// 一次取图标的结果：BGRA 预乘、紧密排列、边长 `size`（物理像素）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconBitmap {
    pub px: Vec<u32>,
    pub w: i32,
    pub h: i32,
}

/// 图标来源：系统 DLL 索引 / 可执行文件路径 / 用户覆盖位图名。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconSource {
    /// `(dll, index)`，例如 `("shell32.dll", 3)`。
    Dll { dll: &'static str, index: i32 },
    /// 可执行文件绝对路径（可含 `%VAR%` 环境变量，取图时展开）。
    Exe { path: &'static str },
    /// 用户覆盖位图名：落在 `<icons_dir>\<name>.bmp`。
    File { name: &'static str },
}

/// 内置应用清单条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppEntry {
    /// 应用标识，上层按此接线。
    pub key: &'static str,
    /// 显示名。
    pub name: &'static str,
    pub source: IconSource,
}

/// 内置常用应用清单（≥40 项）。
///
/// `Exe` 路径里的 `%SystemRoot%` / `%LOCALAPPDATA%` / `%APPDATA%` / `%ProgramFiles(x86)%`
/// 在取图时展开；机器上未安装的程序返回 `None`，落到调用方占位。
#[rustfmt::skip]
pub fn builtin_apps() -> &'static [AppEntry] {
    static APPS: &[AppEntry] = &[
        // —— 系统自带可执行文件（真机已验证存在）——
        AppEntry { key: "explorer",   name: "资源管理器", source: IconSource::Exe { path: r"%SystemRoot%\explorer.exe" } },
        AppEntry { key: "settings",   name: "设置",       source: IconSource::Exe { path: r"%SystemRoot%\ImmersiveControlPanel\SystemSettings.exe" } },
        AppEntry { key: "terminal",   name: "终端",       source: IconSource::Exe { path: r"%LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe" } },
        AppEntry { key: "powershell", name: "PowerShell", source: IconSource::Exe { path: r"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" } },
        AppEntry { key: "cmd",        name: "命令提示符", source: IconSource::Exe { path: r"%SystemRoot%\System32\cmd.exe" } },
        AppEntry { key: "edge",       name: "Edge",       source: IconSource::Exe { path: r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe" } },
        AppEntry { key: "notepad",    name: "记事本",     source: IconSource::Exe { path: r"%SystemRoot%\System32\notepad.exe" } },
        AppEntry { key: "calc",       name: "计算器",     source: IconSource::Exe { path: r"%SystemRoot%\System32\calc.exe" } },
        AppEntry { key: "control",    name: "控制面板",   source: IconSource::Exe { path: r"%SystemRoot%\System32\control.exe" } },
        AppEntry { key: "taskmgr",    name: "任务管理器", source: IconSource::Exe { path: r"%SystemRoot%\System32\Taskmgr.exe" } },
        AppEntry { key: "git",        name: "Git",        source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\Git\cmd\git.exe" } },
        AppEntry { key: "steam",      name: "Steam",      source: IconSource::Exe { path: r"D:\Program Files (x86)\Steam\Steam.exe" } },
        AppEntry { key: "wechat",     name: "微信",       source: IconSource::Exe { path: r"D:\wechat\Weixin\Weixin.exe" } },
        AppEntry { key: "qq",         name: "QQ",         source: IconSource::Exe { path: r"D:\Program Files\Tencent\QQNT\QQ.exe" } },
        AppEntry { key: "feishu",     name: "飞书",       source: IconSource::Exe { path: r"D:\Feishu\Feishu.exe" } },
        AppEntry { key: "github",     name: "GitHub Desktop", source: IconSource::Exe { path: r"%LOCALAPPDATA%\GitHubDesktop\GitHubDesktop.exe" } },
        AppEntry { key: "trae",       name: "Trae",        source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\Trae\Trae.exe" } },
        AppEntry { key: "sevenzip",   name: "压缩包",     source: IconSource::Exe { path: r"D:\Program Files\7-Zip\7zFM.exe" } },

        // —— 系统文件夹 / 类型图标（shell32 / imageres 索引，真机探针核对）——
        AppEntry { key: "recyclebin", name: "回收站", source: IconSource::Dll { dll: "shell32.dll", index: 102 } },
        AppEntry { key: "downloads",  name: "下载",   source: IconSource::Dll { dll: "shell32.dll", index: 122 } },
        AppEntry { key: "documents",   name: "文档",   source: IconSource::Dll { dll: "imageres.dll", index: 14 } },
        AppEntry { key: "pictures",   name: "图片",   source: IconSource::Dll { dll: "imageres.dll", index: 16 } },
        AppEntry { key: "music",      name: "音乐",   source: IconSource::Dll { dll: "imageres.dll", index: 17 } },
        AppEntry { key: "videos",     name: "视频",   source: IconSource::Dll { dll: "imageres.dll", index: 18 } },
        AppEntry { key: "computer",   name: "此电脑", source: IconSource::Dll { dll: "imageres.dll", index: 20 } },
        AppEntry { key: "network",    name: "网络",   source: IconSource::Dll { dll: "shell32.dll", index: 18 } },
        AppEntry { key: "folder",     name: "文件夹", source: IconSource::Dll { dll: "imageres.dll", index: 3 } },
        AppEntry { key: "documents2", name: "文稿",   source: IconSource::Dll { dll: "imageres.dll", index: 14 } },
        AppEntry { key: "pdf",         name: "PDF",    source: IconSource::Dll { dll: "shell32.dll", index: 2 } },
        AppEntry { key: "mail",       name: "邮件",   source: IconSource::Dll { dll: "imageres.dll", index: 15 } },
        AppEntry { key: "photos",     name: "照片",   source: IconSource::Dll { dll: "imageres.dll", index: 64 } },
        AppEntry { key: "music_app",  name: "音乐应用", source: IconSource::Dll { dll: "imageres.dll", index: 128 } },
        AppEntry { key: "video_app",  name: "视频应用", source: IconSource::Dll { dll: "imageres.dll", index: 127 } },
        AppEntry { key: "store",      name: "商店",   source: IconSource::Dll { dll: "imageres.dll", index: 68 } },
        AppEntry { key: "paint",      name: "画图",   source: IconSource::Dll { dll: "imageres.dll", index: 112 } },

        // —— 未安装程序：给标准安装路径，本机取不到时返回 `None`，由上层占位 ——
        AppEntry { key: "chrome",   name: "Chrome",     source: IconSource::Exe { path: r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe" } },
        AppEntry { key: "firefox", name: "Firefox",    source: IconSource::Exe { path: r"%ProgramFiles%\Mozilla Firefox\firefox.exe" } },
        AppEntry { key: "vscode",   name: "VS Code",    source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\Microsoft VS Code\Code.exe" } },
        AppEntry { key: "cursor",   name: "Cursor",     source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\cursor\Cursor.exe" } },
        AppEntry { key: "npp",      name: "Notepad++",  source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\npp\Notepad++.exe" } },
        AppEntry { key: "dingtalk",  name: "钉钉",       source: IconSource::Exe { path: r"%LOCALAPPDATA%\Programs\DingTalk\DingTalk.exe" } },
        AppEntry { key: "discord",   name: "Discord",    source: IconSource::Exe { path: r"%LOCALAPPDATA%\Discord\Discord.exe" } },
        AppEntry { key: "telegram", name: "Telegram",   source: IconSource::Exe { path: r"%LOCALAPPDATA%\Telegram Desktop\Telegram.exe" } },
        AppEntry { key: "spotify",   name: "Spotify",    source: IconSource::Exe { path: r"%APPDATA%\Spotify\Spotify.exe" } },
        AppEntry { key: "docker",    name: "Docker",    source: IconSource::Exe { path: r"%ProgramFiles%\Docker\Docker\resources\bin\docker.exe" } },
        AppEntry { key: "obs",       name: "OBS",       source: IconSource::Exe { path: r"%ProgramFiles%\obs-studio\bin\64bit\obs64.exe" } },
        AppEntry { key: "vlc",       name: "VLC",       source: IconSource::Exe { path: r"%ProgramFiles%\VideoLAN\VLC\vlc.exe" } },
        AppEntry { key: "word",      name: "Word",      source: IconSource::Exe { path: r"%ProgramFiles(x86)%\Microsoft Office\root\Office16\WINWORD.EXE" } },
        AppEntry { key: "excel",     name: "Excel",     source: IconSource::Exe { path: r"%ProgramFiles(x86)%\Microsoft Office\root\Office16\EXCEL.EXE" } },
        AppEntry { key: "ppt",       name: "PowerPoint", source: IconSource::Exe { path: r"%ProgramFiles(x86)%\Microsoft Office\root\Office16\POWERPNT.EXE" } },
    ];
    APPS
}

/// 按应用标识取图标，`size` 为物理像素（真机 144 DPI 下常用 90 / 45）。
///
/// 先取系统来源，失败再读 `<icons_dir>\<key>.bmp`；都失败返回 `None`。
pub fn app_icon(app: &str, size: i32) -> Option<IconBitmap> {
    let size = size.clamp(1, MAX_PX);
    let entry = builtin_apps()
        .iter()
        .find(|e| e.key.eq_ignore_ascii_case(app))?;

    let system = match entry.source {
        IconSource::Dll { dll, index } => dll_icon(dll, index, size),
        IconSource::Exe { path } => {
            let expanded = expand_env(path);
            if Path::new(&expanded).exists() {
                apps::icon_frame_from_path(&expanded, size).map(Into::into)
            } else {
                None
            }
        }
        // `File` 本身就是覆盖位图，没有系统图可取。
        IconSource::File { .. } => None,
    };

    system.or_else(|| read_override_bmp(entry.key, size))
}

/// 按 `(dll, index)` 取系统图标。
///
/// 优先 `PrivateExtractIconsW`（资源原生帧，按目标边长挑帧）；拿不到再用
/// `ExtractIconExW`（老式大图标）。提取后走 `apps` 的 `GetIconInfo` + `GetDIBits`
/// 栅格化与 alpha 兜底，失败返回 `None`。
pub fn dll_icon(dll: &str, index: i32, size: i32) -> Option<IconBitmap> {
    let size = size.clamp(1, MAX_PX);
    let wide: Vec<u16> = dll.encode_utf16().chain(std::iter::once(0)).collect();

    let mut icon: HICON = std::ptr::null_mut();
    let count = unsafe {
        PrivateExtractIconsW(
            wide.as_ptr(),
            index,
            size,
            size,
            &mut icon,
            std::ptr::null_mut(),
            1,
            0,
        )
    };
    if count == 0 || icon.is_null() {
        let mut large: HICON = std::ptr::null_mut();
        let count =
            unsafe { ExtractIconExW(wide.as_ptr(), index, &mut large, std::ptr::null_mut(), 1) };
        if count == 0 || large.is_null() {
            return None;
        }
        icon = large;
    }

    let frame = apps::icon_frame_at(icon as isize, size);
    unsafe {
        DestroyIcon(icon);
    }
    frame.map(Into::into)
}

/// 用户覆盖位图目录：`%APPDATA%\IsleDesk\icons`。取不到 `APPDATA` 时返回 `None`。
fn icons_dir() -> Option<std::path::PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    Some(
        std::path::PathBuf::from(appdata)
            .join("IsleDesk")
            .join("icons"),
    )
}

/// 读 `<icons_dir>\<key>.bmp`：32bpp（兼容 24bpp），BI_RGB，顶朝下 / 底朝上都支持。
///
/// alpha 通道全 0（老位图常见）时按不透明处理：绝不让整块变黑。读到形状不对、
/// 位深不支持或文件损坏一律返回 `None`，不 panic。
fn read_override_bmp(key: &str, size: i32) -> Option<IconBitmap> {
    let dir = icons_dir()?;
    let path = dir.join(format!("{key}.bmp"));
    let bytes = fs::read(path).ok()?;
    decode_bmp(&bytes, size)
}

/// 最小 BMP 解码器：只覆盖本模块兜底位图用到的子集（无压缩、24/32bpp）。
fn decode_bmp(bytes: &[u8], size: i32) -> Option<IconBitmap> {
    // BITMAPFILEHEADER: 2 + 4 + 4 + 4；BIH: 40。
    if bytes.len() < 14 + 40 || &bytes[0..2] != b"BM" {
        return None;
    }
    let le32 = |off: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?))
    };
    let width = le32(18)? as i32;
    let height_raw = le32(22)? as i32;
    let bit_count = u16::from_le_bytes(bytes[28..30].try_into().ok()?) as u32;
    let compression = le32(30)?;
    if width <= 0 || width > MAX_PX || height_raw == 0 || compression != 0 {
        return None;
    }
    if bit_count != 24 && bit_count != 32 {
        return None;
    }
    let bottom_up = height_raw > 0;
    let height = height_raw.abs();
    if height <= 0 || height > MAX_PX {
        return None;
    }
    let data_off = le32(10)? as usize;
    let bpp = (bit_count / 8) as usize;
    let stride = (width as usize * bpp).div_ceil(4) * 4;

    let mut px = Vec::with_capacity((width * height) as usize);
    for row in 0..height {
        // 底朝上：文件里最后一行是画面第一行。
        let file_row = if bottom_up { height - 1 - row } else { row };
        let base = data_off + file_row as usize * stride;
        if base + stride > bytes.len() {
            return None;
        }
        for col in 0..width {
            let off = base + col as usize * bpp;
            let b = bytes[off] as u32;
            let g = bytes[off + 1] as u32;
            let r = bytes[off + 2] as u32;
            let a = if bpp == 4 { bytes[off + 3] as u32 } else { 255 };
            px.push((a << 24) | (r << 16) | (g << 8) | b);
        }
    }

    // alpha 全 0 的老位图：按不透明处理（绝不出全黑方块）。
    if px.iter().all(|p| (p >> 24) == 0) {
        for p in px.iter_mut() {
            *p = (*p & 0x00FF_FFFF) | 0xFF00_0000;
        }
    }
    let premultiplied = premultiply(px);

    let frame = apps::Frame {
        w: width,
        h: height,
        px: premultiplied,
    };
    // 兜底位图未必是方形 / 目标边长：交给既有重采样对齐到 `size`。
    let resampled = apps::resample(&frame, size, size)?;
    Some(IconBitmap {
        px: resampled.px,
        w: resampled.w,
        h: resampled.h,
    })
}

/// 预乘：`c' = c * a / 255`，四舍五入；alpha 为 0 的像素整块清零。
fn premultiply(px: Vec<u32>) -> Vec<u32> {
    px.into_iter()
        .map(|p| {
            let a = p >> 24;
            match a {
                255 => p,
                0 => 0,
                _ => {
                    let r = ((p >> 16) & 0xFF) * a / 255;
                    let g = ((p >> 8) & 0xFF) * a / 255;
                    let b = (p & 0xFF) * a / 255;
                    (a << 24) | (r << 16) | (g << 8) | b
                }
            }
        })
        .collect()
}

/// 展开路径里的 `%VAR%`；取不到的变量替换为空串。
fn expand_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let var = &after[..end];
                let value = std::env::var(var).unwrap_or_default();
                out.push_str(&value);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(rest);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

impl From<apps::Frame> for IconBitmap {
    fn from(frame: apps::Frame) -> Self {
        Self {
            px: frame.px,
            w: frame.w,
            h: frame.h,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_list_has_at_least_forty_entries() {
        assert!(
            builtin_apps().len() >= 40,
            "清单只有 {} 项",
            builtin_apps().len()
        );
    }

    #[test]
    fn builtin_keys_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for entry in builtin_apps() {
            assert!(
                seen.insert(entry.key.to_ascii_lowercase()),
                "key 重复：{}",
                entry.key
            );
        }
    }

    #[test]
    fn expand_env_replaces_known_variable() {
        std::env::set_var("ISLE_TEST_VAR", "island");
        assert_eq!(expand_env(r"x\%ISLE_TEST_VAR%\y"), r"x\island\y");
        // 取不到的变量替换为空，分隔符保留。
        assert_eq!(expand_env(r"%ISLE_TEST_MISSING%\z"), r"\z");
    }

    #[test]
    fn decode_bmp_rejects_garbage() {
        assert!(decode_bmp(&[], 48).is_none());
        assert!(decode_bmp(b"not a bmp", 48).is_none());
        // 头对了但位深是 16bpp：本解码器不支持，返回 `None` 而不是 panic。
        let mut bytes = vec![0u8; 14 + 40];
        bytes[0] = b'B';
        bytes[1] = b'M';
        bytes[18..22].copy_from_slice(&8i32.to_le_bytes());
        bytes[22..26].copy_from_slice(&8i32.to_le_bytes());
        bytes[28..30].copy_from_slice(&16u16.to_le_bytes());
        assert!(decode_bmp(&bytes, 48).is_none());
    }

    #[test]
    fn premultiply_scales_color_by_alpha() {
        // 半透明红：预乘后红通道跟着掉到一半。
        assert_eq!(premultiply(vec![0x80FF_0000]), vec![0x8080_0000]);
        assert_eq!(premultiply(vec![0xFF12_3456]), vec![0xFF12_3456]);
        assert_eq!(premultiply(vec![0x0012_3456]), vec![0x0000_0000]);
    }
}
