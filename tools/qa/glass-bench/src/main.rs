//! 玻璃合成 A/B 验台。
//!
//! 为什么要有它：Dock 的绘制代码在 `bins/isled/src/dock.rs`，本轮不由本工作流改动
//! （同事正在改），所以"玻璃到底长什么样"没法靠 Dock 自己证明。这个验台绕开 Dock，
//! 直接调用 `isle_core::glass::render_plate` + `isle_win32::glass`，把同一块玻璃铺到
//! **真实桌面**上的一块分层窗口里，供：
//!
//! - 人眼判断质感（是否接近 macOS 液态玻璃，是否又是"平灰半透明白块"）
//! - PowerShell + `Graphics.CopyFromScreen` 像素级截图取证
//! - 三套候选（磨砂 / 折射边缘 / 高光+内阴影全开）在同一背景下的对照
//!
//! 用法：
//! ```text
//! set ISLEDESK_GLASS_VARIANT=refract   # frosted | refract | bloom，缺省取 tokens 的默认候选
//! set ISLEDESK_BENCH_INK=1             # 深色实例
//! set ISLEDESK_BENCH_MATTE=1           # 垫一块深色窗口当背景（"深色窗口背景"那张对照）
//! glass-bench.exe                      # 数字键 1/2/3 切候选，Esc / Q 退出
//! ```
//!
//! 它不修改任何产品行为，也不进发布产物。

fn main() {
    #[cfg(windows)]
    imp::run();
    #[cfg(not(windows))]
    {
        eprintln!("glass-bench 只在 Windows 上有意义（分层窗口 + 桌面采集）");
        std::process::exit(2);
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    use isle_core::glass::{render_plate, PanelSpec, Params, Plate, Sample};
    use isle_core::tokens::{self, glass as gt, MaterialKind};
    use isle_win32::glass::{self as bd, Rect};
    use isle_win32::input;
    use isle_win32::qa_pipe::{self, DumpFn, QaServer};
    use isle_win32::surface::{present, Dib};
    use isle_win32::{apps, RawHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
        PostQuitMessage, RegisterClassW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
        HWND_TOPMOST, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_DESTROY,
        WM_KEYDOWN, WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const CLASS: &str = "IsleDesk.GlassBench";
    /// 深色背景垫：一块纯深色的普通窗口，垫在面板下面，用来复现"深色窗口背景"那张对照。
    const MATTE_CLASS: &str = "IsleDesk.GlassBench.Matte";
    /// 垫底色（深灰蓝，接近 Win11 深色窗口底色）。
    const MATTE_COLOR: u32 = 0x0012_1418;
    const TIMER_ID: usize = 1;
    const TIMER_MS: u32 = 80;
    const VK_ESCAPE: usize = 0x1B;
    const VK_Q: usize = 0x51;
    /// `WM_MOUSELEAVE`（windows-sys 在 Controls 特性下，验台不引该特性，这里按契约常量补齐）。
    const WM_MOUSELEAVE: u32 = 0x02A3;
    /// 采不到桌面时（非交互桌面 / 远程会话）用的兜底底色：只是不崩，**不能当验收**。
    const FALLBACK_BG: u32 = 0xFF20_2430;

    /// 深色背景垫的窗口句柄（退出时销毁）。
    static MATTE: AtomicIsize = AtomicIsize::new(0);
    /// 单实例验台：全局槽位存状态（不用 `static mut`，免得踩 UB）。
    static BENCH: OnceLock<Mutex<Option<Bench>>> = OnceLock::new();

    struct Bench {
        hwnd: RawHandle,
        dib: Dib,
        panel: Rect,
        frame: Rect,
        shadow_margin: i32,
        dpi: u32,
        ink: bool,
        /// 窗口能否排除出捕获：能则直接 BitBlt（不闪），不能则退回"隐藏—采—显示"。
        excluded: bool,
        variants: [&'static str; 3],
        current: usize,
        frames: u64,
        /// QA 注入的客户区悬停坐标（`None` = 无标记）。确定性绘制，不带时间戳。
        hover: Option<(i32, i32)>,
        /// QA 管道服务句柄：存活期间管道在线，析构即停服。
        qa: Option<QaServer>,
    }

    /// 圆角矩形有向距离（正 = 在外侧），与 `isle_core::glass` 的遮罩同口径。
    fn sdf_round(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
        let r = r.clamp(0.0, w.min(h) / 2.0);
        let cx = (w - 1.0) / 2.0;
        let cy = (h - 1.0) / 2.0;
        let qx = (x - cx).abs() - (w / 2.0 - r);
        let qy = (y - cy).abs() - (h / 2.0 - r);
        let ax = qx.max(0.0);
        let ay = qy.max(0.0);
        (ax * ax + ay * ay).sqrt() + qx.max(qy).min(0.0) - r
    }

    /// 外投影：把 `material.shadow` 的每一层按"高斯衰减的有向距离"铺开。
    ///
    /// 面板本体不带影子（窗口层负责），但验收照片少了影子就像贴纸。这里用 SDF +
    /// 指数衰减近似高斯，和真高斯在小模糊半径下肉眼无差，且不需要额外缓冲。
    #[allow(clippy::too_many_arguments)]
    fn soft_shadow(
        dst: &mut [u32],
        dw: i32,
        dh: i32,
        margin: i32,
        pw: i32,
        ph: i32,
        m: &isle_core::tokens::Material,
        dpi: u32,
    ) {
        let scale = dpi as f32 / 96.0;
        let radius = m.radius as f32 * scale;
        for sh in m.shadow.iter() {
            let sigma = (sh.blur as f32 * scale * 0.5).max(1.0);
            let ox = sh.dx as f32 * scale;
            let oy = sh.dy as f32 * scale;
            for y in 0..dh {
                for x in 0..dw {
                    let px = x as f32 - margin as f32 - ox;
                    let py = y as f32 - margin as f32 - oy;
                    let d = sdf_round(px, py, pw as f32, ph as f32, radius);
                    let t = (d.max(0.0) / sigma).clamp(0.0, 4.0);
                    let falloff = (-t * t).exp();
                    if falloff < 0.002 {
                        continue;
                    }
                    let a = sh.color.a * falloff;
                    if a <= 0.0 {
                        continue;
                    }
                    let i = (y * dw + x) as usize;
                    // src-over（预乘）：dst = src + dst*(1-sa)
                    let da = ((dst[i] >> 24) & 0xFF) as f32 / 255.0;
                    let db = (dst[i] & 0xFF) as f32;
                    let dg = ((dst[i] >> 8) & 0xFF) as f32;
                    let dr = ((dst[i] >> 16) & 0xFF) as f32;
                    let ob = sh.color.b as f32 * a + db * (1.0 - a);
                    let og = sh.color.g as f32 * a + dg * (1.0 - a);
                    let or = sh.color.r as f32 * a + dr * (1.0 - a);
                    let oa = a + da * (1.0 - a);
                    let pack = |v: f32| v.round().clamp(0.0, 255.0) as u32;
                    dst[i] =
                        ((pack(oa * 255.0)) << 24) | (pack(or) << 16) | (pack(og) << 8) | pack(ob);
                }
            }
        }
    }

    /// 预乘 src-over：把 `pw×ph` 的板贴到 `dst` 的 (ox,oy)。
    #[allow(clippy::too_many_arguments)]
    fn composite_over(
        dst: &mut [u32],
        dw: i32,
        dh: i32,
        ox: i32,
        oy: i32,
        src: &[u32],
        pw: i32,
        ph: i32,
    ) {
        for y in 0..ph {
            let dy = oy + y;
            if dy < 0 || dy >= dh {
                continue;
            }
            for x in 0..pw {
                let dx = ox + x;
                if dx < 0 || dx >= dw {
                    continue;
                }
                let s = src[(y * pw + x) as usize];
                let sa = ((s >> 24) & 0xFF) as f32 / 255.0;
                if sa <= 0.0 {
                    continue;
                }
                let i = (dy * dw + dx) as usize;
                let da = ((dst[i] >> 24) & 0xFF) as f32 / 255.0;
                let db = (dst[i] & 0xFF) as f32;
                let dg = ((dst[i] >> 8) & 0xFF) as f32;
                let dr = ((dst[i] >> 16) & 0xFF) as f32;
                let sb = (s & 0xFF) as f32;
                let sg = ((s >> 8) & 0xFF) as f32;
                let sr = ((s >> 16) & 0xFF) as f32;
                let ob = sb + db * (1.0 - sa);
                let og = sg + dg * (1.0 - sa);
                let or = sr + dr * (1.0 - sa);
                let oa = sa + da * (1.0 - sa);
                let pack = |v: f32| v.round().clamp(0.0, 255.0) as u32;
                dst[i] = ((pack(oa * 255.0)) << 24) | (pack(or) << 16) | (pack(og) << 8) | pack(ob);
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn variant_names() -> [&'static str; 3] {
        let mut out = ["", "", ""];
        for (i, v) in gt::VARIANTS.iter().enumerate().take(3) {
            out[i] = v.name;
        }
        out
    }

    fn variant_index(name: &str) -> usize {
        gt::VARIANTS
            .iter()
            .position(|v| v.name == name)
            .or_else(|| {
                gt::VARIANTS
                    .iter()
                    .position(|v| v.name == gt::DEFAULT_VARIANT)
            })
            .unwrap_or(0)
    }

    fn slot() -> &'static Mutex<Option<Bench>> {
        BENCH.get_or_init(|| Mutex::new(None))
    }

    /// 借用一次状态：拿不到锁就什么也不做，不 panic。
    fn with_bench<R>(f: impl FnOnce(&mut Bench) -> R) -> Option<R> {
        let mut g = slot().lock().ok()?;
        g.as_mut().map(f)
    }

    unsafe extern "system" fn matte_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run() {
        apps::enable_dpi_awareness();
        let Some((wx, wy, ww, wh)) = apps::work_area() else {
            eprintln!("[bench] 取不到工作区");
            return;
        };
        let hinstance = unsafe { GetModuleHandleW(std::ptr::null_mut()) };

        let class = wide(CLASS);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        unsafe {
            RegisterClassW(&wc);
        }
        let title = wide("IsleDesk Glass Bench");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            eprintln!("[bench] CreateWindowExW 失败");
            return;
        }
        // 静态取证模式：一次性合成后不再重绘（截图脚本用）。
        //
        // 注意 `WDA_EXCLUDEFROMCAPTURE` 会把窗口从**所有**捕获里剔除，包括
        // `Graphics.CopyFromScreen`——那样截出来的图里根本没有玻璃。所以静态模式
        // 不设排除，改为"在 ShowWindow 之前就把桌面采好"（此时窗口不可见，不会采到自己）。
        let static_mode = std::env::var("ISLEDESK_BENCH_STATIC")
            .map(|v| v == "1")
            .unwrap_or(false);
        // 动态模式下关掉"窗口出现在捕获里"，之后每帧都能直接 BitBlt，不必隐藏（隐藏会闪）。
        let excluded = !static_mode && bd::exclude_from_capture(hwnd as RawHandle);
        let hwnd = hwnd as RawHandle;
        let dpi = apps::window_dpi(hwnd);
        let scale = dpi as f32 / 96.0;

        // 面板：宽度取工作区 70%（上限 980 DIP），高度 = Dock 厚度，贴底留边距。
        let panel_w = ((ww as f32 * 0.7).min(980.0 * scale)) as i32;
        let panel_h = (tokens::size::DOCK_THICKNESS as f32 * scale).round() as i32;
        let margin = (tokens::size::DOCK_EDGE_MARGIN as f32 * scale).round() as i32;
        // 垂直位置：缺省贴底（真实 Dock 的位置）；取证时可用 ISLEDESK_BENCH_Y 指定
        // 0..1 的比例，把面板挪到壁纸中段的彩色/高对比区域——贴底那条背景往往是一条
        // 高频条纹带，模糊之后什么都看不见，反而看不清管线本身长什么样。
        let y_ratio = std::env::var("ISLEDESK_BENCH_Y")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v.clamp(0.0, 1.0));
        let panel = Rect::new(
            wx + (ww - panel_w) / 2,
            match y_ratio {
                Some(r) => wy + ((wh - panel_h) as f32 * r) as i32,
                None => wy + wh - panel_h - margin,
            },
            panel_w,
            panel_h,
        );
        // 外投影边距：面板自己不带影子（那是窗口层的事），但验收照片里没有影子会像
        // 一张贴纸，所以验台按 material.shadow 令牌自己补一层柔影。
        let shadow_margin = (tokens::size::DOCK_SHADOW_MARGIN as f32 * scale).round() as i32;
        let frame = Rect::new(
            panel.x - shadow_margin,
            panel.y - shadow_margin,
            panel.w + shadow_margin * 2,
            panel.h + shadow_margin * 2,
        );
        let Some(dib) = Dib::new(frame.w, frame.h) else {
            eprintln!("[bench] DIB 创建失败");
            return;
        };

        // 背景垫：`1`/`dark` = 深色窗口，`color` = 多彩底窗（渐变+色块+细竖条）。
        // 垫在面板之下（面板是 TOPMOST，会盖在它上面）。
        let mut has_backdrop = false;
        match std::env::var("ISLEDESK_BENCH_MATTE")
            .unwrap_or_default()
            .trim()
        {
            "1" | "dark" => {
                spawn_backdrop(hinstance, panel, margin, false);
                has_backdrop = true;
            }
            "color" => {
                spawn_backdrop(hinstance, panel, margin, true);
                has_backdrop = true;
            }
            _ => {}
        }
        if has_backdrop {
            // 底窗是 TOPMOST 且晚于面板创建，会盖住面板：把面板重新提回最前。
            unsafe {
                SetWindowPos(
                    hwnd as HWND,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            // 分层窗口要等 DWM 合成一帧，静态模式下马上就采样，否则采到的是旧桌面。
            std::thread::sleep(std::time::Duration::from_millis(250));
        }

        let want = std::env::var("ISLEDESK_GLASS_VARIANT").unwrap_or_default();
        let ink = std::env::var("ISLEDESK_BENCH_INK")
            .map(|v| v == "1")
            .unwrap_or(false);
        let variants = variant_names();
        let current = variant_index(want.trim());
        let name = variants[current];
        let bench = Bench {
            hwnd,
            dib,
            panel,
            frame,
            shadow_margin,
            dpi,
            ink,
            excluded,
            variants,
            current,
            frames: 0,
            hover: None,
            qa: None,
        };
        if let Ok(mut g) = slot().lock() {
            *g = Some(bench);
        }

        // QA 注入通道：仅 `ISLEDESK_QA=1` 时起服务（契约 §1 三重闸门）。
        if qa_pipe::enabled() {
            let dump: DumpFn = Box::new(move |path: &str| {
                with_bench(|b| b.dump_png(path))
                    .unwrap_or_else(|| Err("bench 状态不可用".to_string()))
            });
            let server = qa_pipe::start(hwnd, dump);
            if let Ok(mut g) = slot().lock() {
                if let Some(b) = g.as_mut() {
                    b.qa = server;
                }
            }
        }

        println!(
            "[bench] 面板 {}x{} @ ({},{}) dpi {} ink={} 排除捕获={} 候选={}",
            panel.w, panel.h, panel.x, panel.y, dpi, ink, excluded, name
        );
        println!(
            "[bench] 候选一览：{}",
            gt::VARIANTS
                .iter()
                .map(|v| format!("{}={}", v.name, v.label))
                .collect::<Vec<_>>()
                .join(" | ")
        );

        // 先采后显：`paint` 在窗口可见之前跑完，采到的桌面里没有自己。
        with_bench(|b| b.paint(true));
        unsafe {
            ShowWindow(hwnd as HWND, SW_SHOWNOACTIVATE);
            if !static_mode {
                SetTimer(hwnd as HWND, TIMER_ID, TIMER_MS, None);
            }
        }
        if static_mode {
            println!("[bench] 静态取证模式：已合成一帧，等截图后退出");
        }

        let mut msg = MSG::default();
        loop {
            let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if got <= 0 {
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe {
            KillTimer(hwnd as HWND, TIMER_ID);
            let matte = MATTE.swap(0, Ordering::AcqRel);
            if matte != 0 {
                DestroyWindow(matte as HWND);
            }
        }
        if let Ok(mut g) = slot().lock() {
            *g = None;
        }
    }

    /// 背景垫：`colorful=false` 出深色窗口（复现"深色窗口背景"），`true` 出多彩底窗。
    ///
    /// 多彩底窗不是"壁纸"的替代品，而是可控的验收底图：斜向三段渐变（看玻璃有没有把
    /// 色相拉开）+ 高饱和色块（看模糊是否还在保留结构）+ 高频细竖条（看折射有没有把
    /// 背景推开）。跑这台机器时桌面上常驻着壁纸引擎和一堆窗口，直接用壁纸取证结果不可
    /// 复现，所以底图由验台自己画、自己 present 到真窗口上，再让面板去采真实桌面像素。
    fn spawn_backdrop(hinstance: *mut core::ffi::c_void, panel: Rect, margin: i32, colorful: bool) {
        let matte = wide(MATTE_CLASS);
        let brush = unsafe { CreateSolidBrush(MATTE_COLOR) };
        let mwc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(matte_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: brush,
            lpszMenuName: std::ptr::null(),
            lpszClassName: matte.as_ptr(),
        };
        unsafe {
            RegisterClassW(&mwc);
        }
        let mw = (panel.w + 2 * margin).max(120);
        let mh = (panel.h * 3).max(120);
        let mx = panel.x - margin;
        let my = panel.y + panel.h - mh;
        let ex = WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST;
        let matte_hwnd = unsafe {
            CreateWindowExW(
                ex,
                matte.as_ptr(),
                wide("IsleDesk Glass Bench Matte").as_ptr(),
                WS_POPUP,
                mx,
                my,
                mw,
                mh,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            )
        };
        if matte_hwnd.is_null() {
            eprintln!("[bench] 背景垫创建失败");
            return;
        }
        if let Some(mut dib) = Dib::new(mw, mh) {
            if colorful {
                paint_colorful(dib.pixels(), mw, mh, panel.h);
            } else {
                paint_dark(dib.pixels(), mw, mh, panel.h);
            }
            let _ = present(matte_hwnd as RawHandle, &dib, mx, my);
        }
        unsafe {
            ShowWindow(matte_hwnd, SW_SHOWNOACTIVATE);
        }
        MATTE.store(matte_hwnd as RawHandle, Ordering::Release);
        println!(
            "[bench] 背景垫 {} {mw}x{mh} @ ({mx},{my})",
            if colorful { "多彩" } else { "深色" }
        );
    }

    /// 多彩底图：三段渐变 + 色块 + 细竖条 + 深色横带（给折射一个可读的边缘）。
    /// 深色底图：接近 Win11 深色窗口底色，但留一条略亮的标题带 + 几根暗竖条，
    /// 让玻璃边缘的折射/内阴影在深底上也看得见（纯色底什么都看不出来）。
    fn paint_dark(px: &mut [u32], w: i32, h: i32, ph: i32) {
        let band_top = (h - ph.max(1)).max(0);
        for y in 0..h {
            for x in 0..w {
                let mut c = [0x12u32, 0x14, 0x18];
                if y < band_top {
                    // 上半部分是"窗口内容区"，比标题带更暗一点。
                    c = [0x0E, 0x10, 0x14];
                }
                if y >= band_top && y < band_top + ph / 3 {
                    c = [0x22, 0x26, 0x30];
                }
                if y >= band_top && (x % 160) < 34 {
                    c = [0x1A, 0x1E, 0x28];
                }
                // 几块比模糊半径大的暗色块：深底上也要能看出"折射把边推开了"。
                let fx = x as f32 / w as f32;
                if y >= band_top {
                    for (bx, bw, tone) in [
                        (0.05f32, 0.12f32, [0x18u32, 0x2A, 0x3A]),
                        (0.30, 0.09, [0x2A, 0x22, 0x34]),
                        (0.52, 0.15, [0x1C, 0x2E, 0x28]),
                        (0.74, 0.10, [0x30, 0x2A, 0x1C]),
                    ] {
                        if fx >= bx && fx < bx + bw {
                            c = tone;
                        }
                    }
                }
                if y >= band_top + ph / 2 - 3 && y <= band_top + ph / 2 + 2 {
                    c = [0x2E, 0x33, 0x40];
                }
                px[(y * w + x) as usize] = 0xFF00_0000 | (c[0] << 16) | (c[1] << 8) | c[2];
            }
        }
    }

    fn paint_colorful(px: &mut [u32], w: i32, h: i32, ph: i32) {
        const STOPS: [(f32, [f32; 3]); 3] = [
            (0.00, [24.0, 34.0, 92.0]),
            (0.55, [178.0, 44.0, 158.0]),
            (1.00, [246.0, 168.0, 64.0]),
        ];
        let lerp = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]
        };
        let band_top = (h - ph.max(1)).max(0);
        for y in 0..h {
            for x in 0..w {
                let t = (x as f32 / w as f32) * 0.62 + (y as f32 / h as f32) * 0.38;
                let mut c = if t <= STOPS[1].0 {
                    lerp(
                        STOPS[0].1,
                        STOPS[1].1,
                        (t - STOPS[0].0) / (STOPS[1].0 - STOPS[0].0),
                    )
                } else {
                    lerp(
                        STOPS[1].1,
                        STOPS[2].1,
                        (t - STOPS[1].0) / (STOPS[2].0 - STOPS[1].0),
                    )
                };
                // 高饱和色块（显式矩形，尺寸远大于模糊半径，模糊后仍是可辨认的色团；
                // 玻璃边缘的折射会把它们的边推开，肉眼可读）。
                let blocks = [
                    (0.06f32, 0.62f32, 0.14f32, 0.72f32, [40.0f32, 210.0, 250.0]),
                    (0.22, 0.30, 0.10, 0.55, [250.0, 60.0, 120.0]),
                    (0.44, 0.10, 0.12, 0.45, [120.0, 250.0, 120.0]),
                    (0.60, 0.55, 0.16, 0.80, [255.0, 230.0, 90.0]),
                    (0.82, 0.20, 0.10, 0.62, [150.0, 120.0, 255.0]),
                ];
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                for (bx, by, bw, bh, bc) in blocks {
                    if fx >= bx && fx < bx + bw && fy >= by && fy < by + bh {
                        c = bc;
                    }
                }
                // 高频细竖条：3px 亮线 / 12px 间隔，铺在玻璃板后面那一带。
                if y >= band_top && (x % 12) < 3 {
                    c = [250.0, 240.0, 235.0];
                }
                // 一条深色横带：正好压在玻璃板中线，折射在它上面能看出来。
                if y >= band_top + ph / 2 - 9 && y < band_top + ph / 2 + 9 {
                    c = [10.0, 12.0, 26.0];
                }
                let v = |f: f32| f.clamp(0.0, 255.0) as u32;
                let (r, g, b) = (v(c[0]), v(c[1]), v(c[2]));
                px[(y * w + x) as usize] = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    }

    impl Bench {
        fn params(&self) -> Params {
            Params::resolve(
                MaterialKind::LiquidGlass,
                self.ink,
                self.dpi,
                Some(self.variants[self.current]),
            )
        }

        fn inset(&self, params: &Params) -> i32 {
            params.band_px.ceil() as i32 + 2
        }

        /// 采一次桌面 + 合成一帧。
        fn paint(&mut self, force: bool) {
            let params = self.params();
            let inset = self.inset(&params);
            let rect = self.panel.inflate(inset);
            let now = bd::monotonic_ms();
            let captured =
                bd::capture_region(self.hwnd, self.excluded, rect.x, rect.y, rect.w, rect.h);
            let bgra = match captured {
                Some(px) => px,
                None => {
                    if force {
                        eprintln!("[bench] 桌面采集失败，本次用兜底底色（不能当验收）");
                    }
                    vec![FALLBACK_BG; (rect.w * rect.h) as usize]
                }
            };
            let sample = Sample::new(rect.w, rect.h, bgra, now);
            let spec = PanelSpec {
                inset,
                radius_dip: MaterialKind::LiquidGlass.material(self.ink).radius,
            };
            let t0 = Instant::now();
            let Some(plate) = render_plate(&sample, &params, &spec) else {
                if force {
                    eprintln!("[bench] render_plate 返回 None（尺寸不匹配？）");
                }
                return;
            };
            let cost = t0.elapsed().as_secs_f64() * 1000.0;
            self.frames += 1;
            if let Err(e) = self.blit_and_present(&plate) {
                if force {
                    eprintln!("[bench] 提交失败：{e}");
                }
                return;
            }
            if force {
                println!(
                    "[bench] 候选 {} — 合成 {:.1} ms（样本 {}x{} → 板 {}x{}，inset {}）",
                    params.variant.name, cost, sample.w, sample.h, plate.w, plate.h, inset
                );
            }
        }

        fn blit_and_present(&mut self, plate: &Plate) -> Result<(), String> {
            let (w, h) = (self.dib.width(), self.dib.height());
            if plate.w + self.shadow_margin * 2 != w || plate.h + self.shadow_margin * 2 != h {
                return Err(format!(
                    "尺寸不匹配：板 {}x{} + 投影边 {} vs 窗口 {}x{}",
                    plate.w, plate.h, self.shadow_margin, w, h
                ));
            }
            // 先铺外投影（预乘 BGRA），再把玻璃板 over 上去。
            soft_shadow(
                self.dib.pixels(),
                w,
                h,
                self.shadow_margin,
                plate.w,
                plate.h,
                MaterialKind::LiquidGlass.material(self.ink),
                self.dpi,
            );
            composite_over(
                self.dib.pixels(),
                w,
                h,
                self.shadow_margin,
                self.shadow_margin,
                &plate.bgra,
                plate.w,
                plate.h,
            );
            self.paint_marker();
            present(self.hwnd, &self.dib, self.frame.x, self.frame.y).map_err(|e| format!("{e:?}"))
        }

        fn switch_to(&mut self, idx: usize) {
            self.current = idx.min(self.variants.len().saturating_sub(1));
            println!("[bench] 切到候选：{}", self.variants[self.current]);
            self.paint(true);
        }

        /// 在悬停点画一个 18×18 不透明品红（#FF00FF）标记。
        ///
        /// 确定性：只依赖 `hover` 坐标，不带动画 / 时间戳；同一坐标重绘两次像素一致。
        /// 标记盒夹紧在面板矩形内（面板在 DIB 中起点为 `shadow_margin`）。
        fn paint_marker(&mut self) {
            let Some((lx, ly)) = self.hover else {
                return;
            };
            let dw = self.dib.width();
            let px = self.dib.pixels();
            let m = self.shadow_margin;
            let pw = self.panel.w;
            let ph = self.panel.h;
            const HALF: i32 = 9;
            /// 不透明品红：BGRA 预乘序 `0xFFFF00FF`（R=FF, G=00, B=FF）。
            const MARKER: u32 = 0xFFFF_00FF;
            let x0 = (lx - HALF).clamp(m, m + pw - 1);
            let y0 = (ly - HALF).clamp(m, m + ph - 1);
            let x1 = (lx + HALF).clamp(m, m + pw);
            let y1 = (ly + HALF).clamp(m, m + ph);
            for y in y0..y1 {
                for x in x0..x1 {
                    px[(y * dw + x) as usize] = MARKER;
                }
            }
        }

        /// 把当前合成的面板写 PNG 到请求路径；`path` 为空时落临时目录默认名。
        /// 返回写盘字节数。复用现有 DIB 像素来源，不另起一套表面合成。
        fn dump_png(&mut self, path: &str) -> Result<u64, String> {
            let w = self.panel.w;
            let h = self.panel.h;
            if w <= 0 || h <= 0 {
                return Err("面板尺寸为空".to_string());
            }
            let dw = self.dib.width();
            let px = self.dib.pixels();
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let i = ((self.shadow_margin + y) * dw + (self.shadow_margin + x)) as usize;
                    let p = px[i];
                    let b = (p & 0xFF) as f32;
                    let g = ((p >> 8) & 0xFF) as f32;
                    let r = ((p >> 16) & 0xFF) as f32;
                    let a = ((p >> 24) & 0xFF) as f32 / 255.0;
                    // DIB 是预乘 alpha；导出 PNG 前还原成直 alpha。
                    let (r, g, b) = if a > 0.001 {
                        (r / a, g / a, b / a)
                    } else {
                        (0.0, 0.0, 0.0)
                    };
                    let pack = |v: f32| v.round().clamp(0.0, 255.0) as u8;
                    rgba.push(pack(r));
                    rgba.push(pack(g));
                    rgba.push(pack(b));
                    rgba.push(pack(a * 255.0));
                }
            }
            let png = encode_png(w, h, &rgba);
            let out = if path.is_empty() {
                std::env::temp_dir().join("isledesk-bench-dump.png")
            } else {
                std::path::PathBuf::from(path)
            };
            std::fs::write(&out, &png).map_err(|e| format!("{}: {e}", out.display()))?;
            Ok(png.len() as u64)
        }
    }

    // -----------------------------------------------------------------------
    // 极简无压缩 PNG 编码（存储型 deflate 块，不引图像依赖）
    // -----------------------------------------------------------------------

    fn encode_png(w: i32, h: i32, rgba: &[u8]) -> Vec<u8> {
        let mut raw: Vec<u8> = Vec::with_capacity((w * h * 4 + h) as usize);
        for y in 0..h {
            raw.push(0); // 过滤器：None
            let row = &rgba[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
            raw.extend_from_slice(row);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.push(8); // 位深 8
        ihdr.push(6); // 颜色类型 RGBA
        ihdr.push(0);
        ihdr.push(0);
        ihdr.push(0);
        png_chunk(&mut out, b"IHDR", &ihdr);
        let idat = zlib_store(&raw);
        png_chunk(&mut out, b"IDAT", &idat);
        png_chunk(&mut out, b"IEND", &[]);
        out
    }

    fn png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(tag);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    fn zlib_store(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(raw.len() + 16);
        out.push(0x78);
        out.push(0x01); // 无字典，压缩级别默认
        let mut pos = 0usize;
        while pos < raw.len() {
            let end = (pos + 65535).min(raw.len());
            let chunk = &raw[pos..end];
            let final_block = end >= raw.len();
            out.push(if final_block { 1 } else { 0 });
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
            pos = end;
        }
        out.extend_from_slice(&adler32(raw).to_be_bytes());
        out
    }

    fn adler32(data: &[u8]) -> u32 {
        const MOD: u32 = 65521;
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &x in data {
            a = (a + x as u32) % MOD;
            b = (b + a) % MOD;
        }
        (b << 16) | a
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_EDB8 & mask);
            }
        }
        !crc
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEMOVE => {
                let xy = input::pointer_from_client_lparam(lparam);
                with_bench(|b| {
                    b.hover = xy;
                    b.paint(false);
                });
                0
            }
            WM_MOUSELEAVE => {
                with_bench(|b| {
                    b.hover = None;
                    b.paint(false);
                });
                0
            }
            WM_TIMER => {
                with_bench(|b| b.paint(false));
                0
            }
            WM_KEYDOWN => {
                match wparam {
                    VK_ESCAPE | VK_Q => unsafe { PostQuitMessage(0) },
                    0x31..=0x33 => {
                        with_bench(|b| b.switch_to(wparam - 0x31));
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => 0,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
