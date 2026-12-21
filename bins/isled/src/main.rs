//! `isled.exe` 入口：只负责解析命令行 + 分发，桌面行为都在 `app` 模块。
//!
//! 用法：
//! ```text
//! isled.exe                 # 托盘常驻（默认）
//! isled.exe --no-tray       # 无托盘常驻（前台，Ctrl+C 退出）
//! isled.exe --selftest      # 自检，全绿退出码 0
//! isled.exe --selftest --no-tray --verbose
//! isled.exe --diagnose      # 打印环境诊断，退出码 0
//! isled.exe --quit          # 让正在运行的实例退出
//! isled.exe --reload        # 让正在运行的实例重载配置
//! isled.exe --dump-media <路径>  # 拍一份系统侧（GSMTC）快照落一行，供 verify-rig 离线判 ①
//! isled.exe --version | --help
//! ```

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod dock;
#[cfg(windows)]
mod dock_geom;
#[cfg(windows)]
mod island;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod tray;

use std::path::PathBuf;

/// 退出码约定（CI 依赖这些值）。
pub mod exit_code {
    /// 正常结束
    pub const OK: i32 = 0;
    /// 自检有失败项
    pub const SELFTEST_FAILED: i32 = 1;
    /// 参数错误
    pub const USAGE: i32 = 2;
    /// 已有实例在跑
    pub const ALREADY_RUNNING: i32 = 3;
    /// 运行期不可恢复错误
    pub const RUNTIME: i32 = 4;
}

const HELP: &str = "\
IsleDesk v{VERSION}

用法:
  isled.exe [选项]

选项:
  --selftest          无界面自检（配置往返 / 注册表备份还原 / 算法用例），全绿退出码 0
  --diagnose          打印版本、配置路径、当前主题、下次切换时间，退出码 0
  --no-tray           不创建托盘图标（无交互桌面 / CI 用），进程仍前台常驻
  --verbose           输出更详细的信息
  --quit              让正在运行的实例退出
  --reload            让正在运行的实例重新加载配置
  --island-notify <文本>  往运行中的灵动岛推一条通知（岛没开则报错退出码 4）
  --config <路径>     使用指定配置文件（默认 %APPDATA%\\IsleDesk\\config.toml）
  --dump-media <路径> 把此刻 GSMTC 在放什么落一行到该文件（拍快照，不建窗口、不改配置）
  --dump-readout <路径> 把此刻电量 / 音量 / 无线 / 内存落一行到该文件（A–D ④ 的离线判读口）
  -V, --version       打印版本
  -h, --help          打印本帮助

退出码: 0 正常 / 1 自检失败 / 2 参数错误 / 3 已有实例 / 4 运行期错误
";

#[derive(Debug, Clone, Default)]
struct Args {
    selftest: bool,
    diagnose: bool,
    no_tray: bool,
    verbose: bool,
    quit: bool,
    reload: bool,
    /// `--island-notify <文本>`：往运行中的岛推一条通知。
    island_notify: Option<String>,
    version: bool,
    help: bool,
    config: Option<PathBuf>,
    /// `--dump-media <路径>`：拍一份系统侧快照落一行（A–D ① 的离线判读口）。
    dump_media: Option<PathBuf>,
    /// `--dump-readout <路径>`：拍一份系统侧读数落一行（A–D ④ 的离线判读口）。
    dump_readout: Option<PathBuf>,
}

impl Args {
    fn parse<I: Iterator<Item = String>>(mut it: I) -> Result<Self, String> {
        let mut args = Args::default();
        while let Some(raw) = it.next() {
            match raw.as_str() {
                "--selftest" => args.selftest = true,
                "--diagnose" => args.diagnose = true,
                "--no-tray" | "--notray" => args.no_tray = true,
                "--verbose" | "-v" => args.verbose = true,
                "--quit" => args.quit = true,
                "--reload" => args.reload = true,
                "--island-notify" => {
                    let text = it
                        .next()
                        .ok_or_else(|| "--island-notify 需要一段文本".to_string())?;
                    args.island_notify = Some(text);
                }
                other if other.starts_with("--island-notify=") => {
                    args.island_notify = Some(other["--island-notify=".len()..].to_string());
                }
                "-V" | "--version" => args.version = true,
                "-h" | "--help" => args.help = true,
                "--config" => {
                    let path = it
                        .next()
                        .ok_or_else(|| "--config 需要一个路径".to_string())?;
                    args.config = Some(PathBuf::from(path));
                }
                other if other.starts_with("--config=") => {
                    args.config = Some(PathBuf::from(&other["--config=".len()..]));
                }
                "--dump-media" => {
                    let path = it
                        .next()
                        .ok_or_else(|| "--dump-media 需要一个路径".to_string())?;
                    args.dump_media = Some(PathBuf::from(path));
                }
                other if other.starts_with("--dump-media=") => {
                    args.dump_media = Some(PathBuf::from(&other["--dump-media=".len()..]));
                }
                "--dump-readout" => {
                    let path = it
                        .next()
                        .ok_or_else(|| "--dump-readout 需要一个路径".to_string())?;
                    args.dump_readout = Some(PathBuf::from(path));
                }
                other if other.starts_with("--dump-readout=") => {
                    args.dump_readout = Some(PathBuf::from(&other["--dump-readout=".len()..]));
                }
                other => return Err(format!("未知参数：{other}")),
            }
        }
        Ok(args)
    }
}

pub(crate) fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn main() {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("用 --help 查看用法");
            std::process::exit(exit_code::USAGE);
        }
    };

    if args.help {
        print!("{}", HELP.replace("{VERSION}", version()));
        std::process::exit(exit_code::OK);
    }
    if args.version {
        println!("isled {}", version());
        std::process::exit(exit_code::OK);
    }

    let config_path = args
        .config
        .clone()
        .unwrap_or_else(isle_core::paths::config_path);

    #[cfg(windows)]
    {
        match app::dispatch(&args, &config_path) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("isled 运行失败：{e}");
                std::process::exit(exit_code::RUNTIME);
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = &config_path;
        if args.dump_media.is_some() {
            eprintln!("--dump-media 要读 Windows 的 GSMTC 会话，当前平台没有。");
            std::process::exit(exit_code::RUNTIME);
        }
        if args.dump_readout.is_some() {
            eprintln!("--dump-readout 要读 Windows 的电源 / 音频 / 网卡状态，当前平台没有。");
            std::process::exit(exit_code::RUNTIME);
        }
        eprintln!("isled 只支持 Windows。当前平台无法运行桌面内核。");
        std::process::exit(exit_code::RUNTIME);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn parse(v: &[&str]) -> Result<Args, String> {
        Args::parse(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_selftest_flags() {
        let a = parse(&["--selftest", "--no-tray", "--verbose"]).unwrap();
        assert!(a.selftest && a.no_tray && a.verbose);
        assert!(!a.diagnose);
    }

    #[test]
    fn parses_config_path_both_forms() {
        let a = parse(&["--config", "C:\\tmp\\c.toml"]).unwrap();
        assert_eq!(a.config.unwrap().to_str().unwrap(), "C:\\tmp\\c.toml");
        let b = parse(&["--config=/tmp/x.toml"]).unwrap();
        assert_eq!(b.config.unwrap().to_str().unwrap(), "/tmp/x.toml");
    }

    #[test]
    fn parses_island_notify_both_forms() {
        let a = parse(&["--island-notify", "下载完成"]).unwrap();
        assert_eq!(a.island_notify.as_deref(), Some("下载完成"));
        let b = parse(&["--island-notify=构建成功"]).unwrap();
        assert_eq!(b.island_notify.as_deref(), Some("构建成功"));
        assert!(parse(&["--island-notify"]).is_err());
    }

    #[test]
    fn parses_dump_media_both_forms() {
        let a = parse(&["--dump-media", "C:\\tmp\\sys.log"]).unwrap();
        assert_eq!(a.dump_media.as_deref(), Some(Path::new("C:\\tmp\\sys.log")));
        let b = parse(&["--dump-media=/tmp/sys.log"]).unwrap();
        assert_eq!(b.dump_media.as_deref(), Some(Path::new("/tmp/sys.log")));
        assert!(parse(&["--dump-media"]).is_err());
        // 默认不拍快照：老命令行一个字不改，行为不变
        assert!(parse(&[]).unwrap().dump_media.is_none());
    }

    #[test]
    fn parses_dump_readout_both_forms() {
        let a = parse(&["--dump-readout", "C:\\tmp\\sys-readout.log"]).unwrap();
        assert_eq!(
            a.dump_readout.as_deref(),
            Some(Path::new("C:\\tmp\\sys-readout.log"))
        );
        let b = parse(&["--dump-readout=/tmp/sys-readout.log"]).unwrap();
        assert_eq!(
            b.dump_readout.as_deref(),
            Some(Path::new("/tmp/sys-readout.log"))
        );
        assert!(parse(&["--dump-readout"]).is_err());
        assert!(parse(&[]).unwrap().dump_readout.is_none());
        // 两个快照口互不影响
        let c = parse(&["--dump-media", "/tmp/a.log", "--dump-readout", "/tmp/b.log"]).unwrap();
        assert!(c.dump_media.is_some() && c.dump_readout.is_some());
    }

    #[test]
    fn unknown_flag_is_usage_error() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--config"]).is_err());
    }

    #[test]
    fn help_and_version() {
        assert!(parse(&["-h"]).unwrap().help);
        assert!(parse(&["-V"]).unwrap().version);
    }

    #[test]
    fn exit_codes_are_distinct() {
        let codes = [
            exit_code::OK,
            exit_code::SELFTEST_FAILED,
            exit_code::USAGE,
            exit_code::ALREADY_RUNNING,
            exit_code::RUNTIME,
        ];
        let mut sorted = codes.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), codes.len());
    }
}
