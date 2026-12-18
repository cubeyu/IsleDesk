//! `isled-island` —— 灵动岛独立表面进程。
//!
//! 用法：直接跑（无参数）。它自己建 `IsleDeskIslandSurface` 窗口并跑消息泵。
//! `--help` 打印几何与参数后退出（参数全部来自 `isle_core::tokens`，别在这里另写一套）。

#[cfg(windows)]
fn main() {
    use isle_core::island::Metrics;
    use isle_core::tokens::motion;

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let m = Metrics::for_dpi(144);
        println!("isled-island —— IsleDesk 灵动岛独立表面（类名 IsleDeskIslandSurface）");
        println!(
            "  几何 @dpi144：收起 {}×{} px，展开 {}×{} px，圆角 {} px，顶边 {} px（水平居中）",
            m.w_capsule, m.height, m.w_expanded, m.height, m.radius_capsule, m.top_margin
        );
        println!(
            "  动画：ease-out {}ms（{}→{}px 解析插值）悬停延迟 {}ms 离开延迟 {}ms",
            motion::ISLAND_EXPAND_MS,
            m.w_capsule,
            m.w_expanded,
            motion::ISLAND_HOVER_DELAY_MS,
            motion::ISLAND_LEAVE_DELAY_MS
        );
        return;
    }
    std::process::exit(isle_island::run());
}

// 整个 crate 是 `#![cfg(windows)]`，非 Windows 编出来是空壳，`run`/`BarGeom` 之类都不存在。
// 不给这个分支，`cargo clippy --workspace` 会在 Linux 上 E0425/E0432 把 CI 打红。
#[cfg(not(windows))]
fn main() {
    eprintln!("isled-island 只支持 Windows");
    std::process::exit(1);
}
