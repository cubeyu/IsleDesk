//! `isled-genie-demo.exe` — Genie 最小化动画真机演示。
//!
//! 用法：
//! ```text
//! isled-genie-demo.exe --once                 # 抓当前前台窗口，朝屏幕底部中央播一次 genie
//! isled-genie-demo.exe --once --dump <abs>   # 同时把首/中/末三帧横排拼图落盘（.bmp）
//! isled-genie-demo.exe --once --hwnd <n>     # QA 定向：直接指定目标窗口句柄（十进制）
//! ```
//!
//! 只播动画，**不改**源窗口的窗口状态：不最小化、不改 z 序、不抢焦点。

#[cfg(windows)]
use isle_win32::genie_anim::FrameCapture;

fn main() {
    #[cfg(windows)]
    {
        match run() {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(4);
            }
        }
    }
    #[cfg(not(windows))]
    {
        println!("isled-genie-demo 仅在 Windows 上可运行（跨平台编译占位）");
    }
}

#[cfg(windows)]
fn run() -> Result<i32, String> {
    use isle_win32::apps;
    use isle_win32::genie_anim::{play_minimize_recorded, AnimRect};
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    apps::enable_dpi_awareness();

    let mut once = false;
    let mut dump: Option<String> = None;
    let mut hwnd_override: Option<isize> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => once = true,
            "--dump" => dump = Some(args.next().ok_or("--dump 需要一个路径参数")?),
            "--hwnd" => {
                let raw = args.next().ok_or("--hwnd 需要一个句柄参数")?;
                hwnd_override = Some(
                    raw.parse::<isize>()
                        .map_err(|_| format!("--hwnd 句柄不是合法整数: `{raw}`"))?,
                );
            }
            other => return Err(format!("未知参数 `{other}`")),
        }
    }
    if !once {
        return Err("演示请加 `--once`（只播一次，不改源窗口状态）".into());
    }

    let hwnd = match hwnd_override {
        Some(h) => h as windows_sys::Win32::Foundation::HWND,
        None => unsafe { GetForegroundWindow() },
    };
    if hwnd.is_null() {
        return Err("取不到目标窗口".into());
    }
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(hwnd, &mut rc) };
    let from = AnimRect {
        left: rc.left,
        top: rc.top,
        right: rc.right,
        bottom: rc.bottom,
    };
    if from.width() <= 0 || from.height() <= 0 {
        return Err("前台窗口矩形为空".into());
    }

    // 槽位：屏幕底部中央（Dock 位置），图标尺寸取 64 px。
    let (wx, wy, ww, wh) = apps::work_area().unwrap_or((0, 0, 1920, 1080));
    let icon = 64;
    let cx = wx + ww / 2;
    let bottom = wy + wh;
    let to = AnimRect {
        left: cx - icon / 2,
        top: bottom - icon,
        right: cx + icon / 2,
        bottom,
    };

    let mut frames: Vec<FrameCapture> = Vec::new();
    let result = play_minimize_recorded(hwnd as isize, from, to, &mut frames)
        .ok_or("genie 播放失败（抓快照 / 建分层窗口失败）")?;

    println!(
        "genie minimize: frames={} elapsed_ms={} from=({},{})-({},{}) to=({},{})-({},{})",
        result.frames,
        result.elapsed_ms,
        from.left,
        from.top,
        from.right,
        from.bottom,
        to.left,
        to.top,
        to.right,
        to.bottom
    );

    if let Some(path) = dump {
        write_bmp(&path, &frames).map_err(|e| format!("三帧拼图落盘失败：{e}"))?;
        println!("三帧拼图已写入 {path}");
    }
    Ok(0)
}

/// 把首 / 中 / 末三帧横排拼成一张 32bpp BMP（top-down，免引入图片编码器）。
#[cfg(windows)]
fn write_bmp(path: &str, frames: &[FrameCapture]) -> Result<(), String> {
    if frames.is_empty() {
        return Err("没有可落盘的帧".into());
    }
    let fw = frames[0].w as usize;
    let fh = frames[0].h as usize;
    let count = frames.len().max(3);
    let w = fw * count;
    let h = fh;
    let row_bytes = w * 4;
    let pixel_bytes = row_bytes * h;
    let file_size = 14 + 40 + pixel_bytes;

    let mut out: Vec<u8> = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER
    out.extend_from_slice(&0x4D42u16.to_le_bytes());
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER（biHeight 为负 = top-down）
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    // 像素（BGRA，u32 小端落字节即 BGRA）
    for row in 0..h {
        for col in 0..w {
            let slot = col / fw;
            let fx = col % fw;
            let px = frames
                .get(slot)
                .and_then(|f| f.px.get(row * fw + fx))
                .copied()
                .unwrap_or(0);
            out.extend_from_slice(&px.to_le_bytes());
        }
    }

    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(path, &out).map_err(|e| e.to_string())?;
    Ok(())
}
