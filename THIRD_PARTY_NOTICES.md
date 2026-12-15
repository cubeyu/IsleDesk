# 第三方代码声明（Third-Party Notices）

本仓库包含移植自第三方开源项目的代码。原始许可证与版权声明如下，移植处的文件头均标注来源与原作者。

---

## crafter-station/Muelle

- 仓库：https://github.com/crafter-station/Muelle
- 许可证：MIT
- 版权：Copyright (c) 2026 Muelle contributors
- 引入版本：v0.1.40 时代的主干（本地浅克隆对照，仓库内不保留上游源码）

### 移植清单

| IsleDesk 目标文件 | 上游来源 | 说明 |
|---|---|---|
| `crates/isle-win32/src/thumbnail.rs` | `apps/dock/src/thumbnails.rs`、`apps/dock/src/flight.rs` | `DwmRegisterThumbnail` / `DwmUpdateThumbnailProperties` / `DwmUnregisterThumbnail` / `DwmQueryThumbnailSourceSize` 的调用顺序与属性标志组合（RAII 封装为本仓库重写） |
| `bins/isled/src/preview.rs` | 同上 + `apps/dock/src/multi_window_view.rs` | Dock 图标悬停预览窗的定位 / 尺寸 / 收起时序思路 |
| `crates/isle-core/src/genie.rs` | `crates/muelle-core/src/genie.rs` | Genie 最小化形变的纯数学模型与单测 |
| `crates/isle-win32/src/genie_anim.rs` | `spikes/src/bin/spike_genie.rs`、`apps/dock/src/flight.rs` | 按带切分绘制形变、逐帧呈现的做法 |
| `crates/isle-core/src/dock.rs`（`elastic::Band`） | `crates/muelle-core/src/magnify.rs` | 鱼眼弹性带的拉伸中心、峰值倍率与影响半径闭式解；算法搬入本仓库重写，常量对齐 `tokens::size::DOCK_MAGNIFY_MAX_SCALE / DOCK_MAGNIFY_RANGE` |
| `bins/isled-shell/src/scene.rs`（Dock 字形 / 舞台卡示意块） | `crates/muelle-shell/src/launcher.rs`、`files.rs`、`folder.rs`、`icon_cache.rs`、`imagery.rs` | 应用图标与窗口缩略图的排布思路；本轮几何 / 配色以 `docs/macshell-b/spec.svg` 为准，网格与卡片均为 SDF / 灰条静态占位，**未移植**配置 / 搜索 / 真实文件枚举，未读真实 `.ico` |
| `bins/isled-shell/src/scene.rs`（天气卡） | `crates/muelle-weather/src/model.rs`、`met.rs`、`client.rs` | 天气卡片的字段口径（当前温度 / 高低温 / 时段）；**未接**网络客户端，本 spike 为静态假数据 |

### 移植原则

- **只搬算法与 API 用法**，不搬产品形态、不搬其 UI 布局与文案；
- 上游代码里的 agent 生成痕迹较重（冗余抽象、注释与实现不同步），落进本仓库时按本项目风格重写外壳，算法与常量保持等价；
- 许可证为 MIT，故本仓库整体仍以 MIT 分发，义务仅为保留上述版权与许可声明。

### 与 MyDockFinder / Seelen 的关系

- MyDockFinder：闭源，**不参考、不反编译、不复制**；
- Seelen UI：AGPL-3.0，**一行都不引入**（会把整个仓库传染成 AGPL），只在架构讨论里做思路对照。

---

## e1roy/stage-manager-for-windows

- 仓库：https://github.com/e1roy/stage-manager-for-windows
- 许可证：MIT
- 版权：Copyright (c) 2026 Renkai
- 语言：上游为 Go，**不编译进本仓库**；只读取分组 / 排布 / 让位曲线算法，用 Rust 重写。

### 参考清单

| IsleDesk 目标位置 | 上游来源 | 说明 |
|---|---|---|
| `bins/isled-shell/src/scene.rs`（台前调度侧栏卡片排布） | `stage_mgr_go/internal/app/layout.go`、`lineup.go`、`flights.go`、`corner.go` | 侧栏卡片尺寸 / 间距 / 当前舞台高亮与分组让位思路；卡片缩略图本轮为渐变占位，算法本身未落地为可交互舞台 |

---

## Renly1994/xiaotang-daozai（岛仔）

- 仓库：https://github.com/Renly1994/xiaotang-daozai
- 许可证：MIT
- 移植文件：`crates/isle-core/src/island.rs`

### 参考清单

| IsleDesk 目标文件 | 上游来源 | 说明 |
|---|---|---|
| `crates/isle-core/src/island.rs` | `src/app.rs`、`src/anim.rs`、`src/model.rs` | 灵动岛收 / 放两态状态机、收放进度 0..1、内容槽与尺寸插值；收放延迟 / 微胀系数 / 弹簧刚度等常量逐条在文件头注释标注上游文件与原值。本 spike 的壳层只渲染静态两态，未接弹簧实时动画 |

---

## 许可证全文（MIT）

```
MIT License

Copyright (c) 2026 Muelle contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```