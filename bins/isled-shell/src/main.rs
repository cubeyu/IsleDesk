//! IsleDesk Mac 桌面整屏 spike（方案 B）。
//!
//! 两种运行方式：
//! - 双击 / 不带参数：全屏分层窗口实时显示 `desktop` 画面；
//! - `--pose <desktop|dock-hover|island-open> --out <png>`：离屏渲染同一条绘制链路，
//!   手写 PNG 编码落盘，不截整屏、不依赖 DComp 背景刷。
//! - `--quit`：通知正在运行的实例退出。
//!
//! 绘制链路：`wallpaper`（数学壁纸 + 三遍软件模糊）→ `scene`（顶栏 / Dock / 岛 /
//! 台前调度 / 小组件 / 访达窗）→ `text`（GDI 覆盖率光栅）→ `png`（手写编码）。

mod icons;
mod layout;
mod pose;
mod scene;
mod text;
mod wallpaper;
mod window;

use isle_core::png;
use pose::Pose;
use scene::{Scene, PHYS_H, PHYS_W};

/// 渲染一帧 2560×1440 BGRA 位图（离屏出图与实时窗口共用）。
fn render_frame(pose: Pose) -> Vec<u32> {
    let (wall, blur) = wallpaper::build(PHYS_W as usize, PHYS_H as usize);
    let mut frame = vec![0u32; (PHYS_W * PHYS_H) as usize];
    let mut sink = text::Sink::default();
    let mut scene = Scene::new(&mut frame, &wall, &blur, pose);
    scene.render(&mut sink);
    frame
}

fn print_help() {
    println!("isled-shell — Mac 桌面整屏 spike（方案 B）");
    println!();
    println!("用法:");
    println!("  isled-shell.exe                              全屏窗口显示 desktop");
    println!("  isled-shell.exe --pose <姿态> --out <png>    离屏渲染 PNG");
    println!("  isled-shell.exe --quit                       通知运行中的实例退出");
    println!();
    println!("姿态: desktop | dock-hover | island-open");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut pose = Pose::Desktop;
    let mut out: Option<String> = None;
    let mut quit = false;
    let mut help = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--pose" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    match Pose::parse(v) {
                        Some(p) => pose = p,
                        None => {
                            eprintln!("未知姿态: {v}（desktop | dock-hover | island-open）");
                            std::process::exit(2);
                        }
                    }
                }
            }
            "--out" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--quit" => quit = true,
            "--help" | "-h" => help = true,
            other => {
                eprintln!("未知参数: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    if help {
        print_help();
        return;
    }
    if quit {
        window::quit();
        return;
    }

    match out {
        Some(path) => {
            let frame = render_frame(pose);
            let bytes = png::encode_bgra(&frame, PHYS_W as usize, PHYS_H as usize);
            if let Err(e) = std::fs::write(&path, bytes) {
                eprintln!("写 PNG 失败 {path}: {e}");
                std::process::exit(1);
            }
            println!("已写出 {path}（{PHYS_W}×{PHYS_H}，姿态 {})", pose.as_str());
        }
        None => std::process::exit(window::run(pose)),
    }
}
