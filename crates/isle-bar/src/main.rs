//! `isled-bar` —— 顶栏独立表面进程。
//!
//! 用法：直接跑（无参数）。它自己建 `IsleDeskBarSurface` 窗口并跑消息泵。
//! `--help` 打印几何、令牌与挂件位次后退出（参数全部来自 `isle_core::tokens` 与
//! `isle_core::bar_widgets`，别在这里另写一套）。

#[cfg(windows)]
fn main() {
    use isle_bar::BarGeom;
    use isle_core::tokens::size;

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let g = BarGeom::for_screen(2560, 144);
        println!("isled-bar —— IsleDesk 顶栏独立表面（类名 IsleDeskBarSurface）");
        println!(
            "  令牌：高 {} DIP / 屏幕边距 {} DIP / 段内内边距 {} DIP / 段间距 {} DIP / 圆角 {} DIP",
            size::BAR_HEIGHT,
            size::BAR_SCREEN_MARGIN_X,
            size::BAR_PAD_X,
            size::BAR_SEG_GAP,
            size::BAR_RADIUS
        );
        println!(
            "  几何 @dpi144 屏宽 2560：窗口 {}×{} @({}, {})，左段 {}px，岛让位 [{}, {})，右段起 {}px",
            g.win_w, g.win_h, g.win_x, g.win_y, g.left_w, g.island_lo, g.island_hi, g.right_x
        );
        println!(
            "  按钮：{}×{} px，刷新 @x={}，退出 @x={}",
            g.btn_w,
            g.height,
            g.refresh_rect().x,
            g.exit_rect().x
        );
        // 右段挂件：位次与优先级只有一张真值表（`isle_core::bar_widgets::SYSTEM_ROWS`），
        // 这里照它打印，不自带「三枚」的旧清单。宽度用「全部读不到（全 `—`）」这个真实可能的
        // 状态算：读数更长就更宽；文本宽这里走纯文本估算器（`layout` = `Estimate`），
        // 运行期是 GDI 真度量，两边的像素数会有出入。
        use isle_core::bar_widgets::{
            layout as widgets_layout, system_widgets_ext, BarWidgets, SystemTexts, WidgetRules,
            DASH, SYSTEM_ROWS,
        };
        use isle_core::sysctl::{Bluetooth, Brightness};
        let rules = WidgetRules::bar();
        // 常态：蓝牙这一路没提供（无硬件 / 未接），亮度与监控「读不到」但照样占位
        let all_dash = SystemTexts {
            power: DASH.to_string(),
            volume: DASH.to_string(),
            wifi: DASH.to_string(),
            ..SystemTexts::default()
        }
        .with_brightness(Brightness::new(None))
        .with_monitor(None, None);
        // 蓝牙有硬件时多占一格（`Off` 这条取数路径还没接，见 docs/进度.md）
        let with_bt = all_dash.clone().with_bluetooth(Bluetooth::Off);
        let seg = isle_core::layout::Rect::new(g.right_x, 0, g.right_w, g.height);
        let ws_normal = system_widgets_ext(&all_dash);
        let ws_bt = system_widgets_ext(&with_bt);
        let plan_normal = widgets_layout(seg, g.dpi, &ws_normal, rules);
        let plan_bt = widgets_layout(seg, g.dpi, &ws_bt, rules);
        let used = |p: &BarWidgets<'_>| {
            p.placed
                .last()
                .zip(p.band)
                .map_or(0, |(l, b)| b.right() - l.rect.x)
        };
        println!(
            "  挂件位次（{} 枚，从右往左；优先级高的最后才被丢）：",
            SYSTEM_ROWS.len()
        );
        for (i, placed) in plan_normal.placed.iter().enumerate() {
            let priority = SYSTEM_ROWS
                .iter()
                .find(|(id, _)| *id == placed.id)
                .map_or(0, |(_, p)| *p);
            println!(
                "    {}. {}（优先级 {}）宽 {} px",
                i + 1,
                placed.id,
                priority,
                placed.rect.w
            );
        }
        let band_w = plan_normal.band.map_or(0, |b| b.w);
        println!(
            "  挂件带：段宽 {} px − 固定开销（内边距 / 两枚按钮 / 间距）{} px = {} px",
            g.right_w,
            g.right_w - band_w,
            band_w
        );
        println!(
            "  全 `{}` 时的占宽 @dpi{}（估算器，非 GDI 真度量）：常态 {} 枚 = {} px；蓝牙有硬件时 {} 枚 = {} px（读数更长就更宽，塞不下按优先级从前往后丢）",
            DASH,
            g.dpi,
            plan_normal.placed.len(),
            used(&plan_normal),
            plan_bt.placed.len(),
            used(&plan_bt)
        );
        println!(
            "  读数口径：电量 / 音量 / Wi-Fi 走 isle_core::status；屏亮度 / CPU / 内存走 isle_win32::sysctl（CPU 要两个样本才算得出）；蓝牙由 RadioProbe 定四态 —— 没硬件（`Absent`）不画，有硬件才占位，`Off` 这条取数路径还没接。读不到一律 `{}`；文本宽由 GDI 真度量给，拿不到 DC 时不排字（不退回估算）",
            DASH
        );
        return;
    }
    std::process::exit(isle_bar::run());
}

// 整个 crate 是 `#![cfg(windows)]`，非 Windows 编出来是空壳，`run`/`BarGeom` 之类都不存在。
// 不给这个分支，`cargo clippy --workspace` 会在 Linux 上 E0425/E0432 把 CI 打红。
#[cfg(not(windows))]
fn main() {
    eprintln!("isled-bar 只支持 Windows");
    std::process::exit(1);
}
