# 版本记录

产品版本只有一处真源：`Cargo.toml` → `[workspace.package] version`。发布时 CI 从这个字段取版本号（`ci.yml` 的 `Resolve version from Cargo.toml` 步骤），不读别的地方。

两个容易认错的"版本"：

- `design/tokens.json` 里的 `"version": "1.0.0"` 是**视觉底座 schema 版本**（tokens 文件格式的版本），不是产品版本。
- `apps/settings/src-tauri/Cargo.toml` 的 `0.0.1` 是设置台前端壳自己的版本线，不进产品版本。

## 台账

| 产品版本 | tag 指向 | 在 main 上 | GitHub Release | 备注 |
|---|---|---|---|---|
| **0.0.6** | `c5f81e15` | 是 | Pre-release，`isled-v0.0.6-win64.zip` 566,158 B + `SHA256SUMS.txt` 702 B（tag 流水线 `run 50453137459` 全绿） | 当前开发版，内容见下 |
| 0.0.5 | `98c3889c` | **否**（与 main diverged：落后 8、领先 133） | Pre-release，`IsleDesk-v0.0.5-win64.zip` 908,323 B | 整屏叠层试验版：四个表面画在同一张全屏图上，无窗口句柄、点不动。用户判定"假的"。这批代码**不在** main 上，之后被三条红线取代 |
| 0.0.4 | `46faea01` | 是 | Pre-release，488,015 B | 合并前最后一个产品版本号；此后 43 个 PR 合入 main 都没再动过这个字段 |
| 0.0.3 | `1f9f0597` | 是 | Release（**"Latest" 指针挂在这里**），419,207 B | |
| 0.0.2 | `0bcc4ab5` | 是 | Pre-release，378,705 B | |
| 0.0.1 | `e9cf955a` | 是 | Pre-release，312,956 B | 第一个可运行 alpha |

"Latest" 指针仍停在 0.0.3 的原因不是漏改，而是 CI 发布步骤写死 `prerelease: true`（`ci.yml` → `Publish GitHub Release`），预发布版永远不会被 GitHub 选为 Latest。要挪指针就得把某个版本发成非预发布，这是发布口径的决定，等维护者定。

## 0.0.6（2026-12-19）

版本号从 `0.0.4` 一次跳到 `0.0.6`，跳过 `0.0.5`：`0.0.5` 这个号已经被那个整屏叠层试验版占用并发了包，不能复用同一个号指向完全不同的代码。

**相对 0.0.4 的主要变化**（PR #42–#51，均已合入 main）：

- **六个里程碑全部落地**（#20–#41）：Dock / 灵动岛 / 顶栏 / 台前调度四个表面各自独立 `WS_POPUP` 分层窗口，能点、能命中测试、能各自带一块真玻璃（DComp）；真图标抽取（与系统图标 Pearson r ≥ 0.97）；`crates/isle-kernel` 一进程多表面。
- **顶栏系统读数**（#47 及其中第十七～二十一批）：CPU / 内存 / 电量 / 音量 / 亮度 / 蓝牙六枚挂件上屏（蓝牙枚有意留空位，理由是 `Off` 态取不到公开口径）；每秒一次采样同步。
- **几何与多屏**（#38、#39）：Dock 外壳几何改由实际屏幕尺寸 + DPI 算出，40 DIP 紧凑几何收进 `isle_core::dock` 单一入口。
- **`too_many_arguments` 清零**（#43、#44、#45）：设置台控件改收 `Host` / `Place`，岛绘制改收 `Painter`，文本改收 `TextStyle`，玻璃验台改收 `Img` / `ImgMut` 视图。
- **依赖表修正**（#46）：五个表面 crate 的 `isle-core` 迁进 `cfg(windows)` 依赖表。
- **亮度取数缓存**（#51）：新增物理显示器句柄表缓存，每秒 5 次系统调用降到 1 次。
- **验收台 `verify-rig`**（#50）：A–D 四条验收判据固化成程序，判定逻辑收成纯函数 + 19 条单测。

**本版本已验证到什么程度**（只写做过的事）：

- Linux 纯逻辑测试：`cargo test --workspace` **377 条**全绿（本机实测；重演链上的 370 少了 7 条，来自 #51 亮度缓存新增的单测）。
- 格式与静态检查：`cargo fmt --check`、`cargo clippy -D warnings`（host 与 gnu 双目标）全绿；`x86_64-pc-windows-msvc` 目标 `cargo check --workspace` 通过。
- Windows：CI 在 `windows-latest` 上编译并**实跑**自检（建窗、玻璃、Dock 悬停、岛展开、右键菜单、缩略图等），合并后 `run 50451930692` 双绿。

**本版本没验的部分**（不要当成已完成）：

- 真实桌面上的观感（A–D 判据、浅玻璃白字对比度、七枚挂件是否过密）一次都没在真机看过。
- `verify-rig` 从未在 Windows 上跑过一次（它现在是纯函数 + 单测，未接过真窗口）。
- `read_cpu_times` / `read_memory` / `read_brightness` / `read_bluetooth` 没有一次真实读数被人工核对过。
- 亮度缓存"是否真不掉帧"未测；≥6 h soak 未挂。

## 版本纪律

1. 合进 main 的功能批次，改动 `docs/进度.md` §4 台账；**只有**要发版时才动 `Cargo.toml` 的 `version`，并同步 `ci.yml` 的 `VERSION` 与 `tools/package.ps1` 的默认值（三处必须一致，否则 zip 名与 tag 名会错位）。
2. tag 一律 `v<version>`，且只打在 main 的历史提交上（`v0.0.5` 打在了 main 之外的分叉上，就是它变成孤儿包的原因）。
3. 打 tag 前 main 的 CI 必须双绿；打 tag 后看 Release job 是否真的挂了 zip（`gh release view v<version> --json assets`），不能只看 tag 存在。
