// IsleDesk DComp 玻璃 spike —— 只为拿一张对照表，用完即弃。
//
// 两条后端：
//   ISLEDESK_GLASS=dcomp   Compositor + CreateHostBackdropBrush + DesktopWindowTarget（DWM 实时合成，零抓屏）
//   ISLEDESK_GLASS=ulw     现状路线最小复现：启动抓一次桌面 → CPU 模糊 → UpdateLayeredWindow（死快照）
//
// 纪律：不碰 bins/isled/src/dock.rs、不碰 design/tokens.json；ULW 路径不删，靠开关切换。
//
// Muelle 的两个坑（照抄）：
//   1) 系统「节能模式 / Energy Saver」开启时，Windows 会禁掉 host backdrop brush，画面会发黑/丢失，
//      必须检测并降级（这里只在 --diagnose 里报出电源状态，不自动切换，spike 不做产品逻辑）。
//   2) Win10 在**活**的 composition HWND 上重复调 SetWindowCompositionAttribute 会 AV 崩在 dwmcore.dll。
//      本 spike 的 dcomp 路径完全不调 SetWindowCompositionAttribute，只在 Win10 回退分支才用，且只调一次。

use std::io::Write as _;

use windows_numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, SpriteVisual, Visual};

use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY, BLENDFUNCTION, BeginPaint, EndPaint,
    PAINTSTRUCT, AC_SRC_ALPHA, AC_SRC_OVER,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_ISLEDESK_QUIT: u32 = 0x8001; // 与 isle_win32::instance 同值（32769）
const CLASS_NAME: &str = "IsleDesk.DcompSpike\0";
const ID_TIMER_HOVER: usize = 1;

// DIP 495x155、圆角 16 DIP（150% -> 743x233 / 24px），写死，不换数。
const DIP_W: f32 = 495.0;
const DIP_H: f32 = 155.0;
const DIP_R: f32 = 16.0;
const DIP_DPI: f32 = 144.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Backend {
    Dcomp,
    Ulw,
}

impl Backend {
    fn name(self) -> &'static str {
        match self {
            Backend::Dcomp => "dcomp",
            Backend::Ulw => "ulw",
        }
    }
}

struct State {
    backend: Backend,
    w: i32,
    h: i32,
    radius: f32,
    compositor: Option<Compositor>,
    root: Option<windows::UI::Composition::ContainerVisual>,
    marker: Option<SpriteVisual>,
    target: Option<DesktopWindowTarget>,
    dq: Option<windows::System::DispatcherQueueController>,
    host_opt_in: bool,
    snapshot: Vec<u8>,
    hover: Option<(i32, i32)>,
    tracking: bool,
}

static mut STATE: Option<State> = None;

fn state() -> &'static mut State {
    unsafe { (*std::ptr::addr_of_mut!(STATE)).as_mut().unwrap() }
}

fn log(msg: &str) {
    println!("{msg}");
    let _ = std::io::stdout().flush();
}

fn phys(dip: f32, dpi: f32) -> i32 {
    (dip * dpi / 96.0).round() as i32
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--diagnose") {
        let host = host_backdrop_available();
        log(&format!(
            "glass: {} (host backdrop) avail={} host_opted_in={} build={} dpi={} panel={}x{} radius={} energy_saver={}",
            std::env::var("ISLEDESK_GLASS").unwrap_or_else(|_| "dcomp".into()),
            if host { 1 } else { 0 },
            if host { 1 } else { 0 },
            os_build(),
            DIP_DPI as i32,
            phys(DIP_W, DIP_DPI),
            phys(DIP_H, DIP_DPI),
            (DIP_R * DIP_DPI / 96.0) as i32,
            if energy_saver_on() { 1 } else { 0 }
        ));
        return;
    }

    let backend = match std::env::var("ISLEDESK_GLASS")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "ulw" => Backend::Ulw,
        _ => Backend::Dcomp,
    };
    let dpi = std::env::var("ISLEDESK_SPIKE_DPI")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(DIP_DPI);
    let w = phys(DIP_W, dpi);
    let h = phys(DIP_H, dpi);
    let radius = DIP_R * dpi / 96.0;

    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls: Vec<u16> = CLASS_NAME.encode_utf16().collect();
        let title: Vec<u16> = "IsleDesk DComp Spike".encode_utf16().chain([0u16]).collect();
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.lpszClassName = cls.as_ptr();
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = std::ptr::null_mut();
        if RegisterClassW(&wc) == 0 {
            log(&format!(
                "error: RegisterClassW failed {}",
                std::io::Error::last_os_error()
            ));
            std::process::exit(1);
        }

        let mut ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        if backend == Backend::Dcomp {
            ex |= WS_EX_NOREDIRECTIONBITMAP;
        } else {
            ex |= WS_EX_LAYERED;
        }

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = (sw - w) / 2;
        let y = sh - h - phys(40.0, dpi);

        let hwnd = CreateWindowExW(
            ex,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            log(&format!(
                "error: CreateWindowExW failed {}",
                std::io::Error::last_os_error()
            ));
            std::process::exit(1);
        }

        let mut st = State {
            backend,
            w,
            h,
            radius,
            compositor: None,
            root: None,
            marker: None,
            target: None,
            dq: None,
            host_opt_in: false,
            snapshot: Vec::new(),
            hover: None,
            tracking: false,
        };

        if backend == Backend::Dcomp {
            match init_dcomp(hwnd, w, h, radius) {
                Ok((comp, root, marker, target, dq, opted)) => {
                    st.compositor = Some(comp);
                    st.root = Some(root);
                    st.marker = Some(marker);
                    st.target = Some(target);
                    st.dq = dq;
                    st.host_opt_in = opted;
                    log(&format!(
                        "glass: dcomp (host backdrop) avail={} host_opted_in={} panel={}x{} radius={}",
                        if host_backdrop_available() { 1 } else { 0 },
                        if opted { 1 } else { 0 },
                        w,
                        h,
                        radius as i32
                    ));
                }
                Err(e) => {
                    log(&format!("error: dcomp init failed: {e}"));
                    DestroyWindow(hwnd);
                    std::process::exit(3);
                }
            }
        } else {
            st.snapshot = capture_once(x, y, w, h, radius);
            log(&format!(
                "glass: ulw (single snapshot) panel={}x{} radius={} bytes={}",
                w,
                h,
                radius as i32,
                st.snapshot.len()
            ));
        }

        STATE = Some(st);

        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if backend == Backend::Ulw {
            present_ulw(hwnd);
        }

        log(&format!(
            "ready hwnd=0x{:08X} pos={},{} size={}x{}",
            hwnd as usize, x, y, w, h
        ));

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // CreateWindowExW 期间就会派消息（WM_NCCREATE 等），此时 STATE 还没装
    if (*std::ptr::addr_of!(STATE)).is_none() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let st = state();
            st.hover = Some((x, y));
            if !st.tracking {
                let mut tme: TRACKMOUSEEVENT = std::mem::zeroed();
                tme.cbSize = std::mem::size_of::<TRACKMOUSEEVENT>() as u32;
                tme.dwFlags = TME_LEAVE;
                tme.hwndTrack = hwnd;
                TrackMouseEvent(&mut tme);
                st.tracking = true;
            }
            if st.backend == Backend::Ulw {
                present_ulw(hwnd);
            } else {
                // 悬停期间才起定时器，静止时不占 CPU
                SetTimer(hwnd, ID_TIMER_HOVER, 16, None);
            }
            0
        }
        WM_MOUSELEAVE => {
            let st = state();
            st.hover = None;
            st.tracking = false;
            KillTimer(hwnd, ID_TIMER_HOVER);
            if st.backend == Backend::Ulw {
                present_ulw(hwnd);
            } else {
                set_marker(None);
            }
            0
        }
        WM_TIMER => {
            if wparam == ID_TIMER_HOVER {
                let st = state();
                if st.backend == Backend::Dcomp {
                    let hv = st.hover;
                    set_marker(hv);
                }
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            BeginPaint(hwnd, &mut ps);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        m if m == WM_ISLEDESK_QUIT => {
            log("quit: WM_ISLEDESK_QUIT");
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ---------------------------------------------------------------- dcomp

type DcompParts = (
    Compositor,
    windows::UI::Composition::ContainerVisual,
    SpriteVisual,
    DesktopWindowTarget,
    Option<windows::System::DispatcherQueueController>,
    bool,
);

fn init_dcomp(hwnd: HWND, w: i32, h: i32, radius: f32) -> windows::core::Result<DcompParts> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }

    // Compositor 要求当前线程已有 DispatcherQueue，否则 CreateDesktopWindowTarget 直接 0x80070005
    let opts = windows::Win32::System::WinRT::DispatcherQueueOptions {
        dwSize: std::mem::size_of::<windows::Win32::System::WinRT::DispatcherQueueOptions>() as u32,
        threadType: windows::Win32::System::WinRT::DQTYPE_THREAD_CURRENT,
        apartmentType: windows::Win32::System::WinRT::DQTAT_COM_STA,
    };
    let dq = unsafe { windows::Win32::System::WinRT::CreateDispatcherQueueController(opts) }.ok();

    // windows-sys 的 HWND 是 *mut c_void，windows crate 的 HWND 也是 *mut c_void
    let dcomp_hwnd = windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void);

    // DWMWA_USE_HOSTBACKDROPBRUSH = 38：让 DWM 用宿主背景刷合成这个窗口
    let on: i32 = 1;
    let opted = unsafe {
        windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            dcomp_hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(38),
            &on as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
        .is_ok()
    };

    let compositor = Compositor::new()?;
    // 工厂在 ICompositorDesktopInterop 上，不在 DesktopWindowTarget 的静态方法里
    let interop: windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop =
        windows::core::Interface::cast(&compositor)?;
    let target = unsafe { interop.CreateDesktopWindowTarget(dcomp_hwnd, false)? };

    let root = compositor.CreateContainerVisual()?;
    root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;

    let backdrop = compositor.CreateHostBackdropBrush()?;
    let glass = compositor.CreateSpriteVisual()?;
    glass.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
    glass.SetBrush(&backdrop)?;

    let geo = compositor.CreateRoundedRectangleGeometry()?;
    geo.SetSize(Vector2 {
        X: w as f32,
        Y: h as f32,
    })?;
    geo.SetCornerRadius(Vector2 {
        X: radius,
        Y: radius,
    })?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geo)?;
    glass.SetClip(&clip)?;

    let marker = compositor.CreateSpriteVisual()?;
    marker.SetSize(Vector2 { X: 18.0, Y: 18.0 })?;
    marker.SetIsVisible(false)?;
    let brush = compositor.CreateColorBrush()?;
    brush.SetColor(Color {
        A: 255,
        R: 255,
        G: 0,
        B: 255,
    })?;
    marker.SetBrush(&brush)?;

    let children = root.Children()?;
    children.InsertAtBottom(&glass)?;
    children.InsertAtTop(&marker)?;

    target.SetRoot(&root)?;

    Ok((compositor, root, marker, target, dq, opted))
}

fn set_marker(pos: Option<(i32, i32)>) {
    let st = state();
    if let Some(m) = st.marker.as_ref() {
        match pos {
            Some((x, y)) => {
                let x = x.clamp(0, st.w - 18);
                let y = y.clamp(0, st.h - 18);
                let _ = m.SetOffset(Vector3 {
                    X: x as f32,
                    Y: y as f32,
                    Z: 0.0,
                });
                let _ = m.SetIsVisible(true);
            }
            None => {
                let _ = m.SetIsVisible(false);
            }
        }
    }
}

// ---------------------------------------------------------------- ulw

/// 只抓一次：这就是「启动死快照」的复现。之后永不重采。
fn capture_once(x: i32, y: i32, w: i32, h: i32, radius: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // top-down
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB as u32;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        SelectObject(mem, dib);
        let _ = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);
        std::ptr::copy_nonoverlapping(bits as *const u8, buf.as_mut_ptr(), buf.len());
        DeleteObject(dib);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
    }

    let (wi, hi) = (w as usize, h as usize);
    let mut rgb = vec![0f32; wi * hi * 3];
    for i in 0..wi * hi {
        rgb[i * 3] = buf[i * 4 + 2] as f32;
        rgb[i * 3 + 1] = buf[i * 4 + 1] as f32;
        rgb[i * 3 + 2] = buf[i * 4] as f32;
    }
    let mut tmp = rgb.clone();
    for _ in 0..3 {
        box_blur(&mut rgb, &mut tmp, wi, hi, 9);
    }
    for i in 0..wi * hi {
        for c in 0..3 {
            rgb[i * 3 + c] = rgb[i * 3 + c] * 0.88 + 255.0 * 0.12;
        }
    }

    let mut out = vec![0u8; wi * hi * 4];
    for yy in 0..hi {
        for xx in 0..wi {
            let i = yy * wi + xx;
            let a = round_alpha(xx as f32, yy as f32, w as f32, h as f32, radius);
            out[i * 4] = rgb[i * 3 + 2] as u8;
            out[i * 4 + 1] = rgb[i * 3 + 1] as u8;
            out[i * 4 + 2] = rgb[i * 3] as u8;
            out[i * 4 + 3] = a;
        }
    }
    out
}

fn box_blur(src: &mut [f32], tmp: &mut [f32], w: usize, h: usize, r: i32) {
    let r = r as isize;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            let mut n = 0f32;
            for dx in -r..=r {
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let i = (y * w + sx) * 3;
                acc[0] += tmp[i];
                acc[1] += tmp[i + 1];
                acc[2] += tmp[i + 2];
                n += 1.0;
            }
            let o = (y * w + x) * 3;
            src[o] = acc[0] / n;
            src[o + 1] = acc[1] / n;
            src[o + 2] = acc[2] / n;
        }
    }
    tmp.copy_from_slice(src);
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 3];
            let mut n = 0f32;
            for dy in -r..=r {
                let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                let i = (sy * w + x) * 3;
                acc[0] += tmp[i];
                acc[1] += tmp[i + 1];
                acc[2] += tmp[i + 2];
                n += 1.0;
            }
            let o = (y * w + x) * 3;
            src[o] = acc[0] / n;
            src[o + 1] = acc[1] / n;
            src[o + 2] = acc[2] / n;
        }
    }
}

fn round_alpha(x: f32, y: f32, w: f32, h: f32, r: f32) -> u8 {
    let cx = x + 0.5 - w * 0.5;
    let cy = y + 0.5 - h * 0.5;
    let hw = w * 0.5 - r;
    let hh = h * 0.5 - r;
    let dx = (cx.abs() - hw).max(0.0);
    let dy = (cy.abs() - hh).max(0.0);
    let d = (dx * dx + dy * dy).sqrt();
    let cov = (r - d + 0.5).clamp(0.0, 1.0);
    (cov * 255.0) as u8
}

fn present_ulw(hwnd: HWND) {
    let st = state();
    if st.snapshot.is_empty() {
        return;
    }
    let (w, h) = (st.w, st.h);
    let mut buf = st.snapshot.clone();
    if let Some((hx, hy)) = st.hover {
        for yy in hy..(hy + 18).min(h) {
            for xx in hx..(hx + 18).min(w) {
                if xx < 0 || yy < 0 {
                    continue;
                }
                let i = ((yy * w + xx) * 4) as usize;
                buf[i] = 255;
                buf[i + 1] = 0;
                buf[i + 2] = 255;
                buf[i + 3] = 255;
            }
        }
    }

    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB as u32;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        SelectObject(mem, dib);
        std::ptr::copy_nonoverlapping(buf.as_ptr(), bits as *mut u8, buf.len());

        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        let pt_dst = POINT {
            x: wr.left,
            y: wr.top,
        };
        let size = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd, screen, &pt_dst, &size, mem, &pt_src, 0, &blend, ULW_ALPHA,
        );
        DeleteObject(dib);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

// ---------------------------------------------------------------- 环境探测

/// RtlGetVersion 是唯一不说谎的（GetVersionEx 会被 manifest 撒谎）
fn os_build() -> u32 {
    #[repr(C)]
    struct OsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }
    unsafe {
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> i32;
        }
        let mut info: OsVersionInfoW = std::mem::zeroed();
        info.dw_os_version_info_size = std::mem::size_of::<OsVersionInfoW>() as u32;
        let _ = RtlGetVersion(&mut info);
        info.dw_build_number
    }
}

fn host_backdrop_available() -> bool {
    // Composition host backdrop 要 17763+；DWMWA_USE_HOSTBACKDROPBRUSH 要 Win11 22000+
    os_build() >= 22000
}

fn energy_saver_on() -> bool {
    #[repr(C)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
        reserved1: u8,
    }
    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
        }
        let mut s: SystemPowerStatus = std::mem::zeroed();
        if GetSystemPowerStatus(&mut s) == 0 {
            return false;
        }
        s.system_status_flag == 1
    }
}