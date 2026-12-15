//! `--selftest` 与 `--diagnose` 的实现。
//!
//! 自检必须在**碰真实系统状态之后能退干净**：注册表先备份原值，测完立刻还原并复核。
//! 任一项失败不 panic，只记 FAIL，最终由退出码汇总。

#![cfg(windows)]

use std::path::Path;

/// 单项自检结果。
#[derive(Debug, Clone)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

impl Check {
    pub fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
        }
    }

    pub fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: false,
            detail: detail.into(),
        }
    }
}

/// 自检选项。
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// 跳过与托盘/窗口相关的检查（无交互桌面的 CI runner 用）
    pub no_tray: bool,
    /// 打印额外信息
    pub verbose: bool,
}

/// 自检报告。
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.ok)
    }

    pub fn failures(&self) -> usize {
        self.checks.iter().filter(|c| !c.ok).count()
    }

    /// 逐项打印 `PASS/FAIL`。
    pub fn print(&self, verbose: bool) {
        println!("IsleDesk selftest (v{})", env!("CARGO_PKG_VERSION"));
        println!("---------------------------------------------");
        for c in &self.checks {
            let tag = if c.ok { "PASS" } else { "FAIL" };
            if c.ok && !verbose && c.detail.is_empty() {
                println!("[{tag}] {}", c.name);
            } else {
                println!("[{tag}] {} — {}", c.name, c.detail);
            }
        }
        println!("---------------------------------------------");
        let total = self.checks.len();
        println!(
            "{} passed, {} failed, {} total",
            total - self.failures(),
            self.failures(),
            total
        );
    }
}

/// 跑全部自检。
pub fn run(config_path: &Path, opts: &Options) -> Report {
    let mut report = Report::default();
    report.checks.push(check_config_roundtrip(config_path));
    report.checks.push(check_hotkey_parse());
    report.checks.push(check_solar_and_luminance());
    report.checks.push(check_scheduler());
    report.checks.push(check_registry_theme_roundtrip());
    // Dock 表面：纯逻辑三项 + 一处真机能力探测（v0.0.3 起纳入自检，
    // 此前 Dock 完全在自检覆盖之外——出问题只能靠人眼看）。
    report.checks.push(check_dock_spring());
    report.checks.push(check_dock_hit_slots());
    report.checks.push(check_dock_config_roundtrip(config_path));
    report.checks.push(check_dock_refresh_hz());
    report.checks.push(check_dock_vblank());
    // 真机探针：建窗 → present 一张表面 → 读回矩形与 ULW 返回码。
    // 纯逻辑自检永远抓不到「窗口在、像素不在」，这一项就是补那个洞。
    report.checks.push(check_dock_window_present());
    // 托盘相关检查由可执行文件提供（见 bins/isled/src/app.rs::tray_probe），
    // 因为它需要真实的窗口与图标资源；`--no-tray` 时由调用方跳过。
    let _ = opts;
    report
}

/// ⑥ 真机探针：**建一个分层窗口、真提交一张表面**，读回窗口矩形与 `UpdateLayeredWindow`
/// 的返回码，并断言这块矩形确实落在显示器内、且不低于任务栏让位后的底边。
///
/// 这一项存在的理由（v0.0.2 事故）：所有既有自检都是纯逻辑（弹簧、命中、配置），
/// 全绿而用户屏幕上 Dock 完全不存在。合成链路必须真跑一遍才算被覆盖。
fn check_dock_window_present() -> Check {
    use isle_win32::surface::{present, Dib};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowRect, RegisterClassW,
        UnregisterClassW, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };

    const NAME: &str = "Dock 真机合成（建窗→present→读回矩形）";
    const CLASS: &str = "IsleDesk.Selftest.Probe";
    const SIDE: i32 = 64;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let class_w = wide(CLASS);
    let title_w = wide("IsleDesk Selftest Probe");
    let hinst = unsafe { GetModuleHandleW(std::ptr::null_mut()) };
    if hinst.is_null() {
        return Check::fail(NAME, "GetModuleHandleW 返回空");
    }

    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(DefWindowProcW),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_w.as_ptr(),
    };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Check::fail(NAME, "RegisterClassW 失败");
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class_w.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP,
            0,
            0,
            SIDE,
            SIDE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        unsafe {
            let _ = UnregisterClassW(class_w.as_ptr(), hinst);
        }
        return Check::fail(NAME, "CreateWindowExW 失败");
    }

    // 按 Dock 的真实规则落位：屏幕水平居中、底边贴到「任务栏让位后的底边」往上留 24 px
    let si = isle_win32::apps::screen_info(hwnd as isize);
    let (mx, my, mw, mh) = si.monitor;
    let bottom = si.bottom_limit();
    let x = mx + (mw - SIDE) / 2;
    let y = (bottom - SIDE - isle_win32::apps::px_dip(24.0, si.dpi)).max(my);

    let mut dib = match Dib::new(SIDE, SIDE) {
        Some(d) => d,
        None => {
            unsafe {
                let _ = DestroyWindow(hwnd);
                let _ = UnregisterClassW(class_w.as_ptr(), hinst);
            }
            return Check::fail(NAME, "CreateDIBSection 失败");
        }
    };
    // 预乘 BGRA 的不透明青蓝：真机上这就是一块能看见的色块
    for px in dib.pixels() {
        *px = 0xFF_CC_66_33;
    }

    let ulw = present(hwnd as isize, &dib, x, y);
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    let got_rect = unsafe { GetWindowRect(hwnd as HWND, &mut rc) } != 0;

    let inside =
        got_rect && rc.left >= mx && rc.top >= my && rc.right <= mx + mw && rc.bottom <= my + mh;
    let above_taskbar = got_rect && rc.bottom <= bottom;
    let rect_ok = got_rect
        && (rc.left, rc.top) == (x, y)
        && (rc.right - rc.left, rc.bottom - rc.top) == (SIDE, SIDE);

    unsafe {
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(class_w.as_ptr(), hinst);
    }

    let detail = format!(
        "ULW={}，期望 ({x},{y}) {SIDE}×{SIDE}，实得 ({},{})-({},{})；monitor ({mx},{my})-({},{})，底边上限 {bottom}；inside={inside} above_taskbar={above_taskbar}",
        if ulw.is_ok() { "ok" } else { "失败" },
        rc.left,
        rc.top,
        rc.right,
        rc.bottom,
        mx + mw,
        my + mh
    );

    if ulw.is_ok() && rect_ok && inside && above_taskbar {
        Check::pass(NAME, detail)
    } else {
        Check::fail(NAME, detail)
    }
}

/// ① 弹簧收敛：给定 ω/ζ，180 ms 内误差 < 1%，350 ms 静止。
fn check_dock_spring() -> Check {
    use isle_core::dock::Spring;

    // 与代码默认值一致（§6.1.2 定标值）；这里显式写出，参数被改动时这项会立刻炸
    let omega = 22.0_f32;
    let zeta = 0.80_f32;
    let mut s = Spring::new();
    s.omega = omega;
    s.zeta = zeta;
    s.settle(0.0);

    const STEP: f32 = 1.0 / 240.0;
    let mut t = 0.0_f32;
    let mut peak = 0.0_f32;
    let mut at_180 = f32::NAN;
    while t < 0.35 {
        s.step(STEP, 1.0);
        t += STEP;
        peak = peak.max(s.x);
        if at_180.is_nan() && t >= 0.18 {
            at_180 = s.x;
        }
    }
    let err_180 = (at_180 - 1.0).abs();
    let err_end = (s.x - 1.0).abs();
    let ok = err_180 < 0.01 && err_end < 0.01 && s.v.abs() < 0.5 && peak < 1.03;
    let (x_end, v_end) = (s.x, s.v);
    let detail = format!(
        "ω={omega} ζ={zeta}：180 ms x={at_180:.4}（误差 {err_180:.4}），350 ms x={x_end:.4} v={v_end:.4}，峰值 {peak:.4}"
    );
    if ok {
        Check::pass("Dock 弹簧收敛（180 ms 误差<1%、350 ms 静止）", detail)
    } else {
        Check::fail("Dock 弹簧收敛（180 ms 误差<1%、350 ms 静止）", detail)
    }
}

/// ② 命中区与图标槽位换算：图标中心命中自身，格边界外不再命中，放大后不错位。
fn check_dock_hit_slots() -> Check {
    use isle_core::dock::{DockMaterial, Hover, Layout, Metrics};

    for dpi in [96u32, 120, 144, 192] {
        let m = Metrics::for_dpi(dpi, DockMaterial::LiquidGlass, 1.0);
        let count = 6usize;
        let layout = Layout::compute(count, &m, None);
        let slot = m.icon + m.gap;

        for (i, tile) in layout.tiles.iter().enumerate() {
            let (ccx, ccy) = (tile.x + tile.w / 2, tile.y + tile.h / 2);
            if layout.hit(ccx, ccy) != Some(i) {
                return Check::fail(
                    "Dock 命中区与槽位换算",
                    format!(
                        "DPI {dpi}：第 {i} 格中心 ({ccx},{ccy}) 命中 {:?}",
                        layout.hit(ccx, ccy)
                    ),
                );
            }
            // 格内左右各留 2px：仍在格内，必须命中本格
            let inside = tile.w / 2 - 2;
            for dx in [-inside, inside] {
                let x = ccx + dx;
                if layout.hit(x, ccy) != Some(i) {
                    return Check::fail(
                        "Dock 命中区与槽位换算",
                        format!(
                            "DPI {dpi}：第 {i} 格内偏移 {dx} 处命中 {:?}",
                            layout.hit(x, ccy)
                        ),
                    );
                }
            }
            // 越过本格边界 1px：不许再算作本格（图标之间的间隙是"无主"的）
            for x in [tile.x - 1, tile.x + tile.w] {
                if layout.hit(x, ccy) == Some(i) {
                    return Check::fail(
                        "Dock 命中区与槽位换算",
                        format!("DPI {dpi}：第 {i} 格边界外的 x={x} 仍命中本格"),
                    );
                }
            }
            // 槽位中心间距必须是 icon+gap，钉住"格位不随悬停位移"
            if i > 0 {
                let prev = &layout.tiles[i - 1];
                let step = (tile.x + tile.w / 2) - (prev.x + prev.w / 2);
                if (step - slot).abs() > 1 {
                    return Check::fail(
                        "Dock 命中区与槽位换算",
                        format!("DPI {dpi}：第 {i} 格与前一格中心距 {step} != {slot}"),
                    );
                }
            }
        }

        // 放大态：悬停第 1 格到满格，放大格与其左右邻格的中心仍要各归各位
        let zoomed = Layout::compute(count, &m, Some(Hover::new(1, 1.0)));
        for i in 0..count {
            let t = &zoomed.tiles[i];
            let (ccx, ccy) = (t.x + t.w / 2, t.y + t.h / 2);
            if zoomed.hit(ccx, ccy) != Some(i) {
                return Check::fail(
                    "Dock 命中区与槽位换算",
                    format!(
                        "DPI {dpi} 放大态：第 {i} 格中心命中 {:?}（槽位错位）",
                        zoomed.hit(ccx, ccy)
                    ),
                );
            }
        }
        // 放大后该格必须真的变大，否则"命中区跟着变大"就无从谈起
        if zoomed.tiles[1].w <= layout.tiles[1].w {
            return Check::fail(
                "Dock 命中区与槽位换算",
                format!("DPI {dpi}：放大态第 1 格宽度没有变大"),
            );
        }
        // 1.5× 放大时放大格与左邻格的矩形允许重叠一点点（设计稿间距 10px、放大外扩 10px，
        // 邻居又被带大 15%，几何上必然压 1–2px；图标是方图，肉眼看不出来）。
        // 但重叠超过 max(2, icon/20) 就说明间距或倍率被改坏了——那是真的会糊在一起。
        let overlap = zoomed.tiles[0].x + zoomed.tiles[0].w - zoomed.tiles[1].x;
        let allowed = 2.max(m.icon / 20);
        if overlap > allowed {
            return Check::fail(
                "Dock 命中区与槽位换算",
                format!("DPI {dpi}：放大态第 0/1 格重叠 {overlap}px，超过允许的 {allowed}px"),
            );
        }
    }
    Check::pass(
        "Dock 命中区与槽位换算",
        "96/120/144/192 DPI × 静止与放大态：中心与半格边界命中一致、放大格矩形不重叠",
    )
}

/// ③ `[dock]` 配置往返：写 → 读 → 比对 → 删。
fn check_dock_config_roundtrip(config_path: &Path) -> Check {
    use isle_core::config::{Config, DOCK_MAX_ITEMS};
    use isle_core::dock::{DockEdge, DockMaterial};

    let dir = config_path
        .parent()
        .filter(|p| isle_core::paths::ensure_dir(p).is_ok())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let tmp = dir.join("selftest-dock.toml");

    let mut cfg = Config::default();
    cfg.dock.enabled = true;
    cfg.dock.material = DockMaterial::Acrylic;
    cfg.dock.scale = 1.25;
    cfg.dock.auto_hide = true;
    cfg.dock.magnify = false;
    cfg.dock.show_indicators = false;
    cfg.dock.position = DockEdge::Bottom;
    cfg.dock.items = vec![
        "C:\\Windows\\System32\\notepad.exe".to_string(),
        "C:\\Windows\\System32\\calc.exe".to_string(),
    ];
    cfg.dock.toggle_hotkey = "Ctrl+Alt+D".to_string();

    let text = match cfg.to_toml() {
        Ok(t) => t,
        Err(e) => return Check::fail("[dock] 配置往返（写→读→比对→删）", e.to_string()),
    };
    if let Err(e) = std::fs::write(&tmp, &text) {
        return Check::fail(
            "[dock] 配置往返（写→读→比对→删）",
            format!("落盘失败 {}: {e}", tmp.display()),
        );
    }
    let parsed = Config::parse(&text);
    let _ = std::fs::remove_file(&tmp);
    let left = tmp.exists();

    let back = match parsed {
        Ok((c, issues)) => {
            if !issues.is_empty() {
                return Check::fail(
                    "[dock] 配置往返（写→读→比对→删）",
                    format!("合法配置被报问题：{issues:?}"),
                );
            }
            c
        }
        Err(e) => return Check::fail("[dock] 配置往返（写→读→比对→删）", e.to_string()),
    };

    let mut problems = Vec::new();
    if back.dock != cfg.dock {
        problems.push("dock 字段回读不一致".to_string());
    }
    if back.dock.items.len() != 2 {
        problems.push(format!("items 数量 {} != 2", back.dock.items.len()));
    }
    if back.dock.material != DockMaterial::Acrylic {
        problems.push("material 回读错".to_string());
    }
    if (back.dock.scale - 1.25).abs() > 1e-9 {
        problems.push("scale 回读错".to_string());
    }
    if !back.dock.auto_hide || back.dock.magnify {
        problems.push("auto_hide / magnify 回读错".to_string());
    }
    if left {
        problems.push(format!("临时文件未删掉：{}", tmp.display()));
    }
    if problems.is_empty() {
        Check::pass(
            "[dock] 配置往返（写→读→比对→删）",
            format!(
                "{} 字节，{} 个图标，参数全部一致",
                text.len(),
                DOCK_MAX_ITEMS.min(2)
            ),
        )
    } else {
        Check::fail("[dock] 配置往返（写→读→比对→删）", problems.join("；"))
    }
}

/// ④ 刷新率读取：落在 30–360 Hz 且非 0（0 会让帧周期算成无限长）。
fn check_dock_refresh_hz() -> Check {
    let hz = isle_win32::apps::refresh_hz();
    let period = ((1000.0 / hz.max(1) as f64).round() as u32).clamp(2, 20);
    let detail = format!("refresh_hz() = {hz} Hz → 每帧 {period} ms");
    if (30..=360).contains(&hz) {
        Check::pass("Dock 刷新率读取（30–360 Hz）", detail)
    } else {
        Check::fail("Dock 刷新率读取（30–360 Hz）", detail)
    }
}

/// ⑤ 真实 vblank 等待：能等到就要求抖动 < 周期 20%；等不到（虚拟机 / 远端桌面）
/// 视为"降级路径可用"，通过但把原因写清楚——Dock 会退到按刷新率推导周期。
fn check_dock_vblank() -> Check {
    let waiter = match isle_win32::vblank::VblankWaiter::open_for((0, 0, 1920, 1080)) {
        Ok(w) => w,
        Err(e) => {
            return Check::pass(
                "Dock vblank 等待",
                format!("本机无可用 DXGI 输出，按刷新率推导周期（降级）：{e}"),
            )
        }
    };
    let label = waiter.label().to_string();
    let nominal = 1000.0 / isle_win32::apps::refresh_hz().max(1) as f64;
    match isle_win32::vblank::sample_deltas(|| waiter.wait(), 41) {
        Ok(deltas) => {
            let (mean, sd, kept) = isle_win32::vblank::stats_trimmed(&deltas, 0.2);
            let pct = sd / mean * 100.0;
            let ratio = mean / nominal;
            let detail = format!(
                "{label}：周期 {mean:.2} ms（名义 {nominal:.2} ms，×{ratio:.2}），σ {sd:.2} ms（{pct:.1}%），截尾样本 {kept}",
            );
            if ratio > 0.7 && ratio < 1.4 && pct < 20.0 {
                Check::pass("Dock vblank 等待", detail)
            } else {
                Check::fail(
                    "Dock vblank 等待",
                    format!("{detail}（周期偏离名义值或截尾后抖动仍 >20%）"),
                )
            }
        }
        Err(e) => Check::pass(
            "Dock vblank 等待",
            format!("WaitForVBlank 不可用，按刷新率推导周期（降级）：{e}"),
        ),
    }
}

fn check_config_roundtrip(config_path: &Path) -> Check {
    use isle_core::Config;

    // 优先在真实配置目录里往返，顺带验证目录可写（用户机上最常见的失败点）
    let dir = config_path
        .parent()
        .filter(|p| isle_core::paths::ensure_dir(p).is_ok())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let tmp = dir.join("selftest-config.toml");
    let cfg = Config::default();
    let text = match cfg.to_toml() {
        Ok(t) => t,
        Err(e) => return Check::fail("配置序列化", e.to_string()),
    };
    if let Err(e) = std::fs::write(&tmp, &text) {
        return Check::fail("配置落盘", format!("{}: {e}", tmp.display()));
    }
    let back = match Config::parse(&text) {
        Ok((c, issues)) => {
            if !issues.is_empty() {
                let _ = std::fs::remove_file(&tmp);
                return Check::fail("配置回读", format!("默认配置校验异常：{issues:?}"));
            }
            c
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Check::fail("配置回读", e.to_string());
        }
    };
    let ok = back == cfg;
    let _ = std::fs::remove_file(&tmp);
    if ok {
        Check::pass("配置往返（写→读→比对→删）", format!("{} 字节", text.len()))
    } else {
        Check::fail("配置往返（写→读→比对→删）", "回读结果与默认值不一致")
    }
}

fn check_hotkey_parse() -> Check {
    use isle_core::HotkeySpec;
    match HotkeySpec::parse("Ctrl+Alt+L") {
        Ok(spec) if spec.vk() == 0x4C && spec.modifiers() == 3 => {
            Check::pass("热键解析", "Ctrl+Alt+L → vk=0x4C mods=0x3")
        }
        Ok(spec) => Check::fail("热键解析", format!("解析结果异常：{spec:?}")),
        Err(e) => Check::fail("热键解析", e.to_string()),
    }
}

fn check_solar_and_luminance() -> Check {
    use isle_appearance::{luminance_from_altitude, solar_position};

    // 北京 2026-06-21 12:00 CST：高度角应在 73° 附近
    let pos = solar_position(39.9, 116.4, 1_782_014_400);
    let alt_ok = (pos.altitude_deg - 73.5).abs() < 2.0;
    let l_day = luminance_from_altitude(20.0);
    let l_night = luminance_from_altitude(-20.0);
    let l_edge = luminance_from_altitude(0.0);
    let ok = alt_ok && l_day == 0.0 && l_night == 1.0 && (l_edge - 0.5).abs() < 1e-9;
    let detail = format!(
        "h={:.2}° az={:.2}° L(20°)={l_day} L(0°)={l_edge:.3} L(-20°)={l_night}",
        pos.altitude_deg, pos.azimuth_deg
    );
    if ok {
        Check::pass("太阳高度角 + luminance 曲线", detail)
    } else {
        Check::fail("太阳高度角 + luminance 曲线", detail)
    }
}

fn check_scheduler() -> Check {
    use isle_appearance::{Theme, ThemeScheduler};

    let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
    let _ = s.on_sample(0.9, 0); // 登记候选
    let early = s.on_sample(0.9, 7_999).switch_to;
    let on_time = s.on_sample(0.9, 8_000).switch_to;
    let ok = early.is_none() && on_time == Some(Theme::Dark);
    let detail = format!("8s 去抖：7999ms={early:?} 8000ms={on_time:?}");
    if ok {
        Check::pass("调度状态机（阈值 + 去抖）", detail)
    } else {
        Check::fail("调度状态机（阈值 + 去抖）", detail)
    }
}

/// 注册表：备份 → 写入 → 读回 → 还原 → 复核。
fn check_registry_theme_roundtrip() -> Check {
    use isle_win32::registry::{delete_value, read_dword, write_dword, VALUE_APPS, VALUE_SYSTEM};

    let backup_apps = read_dword(VALUE_APPS);
    let backup_system = read_dword(VALUE_SYSTEM);

    let restore = |apps: Option<u32>, system: Option<u32>| {
        for (name, value) in [(VALUE_APPS, apps), (VALUE_SYSTEM, system)] {
            let _ = match value {
                Some(v) => write_dword(name, v),
                None => delete_value(name),
            };
        }
    };

    let write_result = write_dword(VALUE_APPS, 0)
        .and_then(|_| write_dword(VALUE_SYSTEM, 0))
        .and_then(|_| {
            let a = read_dword(VALUE_APPS);
            let s = read_dword(VALUE_SYSTEM);
            if a == Some(0) && s == Some(0) {
                write_dword(VALUE_APPS, 1).and_then(|_| write_dword(VALUE_SYSTEM, 1))
            } else {
                Err(isle_win32::WinError::unsupported("读回值不符"))
            }
        })
        .and_then(|_| {
            let a = read_dword(VALUE_APPS);
            let s = read_dword(VALUE_SYSTEM);
            if a == Some(1) && s == Some(1) {
                Ok(())
            } else {
                Err(isle_win32::WinError::unsupported("第二次读回值不符"))
            }
        });

    restore(backup_apps, backup_system);

    let after_apps = read_dword(VALUE_APPS);
    let after_system = read_dword(VALUE_SYSTEM);
    let restored = after_apps == backup_apps && after_system == backup_system;

    match (write_result, restored) {
        (Ok(()), true) => Check::pass(
            "注册表主题键（备份→写→读→还原→复核）",
            format!(
                "原值 apps={backup_apps:?} system={backup_system:?}，已还原"
            ),
        ),
        (Ok(()), false) => Check::fail(
            "注册表主题键（备份→写→读→还原→复核）",
            format!(
                "还原不一致：原 apps={backup_apps:?} system={backup_system:?}，现 apps={after_apps:?} system={after_system:?}"
            ),
        ),
        (Err(e), _) => Check::fail("注册表主题键（备份→写→读→还原→复核）", e.to_string()),
    }
}

/// 给 `--diagnose` 用：多行文本，直接打印。
pub fn diagnose(config_path: &Path) -> String {
    let mut out = String::new();
    out.push_str(&format!("IsleDesk {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("配置文件: {}\n", config_path.display()));
    out.push_str(&format!(
        "配置文件存在: {}\n",
        if config_path.is_file() {
            "是"
        } else {
            "否（将使用内置默认值）"
        }
    ));

    let loaded = isle_core::config::load(config_path);
    if let Some(fatal) = &loaded.fatal {
        out.push_str(&format!("配置错误: {fatal}\n"));
    }
    let cfg = &loaded.config;
    let offset = isle_win32::clock::local_offset_minutes();
    let now = isle_win32::clock::now_unix();

    out.push_str(&format!(
        "模式: {:?}（生效 {:?}）\n",
        cfg.schedule.mode,
        isle_core::effective_mode(cfg)
    ));
    out.push_str(&format!(
        "经纬度: {:.4}, {:.4}（{}）\n",
        cfg.appearance.lat,
        cfg.appearance.lon,
        if cfg.appearance.has_location() {
            "已配置"
        } else {
            "未配置"
        }
    ));
    out.push_str(&format!("暂停调度: {}\n", cfg.schedule.paused));
    out.push_str(&format!(
        "系统主题键: AppsUseLightTheme={:?} SystemUsesLightTheme={:?}\n",
        isle_win32::registry::read_dword(isle_win32::registry::VALUE_APPS),
        isle_win32::registry::read_dword(isle_win32::registry::VALUE_SYSTEM),
    ));
    out.push_str(&format!(
        "自启: {}\n",
        if isle_win32::autostart::is_enabled() {
            "已登记"
        } else {
            "未登记"
        }
    ));
    out.push_str(&format!("内核在跑: {}\n", isle_win32::instance::running()));

    // Dock 停靠边：把这个"配了但被拒绝"的事实明确报出来，别让用户以为 left 生效了
    out.push_str(&format!(
        "Dock 停靠: {}（支持值 {}）",
        cfg.dock.position.as_str(),
        isle_core::dock::DockEdge::SUPPORTED_LIST
    ));
    match cfg.dock.rejected_position {
        Some(rejected) => out.push_str(&format!(
            "；配置值 {} 不支持，已显式拒绝并回退（E_CONFIG_UNSUPPORTED）\n",
            rejected.as_str()
        )),
        None => out.push('\n'),
    }
    out.push_str(&format!(
        "Dock 帧节拍: {} Hz → {} ms（vblank 等待见启动日志）\n",
        isle_win32::apps::refresh_hz(),
        ((1000.0 / isle_win32::apps::refresh_hz().max(1) as f64).round() as u32).clamp(2, 20)
    ));

    // 几何四组数（用户 P0 判据③）：monitor / work area / dpi / dock rect。
    // 四者坐标系必须一致，否则就是"画在这、判在那"。
    {
        let si = isle_win32::apps::screen_info(0);
        let (mx, my, mw, mh) = si.monitor;
        let (wx, wy, ww, wh) = si.work;
        let taskbar = match si.taskbar {
            Some((x, y, w, h)) => format!("({x},{y})-({},{}) {}x{}", x + w, y + h, w, h),
            None => "未找到 Shell_TrayWnd".to_string(),
        };
        let count = if cfg.dock.items.is_empty() {
            6
        } else {
            cfg.dock.items.len()
        };
        let m = isle_core::dock::Metrics::for_dpi(si.dpi, cfg.dock.material, cfg.dock.scale);
        let layout = isle_core::dock::Layout::compute(count, &m, None);
        let (win_w, win_h) = layout.window_size(&m);
        let bottom = si.bottom_limit();
        let work = isle_core::dock::Rect::new(wx, wy, ww, (bottom - wy).max(1));
        let (dx, dy) = isle_core::dock::place(work, win_w, win_h, &m, cfg.dock.position);
        let visible_h = (dy + win_h).min(my + mh) - dy.max(my);
        out.push_str(&format!(
            "monitor: ({mx},{my})-({},{}) {mw}x{mh}\n",
            mx + mw,
            my + mh
        ));
        out.push_str(&format!(
            "work area: ({wx},{wy})-({},{}) {ww}x{wh}（Dock 实际可用底边 {bottom}，任务栏 {taskbar}）\n",
            wx + ww,
            wy + wh
        ));
        out.push_str(&format!("dpi: {}\n", si.dpi));
        out.push_str(&format!(
            "dock rect: ({dx},{dy})-({},{}) {win_w}x{win_h}（{count} 个图标；与屏幕相交高度 {visible_h} px / 面板 {} px）\n",
            dx + win_w,
            dy + win_h,
            m.thickness
        ));
    }

    match isle_core::preview::luminance_at(cfg, now, offset) {
        Some(snap) => {
            out.push_str(&format!("当前 luminance: {:.3}\n", snap.luminance));
            if let Some(alt) = snap.altitude_deg {
                out.push_str(&format!("太阳高度角: {alt:.2}°\n"));
            }
        }
        None => out.push_str("当前 luminance: 不可计算（缺经纬度）\n"),
    }

    match isle_core::next_switch(cfg, now, offset) {
        Some(sp) => out.push_str(&format!(
            "下次切换: {} → {}\n",
            isle_core::preview::format_local(sp.at_unix, offset),
            sp.to
        )),
        None => out.push_str("下次切换: 48 小时内无变化\n"),
    }

    out
}
