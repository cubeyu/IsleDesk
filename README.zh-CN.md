<p align="center">
  <img src="design/icons/app-icon-color.svg" width="96" alt="IsleDesk 图标：深靛蓝底上，橙色日弧下有一座青色小岛">
</p>

<h1 align="center">IsleDesk</h1>

<h3 align="center">外面的光，决定里面的光。</h3>

<p align="center">一个 Windows 外观调度内核。它按你所在的经纬度算出太阳高度角，折算成一个 0 到 1 之间的数；将来 Dock、顶栏、桌面岛这些表面，读的都是同一个数。<br>不是开关式的主题切换，而是整个桌面共享的一根连续轴。</p>

<p align="center">
  <a href="#装"><strong>装 IsleDesk →</strong></a>　·　
  <a href="#这一版是什么">这一版是什么</a>　·　
  <a href="#它为什么存在">它为什么存在</a>　·　
  <a href="#这一版能做什么">能做什么</a>　·　
  <a href="#这一版还不能">还不能</a>　·　
  <a href="#路线">路线</a>　·　
  <a href="README.md">English</a>
</p>

<p align="center"><sub>Alpha v0.0.3 · Windows 10 / 11 · x64 · Rust + Win32 · 内核里没有 Electron，没有 WebView · MIT</sub></p>

## 这一版是什么

IsleDesk 按四层做。前两层里已经有能跑的东西，另外两层有设计、有验收判据、有目录，但还没跟内核接上。下面这张表就是实情。

| 层 | 是什么 | 到哪一步了 |
| --- | --- | --- |
| 内核 | `isled.exe`，Rust + Win32：太阳高度角 → luminance → 调度状态机 → 两个系统主题键 | **能用。** 会排程、会去抖、重启不丢、能自检 |
| 表面 | Dock、顶栏、桌面岛、台前调度，全是原生分层窗口，不套网页 | **Dock 能用**（v0.0.3）。顶栏、岛、台前调度还是只有设计 |
| 材质系统 | 液态玻璃 / 亚克力 / 轻拟物 / 像素方块，做成一条可参数化的管线，而不是四张手画的皮肤 | `design/` 里有稿；Dock 先自绘了一版玻璃底板，还不是完整管线 |
| 设置台 | Tauri v2，复用同一套四风格 | `apps/settings/` 里有 mock 后端原型，没接内核 |

一句话说清：**决定「该长什么样」的那个脑子已经在跑了，而且它要打扮的东西里，Dock 这一件已经真的在了、也会动。**

## 它为什么存在

Windows 上不缺 Dock。MyDockFinder、几个 MacDock 的 fork、岛仔，都能画出一个很像 macOS 的 Dock。它们没有一家做的事是：彼此对「外观」这件事达成一致。每个工具自己决定模糊半径、自己决定着色、自己决定动画曲线，亮暗也各算一遍。装两个，一块屏幕上就有两套桌面在打架。

所以空位不是再做一条 Dock，空位是一处唯一可信的源头。

| | 一条 Dock 工具 | IsleDesk |
| --- | --- | --- |
| 外观从哪来 | 它自己的设置页，一表面一套 | 一个 luminance 值，所有表面共用 |
| 亮和暗 | 你手动翻的布尔值 | 一根连续曲线，过 0.5 才交叉淡入 |
| 同时有多个表面 | 各画各的，彼此不一致 | 都从同一条总线取值，想不一致都难 |
| 屏幕边缘归谁 | 谁先注册算谁的 | 一个消费者赢下 AppBar 仲裁，其余让位 |
| 太阳 | 不建模 | 按你的经纬度算高度角与方位角 |

整个赌注就这一句：**外观是连续量，不是主题开关。** 一个数驱动一切之后，再加第五个表面，成本是多一个订阅者，而不是多一套设计语言。

## 这一版能做什么

v0.0.3 是一个托盘程序，里面装了一个调度器，外加一条**在真屏幕上确实画得出来**的 Dock：它采集并模糊自己身后的桌面，避开自动隐藏的任务栏，而且验收看的是像素差，不是它自己报的状态。下面每一条，发版前都在 Windows 11 上跑过。

| 事情 | 现在怎么样 |
| --- | --- |
| **Dock 表面** | 自绘的分层窗口，334×107 DIP，贴主屏工作区底部居中。没有网页，也没拿亚克力凑：底板、阴影、指示点每帧用 CPU 光栅进一张 32 位 DIB |
| Dock 鱼眼放大 | 悬停那一格长到 1.5 倍，约 180 ms 缓出；左右邻格按 15% 权重被带着动，整条是「呼吸」而不是硬切。每格的中心是钉死的，所以整行不会横移，最右边那格也不会被切掉 |
| Dock 图标 | 读你真正固定在任务栏上的应用，图标和名字都从 shell 取（一个都没固定时回退到内置集合）。左键启动或切到前台 |
| Dock 右键 | 整条一个菜单：显示/隐藏 Dock、按名字启动任一项、打开配置目录、重新加载配置、退出 |
| Dock 指示点 | 有窗口打开的应用，图标下方一个点，颜色跟当前主题强调色 |
| Dock 隐藏/唤出 | 可选自动隐藏：指针离开后收成贴边窄条，指针碰边再弹回来。`Ctrl+Alt+D`（或两个菜单任意一个）整体开关 Dock |
| Dock 材质 | 一条光栅器后面的四套预设：液态玻璃（默认）、亚克力、轻拟物、像素方块——`[dock] material` |
| 托盘与菜单 | 绿色圆角图标。右键：浅色 / 深色 / 跟随日程 / 暂停调度 / 打开配置 / 重新加载配置 / 开关 Dock / 退出 |
| 按日程切换 | 两种模式。**固定时刻**（比如 07:00 亮、19:00 暗），或者 **太阳**——按你的经纬度算高度角，经曲线折算成 0..1 |
| 过线那一刻 | 亮度是连续的，只有跨过 0.5 才真的切主题；带 8 秒去抖，阴天日出不会让你的桌面来回抖 |
| 全局热键 | `Ctrl+Alt+L` 立刻切一次，并钉住状态，直到下一个日程边界 |
| 开机自启 | 写一条 `HKCU\...\Run`，不主动开 |
| 壁纸 | 有基础切换；`IDesktopWallpaper` 的逐显示器控制还没有 |
| 配置 | `%APPDATA%\IsleDesk\config.toml`，示例配置随 zip 一起发。`[dock]` 段有 `enabled`、`position`、`material`、`scale`、`auto_hide`、`magnify`、`show_indicators`、`items`、`toggle_hotkey` |
| 自检 | `isled.exe --selftest --verbose`：配置往返、热键解析、太阳曲线、去抖状态机、注册表备份还原、弹簧收敛、96/120/144/192 四档 DPI 的命中换算、`[dock]` 配置往返、刷新率读取、真 `WaitForVBlank` 实测、真分层窗口 present 往返、托盘建窗。**12 项**，全绿退出码 0 |
| 诊断 | `isled.exe --diagnose`：配置路径、当前模式、主题键值、下次切换时间、内核是否已在跑 |
| 构建门禁 | CI 在 `windows-latest` 上跑 fmt、clippy `-D warnings`、115 条单测、release 构建；硬门禁是无界面自检必须退 0，以及真烟雾测试：起进程、存活 8 秒、优雅退出、无残留。本机另有 `tools/qa/dock-smoke.ps1`：**15 项**，跟启动前的基线做像素差、在落盘的 DIB 里数图标列、拿悬停态和静止态比哈希、还要求 `isled.log` 里 `[quit]` 打点齐全。没有交互桌面的 runner 上它打印 SKIP 并退 0，不伪装成通过 |

它到底动了你系统里的什么，全在这里：`HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize` 下的 `AppsUseLightTheme` 和 `SystemUsesLightTheme`，以及你主动开启自启时那一条 Run 值。别的不碰。还原方法写在 [RUNBOOK.md](RUNBOOK.md)。

## 这一版还不能

这是一版赶出来的 alpha，缺口写在这里，不藏在别处。

- **没有顶栏。** 36 DIP 那条栏、菜单、状态项，都没有。
- **没有桌面岛。** 128×48 的胶囊态、展开的 320/360、220 ms 过渡，都没有。
- **没有台前调度。** 分组、侧边栏、停靠窗口缩略图，一件都没有。
- **Dock 只能贴底、只在主屏。** 配置写 `position = "left"` 或 `"right"` 会回退成 `bottom` 并记 `E_CONFIG_UNSUPPORTED`。多屏各一条 Dock、窗口停放、拖动排序都还没做。
- **玻璃是近似，不是折射。** v0.0.3 用 GDI `BitBlt` 把 Dock 身后的屏幕区域抓下来，两遍可分离盒式模糊（150% DPI 下半径约 21 px），再按圆角覆盖率掩膜贴回去——面板里真的是模糊后的桌面。但它不跟着壁纸折射：窗口图形捕获（WGC）与真正的材质管线仍在计划里（§6.8.7）。
- **材质系统不在代码里。** 液态玻璃那八层（深底上墨色 42%）目前只是设计 token 和 HTML，不是合成器管线。
- **标题栏融合没做。** 三档方案（A：`DwmSetWindowAttribute` 染色；B：自绘；C：覆盖层代理转发 hit rects）已经设计并写进文档，一档都没实现。
- **没有设置台。** 有一个十一页、能点能改的 mock 原型，但它不跟内核说话。
- **没有自动定位。** 经纬度要你自己填，Windows 定位 API 没接。
- **文档里还有一批待验证项。** 参考仓库里有几个是在别的口径下读的，附录 C/D 里逐条标了「待复测」；开发文档里的性能数字，只有第 10 章列出的那几项是本机实测值（其余是设计值）。
- **没有自动更新。** 新版本自己去 Releases 下。

## 装

到 [Releases](https://github.com/cubeyu/IsleDesk/releases) 下 `IsleDesk-v0.0.3-windows-x64.zip`，解压到任意位置，双击 `isled.exe`。

```
https://github.com/cubeyu/IsleDesk/releases/download/v0.0.3/IsleDesk-v0.0.3-windows-x64.zip
```

如果所在网络访问 `github.com` 不通，在同一个地址前加镜像前缀，例如 `https://gh-proxy.com/`。

托盘区出现绿色图标就是起来了，同时主屏底部会出现 Dock。**不会弹窗，这是托盘程序。** 要停：托盘右键「退出」，或者命令行 `isled.exe --quit`。

信它之前，先让它自己证明一遍：

```powershell
isled.exe --selftest --verbose
isled.exe --diagnose
```

退出码：`0` 正常，`1` 自检失败，`2` 参数错，`3` 已有实例在跑，`4` 运行期错误。

安装、还原、「症状 → 原因 → 处理」对照表都在 [RUNBOOK.md](RUNBOOK.md)。

## 路线

里程碑顺序是开发文档定死的，周次按一个人加若干智能体估的。这里不承诺发布日期。

| 里程碑 | 内容 | 周 |
| --- | --- | --- |
| P0 | 内核、托盘、调度、CI（就是 v0.0.1） | 已完成 |
| P1 | 外观总线 + 材质管线做成库 | 3 |
| P2 | Dock：放大、运行指示、窗口停靠（放大与指示已在 v0.0.2 发出；停放与拖动排序还没做） | 4 |
| P3 | 顶栏：菜单、状态项、日历面 | 3 |
| P4a / P4b | 台前调度：分组与台账 / 渲染与缩略图 | 3 + 3 |
| P5 | 桌面岛：胶囊态、展开、多任务态 | 3 |
| P6 | 设置台（Tauri v2）与四套材质预设 | 3 |

合计 25 周。有两条不改：内核和所有原生表面都用 Rust + Win32 + DirectComposition（合成路径里没有网页），并且**绝不往别人的进程里注入 DLL**——标题栏那一层用的是覆盖窗口转发命中矩形。

## 编译

```bash
cargo test                                    # 纯逻辑单测，Linux 也能跑
cargo check --target x86_64-pc-windows-msvc   # Windows 目标编译检查
```

链接需要 MSVC 工具链**和 Windows SDK**，只装 Visual Studio 不够（症状是 `LNK1181: 无法打开输入文件 kernel32.lib`）。

没有 Windows SDK 时改走 gnu 宿主——一个便携 mingw-w64 就能在完全没装 Visual Studio 的机器上出完整 release：

```bash
cargo +stable-x86_64-pc-windows-gnu build --release --bin isled
```

`.github/workflows/ci.yml` 跑三个 job：`linux-tests`（fmt、clippy、纯逻辑 crate 的测试）、`windows-build`（fmt、clippy、测试、release 构建、无界面自检必须退 0、8 秒烟雾测试、上传产物）、`release`（打包 `IsleDesk-v<版本>-windows-x64.zip`，推 `v*` 标签时发 GitHub Release）。

Dock 另有一条本机门禁：`pwsh -NoProfile -File tools/qa/dock-smoke.ps1`——**15 项**，起真实例、跟启动前的基线截图做像素差、在落盘的 DIB 里数图标列、拿悬停态和静止态比哈希、断言退出后进程消失且 `isled.log` 里 `[quit]` 打点齐全。没有交互桌面的 runner 上它打印 SKIP 并退 0，不伪装成通过。要 pwsh 7（Windows PowerShell 5.1 读无 BOM 的 UTF-8 脚本会解析失败）。

## 目录结构

| 路径 | 职责 |
| --- | --- |
| `crates/isle-core` | 纯逻辑：配置模型、版本迁移、校验、路径推导、热键解析 |
| `crates/isle-appearance` | 纯逻辑：太阳高度角 → luminance → 调度状态机，不依赖 Win32 |
| `crates/isle-win32` | Win32 薄封装：主题注册表、自启、全局热键、壁纸、单实例互斥体、DIB 表面呈现、shell 图标与窗口枚举 |
| `crates/isle-selftest` | `--selftest` 与 `--diagnose` |
| `bins/isled` | 内核入口：命令行分发与桌面接线，以及 `dock.rs`（Dock 窗口） |
| `design/` | Dock、顶栏、岛、材质、设置台的 HTML 原型与 token |
| `apps/settings/` | 设置台原型（mock 后端） |
| `docs/` | 开发文档（18 章）、QA 计划、索引 |
| `tools/` | 打包、太阳历夹具生成、QA 脚本（`tools/qa/dock-smoke.ps1`） |
| `tests/` | 验收计划映射与测试数据 |

这个仓库对自己的描述之所以这么不留情面，是因为它背后有一份开发文档：18 章、M0–M7 共 74 条机器可判的判据，每个假设都标了「已验证」还是「没验证」。

## 许可证

[MIT](LICENSE)