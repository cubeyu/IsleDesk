//! `isled-stage` —— 台前调度独立表面进程。
//!
//! 用法：直接跑（无参数）。它自己建 `IsleDeskStageSurface` 窗口、列真窗口、抓真缩略图，
//! 然后跑消息泵。`--help` 打印几何与令牌后退出。

#[cfg(windows)]
fn main() {
    use isle_core::tokens::{motion, size};
    use isle_stage::{StageGeom, SLOTS};

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let g = StageGeom::for_screen(2560, 144);
        println!("isled-stage —— IsleDesk 台前调度独立表面（类名 IsleDeskStageSurface）");
        println!(
            "  令牌：卡 {}×{} DIP / 间距 {} DIP / 内边距 {} DIP / 圆角 {} DIP / 标题 {} DIP / 顶边 {} DIP",
            size::STAGE_CARD_W,
            size::STAGE_CARD_H,
            size::STAGE_CARD_GAP,
            size::STAGE_CARD_PAD,
            size::STAGE_CARD_RADIUS,
            size::STAGE_TITLE_H,
            size::STAGE_TOP
        );
        println!(
            "  几何 @dpi144 屏宽 2560：{} 张卡，窗口 {}×{} @({}, {}), 卡 {}×{} 间距 {}px 标题 {}px",
            SLOTS, g.win_w, g.win_h, g.win_x, g.win_y, g.card_w, g.card_h, g.gap, g.title_h
        );
        println!(
            "  缩略图：wincap::capture_thumbnail 真窗口抓取，{}ms 刷新一轮",
            motion::STAGE_REFRESH_MS
        );
        return;
    }
    std::process::exit(isle_stage::run());
}

// 整个 crate 是 `#![cfg(windows)]`，非 Windows 编出来是空壳，`run`/`BarGeom` 之类都不存在。
// 不给这个分支，`cargo clippy --workspace` 会在 Linux 上 E0425/E0432 把 CI 打红。
#[cfg(not(windows))]
fn main() {
    eprintln!("isled-stage 只支持 Windows");
    std::process::exit(1);
}
