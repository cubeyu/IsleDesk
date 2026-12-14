//! `--selftest` 与 `--diagnose` 的实现。
//!
//! 自检必须在**碰真实系统状态之后能退干净**：注册表先备份原值，测完立刻还原并复核。
//! 任一项失败不 panic，只记 FAIL，最终由退出码汇总。

#![cfg(windows)]

use std::path::Path;

/// 单项自检结果。
#[derive(Debug, Clone)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

impl Check {
    pub fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
        }
    }

    pub fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: false,
            detail: detail.into(),
        }
    }
}

/// 自检选项。
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// 跳过与托盘/窗口相关的检查（无交互桌面的 CI runner 用）
    pub no_tray: bool,
    /// 打印额外信息
    pub verbose: bool,
}

/// 自检报告。
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.ok)
    }

    pub fn failures(&self) -> usize {
        self.checks.iter().filter(|c| !c.ok).count()
    }

    /// 逐项打印 `PASS/FAIL`。
    pub fn print(&self, verbose: bool) {
        println!("IsleDesk selftest (v{})", env!("CARGO_PKG_VERSION"));
        println!("---------------------------------------------");
        for c in &self.checks {
            let tag = if c.ok { "PASS" } else { "FAIL" };
            if c.ok && !verbose && c.detail.is_empty() {
                println!("[{tag}] {}", c.name);
            } else {
                println!("[{tag}] {} — {}", c.name, c.detail);
            }
        }
        println!("---------------------------------------------");
        let total = self.checks.len();
        println!(
            "{} passed, {} failed, {} total",
            total - self.failures(),
            self.failures(),
            total
        );
    }
}

/// 跑全部自检。
pub fn run(config_path: &Path, opts: &Options) -> Report {
    let mut report = Report::default();
    report.checks.push(check_config_roundtrip(config_path));
    report.checks.push(check_hotkey_parse());
    report.checks.push(check_solar_and_luminance());
    report.checks.push(check_scheduler());
    report.checks.push(check_registry_theme_roundtrip());
    // 托盘相关检查由可执行文件提供（见 bins/isled/src/app.rs::tray_probe），
    // 因为它需要真实的窗口与图标资源；`--no-tray` 时由调用方跳过。
    let _ = opts;
    report
}

fn check_config_roundtrip(config_path: &Path) -> Check {
    use isle_core::Config;

    // 优先在真实配置目录里往返，顺带验证目录可写（用户机上最常见的失败点）
    let dir = config_path
        .parent()
        .filter(|p| isle_core::paths::ensure_dir(p).is_ok())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(std::env::temp_dir);
    let tmp = dir.join("selftest-config.toml");
    let cfg = Config::default();
    let text = match cfg.to_toml() {
        Ok(t) => t,
        Err(e) => return Check::fail("配置序列化", e.to_string()),
    };
    if let Err(e) = std::fs::write(&tmp, &text) {
        return Check::fail("配置落盘", format!("{}: {e}", tmp.display()));
    }
    let back = match Config::parse(&text) {
        Ok((c, issues)) => {
            if !issues.is_empty() {
                let _ = std::fs::remove_file(&tmp);
                return Check::fail("配置回读", format!("默认配置校验异常：{issues:?}"));
            }
            c
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Check::fail("配置回读", e.to_string());
        }
    };
    let ok = back == cfg;
    let _ = std::fs::remove_file(&tmp);
    if ok {
        Check::pass("配置往返（写→读→比对→删）", format!("{} 字节", text.len()))
    } else {
        Check::fail("配置往返（写→读→比对→删）", "回读结果与默认值不一致")
    }
}

fn check_hotkey_parse() -> Check {
    use isle_core::HotkeySpec;
    match HotkeySpec::parse("Ctrl+Alt+L") {
        Ok(spec) if spec.vk() == 0x4C && spec.modifiers() == 3 => {
            Check::pass("热键解析", "Ctrl+Alt+L → vk=0x4C mods=0x3")
        }
        Ok(spec) => Check::fail("热键解析", format!("解析结果异常：{spec:?}")),
        Err(e) => Check::fail("热键解析", e.to_string()),
    }
}

fn check_solar_and_luminance() -> Check {
    use isle_appearance::{luminance_from_altitude, solar_position};

    // 北京 2026-06-21 12:00 CST：高度角应在 73° 附近
    let pos = solar_position(39.9, 116.4, 1_782_014_400);
    let alt_ok = (pos.altitude_deg - 73.5).abs() < 2.0;
    let l_day = luminance_from_altitude(20.0);
    let l_night = luminance_from_altitude(-20.0);
    let l_edge = luminance_from_altitude(0.0);
    let ok = alt_ok && l_day == 0.0 && l_night == 1.0 && (l_edge - 0.5).abs() < 1e-9;
    let detail = format!(
        "h={:.2}° az={:.2}° L(20°)={l_day} L(0°)={l_edge:.3} L(-20°)={l_night}",
        pos.altitude_deg, pos.azimuth_deg
    );
    if ok {
        Check::pass("太阳高度角 + luminance 曲线", detail)
    } else {
        Check::fail("太阳高度角 + luminance 曲线", detail)
    }
}

fn check_scheduler() -> Check {
    use isle_appearance::{Theme, ThemeScheduler};

    let mut s = ThemeScheduler::new(Theme::Light, 0.5, 8000);
    let _ = s.on_sample(0.9, 0); // 登记候选
    let early = s.on_sample(0.9, 7_999).switch_to;
    let on_time = s.on_sample(0.9, 8_000).switch_to;
    let ok = early.is_none() && on_time == Some(Theme::Dark);
    let detail = format!("8s 去抖：7999ms={early:?} 8000ms={on_time:?}");
    if ok {
        Check::pass("调度状态机（阈值 + 去抖）", detail)
    } else {
        Check::fail("调度状态机（阈值 + 去抖）", detail)
    }
}

/// 注册表：备份 → 写入 → 读回 → 还原 → 复核。
fn check_registry_theme_roundtrip() -> Check {
    use isle_win32::registry::{delete_value, read_dword, write_dword, VALUE_APPS, VALUE_SYSTEM};

    let backup_apps = read_dword(VALUE_APPS);
    let backup_system = read_dword(VALUE_SYSTEM);

    let restore = |apps: Option<u32>, system: Option<u32>| {
        for (name, value) in [(VALUE_APPS, apps), (VALUE_SYSTEM, system)] {
            let _ = match value {
                Some(v) => write_dword(name, v),
                None => delete_value(name),
            };
        }
    };

    let write_result = write_dword(VALUE_APPS, 0)
        .and_then(|_| write_dword(VALUE_SYSTEM, 0))
        .and_then(|_| {
            let a = read_dword(VALUE_APPS);
            let s = read_dword(VALUE_SYSTEM);
            if a == Some(0) && s == Some(0) {
                write_dword(VALUE_APPS, 1).and_then(|_| write_dword(VALUE_SYSTEM, 1))
            } else {
                Err(isle_win32::WinError::unsupported("读回值不符"))
            }
        })
        .and_then(|_| {
            let a = read_dword(VALUE_APPS);
            let s = read_dword(VALUE_SYSTEM);
            if a == Some(1) && s == Some(1) {
                Ok(())
            } else {
                Err(isle_win32::WinError::unsupported("第二次读回值不符"))
            }
        });

    restore(backup_apps, backup_system);

    let after_apps = read_dword(VALUE_APPS);
    let after_system = read_dword(VALUE_SYSTEM);
    let restored = after_apps == backup_apps && after_system == backup_system;

    match (write_result, restored) {
        (Ok(()), true) => Check::pass(
            "注册表主题键（备份→写→读→还原→复核）",
            format!(
                "原值 apps={backup_apps:?} system={backup_system:?}，已还原"
            ),
        ),
        (Ok(()), false) => Check::fail(
            "注册表主题键（备份→写→读→还原→复核）",
            format!(
                "还原不一致：原 apps={backup_apps:?} system={backup_system:?}，现 apps={after_apps:?} system={after_system:?}"
            ),
        ),
        (Err(e), _) => Check::fail("注册表主题键（备份→写→读→还原→复核）", e.to_string()),
    }
}

/// 给 `--diagnose` 用：多行文本，直接打印。
pub fn diagnose(config_path: &Path) -> String {
    let mut out = String::new();
    out.push_str(&format!("IsleDesk {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("配置文件: {}\n", config_path.display()));
    out.push_str(&format!(
        "配置文件存在: {}\n",
        if config_path.is_file() {
            "是"
        } else {
            "否（将使用内置默认值）"
        }
    ));

    let loaded = isle_core::config::load(config_path);
    if let Some(fatal) = &loaded.fatal {
        out.push_str(&format!("配置错误: {fatal}\n"));
    }
    let cfg = &loaded.config;
    let offset = isle_win32::clock::local_offset_minutes();
    let now = isle_win32::clock::now_unix();

    out.push_str(&format!(
        "模式: {:?}（生效 {:?}）\n",
        cfg.schedule.mode,
        isle_core::effective_mode(cfg)
    ));
    out.push_str(&format!(
        "经纬度: {:.4}, {:.4}（{}）\n",
        cfg.appearance.lat,
        cfg.appearance.lon,
        if cfg.appearance.has_location() {
            "已配置"
        } else {
            "未配置"
        }
    ));
    out.push_str(&format!("暂停调度: {}\n", cfg.schedule.paused));
    out.push_str(&format!(
        "系统主题键: AppsUseLightTheme={:?} SystemUsesLightTheme={:?}\n",
        isle_win32::registry::read_dword(isle_win32::registry::VALUE_APPS),
        isle_win32::registry::read_dword(isle_win32::registry::VALUE_SYSTEM),
    ));
    out.push_str(&format!(
        "自启: {}\n",
        if isle_win32::autostart::is_enabled() {
            "已登记"
        } else {
            "未登记"
        }
    ));
    out.push_str(&format!("内核在跑: {}\n", isle_win32::instance::running()));

    match isle_core::preview::luminance_at(cfg, now, offset) {
        Some(snap) => {
            out.push_str(&format!("当前 luminance: {:.3}\n", snap.luminance));
            if let Some(alt) = snap.altitude_deg {
                out.push_str(&format!("太阳高度角: {alt:.2}°\n"));
            }
        }
        None => out.push_str("当前 luminance: 不可计算（缺经纬度）\n"),
    }

    match isle_core::next_switch(cfg, now, offset) {
        Some(sp) => out.push_str(&format!(
            "下次切换: {} → {}\n",
            isle_core::preview::format_local(sp.at_unix, offset),
            sp.to
        )),
        None => out.push_str("下次切换: 48 小时内无变化\n"),
    }

    out
}
