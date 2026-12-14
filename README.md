# IsleDesk

IsleDesk 是一个 Windows 桌面外观调度内核：按日程（固定时刻或太阳高度角）自动切换系统亮/暗主题，附带全局热键手动切换、开机自启和基础壁纸切换。

**v0.0.1 alpha 现在能用：** 托盘图标与右键菜单、系统主题按日程切换（固定时刻 / 太阳高度角两种模式）、全局热键手动切换、开机自启、壁纸切换（基础版）、TOML 配置、`--selftest` 无界面自检、`--diagnose` 环境诊断，以及 CI 自动构建门禁。

**现在不能用：** Dock、顶栏、桌面岛、台前调度、Tauri 设置台、材质系统；`IDesktopWallpaper` 多屏逐显示器设置；Windows 定位 API 自动定位。这些在后续里程碑实现，详见 [docs/开发文档-v1.0/](docs/开发文档-v1.0/)。

## 下载

从 GitHub Releases 下载 `IsleDesk-v0.0.1-windows-x64.zip`。zip 内共 5 个文件：

| 文件 | 说明 |
| --- | --- |
| `isled.exe` | 内核可执行程序 |
| `config.sample.toml` | 示例配置 |
| `RUNBOOK.md` | 运行手册：安装、使用、还原、排查、配置速查 |
| `README.md` | 本文件 |
| `LICENSE` | MIT 许可证 |

## 双击后会发生什么

双击 `isled.exe` 后托盘区出现绿色图标即成功。

- 托盘出现，程序在后台常驻；
- **没有窗口弹出是正常的**，这是托盘程序；
- 只改两个主题注册表键（`AppsUseLightTheme`、`SystemUsesLightTheme`）和一条开机自启值，不动其他系统设置。

## 退出

托盘右键 →「退出」；或命令行执行：

```powershell
isled.exe --quit
```

## 自检与诊断

```powershell
isled.exe --selftest --verbose   # 无界面自检，全绿退出码 0
isled.exe --diagnose             # 环境诊断：配置路径、模式、主题键值、下次切换等
```

排查步骤与「症状 → 原因 → 处理」对照表见 [RUNBOOK.md 第 6 节](RUNBOOK.md)。

## 开发

### 常用命令

```bash
cargo test                                              # 纯逻辑单测，Linux 可跑
cargo check --target x86_64-pc-windows-msvc            # Windows 目标编译检查
```

### CI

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

## 状态与路线

**v0.0.1 alpha 已实现：** 托盘常驻与右键菜单、固定时刻 / 太阳高度角两种调度模式、全局热键、开机自启、基础壁纸切换、TOML 配置与校验、自检与诊断、CI 构建门禁。

**未实现：** Dock、顶栏、桌面岛、台前调度、Tauri 设置台、材质系统、多屏逐屏壁纸、自动定位。下一步按开发文档里程碑推进 Dock、顶栏、岛与设置台，当前版本不展开路线承诺。

## 许可证

[MIT](LICENSE)
