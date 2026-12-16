//! `isled-island` —— 灵动岛独立表面进程。
//!
//! 用法：直接跑（无参数）。它自己建 `IsleDeskIslandSurface` 窗口并跑消息泵。
//! `--help` 打印几何与参数后退出（参数全部来自 `isle_core::tokens`，别在这里另写一套）。

use isle_core::island::{EngineKind, Metrics};
use isle_core::tokens::motion;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let m = Metrics::for_dpi(144);
        println!("isled-island —— IsleDesk 灵动岛独立表面（类名 IsleDeskIslandSurface）");
        println!(
            "  几何 @dpi144：收起 {}×{} px，展开 {}×{} px，圆角 {} px，顶边 {} px（水平居中）",
            m.w_capsule, m.height, m.w_expanded, m.height, m.radius_capsule, m.top_margin
        );
        println!(
            "  动画：引擎={} 子步 {}Hz 悬停延迟 {}ms 离开延迟 {}ms 标称展开 {}ms",
            EngineKind::default().name(),
            motion::ISLAND_STEP_HZ,
            motion::ISLAND_HOVER_DELAY_MS,
            motion::ISLAND_LEAVE_DELAY_MS,
            motion::ISLAND_EXPAND_MS
        );
        return;
    }
    std::process::exit(isle_island::run());
}
