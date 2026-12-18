//! `isled-bar` —— 顶栏独立表面进程。
//!
//! 用法：直接跑（无参数）。它自己建 `IsleDeskBarSurface` 窗口并跑消息泵。
//! `--help` 打印几何与令牌后退出（参数全部来自 `isle_core::tokens`，别在这里另写一套）。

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
        // 右段挂件：三枚读数填进「刷新左侧」的挂件带。运行期宽度走 GDI 真度量；
        // 这里只为打印带宽容，用默认估算无害 —— `band` 只由段宽与两枚按钮决定，与文本无关。
        use isle_core::bar_widgets::{
            system_widgets, SystemTexts, WidgetRules, ID_POWER, ID_VOLUME, ID_WIFI,
        };
        let rules = WidgetRules::bar();
        let t = SystemTexts::default();
        let ws = system_widgets(&t);
        let seg = isle_core::layout::Rect::new(g.right_x, 0, g.right_w, g.height);
        let plan = isle_core::bar_widgets::layout(seg, 144, &ws, rules);
        let ids: Vec<&str> = ws.iter().map(|w| w.id).collect();
        println!(
            "  挂件：{} 枚 {:?}（带宽 {} px = 刷新左侧那一段；id 常量 {ID_POWER}/{ID_VOLUME}/{ID_WIFI}）",
            ws.len(),
            ids,
            plan.band.map_or(0, |b| b.w)
        );
        println!(
            "  读数口径：电量 / 音量 / Wi-Fi 都走 isle_core::status（读不到就是 `—`）；文本宽由 GDI 真度量给，拿不到 DC 时不排字（不退回估算）"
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
