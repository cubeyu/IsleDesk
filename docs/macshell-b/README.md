# Mac 桌面整屏 spike · 方案 B（Muelle 路线 · SVG 对齐）

分支：`spike/suite-b-muelle`（基底 `4295a65`，`feat/takeover` tip）
二进制：`bins/isled-shell`，产物 `isled-shell.exe`。

本步只验「观感」：七个元素一次凑齐，功能允许静态占位。离屏出图与实时窗口走
**同一条绘制链路**（`scene::Scene::render`），不截整屏、不依赖 DComp 背景刷。

## 规格来源（硬口径）

- 规格书：[`spec.svg`](spec.svg)（2560×1440，物理像素），本机原件
  `C:\Users\cubeyu\DoubaoWork\isle-bench\spec\b.svg`；预览 `b-preview.png`。
- 坐标表：`bins/isled-shell/src/layout.rs` 常量逐条照抄 SVG 的
  `x / y / width / height / rx / fill / font-size`；改坐标先改 `spec.svg`，再同步 `layout.rs`。
- 1 DIP = 1.5 px；SVG 里已是物理像素值，scene 直接使用，不再乘倍率。
- 验收方式：渲染出图后逐像素采样关键面板边界，数字见文末「自检数值表」，不用「基本一致」。

## 渲染基准

- 画布：`isle_core::paint::Canvas`，BGRA 预乘 SDF 画布；圆角 / 阴影 / 鱼眼全部 SDF 抗锯齿。
- 文字：`bins/isled-shell/src/text.rs`，`CreateFontW` + `ANTIALIASED_QUALITY`，
  禁用 ClearType 子像素（避免彩色描边），白字画 32bpp DIB，取 `max(r,g,b)/255`
  作覆盖率 alpha 预乘回主画布；中文 `Microsoft YaHei UI`，拉丁 `Segoe UI`。
  SVG 的 `y` 是基线，GDI 给的是字格顶边，按 `0.78em` 抬回基线。
- PNG：`isle_core::png` 手写编码（8-bit RGBA、zlib stored 块、CRC32 / Adler32），
  不新增 crates.io 依赖，`Cargo.lock` 无外部条目。

## 元素坐标（照抄 SVG）

### 1. 壁纸

- 路线：先在 **160×90** 小缓冲上算底色线性渐变 + 3 个径向光斑 + 2 条旋转 20~30°、
  长短轴比 4:1 的大椭圆（alpha 0.25~0.30），再 Catmull-Rom 双三次上采样到 2560×1440，
  最后一道半径 2 的轻盒式模糊抹平纹素步阶。柔边由低分辨率上采样自然产生，不在高分辨率画条带。
- 底色：对角渐变 `#dfe9f6 → #c2d6ee(0.45) → #a7c0e3`；椭圆 1 `#3d8bff → #0b3fbe`（25°，0.30）、
  椭圆 2 `#1f6fff → #062a86`（-20°，0.25）；右角深蓝 `#0a2e7d` 0.40；左上白色柔斑；
  轻噪点叠在小缓冲内（±1.5/255，上采样后被抹平）。`wallpaper.rs` 纯数学绘制，无外部位图。
- 三遍可分离盒式模糊（单遍半径 14）出副本，供玻璃面板取背景。

### 2. 顶栏（一整条浅色玻璃）

- 面板：`x=12 y=12 w=2536 h=54 rx=27`，`glassLight`（白 0.72 → `#f2f6fc` 0.52）+ 1.5px `keenedge` 亮边。
- 左：深色圆 logo `(52,39) r=15`；菜单 x = 88/140/192/244/296/348/400，基线 y=44，
  字号 16；`访达` 600 加粗，其余 78% 不透明，文字深墨 `#1b2430`。
- 右：Wi-Fi 半圆罩 `(2229,42) r12` + 小点；定位箭头；电池轮廓 `x=2308 y=31 16×14 rx3`
  + 触点 `x=2326 y=35 3×6`；日期 `x=2444 y=44` 右对齐字号 14；时间 `x=2532 y=44`
  右对齐字号 15 加粗。

### 3. 灵动岛

- 展开：`x=1040 y=8 w=480 h=72 rx=36`，`#04060a` + 1.5px 白 0.12 内描边。
- 收起：`x=1184 y=8 192×72`。内部只画：左侧 28×28 圆角封面 + 中间一行时间/状态 13px
  （`12:48` 白 0.92）+ 右侧 r5 电量圆点；曲名 / 波形 / 播放键 / 进度条一律不显示，
  子元素全部收在胶囊 `rx=36` 圆角内；收起态不画外投影，避免下方多出深色圆弧凸起。
- 展开内部：封面 `x=1056 y=16 56×56 rx14`（`i5` 粉渐变 + 三白声量条）；
  标题 `夜航西飞` `x=1126 y=40` 字号 15；副标题 `Cici Radio · 岛屿电台` `x=1126 y=60` 字号 12 白 0.55；
  8 根 `#f2c48a` 波形 `x=1300…1370`；播放键 `(1478,44) r14` 白 0.12 底 + 白三角。
- 进度条：面板外沿下方 `y=76 h=4`，轨道宽 480 白 0.18，已播 `#f2c48a` 0.95 宽 188。

### 4. 台前调度（左侧竖列）

- 组标题 `x=52 y=352` 字号 14，墨色 0.78；卡片标题墨色 0.85；卡片投影 alpha 0.18。
- 当前窗 Finder：`x=52 y=376 312×196 rx14`，`#f8fafd`；标题栏 28px `#e9eef6`；
  三灯 `cx=70/84/98 cy=390 r4`；标题 `Finder — IsleDesk` `x=116 y=395`；
  图标格 44×44（行一 y=418、行二 y=470）+ 右侧大块 `x=230 y=418 112×96 rx8`。
- 强调描边：`x=48 y=372 320×204 rx16`，`#f2c48a` 0.95，线宽 3。
- Safari：`x=40 y=586 300×190 rx14` 白 0.94；行灰条 + 两个色块。
- Terminal：`x=40 y=792 300×190 rx14` `#20262f`；标题栏 `#2b333f`；6 行等宽示例。

### 5. 右侧组件（两张，浅色玻璃深墨字）

- 天气卡：`x=2140 y=330 340×200 rx28`；`22°` `x=2172 y=404` 字号 58 加粗；
  `晴 · 朔州` y=436 字号 15；`最高 26° 最低 11° · 空气 良` y=462 字号 13；
  5 个小时刻度 x=2200/2262/2324/2386/2448 y=500，上方琥珀色小柱 y=480。
- 今天卡：`x=2140 y=558 340×200 rx28`；`今天` y=596 字号 16；
  两条日程（`设计评审 · 岛与 Dock 对齐` 14:00–15:00 · 线上 / `打包 v0.0.5` 16:30 · 本机），
  色条 `#f2c48a` / `#7fb2ff`。

### 6. Dock

- 面板：`x=794 y=1314 972×96 rx24`，浅色玻璃 + 亮边。
- 桌面态：图标 90px，间距 15px，水平居中，y=1317。
- 悬停态闭式解放大（照抄 SVG 8 格）：中心第 4 枚 135px（抬升 12），左右邻 113/113，
  次邻 100/100，外圈 90/90/90；底部对齐面板上沿。运行点 cy=1397 r3，前 5 枚。
- 图标本体：`icons.rs` SDF 几何字形（播放 / 方框 / 光圈 / 卡片线 / 心形 / 窗口 / 卡片 / 2×2 网格），
  8 格全部有内容，不留空槽；未读真实 `.ico`。

### 7. 窗口预览弹窗（悬停第 4 枚正上方）

- `x=1082 y=966 300×212 rx18` `#f7faff` 0.96；标题栏 34px `#e9eef6` + 三灯 r4.5；
  标题 `Safari — cubeyu.github.io`；正文灰条 + 两个色块。
- 指向 Dock 小三角：`(1232,1178)(1246,1200)(1218,1200)`，同弹窗底色。

## 三种验收姿态

| 姿态 | 命令 | 差异 |
|---|---|---|
| `desktop` | `--pose desktop --out b-desktop.png` | 岛收起、Dock 静止、三舞台卡 + 两组件 |
| `dock-hover` | `--pose dock-hover --out b-dock-hover.png` | 第 4 格闭式解放大 + 预览弹窗 + 指向三角 |
| `island-open` | `--pose island-open --out b-island-open.png` | 岛 480×72 展开 + 波形 + 进度条 |

## 自检数值表（出图后采样，2560×1440）

| 项 | 实测 | 规格 | 偏差 |
|---|---|---|---|
| 画布尺寸 | 2560×1440 | 2560×1440 | 0 |
| 顶栏 x / 宽（行 y=39） | x=12，宽 2535 | x=12，宽 2536 | 边缘抗锯齿 1px |
| 收起岛 x / 宽（行 y=44） | x=1184，宽 192 | x=1184，宽 192 | 0 |
| 展开岛 x / 宽（行 y=44） | x=1040，宽 480 | x=1040，宽 480 | 0 |
| 岛进度条 x / 宽（行 y=78） | x=1040，宽 188 | x=1040，宽 188 | 0 |
| 弹窗 x / 宽（行 y=1050） | x=1082，宽 300 | x=1082，宽 300 | 0 |
| 弹窗顶边（列 x=1232） | y=966 | y=966 | 0（卡片底 1178，三角片到 1200） |
| Dock 面板 x（行 y=1362） | x=794 | x=794 | 0 |
| 壁纸平滑度 y=600，x=400..1600 | 相邻通道差 max=2，失败 0 点 | 阈值 >3 | 通过 |
| 壁纸平滑度 x=1280，y=100..1300 | 相邻通道差 max=3，失败 0 点 | 阈值 >3 | 通过 |
| Finder 大块取色 `(300,450)` | R238 G242 B248 | `#eef2f8` | 一致 |
| 岛封面取色 `(1064,24)` | R250 G138 B164 | 粉渐变 `#ff96ad→#df456e` | 区间内 |

## 静态占位清单（不是 bug，是 spike 口径）

- Dock / 舞台卡图标均为 SDF 几何，未读 `.ico` / 资源位图；
- 台前调度卡片为 SVG 示意块（标题栏 + 灰条 + 色块），未接 DWM 真实窗口缩略图；
- 天气温度 / 时段、日程、岛媒体文案、Terminal 示例行均为写死示例；
- 岛不跑弹簧状态机；窗口模式首帧静态，无 hover / 拖拽 / 缩放交互。

## 已知缺陷

1. **基地既有红测 2 条**（本分支未改 `island.rs`，在干净基底 `4295a65` 上同样失败，
   按约束不为绿删测试）：`island::tests::悬停延迟后才展开`、`island::tests::离开超时后收回`。
2. 玻璃模糊是对自绘壁纸做软件盒模糊，非实时 backdrop 采样；窗口移动后背景不会重算。
3. 文字光栅每次绘制新建 GDI DIB，未做字形缓存；大字号 / 多文本时性能一般。
4. 顶栏 Wi-Fi / 定位 / 电池为简化几何示意，非真实系统状态。
5. 非 Windows 平台文字槽为空实现，仅保证 `cargo test --workspace` 跨平台可编。

## 构建 / 出图命令

```powershell
# 前置：gnu 工具链 self-contained 目录进 PATH（dlltool 所在）
$sc = "C:\Users\cubeyu\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained"
$env:PATH = "$sc;$env:PATH"

cargo +stable-x86_64-pc-windows-gnu build --release -p isled-shell
cargo test --workspace   # 148 passed / 2 基地既有红测 / 1 ignored

target\release\isled-shell.exe --pose desktop    --out docs\macshell-b\b-desktop.png
target\release\isled-shell.exe --pose dock-hover --out docs\macshell-b\b-dock-hover.png
target\release\isled-shell.exe --pose island-open --out docs\macshell-b\b-island-open.png

# 双击运行：全屏分层窗口显示 desktop；--quit 退出
target\release\isled-shell.exe
```
