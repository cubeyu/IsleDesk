# IsleDesk 运行手册（v0.0.3 alpha）

## 1. 这是什么

IsleDesk 是一个 Windows 桌面外观调度内核：按日程（固定时刻或太阳高度角）自动切换系统亮/暗主题，附带全局热键手动切换、开机自启和基础壁纸切换。当前为 **v0.0.3 alpha**：托盘 + 主题调度 + 一条主屏贴底的 Dock（真玻璃近似 + 任务栏避让 + 像素级验收）。不包含顶栏、桌面岛、台前调度和图形设置台（见第 7 节）。

## 2. 怎么跑

1. 解压 Release 包里的 `IsleDesk-v0.0.3-windows-x64.zip`。
2. 双击 `isled.exe`。
3. 托盘区出现绿色图标即成功。**没有窗口弹出是正常的**——这是托盘常驻程序，不像普通桌面程序那样开一个主窗口。

首次运行会在 `%APPDATA%\IsleDesk\` 下生成：

- `config.toml`：配置文件，不存在时用内置默认值生成；
- `isled.log`：运行日志。

如果双击后托盘没有反应，直接跳到第 6 节排查。

### 命令一览

| 命令 | 作用 |
| --- | --- |
| `isled.exe` | 托盘常驻（默认模式） |
| `isled.exe --no-tray` | 不创建托盘图标，前台常驻，Ctrl+C 退出（无交互桌面 / CI 用） |
| `isled.exe --selftest` | 无界面自检（12 项）：配置往返、热键解析、太阳高度角与亮度曲线、调度状态机、注册表主题键备份还原、弹簧收敛、DPI 命中换算、`[dock]` 配置往返、刷新率、真 vblank 实测、真分层窗口 present 往返、托盘建窗 |
| `isled.exe --selftest --no-tray --verbose` | 跳过托盘相关检查并输出详细信息 |
| `isled.exe --diagnose` | 打印版本、配置路径、模式、经纬度、主题键值、自启状态、内核是否在跑、当前亮度与下次切换时间 |
| `isled.exe --quit` | 让正在运行的实例退出 |
| `isled.exe --reload` | 让正在运行的实例重新加载配置 |
| `isled.exe --config <路径>` | 使用指定配置文件（默认 `%APPDATA%\IsleDesk\config.toml`） |
| `isled.exe --version` | 打印版本号 |
| `isled.exe --help` | 打印帮助 |

退出码约定：`0` 正常 / `1` 自检有失败项 / `2` 参数错误 / `3` 已有实例在跑 / `4` 运行期不可恢复错误。

## 3. 怎么用

### 托盘右键菜单

右键托盘图标，菜单项及行为如下：

| 菜单项 | 点了会发生什么 |
| --- | --- |
| 浅色 | 把主题钉在亮色，停止跟随日程；直到再次选择「跟随日程」才恢复自动调度 |
| 深色 | 把主题钉在暗色，行为同上 |
| 跟随日程 | 恢复自动调度，按配置里的 `schedule.mode`（fixed / solar）切换 |
| 暂停调度 | 勾选后停止自动切换，保持当前选择；再点一次取消暂停 |
| 打开配置 | 用系统默认编辑器打开 `config.toml` |
| 重新加载配置 | 不重启进程，重新读取 `config.toml` 并应用（Dock 的材质、缩放、自动隐藏随之生效） |
| 开关 Dock | 显示 / 隐藏 Dock（与 `Ctrl+Alt+D` 等价） |
| 退出 | 请求内核退出，释放单实例互斥体，Dock 窗口一并销毁 |

### Dock

Dock 是主屏工作区底部居中的一条悬浮窗口，独立于托盘存在。

| 操作 | 行为 |
| --- | --- |
| 悬停图标 | 该格放大到 1.5 倍（约 180 ms 缓出），左右邻格按 15% 权重被带动；每格中心固定，整行不横移 |
| 左键图标 | 启动该应用；已在运行时切到前台 |
| 右键 Dock 任意位置 | 弹出整条菜单：显示/隐藏 Dock、按名字启动任一项、打开配置目录、重新加载配置、退出 |
| `Ctrl+Alt+D` | 整体显示 / 隐藏 Dock（可在 `config.toml` 的 `dock.toggle_hotkey` 改） |
| 图标列表 | 默认读任务栏已固定的应用（上限 16 个）；`dock.items` 填可执行文件路径可覆盖 |
| 自动隐藏 | `dock.auto_hide = true` 后，指针离开即收成贴边窄条，指针碰边弹回 |
| 材质 | `dock.material`：`liquid-glass`（默认）/ `acrylic` / `neumorph` / `pixel` |
| 缩放 | `dock.scale`：0.6–1.6，默认 1.0；改完用「重新加载配置」 |

改 Dock 配置后不需要重启进程，托盘「重新加载配置」会重建图标列表并按新参数重排；`dock.items` 里指向不存在路径的条目不会让程序出错，只是那一格画不出图标（空白格），从列表里删掉即可。

### 托盘图标双击

双击托盘图标等同于菜单「打开配置」，直接打开 `config.toml`。

### 全局热键

默认热键 `Ctrl+Alt+L`，在亮/暗之间手动切换。它等价于在亮/暗之间钉住当前选择；只有选择菜单「跟随日程」后，才回到自动调度。

热键串写法：修饰键 `Ctrl` / `Alt` / `Shift` / `Win`（可写 `control` / `super` / `meta`），主键 `A–Z`、`0–9`、`F1–F24`、`Space`；顺序无关，大小写不敏感。Win 组合被保守拒绝，`Alt+Space`、`Alt+F4` 等系统组合不可用。

## 4. 它会改你系统的什么

只改下面这些注册表项和应用数据文件，不动其他系统设置。

### 4.1 系统主题注册表

键路径：

```
HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize
```

| 值名 | 类型 | 取值 | 含义 |
| --- | --- | --- | --- |
| `AppsUseLightTheme` | DWORD | `1` = 亮色，`0` = 暗色 | 应用主题（资源管理器、应用窗口） |
| `SystemUsesLightTheme` | DWORD | `1` = 亮色，`0` = 暗色 | 系统主题（任务栏、开始菜单）；`theme.apply_system = false` 时不写这个值 |

写入后程序广播 `WM_SETTINGCHANGE`（参数 `ImmersiveColorSet`），通知资源管理器重读主题。

### 4.2 开机自启注册表

键路径：

```
HKCU\Software\Microsoft\Windows\CurrentVersion\Run
```

| 值名 | 类型 | 内容 |
| --- | --- | --- |
| `IsleDesk` | REG_SZ | 带引号的 `isled.exe` 绝对路径，例如 `"C:\Tools\IsleDesk\isled.exe"` |

由 `advanced.autostart` 控制：`true` 写入，`false` 删除该值。

### 4.3 应用数据文件

```
%APPDATA%\IsleDesk\config.toml
%APPDATA%\IsleDesk\isled.log
```

> 路径偏差说明：v1.0 开发文档 §7.3 写的是 `%LOCALAPPDATA%\IsleDesk\config\`；v0.0.1 起的实现已简化为上面的 `%APPDATA%\IsleDesk\config.toml`，以本手册和代码为准。

### 4.4 单实例

程序用互斥体 `Local\IsleDesk.Kernel` 保证单实例；`Local\` 前缀表示只在当前会话内生效，不跨用户。已有实例在跑时再次启动会以退出码 `3` 退出。

## 5. 一键还原

下面这段 PowerShell 脚本可以直接整段粘贴执行：请求运行中的实例退出 → 删除自启值 → 还原主题 → 可选删除应用数据目录。每一步都会打印做了什么，每步都有存在性判断。

```powershell
# IsleDesk 一键还原脚本（v0.0.3 alpha）
$ErrorActionPreference = 'Stop'

# 1. 定位 isled.exe：优先脚本同目录，其次 PATH。
$exe = $null
if ($PSScriptRoot) {
    $candidate = Join-Path $PSScriptRoot 'isled.exe'
    if (Test-Path -LiteralPath $candidate) { $exe = $candidate }
}
if (-not $exe) {
    $cmd = Get-Command isled.exe -ErrorAction SilentlyContinue
    if ($cmd) { $exe = $cmd.Source }
}

# 2. 请求正在运行的实例退出（互斥体 Local\IsleDesk.Kernel）。
if ($exe) {
    Write-Host "[1/4] 请求退出运行中的 IsleDesk：$exe"
    & $exe --quit
} else {
    Write-Host "[1/4] 未找到 isled.exe，跳过请求退出；若进程仍在，用任务管理器结束 isled.exe。"
}
Start-Sleep -Seconds 2

# 3. 删除开机自启值。
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
Write-Host "[2/4] 删除自启注册表值：$runKey 下的 IsleDesk"
if (Test-Path $runKey) {
    $existing = Get-ItemProperty -Path $runKey -Name 'IsleDesk' -ErrorAction SilentlyContinue
    if ($existing) {
        Remove-ItemProperty -Path $runKey -Name 'IsleDesk' -Force
        Write-Host "      已删除自启值。"
    } else {
        Write-Host "      自启值不存在，无需删除。"
    }
} else {
    Write-Host "      Run 键不存在，无需删除。"
}

# 4. 还原系统主题。两种写法二选一，改 $restoreMode 切换。
#    A：写回 1/1（浅色）；B：删掉两个值，让 Windows 用自身默认。
$themeKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$restoreMode = 'A'

Write-Host "[3/4] 还原主题（写法 $restoreMode）"
if (Test-Path $themeKey) {
    if ($restoreMode -eq 'A') {
        New-ItemProperty -Path $themeKey -Name 'AppsUseLightTheme' -Value 1 -PropertyType DWord -Force | Out-Null
        New-ItemProperty -Path $themeKey -Name 'SystemUsesLightTheme' -Value 1 -PropertyType DWord -Force | Out-Null
        Write-Host "      已写回 AppsUseLightTheme=1、SystemUsesLightTheme=1（浅色）。"
    } else {
        foreach ($name in 'AppsUseLightTheme', 'SystemUsesLightTheme') {
            $p = Get-ItemProperty -Path $themeKey -Name $name -ErrorAction SilentlyContinue
            if ($p) {
                Remove-ItemProperty -Path $themeKey -Name $name -Force
                Write-Host "      已删除 $name。"
            }
        }
    }
} else {
    Write-Host "      主题键不存在，跳过。"
}

# 5. 可选：删除 %APPDATA%\IsleDesk 整个目录（配置 + 日志）。
$deleteData = $true   # 设为 $false 保留配置与日志
$dataDir = Join-Path $env:APPDATA 'IsleDesk'
Write-Host "[4/4] 清理应用数据目录：$dataDir"
if ($deleteData -and (Test-Path -LiteralPath $dataDir)) {
    Remove-Item -LiteralPath $dataDir -Recurse -Force
    Write-Host "      已删除目录。"
} else {
    Write-Host "      保留目录。"
}

Write-Host "还原完成。"
```

如果还原后主题外观没有立刻刷新，注销重新登录一次，或在 Windows 设置里手动切换一次亮/暗即可。

## 6. 出问题怎么排查

按下面的顺序做，不要跳步。

### 6.1 先跑环境诊断

```powershell
isled.exe --diagnose > diag.txt
```

打开 `diag.txt`，逐字段核对：

| 字段 | 含义 / 怎么看 |
| --- | --- |
| `配置文件` | 实际读取的 `config.toml` 路径；`配置文件存在` 为「否」时说明首次运行，用的是内置默认值 |
| `模式` | `schedule.mode`（`fixed` / `solar`）；括号内「生效」模式是经配置校验、回退规则后的实际模式 |
| `经纬度` | `appearance.lat` / `lon`；`0,0` 标注为「未配置」，solar 模式下会按固定时刻回退 |
| `暂停调度` | `schedule.paused`；为 `true` 时不会自动切换 |
| `系统主题键` | `AppsUseLightTheme` / `SystemUsesLightTheme` 的当前注册表值；`1` 亮、`0` 暗 |
| `自启` | Run 键下 `IsleDesk` 是否已登记 |
| `内核在跑` | 当前会话里是否已有内核实例 |
| `当前 luminance` | 0–1 的亮度标量；缺经纬度时显示「不可计算（缺经纬度）」；solar 模式下附带太阳高度角 |
| `下次切换` | 下一次自动切换的本地时间与目标主题；48 小时内无变化时会注明 |

### 6.2 再跑自检

```powershell
isled.exe --selftest --verbose
```

看哪一项是 `FAIL`。自检覆盖：配置序列化往返、热键解析、太阳高度角与 luminance 曲线、调度状态机（阈值 + 去抖）、注册表主题键备份→写入→读回→还原→复核。自检碰注册表前会备份原值，测完立刻还原并复核。

### 6.3 收集材料

把以下三样一起发回：

1. `diag.txt`（6.1 的输出）；
2. `--selftest --verbose` 的完整控制台输出；
3. `%APPDATA%\IsleDesk\isled.log`。

### 6.4 症状 → 原因 → 处理

| 症状 | 可能原因 | 处理 |
| --- | --- | --- |
| 托盘图标不出现 | explorer 未启动；安全软件拦截；无交互桌面（服务会话、登录前） | 用 `isled.exe --no-tray` 前台常驻，看控制台输出和 `isled.log`；无托盘环境下降级原因会写进日志，程序不崩 |
| 双击后没反应、也没有窗口 | SmartScreen 拦截了未签名程序 | 弹窗点「更多信息」→「仍要运行」；托盘程序本来就不弹窗口，无窗口是正常状态 |
| 热键不生效 | 被其他软件占用；或热键串格式非法被回填默认值 | 改 `config.toml` 里的 `hotkeys.toggle_appearance`，执行 `isled.exe --reload`；用 `--diagnose` 确认配置已加载 |
| 主题不切换 | fixed 模式但当前时刻不在亮色窗口内；solar 模式但经纬度仍是 0,0（回退固定时刻）；调度被暂停；日志里出现 `apply_theme failed` | `--diagnose` 核对模式、经纬度、暂停调度和主题键值；取消暂停；在日志里查注册表写入失败原因 |
| 退出后进程还在 | 退出消息未投递成功，或被强退 | 执行 `isled.exe --quit`；仍残留就在任务管理器结束 `isled.exe` |
| 启动即退出，退出码 3 | 已有实例在跑（互斥体 `Local\IsleDesk.Kernel`） | 先 `isled.exe --quit` 退出旧实例，再重新启动 |

### 6.5 Dock 专项

Dock 是自绘窗口，出问题的表现和托盘完全不同，先按这张表定位，再决定要不要改配置。

| 症状 | 可能原因 | 处理 |
| --- | --- | --- |
| 托盘起来了，屏幕底部没有 Dock | `dock.enabled = false`；或曾经按过 `Ctrl+Alt+D` 隐藏；或主屏工作区被别的全屏窗口占住 | 托盘菜单「开关 Dock」；改 `dock.enabled = true` 后「重新加载配置」；退出全屏应用再看 |
| Dock 在，但一个图标都没有 | 任务栏一个应用都没固定，且 `dock.items` 为空 | 固定几个应用到任务栏，或往 `dock.items` 填 exe 路径，然后「重新加载配置」 |
| 图标点了没反应 | 目标 exe 已被卸载 / 路径失效 | 看 ShellExecute 的失败日志；把它从 `dock.items` 移除，或重新固定到任务栏 |
| 悬停不放大 | `dock.magnify = false` | 改 `true` 后「重新加载配置」 |
| 图标被底板边缘切掉 | 缩放 `dock.scale` 太大，超出工作区可见范围 | 把 `scale` 调回 1.0；这是布局参数问题，不是渲染 bug |
| Dock 位置偏了 / 一半在屏幕外 | 显示器分辨率或 DPI 变了，Dock 没跟随 | 退出（`--quit`）后重启；`--diagnose` 会打印 monitor / work area / taskbar / dpi / dock rect / 与任务栏相交高度六项 |
| 自动隐藏后唤不回来 | 指针没有真正贴到屏幕边缘（多屏时容易贴错屏） | 用 `Ctrl+Alt+D` 先显式唤出，再确认 `auto_hide` 是否真的需要 |
| 想确认放大到底有没有生效 | — | 关掉其他实例后跑 `pwsh -NoProfile -File tools/qa/dock-smoke.ps1`（仓库根目录、pwsh 7）；15 项判据，证据落在 `target\qa-probe\`：`baseline.png`（Dock 未启动）、`final-full.png`、`dock-crop-2x.png`、`dock-surface.bmp` |

## 7. 已知限制

以下是 v0.0.3 alpha 的实际状态，不做美化：

- 壁纸只做基础版：走 `SystemParametersInfoW(SPI_SETDESKWALLPAPER)`，不是 `IDesktopWallpaper`，不支持多屏逐显示器分别设置。
- Windows 定位 API 未接：`location_mode = "auto"` 当前等同手动，必须手填经纬度才能用 solar 模式。
- Dock 只实现「主屏 + 贴底」：`position` 写 `left`/`right` 会回退成 `bottom` 并记 `E_CONFIG_UNSUPPORTED`；多屏各一条 Dock、窗口停放、拖动排序未实现。`Dock` 的玻璃是 GDI 采集 + 盒式模糊的近似（不是 WGC 折射）。
- 顶栏、桌面岛、台前调度、设置台、完整材质管线仍未实现。
- 程序未签名，首次运行 SmartScreen 会提示拦截，需要手动选择「仍要运行」。
- alpha 版配置 schema 后续可能调整；升级时以 `config.toml` 头部注释和本手册为准。
- 托盘菜单没有国际化，仅中文。

## 7.1 屏幕上完全看不到 Dock 时按顺序查

v0.0.3 之前，"看不到" 最常见的三个原因已经修掉（贴底压到自动隐藏的任务栏、DPI 取到假 96、SW_HIDE 后再显示丢内容），再遇到照这个顺序走：

1. **进程在不在**：`isled.exe --diagnose` 看 `kernel running`；不在就先起。
2. **窗口在不在、在哪**：`--diagnose` 的 `dock rect` 与 `monitor`、`work area`、`taskbar` 三段对比。窗口矩形必须**落在 monitor 内**且**底边高于 taskbar 顶边**（`bottom_limit` = min(工作区底边, 显示器底边 − 任务栏预留 48 DIP)）。
3. **是不是被全屏避让藏了**：前台窗口若被判为全屏，Dock 会整体隐藏。v0.0.3 已把 `Progman` / `Shell_TrayWnd` / `XamlExplorerHostIslandWindow` 等 shell 窗口排除，也把**最大化的普通窗口**排除（`WS_MAXIMIZE`）——任务栏自动隐藏时工作区＝整屏，最大化窗口同样能占到 98%，不排掉就会"切个窗口 Dock 就没了"。
4. **有没有真的画**：`%APPDATA%\IsleDesk\isled.log` 里搜 `present ok`。前 3 帧必打，之后每 120 帧一条；失败会逐条记 `present 失败`。一条都没有说明合成线程没起来。
5. **像素级自证**：`pwsh -NoProfile -File tools\qa\dock-smoke.ps1`。它以"与启动前基线的像素差"为准（要求 >30%），不看程序自己报的状态。

## 8. 卸载

1. 退出进程：`isled.exe --quit`（或托盘右键 → 退出）；残留则在任务管理器结束 `isled.exe`。
2. 删除自启值：删除 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的 `IsleDesk` 值（第 5 节脚本第 3 步会做这件事）。
3. 删除应用数据目录：`%APPDATA%\IsleDesk\`（配置与日志）。
4. 删除解压出来的 `isled.exe` 及 zip 包。

## 9. 配置字段速查

配置文件：`%APPDATA%\IsleDesk\config.toml`。字段名与 `crates/isle-core/src/config.rs` 一致；非法值会在日志里记一条校验问题，并就地回填默认值继续运行。

| 键 | 默认值 | 取值 / 范围 | 说明 |
| --- | --- | --- | --- |
| `schema_version` | `1` | u32 | 配置结构版本；文件版本高于程序支持的版本会拒绝启动 |
| `appearance.location_mode` | `"manual"` | `manual` / `auto` | 定位方式；`auto` 当前未接定位 API，等同 manual |
| `appearance.lat` | `0.0` | [-90, 90] 度 | 纬度；与 `lon` 同时为 0 视为未配置 |
| `appearance.lon` | `0.0` | [-180, 180] 度 | 经度 |
| `appearance.sample_period_s` | `10` | (0, 3600] 秒 | 调度采样周期 |
| `appearance.light_filter_tau_s` | `60` | 正数（有限值） | 亮度低通滤波时间常数 τ（秒） |
| `appearance.emit_delta` | `0.002` | [0, 1] | 事件抑制阈值；luminance 变化低于此值不触发切换 |
| `schedule.mode` | `"fixed"` | `fixed` / `solar` | 固定时刻 / 太阳高度角 |
| `schedule.paused` | `false` | bool | 暂停自动调度（托盘菜单可切换） |
| `schedule.light_at` | `"07:00"` | `HH:MM` | fixed 模式亮色窗口起点 |
| `schedule.dark_at` | `"19:00"` | `HH:MM` | fixed 模式亮色窗口终点（暗色起点）；不能与 `light_at` 相同 |
| `schedule.threshold` | `0.5` | [0, 1] | 主题切换阈值 |
| `schedule.debounce_ms` | `8000` | [0, 600000] 毫秒 | 切换去抖时长 |
| `theme.apply_system` | `true` | bool | 是否同时写 `SystemUsesLightTheme`（任务栏 / 开始菜单）；`false` 时只改应用主题 |
| `theme.start` | `"auto"` | `auto` / `light` / `dark` | 启动主题；`auto` 读取当前系统主题 |
| `wallpaper.enabled` | `false` | bool | 是否启用壁纸切换（基础版） |
| `wallpaper.light_path` | `""` | 文件路径 | 亮色主题壁纸；启用时与 `dark_path` 都不能为空 |
| `wallpaper.dark_path` | `""` | 文件路径 | 暗色主题壁纸 |
| `hotkeys.toggle_appearance` | `"Ctrl+Alt+L"` | 热键串 | 手动切换主题的全局热键 |
| `advanced.autostart` | `true` | bool | 是否写入开机自启（Run 键） |
| `advanced.log_retention_count` | `5` | u32（非 0） | 日志保留份数；填 0 会回填默认值 |

Dock 段（`[dock]`）：

| 键 | 默认值 | 取值 / 范围 | 说明 |
| --- | --- | --- | --- |
| `dock.enabled` | `true` | bool | 是否显示 Dock |
| `dock.position` | `"bottom"` | `bottom` / `left` / `right` | v0.0.3 只实现 `bottom`；写 `left`/`right` 会回退成 `bottom` 并记 `E_CONFIG_UNSUPPORTED` |
| `dock.material` | `"liquid-glass"` | `liquid-glass` / `acrylic` / `neumorph` / `pixel` | 底板材质预设 |
| `dock.scale` | `1.0` | 0.6–1.6 | 整体缩放，越界回填默认值 |
| `dock.auto_hide` | `false` | bool | 指针离开后收成贴边窄条 |
| `dock.magnify` | `true` | bool | 悬停鱼眼放大（1.5 倍） |
| `dock.show_indicators` | `true` | bool | 图标下方运行指示点 |
| `dock.items` | `[]` | 可执行文件路径数组（≤16） | 留空表示读任务栏已固定应用；超出 16 条会被截断 |
| `dock.toggle_hotkey` | `"Ctrl+Alt+D"` | 热键串 | 显示 / 隐藏 Dock 的全局热键；格式非法会回填默认值 |

## 10. 性能基线（v0.0.4，真机实测）

### 10.1 测量环境

- 机器：AMD Ryzen 9 6900HX（8 核 16 线程），Windows 11 Insider 29716.1013。
- 显示器：2560×1440 @150%，DPI 144；主屏工作区 `(0,72)-(2560,1440)`，任务栏在顶部 `(0,0)-(2560,72)`。
- 被测产物：`target/release/isled.exe`，`cargo +stable-x86_64-pc-windows-gnu build --release --bin isled`（GNU 工具链，release profile `strip="symbols"`）。
- 采样方式：外部进程采样，**未改动 `bins/` 下任何代码**；CPU 双口径——`Get-Counter '\Process(isled)\% Processor Time'` 每秒一次 + `System.Diagnostics.Process.TotalProcessorTime` 增量；内存 / 句柄 / 线程取 `Get-Process` 快照。
- 注意：采样时本机后台有 `llama-server`、Tabbit Browser、DoubaoWork 等进程，整机负载波动较大；空闲计数器在干净轮次接近 0，在高负载轮次被抬升。下列数字为真机原始值，未做归一化。

### 10.2 指标口径与通过阈值

| 指标 | 口径 | 阈值（建议） |
| --- | --- | --- |
| 空闲 CPU | 稳态空闲期间计数器均值（% 单核；100 = 一整核） | ≤ 2% 均值 |
| 工作集 WS | `WorkingSet64` 稳态快照 | ≤ 40 MB |
| 句柄数 | `HandleCount` 稳态快照 | 记录位，无硬性阈值 |
| 线程数 | `Threads.Count` 稳态快照 | 记录位，无硬性阈值 |
| 悬停稳态 CPU 增量 | 放大到位后静止 5 s 的 `TotalProcessorTime` 增量 | ≤ 50 ms / 5 s |
| 单帧 repaint CPU | 空闲 CPU ms ÷ 窗口内帧数（帧数按日志 vblank 周期推算） | 记录位 |

### 10.3 v0.0.4 实测基线（2026-12-15，`--no-tray`）

| 指标 | 实测值 | 阈值判定 | 备注 |
| --- | --- | --- | --- |
| 空闲 CPU（计数器均值） | **0.31%**（干净轮次；逐秒样本 `1.54,0,0,0,1.53,0,0,0,0,0`） | ≤2%：**通过** | 高负载对照轮次均值 10.23%，样本含 30.46% 尖峰，系后台抢占所致 |
| 空闲 CPU（处理器时间增量） | **78.12 ms / 10 s**（≈0.78% 单核） | — | 另一干净轮次 109.38 ms / 5 s |
| 空闲工作集 WS | **24.60 MB**（另一轮 25.63 MB） | ≤40 MB：**通过** | — |
| 空闲句柄数 | **281**（另一轮 286） | 记录位 | — |
| 空闲线程数 | **17** | 记录位 | — |
| 悬停稳态 CPU 增量（放大到位后 5 s） | **234.38 ms / 5 s**（计数器均值 1.22%，样本 `0,0,3.05,1.53,1.53`）；对照轮 437.5 ms / 5 s（3.06%） | ≤50 ms：**未达** | 本机高负载 + 非真 vblank 节拍下测得；历史坏版本为稳态每帧标脏、≈94% 单核、3 s 增量 2812 ms，本版未出现持续满核 |
| 悬停稳态 WS / 句柄 / 线程 | **25.72–25.84 MB / 281 / 17** | — | — |
| 帧节拍（日志 vblank 实测） | 周期 8.83–49.08 ms，σ 402–695%（n=59，标记「疑似不是真 vblank」） | — | 本机合成输出下 vblank 抖动只报告不判定，见 §6.5 |
| 单帧 repaint CPU（空闲推算） | ≈0.033 ms/帧（78.12 ms ÷ 10 s 内约 240 帧） | 记录位 | 外部采样口径，未插桩；wall-clock 单帧耗时在不改代码前提下不可测 |

历史对照（坏版本，供回归）：悬停稳态每帧标脏吃掉约 94% 单核，3 s CPU 增量 2812 ms；修好后稳态不再持续标脏。

### 10.4 构建用时与产物体积

| 项 | 实测值 |
| --- | --- |
| release 构建用时（gnu，含 LTO thin / codegen-units=1） | **71,955 ms**（1 m 11.955 s） |
| `isled.exe` 体积 | **916,480 B**（≈0.874 MiB）；release profile 已 `strip="symbols"`，`target/release/` 下无 `.pdb` |
| `cargo test --workspace` | **125 passed / 0 failed**（isle-appearance 33、solar-fixture 4、isle-core 68、isle-win32 6、isled 14），退出码 0 |
| `python tools/gen_tokens.py --check` | 通过：`tokens.rs 与 tokens.json 一致`，退出码 0 |

### 10.5 复测命令（基线 / 复测两步）

```powershell
# 0. 加载便携工具链（本机 msvc 宿主必挂 LNK1181 kernel32.lib，必须走 gnu）
. "$env:LOCALAPPDATA\IsleDesk\devshell.ps1"

# 1. 基线构建 + 测试
cargo +stable-x86_64-pc-windows-gnu build --release --bin isled
cargo +stable-x86_64-pc-windows-gnu test --workspace
python tools/gen_tokens.py --check

# 2. 空闲采样（5 s，进程名 isled）
$p = Start-Process .\target\release\isled.exe -ArgumentList '--no-tray','--verbose' -PassThru
Start-Sleep -Seconds 4
$t0 = $p.TotalProcessorTime
1..5 | ForEach-Object {
    (Get-Counter '\Process(isled)\% Processor Time').CounterSamples.CookedValue
    Start-Sleep -Seconds 1
}
$p.Refresh()
"WS_MB={0} Handles={1} Threads={2} CpuMs={3}" -f `
    [math]::Round($p.WorkingSet64/1MB,2), $p.HandleCount, $p.Threads.Count, `
    ($p.TotalProcessorTime - $t0).TotalMilliseconds

# 3. 悬停稳态（仓库自带 QA 钩子强制第 2 格，避开物理鼠标干扰；放大到位后采 5 s）
$env:ISLEDESK_DOCK_FORCE_HOVER = '2'
$p = Start-Process .\target\release\isled.exe -ArgumentList '--no-tray','--verbose' -PassThru
# 等日志出现「放大到位」后再采 5 s；样本口径同第 2 步
& .\target\release\isled.exe --quit
```

### 10.6 原始输出片段（本次真机采集）

`--diagnose`：

```text
IsleDesk 0.0.4
monitor: (0,0)-(2560,1440) 2560x1440
work area: (0,72)-(2560,1440) 2560x1368（任务栏 (0,0)-(2560,72) 2560x72）
dpi: 144
dock rect: (1032,1207)-(1527,1362) 495x155（6 个图标）
```

悬停日志（强制钩子第 2 格，放大到位后稳态）：

```text
2026-12-15 15:18:46 [dock] 指针 (779,709) → 命中 Some(2)（窗口原点 1032,1207）
2026-12-15 15:18:46 [dock] 开始放大第 2 格
2026-12-15 15:18:46 [dock] present ok 1032,1207 495x155（第 2 帧）
2026-12-15 15:18:46 [dock] present ok 1032,1207 495x155（第 3 帧）
2026-12-15 15:18:46 [dock] 放大到位：第 2 格
```

vblank 节拍（本机非真 vblank，只报告不判定）：

```text
2026-12-15 15:18:46 [dock] vblank 实测：周期 9.74 ms（名义 4 ms），σ 41.94 ms = 430.4%，n=59，
前 8 个间隔 [329.14, 8.34, 4.15, 4.18, 4.17, 4.16, 4.14, 4.18]（抖动 >20%，疑似不是真 vblank）
```

### 10.7 已知未达标项

- 悬停稳态 5 s CPU 增量在本机测得 234–438 ms，未达 ≤50 ms 建议阈值；需在空载机器上复测以区分「后台抢占」与「稳态仍有残留 repaint」。计数器均值 1.22–3.06%，未复现坏版本的持续满核。
- 本机 vblank 为降级节拍（周期 / 抖动见上），帧级 wall-clock 耗时无法在不改代码前提下外部测量。
