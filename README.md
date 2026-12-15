# IsleDesk

**English** · [简体中文](#简体中文) · [Download](https://github.com/cubeyu/IsleDesk/releases)

A Windows desktop appearance kernel. It switches the system light/dark theme on a schedule — either fixed times of day or the sun's elevation angle — and adds a global hotkey, launch at login, and basic wallpaper switching. Rust + Win32. No Electron, no WebView, no DLL injection.

**Working in v0.0.1 (alpha):** tray icon and right-click menu, scheduled theme switching (fixed-time and solar-elevation modes), global hotkey, launch at login, basic wallpaper switching, TOML configuration, headless `--selftest`, `--diagnose` environment report, and a CI build gate.

**Not implemented yet:** Dock, top bar, desktop island, Stage Manager, Tauri settings app, material system, per-monitor wallpaper via `IDesktopWallpaper`, automatic location via the Windows location API. These are later milestones — see [docs/](docs/).

## Download

Get `IsleDesk-v0.0.1-windows-x64.zip` from [Releases](https://github.com/cubeyu/IsleDesk/releases).

Direct link:

```
https://github.com/cubeyu/IsleDesk/releases/download/v0.0.1/IsleDesk-v0.0.1-windows-x64.zip
```

If `github.com` is unreachable from your network, prefix the same URL with a mirror such as `https://gh-proxy.com/`.

The zip contains 5 files:

| File | Purpose |
| --- | --- |
| `isled.exe` | Kernel executable |
| `config.sample.toml` | Sample configuration |
| `RUNBOOK.md` | Runbook: install, usage, rollback, troubleshooting, config reference |
| `README.md` | This file |
| `LICENSE` | MIT license |

## What happens when you double-click it

A green icon appears in the notification area — that means it started.

- The tray icon appears and the program stays resident in the background.
- **No window opens. This is expected** — it is a tray application.
- It touches exactly two theme registry values (`AppsUseLightTheme`, `SystemUsesLightTheme`) and one launch-at-login entry. Nothing else on the system is modified.

## Quit

Tray icon → right click → "退出" (Quit). Or from a terminal:

```powershell
isled.exe --quit
```

## Self-test and diagnostics

```powershell
isled.exe --selftest --verbose   # headless self-test; exit code 0 when all checks pass
isled.exe --diagnose             # environment report: config path, mode, theme values, next switch
```

Troubleshooting steps and a symptom → cause → fix table are in [RUNBOOK.md, section 6](RUNBOOK.md).

## Development

### Common commands

```bash
cargo test                                   # pure-logic unit tests, runs on Linux too
cargo check --target x86_64-pc-windows-msvc  # compile check against the Windows target
```

### CI

`.github/workflows/ci.yml` has three jobs:

- **linux-tests** (ubuntu-latest): `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace` on the pure-logic crates.
- **windows-build** (windows-latest): fmt / clippy / tests / release build. Hard gates are the no-tray self-test (exit code must be 0) and a real smoke test (start the process, keep it alive for 8 seconds, exit gracefully, leave nothing behind). On success it exports `config.sample.toml` and uploads the Windows artifact.
- **release**: downloads the Windows artifact, packages `IsleDesk-v<version>-windows-x64.zip` via `tools/package.ps1`, and publishes a GitHub Release when a `v*` tag is pushed.

Upgrading to the toolchain: `rust-toolchain.toml` pins the channel; `rustup show` in the repo root will sync it.

## Repository layout

| Path | Responsibility |
| --- | --- |
| `crates/isle-core` | Pure logic: config model, version migration, validation, path derivation, hotkey string parsing |
| `crates/isle-appearance` | Pure logic: solar elevation → luminance scalar → scheduling state machine, no Win32 dependency |
| `crates/isle-win32` | Thin Win32 wrappers: theme registry read/write, launch at login, global hotkey, wallpaper, single-instance mutex |
| `crates/isle-selftest` | `--selftest` and `--diagnose` implementations |
| `bins/isled` | Kernel executable entry point: CLI parsing and dispatch, desktop behavior wiring |
| `tests/fixtures/` | Reference data for tests (solar ephemeris `solar.csv`, etc.) |
| `tools/` | `package.ps1` packaging script, `gen_solar_fixtures.py` ephemeris generator, `qa/` acceptance script library |
| `docs/` | Development docs (v1.0, split by chapter) and the docs index |

## Status and roadmap

**Implemented in v0.0.1 alpha:** resident tray icon with context menu, fixed-time and solar-elevation scheduling modes, global hotkey, launch at login, basic wallpaper switching, TOML configuration and validation, self-test and diagnostics, CI build gate.

**Not implemented:** Dock, top bar, desktop island, Stage Manager, Tauri settings app, material system, per-monitor wallpaper, automatic location. The next step follows the development-doc milestones: Dock, top bar, island, settings app. No dates are promised here.

## License

[MIT](LICENSE)

---

## 简体中文

[English](#isledesk) · **简体中文**

IsleDesk 是一个 Windows 桌面外观调度内核：按日程（固定时刻或太阳高度角）自动切换系统亮/暗主题，附带全局热键手动切换、开机自启和基础壁纸切换。Rust + Win32 实现，不用 Electron、不用 WebView、不注入任何 DLL。

**v0.0.1 alpha 现在能用：** 托盘图标与右键菜单、系统主题按日程切换（固定时刻 / 太阳高度角两种模式）、全局热键手动切换、开机自启、壁纸切换（基础版）、TOML 配置、`--selftest` 无界面自检、`--diagnose` 环境诊断，以及 CI 自动构建门禁。

**现在不能用：** Dock、顶栏、桌面岛、台前调度、Tauri 设置台、材质系统；`IDesktopWallpaper` 多屏逐显示器设置；Windows 定位 API 自动定位。这些在后续里程碑实现，详见 [docs/](docs/)。

### 下载

从 [Releases](https://github.com/cubeyu/IsleDesk/releases) 下载 `IsleDesk-v0.0.1-windows-x64.zip`。

直链：

```
https://github.com/cubeyu/IsleDesk/releases/download/v0.0.1/IsleDesk-v0.0.1-windows-x64.zip
```

如果所在网络访问 `github.com` 不通，可在同一地址前加镜像前缀，例如 `https://gh-proxy.com/`。

zip 内共 5 个文件：

| 文件 | 说明 |
| --- | --- |
| `isled.exe` | 内核可执行程序 |
| `config.sample.toml` | 示例配置 |
| `RUNBOOK.md` | 运行手册：安装、使用、还原、排查、配置速查 |
| `README.md` | 本文件 |
| `LICENSE` | MIT 许可证 |

### 双击后会发生什么

双击 `isled.exe` 后托盘区出现绿色图标即成功。

- 托盘出现，程序在后台常驻；
- **没有窗口弹出是正常的**，这是托盘程序；
- 只改两个主题注册表键（`AppsUseLightTheme`、`SystemUsesLightTheme`）和一条开机自启值，不动其他系统设置。

### 退出

托盘右键 →「退出」；或命令行执行：

```powershell
isled.exe --quit
```

### 自检与诊断

```powershell
isled.exe --selftest --verbose   # 无界面自检，全绿退出码 0
isled.exe --diagnose             # 环境诊断：配置路径、模式、主题键值、下次切换等
```

排查步骤与「症状 → 原因 → 处理」对照表见 [RUNBOOK.md 第 6 节](RUNBOOK.md)。

### 开发

常用命令：

```bash
cargo test                                              # 纯逻辑单测，Linux 可跑
cargo check --target x86_64-pc-windows-msvc            # Windows 目标编译检查
```

`.github/workflows/ci.yml` 有三个 job：

- **linux-tests**（ubuntu-latest）：`cargo fmt --check`、`cargo clippy -D warnings`、`cargo test --workspace`，跑纯逻辑 crate。
- **windows-build**（windows-latest）：fmt / clippy / 测试 / release 构建；硬门禁为无托盘自检（退出码必须为 0）和真实烟雾测试（起进程、存活 8 秒、优雅退出、无残留）；通过后导出 `config.sample.toml` 并上传 Windows 产物。
- **release**：下载 Windows 产物，`tools/package.ps1` 打包 `IsleDesk-v<版本>-windows-x64.zip`；推送 `v*` 标签时发布 GitHub Release。

### 目录结构

| 路径 | 职责 |
| --- | --- |
| `crates/isle-core` | 纯逻辑：配置模型、版本迁移、校验、路径推导、热键字符串解析 |
| `crates/isle-appearance` | 纯逻辑：太阳高度角 → luminance 标量 → 调度状态机，不依赖 Win32 |
| `crates/isle-win32` | Win32 薄封装：注册表主题读写、开机自启、全局热键、壁纸、单实例互斥体 |
| `crates/isle-selftest` | `--selftest` 自检与 `--diagnose` 诊断实现 |
| `bins/isled` | 内核可执行入口：命令行解析与分发，桌面行为接线 |
| `tests/fixtures/` | 测试对照数据（太阳历 `solar.csv` 等） |
| `tools/` | 打包脚本 `package.ps1`、太阳历数据生成脚本 `gen_solar_fixtures.py`、`qa/` 验收脚本库 |
| `docs/` | 开发文档（v1.0 按章拆分）与文档索引 |

### 状态与路线

**v0.0.1 alpha 已实现：** 托盘常驻与右键菜单、固定时刻 / 太阳高度角两种调度模式、全局热键、开机自启、基础壁纸切换、TOML 配置与校验、自检与诊断、CI 构建门禁。

**未实现：** Dock、顶栏、桌面岛、台前调度、Tauri 设置台、材质系统、多屏逐屏壁纸、自动定位。下一步按开发文档里程碑推进 Dock、顶栏、岛与设置台，当前版本不展开路线承诺。

### 许可证

[MIT](LICENSE)