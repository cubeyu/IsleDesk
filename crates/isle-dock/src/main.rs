//! `isled-dock.exe` —— M1 的独立 Dock 窗口入口。
//!
//! 跑起来就是一个能点、能悬停、能右键退出的 Dock；不带任何安装、自启、注册表副作用。

#[cfg(windows)]
fn main() {
    // `isled-dock.exe --dump-icons <目录>`：只把三格真图标落成 BMP 然后退出（取证用，不开窗）。
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 && args[1] == "--dump-icons" {
        std::process::exit(isle_dock::dump_icons(&args[2]));
    }
    std::process::exit(isle_dock::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("isled-dock 只支持 Windows");
    std::process::exit(1);
}
