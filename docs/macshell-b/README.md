# Mac 桌面整屏 spike · 方案 B（Muelle 路线）

分支：`spike/suite-b-muelle`（基底 `4295a65`，`feat/takeover` tip）
二进制：`bins/isled-shell`，产物 `isled-shell.exe`。

本步只验「观感」：七个元素一次凑齐，功能允许静态占位。离屏出图与实时窗口走
**同一条绘制链路**（`scene::Scene::render`），不截整屏、不依赖 DComp 背景刷。

## 渲染基准

- 真机物理像素 2560×1440，缩放 150%（DPI 144）；DIP 视口 1707×960。
- 代码里所有几何 / 字号先按 DIP 写，绘制时乘倍率 `S = 1.5`（见 `scene.rs::pxf/pxi`）。
- 画布：`isle_core::paint::Canvas`，BGRA 预乘 SDF 画布；圆角 / 阴影 / 鱼眼全部 SDF 抗锯齿。
- 文字：`bins/isled-shell/src/text.rs`，`CreateFontW` + `ANTIALIASED_QUALITY`，
  禁用 ClearType 子像素（避免彩色描边），白字画 32bpp DIB，取 `max(r,g,b)/255`
  作覆盖率 alpha 预乘回主画布；中文 `Microsoft YaHei UI`，拉丁 `Segoe UI`。
- PNG：`isle_core::png` 手写编码（8-bit RGBA、zlib stored 块、CRC32 / Adler32），
  不新增 crates.io 依赖，`Cargo.lock` 无外部条目。

## 七种元素清单

坐标均为 DIP（物理像素 = DIP × 1.5），视口 1707×960。

### 1. 壁纸

- 位置：整屏 0,0 → 1707×960。
- 做法：`wallpaper.rs` 纯数学绘制，无外部位图。竖向锚点
  `(21,29,61) → (43,40,96) → (74,47,94) → (138,74,82) → (36,26,46)`，
  地平线（y≈0.86h）叠径向衰减暖橙光晕 `(232,145,90)`；确定性 LCG 轻噪点（±3/255）。
- 模糊副本：三遍可分离盒式模糊（单遍半径 8），玻璃面板采样这张模糊图。

### 2. 顶栏

- 位置：`y=0, h=26`，全宽玻璃条（`GLASS_BAR`）。
- 左：几何 Apple 形 logo（双圆 + 叶片，SDF 画，不用 emoji）；菜单
  `访达 文件 编辑 显示 前往 窗口 帮助`，字号 13 DIP。
- 右：`拼` → 蓝牙叉形 → Wi-Fi 三段弧 → 电池外框 + `82%` → 控制中心圆点 →
  `12月15日 周二 22:31`。
- 取色：`tokens::color::TEXT_1` (237,242,250)；玻璃参数见 `scene.rs::GLASS_BAR`。
- 备注：任务书取 26 DIP 栏高；`tokens::size::BAR_HEIGHT=36` 未采用。

### 3. Dock

- 位置：底部居中，距底 16 DIP；面板圆角 `tokens::size::DOCK_RADIUS=16`。
- 图标：`DOCK_ICON=40` DIP，悬停 `DOCK_ICON_HOVER=60`；间距 `DOCK_GAP=10`，
  内边距 `DOCK_PAD=8`，运行点 `DOCK_INDICATOR=8` + `DOCK_DOT_GAP=3`。
- 鱼眼：`isle_core::dock` 的弹性带 `elastic::Band`，峰值倍率
  `DOCK_MAGNIFY_MAX_SCALE=1.5`，影响半径 `DOCK_MAGNIFY_RANGE=90` DIP；
  算法参考 Muelle `crates/muelle-core/src/magnify.rs`（MIT，见 `dock.rs:380` 头注）。
- 运行指示：前四个常驻图标（访达 / Safari / 信息 / 音乐）画小圆点。
- 图标本体：`icons.rs` SDF 几何字形，未读真实 `.ico`。

### 4. 灵动岛

- 位置：顶部居中，`y=32`；圆角 `ISLAND_RADIUS=24`，内边距 `ISLAND_PAD=10`。
- 折叠：`ISLAND_W=128 × ISLAND_H=48`，媒体图标 + `22:31` + 电量绿点（`color::OK`）。
- 展开：`ISLAND_W_EXPANDED=320` 宽（高 120 DIP 为 spike 固定值），
  媒体卡（封面 + `夜航西飞` / `陈绮贞 · 时间的歌` + 上一首/播放/下一首 + 42% 进度条）
  + 两条通知行（信息 / 提醒事项）。
- 尺寸口径全部取自 `isle_core::island::Metrics::tokens()`，不自创数值。
- 状态机：`crates/isle-core/src/island.rs`（移植自 Renly1994/xiaotang-daozai，MIT）；
  本 spike 只渲染两态静态画位，未把弹簧 / 收放进度接进实时交互。

### 5. 台前调度侧栏

- 位置：左 `x=16`，`y0=64`；卡片 `140×84`，圆角 14，间距 12，共 4 张
  （浏览器 / 代码 / 文档 / 音乐）。
- 当前舞台（第 1 张）白色 55% 描边高亮。
- 缩略图：**当前为渐变占位**，未接 `isle-win32::thumbnail.rs` 的 DWM 真实缩略图通路；
  排布 / 分组思路参考 e1roy/stage-manager-for-windows（MIT，Go，读算法后 Rust 重写，
  见 `stage-ref/stage_mgr_go/internal/app/layout.go`、`lineup.go`、`flights.go`、`corner.go`）。

### 6. 桌面小组件（3 张，圆角 20 玻璃）

- 列位置：`x=1491, w=200`。
- 时钟卡：`y=64, h=140`，`22:31`（28 DIP）+ `12月15日 周二`。
- 天气卡：`y=216, h=150`，`朔州 18°` + 太阳云几何 + `体感 20° · 风 12 km/h`；
  取数口径参考 Muelle `crates/muelle-weather/src/{model.rs,met.rs,client.rs}`，
  **本 spike 为静态假数据**，未跑网络客户端。
- 系统卡：`y=378, h=170`，CPU 38% / 内存 62% 双进度环（`ACCENT_1` 青 / `ACCENT_2` 蓝紫）。

### 7. 访达窗口

- 位置：`x=520, y=138, 760×480`，圆角 10 玻璃。
- 标题栏：红 `(255,95,86)` / 黄 `(255,189,46)` / 绿 `(39,201,63)` 三灯 + `访达 — 桌面`。
- 左栏（宽 180）：收藏（隔空投送 / 最近使用 / 应用程序 / 桌面 / 文稿 / 下载）+
  位置（iCloud 云盘 / 网络）。
- 主体：4 列 × 2 行图标网格 8 项；底部状态条 `8 个项目，可用 412.6 GB`。
- 布局参考 Muelle `muelle-shell/src/{launcher.rs,files.rs,folder.rs,icon_cache.rs,imagery.rs}`；
  **未接真实文件枚举 / 真实图标缓存**，网格为静态 SDF 占位。

## 三种验收姿态

| 姿态 | 命令 | 差异 |
|---|---|---|
| `desktop` | `--pose desktop --out b-desktop.png` | 岛收起、Dock 静止、访达窗打开 |
| `dock-hover` | `--pose dock-hover --out b-dock-hover.png` | 指针停第 4 格（下标 3，`信息`），鱼眼放大 + tooltip 胶囊 |
| `island-open` | `--pose island-open --out b-island-open.png` | 岛展开：媒体卡 + 两条通知 |

姿态命名与方案 A 对齐，方便并排比对。

## 玻璃质感口径

- 采样：面板内逐像素取模糊壁纸副本，叠 `frost` 模糊覆盖 + `ink` 深色压底 + `tint` 白 tint；
- 顶部 1px 内高光 `rgba(255,255,255,0.12)`；外侧 0.5px 暗描边；
- 投影：y+8、模糊 24、`rgba(0,0,0,0.35)`，按圆角 SDF 裁切；
- 三套参数：`GLASS_PANEL` / `GLASS_BAR` / `GLASS_ISLAND`（`scene.rs`）。

## 静态占位清单（不是 bug，是 spike 口径）

- Dock / 访达网格图标均为 SDF 几何，未读 `.ico` / 资源位图；
- 台前调度卡片为渐变底，未接 DWM 真实窗口缩略图；
- 天气温度 / 体感 / 风速、系统环百分比、岛媒体与通知文案、访达文件清单均为写死示例；
- 访达不枚举真实文件系统；岛不跑弹簧状态机；窗口模式首帧静态，无 hover / 拖拽 / 缩放交互。

## 已知缺陷

1. **基地既有红测 2 条**（本分支未改 `island.rs`，在干净基底 `4295a65` 上同样失败，
   按约束不为绿删测试）：`island::tests::悬停延迟后才展开`、`island::tests::离开超时后收回`。
2. 展开岛的下沿与访达标题栏有轻微纵向交叠（岛在上层绘制，面板压住标题栏）。
3. 玻璃模糊是对自绘壁纸做软件盒模糊，非实时 backdrop 采样；窗口移动后背景不会重算。
4. 文字光栅每次绘制新建 GDI DIB，未做字形缓存；大字号 / 多文本时性能一般。
5. 顶栏蓝牙 / Wi-Fi 为简化几何示意，非真实系统状态。
6. 非 Windows 平台文字槽为空实现，仅保证 `cargo test --workspace` 跨平台可编。

## 下一步

- 接 `isle-win32::thumbnail.rs` DWM 通路给台前调度卡片取真实缩略图；
- 移植 Muelle `icon_cache` / `imagery` 取真实应用与文件图标；
- 接 `muelle-weather` 网络客户端替换静态天气；
- 把 `island.rs` 弹簧状态机接到实时窗口，支持悬停展开 / 离开收回；
- 访达窗接真实文件枚举（文件夹 / 文稿 / 下载）；
- 窗口模式补 hover 命中、Dock 拖拽与 resize，离屏出图与实时画面保持同链路。

## 构建 / 出图命令

```powershell
# 前置：gnu 工具链 self-contained 目录进 PATH（dlltool 所在）
$sc = "C:\Users\cubeyu\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained"
$env:PATH = "$sc;$env:PATH"

cargo +stable-x86_64-pc-windows-gnu build --release -p isled-shell
cargo +stable-x86_64-pc-windows-gnu test --workspace

target\release\isled-shell.exe --pose desktop    --out docs\macshell-b\b-desktop.png
target\release\isled-shell.exe --pose dock-hover --out docs\macshell-b\b-dock-hover.png
target\release\isled-shell.exe --pose island-open --out docs\macshell-b\b-island-open.png

# 双击运行：全屏分层窗口显示 desktop；--quit 退出
target\release\isled-shell.exe
```
