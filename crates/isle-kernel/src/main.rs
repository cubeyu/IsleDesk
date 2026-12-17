//! `isled-kernel` 命令行入口。
//!
//! - 无参数 → 起宿主（一进程四表面）；
//! - `--print-config` → 打印 `components.toml` 路径与当前解析结果，不起窗；
//! - `--quit` → 找控制窗投 `WM_ISLEDESK_QUIT`，让在跑的宿主干净收工。

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = args.first().map(|s| s.as_str()).unwrap_or("");
    match flag {
        "" => {
            let code = isle_kernel::run();
            std::process::exit(code);
        }
        "--quit" => {
            let ok = isle_kernel::request_quit();
            println!(
                "isled-kernel: --quit {}",
                if ok {
                    "已投递 WM_ISLEDESK_QUIT"
                } else {
                    "没找到在跑的宿主（控制窗 IsleDeskKernelControl 不存在）"
                }
            );
            std::process::exit(if ok { 0 } else { 1 });
        }
        "--print-config" => {
            let path = isle_core::paths::components_path();
            let comp = isle_core::components::load(&path);
            println!("isled-kernel: 配置 {}", path.display());
            match &comp {
                isle_core::components::LoadOutcome::Loaded(c) => println!(
                    "isled-kernel: 读到配置 bar={} dock={} island={} stage={} widgets={}",
                    c.bar.enabled,
                    c.dock.enabled,
                    c.island.enabled,
                    c.stage.enabled,
                    c.widgets.enabled
                ),
                isle_core::components::LoadOutcome::Missing => {
                    println!("isled-kernel: 缺文件 → 启动时全开（含缺键=true）")
                }
                isle_core::components::LoadOutcome::Invalid(e) => {
                    println!("isled-kernel: 解析失败（{e:?}）→ 宿主保留上次有效值")
                }
            }
            std::process::exit(0);
        }
        other => {
            eprintln!("isled-kernel: 不认识的参数 {other}");
            eprintln!("用法: isled-kernel [--print-config|--quit]");
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("isled-kernel: 只有 Windows 有实现（Linux 上这些 crate 是空壳）");
    std::process::exit(1);
}
