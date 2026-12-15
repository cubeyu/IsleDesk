// wgcap —— Windows.Graphics.Capture 一次性抓帧取证工具（最小实现，spike 用完即弃）。
//
// 背景：WS_EX_NOREDIRECTIONBITMAP 的 DComp 窗口不进 GDI 截屏管线，
// CopyFromScreen / BitBlt 只能抓到纯黑；这里走 WGC 拿 DWM 合成后的第一帧，
// 出一张 PNG + 亮度统计 JSON。不是通用截屏工具。
//
// CLI 契约：
//   wgcap.exe --hwnd 0x0000000000DE086A -- out shot.png [--json meta.json]
//   wgcap.exe --monitor --out full.png [--json meta.json]

use std::time::Instant;

use windows::core::{factory, Interface};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};

// ---------------------------------------------------------------- 命令行解析

enum Source {
    Hwnd(isize),
    Monitor,
}

struct Args {
    source: Source,
    out: String,
    json: Option<String>,
}

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut args = raw.iter();
    let mut source: Option<Source> = None;
    let mut out: Option<String> = None;
    let mut json: Option<String> = None;

    while let Some(a) = args.next() {
        match a.as_str() {
            "--monitor" => source = Some(Source::Monitor),
            "--hwnd" => {
                let v = args.next().ok_or("--hwnd 缺少参数")?;
                let hwnd = parse_hwnd(&v).map_err(|e| format!("--hwnd 解析失败: {e}"))?;
                if hwnd == 0 {
                    return Err("--hwnd 不能为 0".into());
                }
                source = Some(Source::Hwnd(hwnd));
            }
            "--out" => out = Some(args.next().ok_or("--out 缺少参数")?.clone()),
            "--json" => json = Some(args.next().ok_or("--json 缺少参数")?.clone()),
            other => return Err(format!("未知参数: {other}")),
        }
    }

    let source = source.ok_or("必须指定 --hwnd 或 --monitor")?;
    let out = out.ok_or("缺少 --out")?;
    Ok(Args { source, out, json })
}

fn parse_hwnd(s: &str) -> Result<isize, String> {
    let s = s.trim();
    let v = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|e| e.to_string())?
    } else {
        s.parse::<i64>().map_err(|e| e.to_string())?
    };
    Ok(v as isize)
}

// ---------------------------------------------------------------- 错误模型

struct Fail {
    stage: String,
    err: String,
    hr: Option<String>,
}

impl Fail {
    fn from_winrt(stage: &str, e: windows::core::Error) -> Self {
        let hr = format!("0x{:08X}", e.code().0 as u32);
        Self {
            stage: stage.into(),
            err: e.message(),
            hr: Some(hr),
        }
    }

    fn msg(stage: &str, msg: impl Into<String>) -> Self {
        Self {
            stage: stage.into(),
            err: msg.into(),
            hr: None,
        }
    }
}

// ---------------------------------------------------------------- 统计结果

struct Stats {
    w: u32,
    h: u32,
    mean: f64,
    min: u32,
    max: u32,
    elapsed_ms: f64,
}

impl Stats {
    fn compute(w: u32, h: u32, bgra: &[u8], elapsed_ms: f64) -> Self {
        let n = (w as usize) * (h as usize);
        let mut sum = 0f64;
        let mut min = 255u32;
        let mut max = 0u32;
        for i in 0..n {
            let b = bgra[i * 4] as f64;
            let g = bgra[i * 4 + 1] as f64;
            let r = bgra[i * 4 + 2] as f64;
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            sum += l;
            let li = l.round() as u32;
            min = min.min(li);
            max = max.max(li);
        }
        Self {
            w,
            h,
            mean: sum / n as f64,
            min,
            max,
            elapsed_ms,
        }
    }
}

// ---------------------------------------------------------------- 主流程

fn run(args: &Args) -> Result<Stats, Fail> {
    set_dpi_aware();

    // STA + 当前线程 DispatcherQueue：缺了 WGC 激活直接 0x80070005
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| Fail::from_winrt("com-init", e))?;
    }
    let dq_opts = DispatcherQueueOptions {
        dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_STA,
    };
    let _dq = unsafe { CreateDispatcherQueueController(dq_opts) }
        .map_err(|e| Fail::from_winrt("dispatcher-queue", e))?;

    // D3D11 设备（BGRA 支持）
    let mut d3d_device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            windows::Win32::Foundation::HMODULE(std::ptr::null_mut()),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            Some(&mut context),
        )
        .map_err(|e| Fail::from_winrt("d3d11-device", e))?;
    }
    let d3d_device = d3d_device.ok_or_else(|| Fail::msg("d3d11-device", "设备为空"))?;
    let context = context.ok_or_else(|| Fail::msg("d3d11-device", "上下文为空"))?;

    let dxgi: IDXGIDevice = d3d_device
        .cast()
        .map_err(|e| Fail::from_winrt("dxgi-device", e))?;
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .map_err(|e| Fail::from_winrt("direct3d-device", e))?;
    let direct3d_device: IDirect3DDevice = inspectable
        .cast()
        .map_err(|e| Fail::from_winrt("direct3d-device", e))?;

    // 捕获项工厂：GraphicsCaptureItem 不能直接 new，必须走 interop
    let interop: IGraphicsCaptureItemInterop =
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| Fail::from_winrt("capture-factory", e))?;

    let item = unsafe {
        match args.source {
            Source::Hwnd(h) => {
                interop.CreateForWindow::<GraphicsCaptureItem>(HWND(h as *mut core::ffi::c_void))
            }
            Source::Monitor => {
                let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                interop.CreateForMonitor::<GraphicsCaptureItem>(hmon)
            }
        }
    }
    .map_err(|e| Fail::from_winrt("create-item", e))?;

    let size = item.Size().map_err(|e| Fail::from_winrt("item-size", e))?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct3d_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )
    .map_err(|e| Fail::from_winrt("frame-pool", e))?;
    let session = pool
        .CreateCaptureSession(&item)
        .map_err(|e| Fail::from_winrt("capture-session", e))?;
    session
        .StartCapture()
        .map_err(|e| Fail::from_winrt("start-capture", e))?;

    // 轮询抢第一帧；拿到即停
    let started = Instant::now();
    let frame = loop {
        if let Ok(f) = pool.TryGetNextFrame() {
            break f;
        }
        if started.elapsed().as_secs_f64() > 5.0 {
            return Err(Fail::msg("capture-timeout", "5 秒内未拿到第一帧"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };

    let _ = session.Close();
    let _ = pool.Close();

    let (w, h, bgra) = unsafe { read_frame(&frame, &d3d_device, &context)? };
    let stats = Stats::compute(w, h, &bgra, started.elapsed().as_secs_f64() * 1000.0);

    let png = encode_png(w, h, &bgra);
    write_file(&args.out, &png).map_err(|e| Fail::msg("write-png", e.to_string()))?;

    Ok(stats)
}

/// 从帧表面拷到 staging 纹理，Map 后读出 BGRA 像素（按 RowPitch 跨行，不按宽度直算）。
unsafe fn read_frame(
    frame: &Direct3D11CaptureFrame,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
) -> Result<(u32, u32, Vec<u8>), Fail> {
    let surface = frame
        .Surface()
        .map_err(|e| Fail::from_winrt("frame-surface", e))?;
    let access: IDirect3DDxgiInterfaceAccess = surface
        .cast()
        .map_err(|e| Fail::from_winrt("dxgi-access", e))?;
    let tex: ID3D11Texture2D = access
        .GetInterface()
        .map_err(|e| Fail::from_winrt("texture-2d", e))?;

    let mut desc = std::mem::zeroed::<D3D11_TEXTURE2D_DESC>();
    tex.GetDesc(&mut desc);

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: desc.Width,
        Height: desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging: Option<ID3D11Texture2D> = None;
    device
        .CreateTexture2D(&staging_desc, None, Some(&mut staging))
        .map_err(|e| Fail::from_winrt("staging-texture", e))?;
    let staging = staging.ok_or_else(|| Fail::msg("staging-texture", "staging 纹理为空"))?;

    context.CopyResource(&staging, &tex);

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    context
        .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        .map_err(|e| Fail::from_winrt("map-resource", e))?;

    let w = desc.Width as usize;
    let h = desc.Height as usize;
    let mut bgra = vec![0u8; w * h * 4];
    let src = mapped.pData as *const u8;
    for y in 0..h {
        let row_src = src.add(y * mapped.RowPitch as usize);
        let row_dst = bgra.as_mut_ptr().add(y * w * 4);
        std::ptr::copy_nonoverlapping(row_src, row_dst, w * 4);
    }
    context.Unmap(&staging, 0);

    Ok((desc.Width, desc.Height, bgra))
}

// ---------------------------------------------------------------- PNG 编码（自包含，无图像依赖）

fn encode_png(w: u32, h: u32, bgra: &[u8]) -> Vec<u8> {
    let row_bytes = (w as usize) * 4;
    let mut raw = Vec::with_capacity((h as usize) * (1 + row_bytes));
    for y in 0..h as usize {
        raw.push(0); // 滤波字节：None
        let row = &bgra[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            raw.push(px[2]); // R
            raw.push(px[1]); // G
            raw.push(px[0]); // B
            raw.push(px[3]); // A
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(&[137u8, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.push(8); // 位深
    ihdr.push(6); // 颜色类型 RGBA
    ihdr.push(0); // 压缩
    ihdr.push(0); // 滤波
    ihdr.push(0); // 隔行
    out.extend(png_chunk(b"IHDR", &ihdr));

    out.extend(png_chunk(b"IDAT", &zlib_stored(&raw)));
    out.extend(png_chunk(b"IEND", &[]));
    out
}

/// zlib 头 + 若干 deflate stored 块 + Adler32。不做压缩，只求合规可解码。
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    out.push(0x78);
    out.push(0x01);

    let mut offset = 0;
    while offset < data.len() {
        let len = std::cmp::min(65535, data.len() - offset);
        let bfinal = if offset + len == data.len() { 1 } else { 0 };
        out.push(bfinal); // BTYPE=00（stored）占 bit1-2，补零对齐
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&(!len as u16).to_le_bytes());
        out.extend_from_slice(&data[offset..offset + len]);
        offset += len;
    }

    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn png_chunk(type_: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(type_);
    out.extend_from_slice(data);

    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(type_);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

// ---------------------------------------------------------------- 工具

fn write_file(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, bytes)
}

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn success_json(source: &Source, s: &Stats) -> String {
    let source_name = match source {
        Source::Hwnd(_) => "hwnd",
        Source::Monitor => "monitor",
    };
    format!(
        "{{\"ok\":true,\"source\":\"{}\",\"w\":{},\"h\":{},\"mean_brightness\":{:.2},\"min\":{},\"max\":{},\"elapsed_ms\":{:.2}}}",
        source_name, s.w, s.h, s.mean, s.min, s.max, s.elapsed_ms
    )
}

fn fail_json(stage: &str, err: &str, hr: Option<&str>) -> String {
    format!(
        "{{\"ok\":false,\"stage\":\"{}\",\"err\":\"{}\",\"hresult\":\"{}\"}}",
        json_escape(stage),
        json_escape(err),
        hr.unwrap_or_default()
    )
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDpiAwarenessContext(value: isize) -> i32;
}

fn set_dpi_aware() {
    const PER_MONITOR_AWARE_V2: isize = -4;
    unsafe {
        SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2);
    }
}

// ---------------------------------------------------------------- 入口

fn main() {
    let exit = real_main();
    std::process::exit(exit);
}

fn opt_value(raw: &[String], flag: &str) -> Option<String> {
    let mut it = raw.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().cloned();
        }
    }
    None
}

fn real_main() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw) {
        Ok(a) => a,
        Err(msg) => {
            let line = fail_json("args", &msg, None);
            println!("{line}");
            if let Some(j) = opt_value(&raw, "--json") {
                let _ = write_file(&j, line.as_bytes());
            }
            return 2;
        }
    };

    match run(&args) {
        Ok(stats) => {
            let line = success_json(&args.source, &stats);
            println!("{line}");
            if let Some(j) = &args.json {
                let _ = write_file(j, line.as_bytes());
            }
            0
        }
        Err(f) => {
            let line = fail_json(&f.stage, &f.err, f.hr.as_deref());
            println!("{line}");
            if let Some(j) = &args.json {
                let _ = write_file(j, line.as_bytes());
            }
            1
        }
    }
}
