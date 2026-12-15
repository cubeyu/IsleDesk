//! `isled-shell.exe`：Mac 桌面整屏 spike 入口。
//!
//! 用法：
//! ```text
//! isled-shell.exe                                  # 全屏分层窗口实时显示 desktop 姿态
//! isled-shell.exe --pose desktop --out a-desktop.png
//! isled-shell.exe --pose dock-hover --out a-dock-hover.png
//! isled-shell.exe --pose island-open --out a-island-open.png
//! isled-shell.exe --quit                           # 退出正在运行的窗口实例
//! ```
//!
//! 离屏出图与窗口显示走同一份绘制代码（`scene::render`），只是提交方式不同。

mod layout;
mod scene;
#[cfg(windows)]
mod window;

use std::path::PathBuf;

use scene::Pose;

const HELP: &str = "\
IsleDesk Shell (Mac 整屏 spike)

用法:
  isled-shell.exe [--pose <姿态>] [--out <png>]
  isled-shell.exe --quit

选项:
  --pose <姿态>   desktop | dock-hover | island-open（默认 desktop）
  --out <路径>    离屏渲染并写 PNG；不传则打开全屏分层窗口
  --quit          让正在运行的窗口实例退出
  -h, --help      本帮助
";

#[derive(Debug, Clone)]
struct Args {
    pose: Pose,
    out: Option<PathBuf>,
    quit: bool,
    help: bool,
}

impl Args {
    fn parse<I: Iterator<Item = String>>(mut it: I) -> Result<Self, String> {
        let mut pose = Pose::Desktop;
        let mut out = None;
        let mut quit = false;
        let mut help = false;
        while let Some(raw) = it.next() {
            match raw.as_str() {
                "--pose" => {
                    let v = it.next().ok_or_else(|| "--pose 需要一个姿态名")?;
                    pose = Pose::parse(&v).ok_or_else(|| format!("未知姿态：{v}"))?;
                }
                other if other.starts_with("--pose=") => {
                    let v = &other["--pose=".len()..];
                    pose = Pose::parse(v).ok_or_else(|| format!("未知姿态：{v}"))?;
                }
                "--out" => {
                    let v = it.next().ok_or_else(|| "--out 需要一个路径")?;
                    out = Some(PathBuf::from(v));
                }
                other if other.starts_with("--out=") => {
                    out = Some(PathBuf::from(&other["--out=".len()..]));
                }
                "--quit" => quit = true,
                "-h" | "--help" => help = true,
                other => return Err(format!("未知参数：{other}")),
            }
        }
        Ok(Self { pose, out, quit, help })
    }
}

fn main() {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("用 --help 查看用法");
            std::process::exit(2);
        }
    };

    if args.help {
        print!("{HELP}");
        std::process::exit(0);
    }

    #[cfg(windows)]
    {
        if args.quit {
            window::request_quit();
            std::process::exit(0);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = args.quit;
    }

    let frame = scene::render(args.pose);

    match args.out {
        Some(path) => {
            let Some(png) = scene::encode(&frame) else {
                eprintln!("PNG 编码失败");
                std::process::exit(4);
            };
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            if let Err(e) = std::fs::write(&path, png) {
                eprintln!("写 PNG 失败：{e}");
                std::process::exit(4);
            }
            println!("{} ({}×{})", path.display(), frame.w, frame.h);
        }
        None => {
            #[cfg(windows)]
            {
                let code = window::run(args.pose);
                std::process::exit(code);
            }
            #[cfg(not(windows))]
            {
                eprintln!("isled-shell 窗口模式只支持 Windows；当前仅完成离屏渲染。");
                std::process::exit(4);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_constants_match_svg() {
        // 与 spec.svg 逐条对账：岛收起 192×72、展开 480；Dock 图标 90；卡片 380×240。
        assert_eq!(layout::island::FOLD_W, 192);
        assert_eq!(layout::island::OPEN_W, 480);
        assert_eq!(layout::dock::ICON, 90);
        assert_eq!(layout::stage::W, 380);
        assert_eq!(layout::stage::H, 240);
        assert_eq!(layout::widget::W, 340);
        let f = scene::render(scene::Pose::Desktop);
        assert_eq!((f.w, f.h), (2560, 1440));
    }

    #[test]
    fn parses_poses() {
        let a = Args::parse(vec!["--pose", "dock-hover"].into_iter().map(String::from)).unwrap();
        assert_eq!(a.pose, Pose::DockHover);
        let b = Args::parse(vec!["--pose=island-open"].into_iter().map(String::from)).unwrap();
        assert_eq!(b.pose, Pose::IslandOpen);
    }

    #[test]
    fn unknown_pose_is_rejected() {
        assert!(Args::parse(vec!["--pose", "stage"].into_iter().map(String::from)).is_err());
    }

    #[test]
    fn default_pose_is_desktop() {
        let a = Args::parse(Vec::<String>::new().into_iter()).unwrap();
        assert_eq!(a.pose, Pose::Desktop);
        assert!(a.out.is_none());
    }
}
