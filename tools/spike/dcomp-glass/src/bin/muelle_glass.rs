//! Glass-panel spike ported from Muelle (MIT).
//!
//! Source: https://github.com/crafter-station/Muelle — `spikes/src/bin/spike_glass.rs`
//! Copyright (c) 2026 Muelle contributors, MIT License. See THIRD_PARTY_NOTICES.md.
//!
//! Ported as-is for the DComp backdrop path: same window styles, same DWM opt-in
//! order, same `ICompositorDesktopInterop::CreateDesktopWindowTarget(hwnd, true)`,
//! same "let DefWindowProc handle WM_PAINT" message loop. Only the panel geometry
//! (495x155 DIP / radius 16 DIP) and the removal of the demo icons/control square
//! differ: this binary draws the glass plate only, no icons, no input region.
//!
//! Two upstream traps, carried over verbatim as comments:
//!   1. Energy Saver disables the host backdrop brush — the glass then renders
//!      as flat black until the DWM attribute is re-applied.
//!   2. Re-applying `SetWindowCompositionAttribute` on a live Windows 10
//!      composition HWND can access-violate inside `dwmcore.dll`. Windows 11
//!      re-enables through `DWMWA_USE_HOSTBACKDROPBRUSH` instead.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{env, time::Instant};

use windows_numerics::{Vector2, Vector3};

use windows::{
    System::DispatcherQueueController,
    UI::{
        Color,
        Composition::{Compositor, ContainerVisual, Desktop::DesktopWindowTarget},
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute},
            Gdi::{CreateRoundRectRgn, SetWindowRgn},
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{
                Composition::ICompositorDesktopInterop, CreateDispatcherQueueController,
                DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
            },
        },
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetSystemMetrics,
                KillTimer, MSG, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN,
                SW_SHOWNOACTIVATE, SetTimer, ShowWindow, WM_DESTROY, WM_TIMER, WNDCLASSW,
                WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_POPUP,
            },
        },
    },
    core::{BOOL, Interface, Result, w},
};

/// Panel geometry in physical pixels: 495x155 DIP at 150% -> 743x233 px, radius 16 DIP -> 24 px.
const WIN_W: i32 = 743;
const WIN_H: i32 = 233;
const SCALE: f32 = 1.5;
const PILL_W: f32 = 743.0;
const PILL_H: f32 = 233.0;
const PILL_RADIUS: f32 = 24.0;

const TIMER_QUIT: usize = 2;
/// Same value as `isle_win32::instance::WM_ISLEDESK_QUIT`.
const WM_ISLEDESK_QUIT: u32 = 0x8001;

fn margin_bottom() -> i32 {
    env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(60)
}

fn rgba(a: u8, r: u8, g: u8, b: u8) -> Color {
    Color { A: a, R: r, G: g, B: b }
}

fn window_origin() -> POINT {
    // SAFETY: Read-only metric queries.
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    POINT {
        x: (sw - WIN_W) / 2,
        y: sh - WIN_H - margin_bottom(),
    }
}

/// Visual tree: clipped host-backdrop glass, tint, bright rim. No icons.
fn build_visuals(compositor: &Compositor) -> Result<ContainerVisual> {
    let size = Vector2 { X: PILL_W, Y: PILL_H };

    let root = compositor.CreateContainerVisual()?;
    root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;

    let pill = compositor.CreateContainerVisual()?;
    pill.SetSize(size)?;
    pill.SetOffset(Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
    let geometry = compositor.CreateRoundedRectangleGeometry()?;
    geometry.SetSize(size)?;
    geometry.SetCornerRadius(Vector2 { X: PILL_RADIUS, Y: PILL_RADIUS })?;
    pill.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;

    let backdrop = compositor.CreateSpriteVisual()?;
    backdrop.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
    backdrop.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
    pill.Children()?.InsertAtBottom(&backdrop)?;

    // Upstream tint: 46/255 white.
    let tint = compositor.CreateSpriteVisual()?;
    tint.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
    tint.SetBrush(&compositor.CreateColorBrushWithColor(rgba(46, 255, 255, 255))?)?;
    pill.Children()?.InsertAtTop(&tint)?;
    root.Children()?.InsertAtTop(&pill)?;

    let rim_geometry = compositor.CreateRoundedRectangleGeometry()?;
    rim_geometry.SetSize(Vector2 { X: size.X - 1.0, Y: size.Y - 1.0 })?;
    rim_geometry.SetOffset(Vector2 { X: 0.5, Y: 0.5 })?;
    rim_geometry.SetCornerRadius(Vector2 { X: PILL_RADIUS, Y: PILL_RADIUS })?;
    let rim = compositor.CreateSpriteShapeWithGeometry(&rim_geometry)?;
    rim.SetStrokeBrush(&compositor.CreateColorBrushWithColor(rgba(110, 255, 255, 255))?)?;
    rim.SetStrokeThickness(1.0)?;
    let rim_visual = compositor.CreateShapeVisual()?;
    rim_visual.SetSize(size)?;
    rim_visual.SetOffset(Vector3 { X: 0.0, Y: 0.0, Z: 0.0 })?;
    rim_visual.Shapes()?.Append(&rim)?;
    root.Children()?.InsertAtTop(&rim_visual)?;

    Ok(root)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if w.0 == TIMER_QUIT => {
            // SAFETY: Ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_ISLEDESK_QUIT => {
            // SAFETY: Same as above. No extra `IsleDesk` handler may sit in front of it.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_QUIT);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Same as above.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // WM_PAINT is deliberately left to DefWindowProc: it validates the update
        // region. Handling it by hand here was what produced the 7k/s WM_PAINT storm.
        // SAFETY: Standard message forwarding.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

fn main() -> Result<()> {
    let seconds: u32 = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let started = Instant::now();

    // SAFETY: Single-threaded Win32/WinRT initialization; all passed pointers
    // remain valid for the duration of the call.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;

        // The compositor requires a dispatcher queue on this thread (upstream uses
        // DQTAT_COM_NONE and no explicit CoInitializeEx; ours needed STA — kept as-is
        // here because this file is the upstream shape).
        let _queue: DispatcherQueueController =
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            })?;

        let instance = GetModuleHandleW(None)?;
        let class = w!("IsleDesk.MuelleGlass");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        });

        let origin = window_origin();
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("IsleDesk muelle glass"),
            WS_POPUP,
            origin.x,
            origin.y,
            WIN_W,
            WIN_H,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        // The DWM opt-in must land before the compositor target is created.
        let enable = BOOL::from(true);
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const enable).cast(),
            std::mem::size_of::<BOOL>() as u32,
        )?;

        let compositor = Compositor::new()?;
        let target: DesktopWindowTarget = compositor
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(hwnd, true)?;
        target.SetRoot(&build_visuals(&compositor)?)?;

        // Match the input region to the panel outline; ownership transfers to the system.
        let d = (PILL_RADIUS * SCALE * 2.0) as i32;
        let region = CreateRoundRectRgn(0, 0, WIN_W + 1, WIN_H + 1, d, d);
        SetWindowRgn(hwnd, Some(region), true);

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if seconds > 0 {
            SetTimer(Some(hwnd), TIMER_QUIT, seconds * 1000, None);
        }

        println!(
            "muelle-glass: ready hwnd=0x{:08X} pos={},{} size={}x{} panel={}x{}@{} radius={} scale={} secs={} dpi_ctx=v2",
            hwnd.0 as usize,
            origin.x,
            origin.y,
            WIN_W,
            WIN_H,
            PILL_W,
            PILL_H,
            SCALE,
            PILL_RADIUS,
            SCALE,
            seconds
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
        println!("muelle-glass: exit after {}ms", started.elapsed().as_millis());
    }
    Ok(())
}