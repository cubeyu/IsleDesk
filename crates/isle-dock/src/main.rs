//! `isled-dock.exe` —— M1 的独立 Dock 窗口入口。
//!
//! 跑起来就是一个能点、能悬停、能右键退出的 Dock；不带任何安装、自启、注册表副作用。

#[cfg(windows)]
fn main() {
    std::process::exit(isle_dock::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("isled-dock 只支持 Windows");
    std::process::exit(1);
}
