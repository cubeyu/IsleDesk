//! `isled-shell.exe` —— 外壳渲染层的独立入口（出图 / 单独预览用）。
//!
//! 产品运行态是 `isled.exe`（内核 + 托盘 + 接管 + 叠层），本 bin 只是把
//! `isle-shell` 的渲染层单独拎出来跑，方便出验收图和局部调试。
//!
//! - 不带参数：全屏窗口显示 `desktop`；
//! - `--pose <desktop|dock-hover|island-open> --out <png>`：离屏出图；
//! - `--quit`：通知运行中的实例退出。

use isle_core::png;
use isle_shell::{render_frame, Pose, PHYS_H, PHYS_W};

fn print_help() {
    println!("isled-shell — IsleDesk 外壳渲染层");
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
        isle_shell::window::quit();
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
            println!("已写出 {path}（{PHYS_W}×{PHYS_H}，姿态 {}）", pose.as_str());
        }
        None => std::process::exit(isle_shell::window::run(pose)),
    }
}