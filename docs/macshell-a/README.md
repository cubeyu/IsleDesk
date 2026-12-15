# Mac 桌面整屏 spike — 方案 A（Seelen-UI 样式参考）

分支：`spike/suite-a-seelen`（基线 `4295a65`，`feat/takeover` tip）。
本步骤只验**观感**：功能可以是静态占位 / 假数据 / 写死示例；离屏出图与全屏分层窗口共用同一份绘制代码（`bins/isled-shell/src/scene.rs`）。

## 运行

```text
isled-shell.exe                                   # 全屏分层窗口，实时显示 desktop 姿态
isled-shell.exe --pose desktop    --out a-desktop.png
isled-shell.exe --pose dock-hover --out a-dock-hover.png
isled-shell.exe --pose island-open --out a-island-open.png
isled-shell.exe --quit                            # 退出正在运行的窗口实例
```

- 物理尺寸：2560×1440；Windows 缩放 150%（DPI 144），DIP 视口 1707×960；所有布局先按 DIP 算，绘制时 ×1.5。
- 三张姿态截图：`a-desktop.png`、`a-dock-hover.png`、`a-island-open.png`，均为 2560×1440、1:1 物理像素。

## 三种姿态

| 姿态 | 差异点 |
|---|---|
| `desktop` | 岛折叠、Dock 静止、访达窗口打开 |
| `dock-hover` | 第 4 个图标（终端）鱼眼放大到 1.5×，图标上方浮出「终端」tooltip 胶囊 |
| `island-open` | 岛展开为媒体卡（专辑色块 + 曲名 + 进度条）+ 两条通知行 |

## 画面元素坐标 / 尺寸 / 取色来源

> 坐标单位 DIP；物理像素 = DIP × 1.5。圆角 / 间距 / 阴影口径抄自 Seelen-UI（AGPL-3.0），代码注释逐处标注来源文件；尺寸约束优先取本仓库 `crates/isle-core/src/tokens.rs`。

### 1. 壁纸（纯数学绘制，无外部位图）

- 覆盖全屏 1707×960。
- 三段线性渐变：顶 `(20,27,51)` → 中 `(51,38,77)` → 底 `(138,69,48)`；画面下沿中心半径 620 DIP 软辉光；每像素确定性噪点 ±5/255。
- 玻璃采样底：对壁纸做三遍可分离 box blur（半径 24px），纯软件路线，**不依赖 DComp 背景刷**（GDI 截 DComp 合成层拿不到，会全黑，已在早先 spike 验证）。

### 2. 顶栏

- 全宽，高 26 DIP（任务规格；生产 token `BAR_HEIGHT=36`，spike 取 26，README 注明）。
- 左：几何苹果标识 + 菜单「访达 / 文件 / 编辑 / 显示 / 前往 / 窗口 / 帮助」；右：「拼音 / 蓝牙 / Wi-Fi / 电池 82% / 控制中心 / 12月15日 周二 22:31」。
- 玻璃：模糊壁纸 + 15% 白 tint + 顶部 1px 内高光 `rgba(255,255,255,0.12)` + 外侧 0.5px 暗描边 + 底部投影（y+8、模糊 24、黑 0.35）。

### 3. Dock

- 底部居中悬浮圆角条；图标 40 DIP（token `DOCK_ICON`），内边距 8（`DOCK_PAD`），间距 10（`DOCK_GAP`），圆角 16（`DOCK_RADIUS`，对应 Seelen `--radius-l`）。
- 鱼眼：`DOCK_MAGNIFY_MAX_SCALE=1.5`、`DOCK_MAGNIFY_RANGE=90`，复用 core `dock::elastic::Band`；运行指示点直径 8（`DOCK_INDICATOR`）。
- 图标：真实图标走 `isle_win32::apps::icon_frame_from_path`；取不到的画圆角色块占位（hue + 22% 白内芯）。

### 4. 灵动岛

- 顶部居中。折叠 128×48、展开 320 宽（token `ISLAND_W / ISLAND_W_EXPANDED`，不许自创），圆角 24（`ISLAND_RADIUS`）；展开高 124 DIP。
- 折叠态：小图标 + 时间 + 绿色电量点。展开态：44×44 专辑色块（上下渐变）+ 曲名「夜曲」+ 副标题「周杰伦 — 床边故事」+ 进度条 42% + 通知「信息 / 对方已收到你的消息」「日历 / 22:30 产品评审会」。
- 行为参考岛仔 `Renly1994/xiaotang-daozai`（MIT）；状态机底座在 `crates/isle-core/src/island.rs`。

### 5. 台前调度侧栏

- 左边距 12 DIP，宽 168 DIP，纵向可用高 880 DIP。
- 卡片 140×84、圆角 14、间距 12；4 张：访达 / 终端 / 浏览器 / 设置。当前舞台（访达）1.5px 白描边 + 略提亮。
- 布局算法重写自 `e1roy/stage-manager-for-windows`（MIT，Go 不编译进仓库）：整组垂直居中、放不下按 `minCardScale=0.46` 收缩；见 `crates/isle-core/src/stage.rs` 文件头注释。

### 6. 桌面组件（右列，圆角 20，玻璃）

- 列宽 168，右边距 16，卡间距 12。
- 时钟卡（h118）：大字号「22:31」+ 日期「12月15日 周二」。
- 天气卡（h108）：「朔州 晴 −3°」「高 −1° 低 −9°」。
- 系统卡（h108）：CPU 42% / 内存 68% 双环形（轨道 + 分段进度弧，比例正确即可）。

### 7. 访达窗口

- 居中偏右上，760×480 DIP，圆角 10（Seelen `--radius-m`）。
- 标题栏：红 / 黄 / 绿三灯 + 居中「访达 — 桌面」。
- 左栏 180 DIP：收藏（隔空投送 / 最近使用 / 应用程序 / 桌面 / 文稿 / 下载）、位置（iCloud 云盘 / 网络）。
- 主体：4×2 图标网格 8 项（文稿 / 图片 / 音乐 / 影片 / 下载 / 文件夹 / 应用程序 / 桌面）；底部状态条「8 个项目，可用 412.6 GB」。

## 静态占位清单（允许假数据）

- Dock 中无真实路径的图标（邮件 / 音乐 / 照片 / 日历）为色块占位；访达网格图标为色块占位；舞台缩略图为渐变 + 应用名占位。
- 天气、CPU / 内存百分比、曲名 / 通知文案、电池电量、时间日期均为写死示例。
- 窗口与应用未做真实集成；系统卡环形为分段线段逼近，未用贝塞尔弧。

## 已知缺陷与下一步

- **岛状态机有 2 个基线即红的测试**（`悬停延迟后才展开`、`离开超时后收回`）：在基线 `4295a65` 复现，非本 spike 引入；按门禁要求未删别人测试、未擅自改状态机。下一步先修这两个回归（疑似收起延迟分支过早清空 `hover_since`）。
- 玻璃模糊只采样我们自己画的壁纸；真实桌面壁纸 / DComp 背景模糊尚未接。
- 文字为每帧一次性 GDI 光栅；除 `Microsoft YaHei UI` / `Segoe UI` 外无字体回退；未做字形排版引擎。
- 访达窗口下半部留空；舞台卡片缩略图仍是渐变占位，未接真实窗口截图。
- 下一步：岛接真实通知 / 媒体源；Dock 接真实运行窗口与缩略图；组件接实时数据；解决 DComp 截图路径后再上真背景模糊。

## 第三方与合规

- **Seelen-UI**：https://github.com/eythaann/Seelen-UI ，AGPL-3.0，vendored 于 `vendor/seelen/`，对照 commit `5da75dd2e13f403afff74db1fb32f53636c1f9c3`（拉取日期 2026-12-16）。`vendor/seelen/LICENSE` 为上游原件、逐字节未改（SHA256 已核对一致）。
- **stage-manager-for-windows**：https://github.com/e1roy/stage-manager-for-windows ，MIT，对照 commit `a014272a7ee529362fd882c2cadb51cbe4c21595`；仅读算法，Rust 重写。
- **xiaotang-daozai**：https://github.com/Renly1994/xiaotang-daozai ，MIT；岛行为 / 状态机参考。
- 完整声明见仓库根 `THIRD_PARTY_NOTICES.md`。

> ⚠️ **合规结论**：本分支因包含 vendored 的 AGPL-3.0 代码，**整体分发须遵循 AGPL-3.0**；若最终产品选用方案 A，**整仓需转为 AGPL-3.0 并公开源码**。该决定由产品负责人做出，不在本 spike 内执行；仓库根目录 `LICENSE` 仍为 MIT，未被改动。
