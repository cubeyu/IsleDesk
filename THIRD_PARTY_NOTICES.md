# 第三方代码声明（Third-Party Notices）

本仓库包含移植自第三方开源项目的代码、算法与样式参考。原始许可证与版权声明如下，移植处的文件头均标注来源与原作者。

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

### 移植原则

- **只搬算法与 API 用法**，不搬产品形态、不搬其 UI 布局与文案；
- 上游代码里的 agent 生成痕迹较重（冗余抽象、注释与实现不同步），落进本仓库时按本项目风格重写外壳，算法与常量保持等价；
- 许可证为 MIT，故本仓库整体仍以 MIT 分发，义务仅为保留上述版权与许可声明。

---

## eythaann/Seelen-UI（AGPL-3.0，本 spike 分支 vendored）

- 仓库：https://github.com/eythaann/Seelen-UI
- 许可证：GNU Affero General Public License v3.0（`vendor/seelen/LICENSE` 为上游原件，逐字节未改）
- 引入 commit：`5da75dd2e13f403afff74db1fb32f53636c1f9c3`（拉取日期 2026-12-16）
- 归档路径：`vendor/seelen/ui/`（上游 `src/ui/`）、`vendor/seelen/static/`（上游 `src/static/`）、`vendor/seelen/UPSTREAM.md`
- 取用范围：只抄录 CSS / SCSS 中的真实数值（圆角、间距、色值、字体栈、阴影），转写进 Rust 绘制常量；代码注释逐处标注来源文件。不编译 Seelen 本体（Tauri + Node）。

### 合规提示

- 本分支 `spike/suite-a-seelen` 因包含 vendored 的 AGPL-3.0 代码，**整体分发须遵循 AGPL-3.0**；若最终产品选用方案 A，需整仓转为 AGPL-3.0 并公开源码（该决定由产品负责人做出，不在本 spike 内执行）。
- 仓库根目录的 `LICENSE` 仍为 MIT，未被改动；AGPL 义务仅随本分支及其派生分发生效。
- 上游完整许可证全文见 `vendor/seelen/LICENSE`。

### 与 MyDockFinder 的关系

- MyDockFinder：闭源，**不参考、不反编译、不复制**。

---

## e1roy/stage-manager-for-windows（MIT）

- 仓库：https://github.com/e1roy/stage-manager-for-windows
- 许可证：MIT
- 版权：Copyright (c) 2026 Renkai
- 对照 commit：`a014272a7ee529362fd882c2cadb51cbe4c21595`
- 取用方式：Go 实现**不编译、不进本仓库**；仅阅读其算法（舞台分组、卡片排布、让位 / 回落曲线），重点文件
  `stage_mgr_go/internal/app/layout.go`、`lineup.go`、`flights.go`、`corner.go`，用 Rust 重写，
  重写处文件头注明来源与 MIT 许可证。

---

## Renly1994/xiaotang-daozai（MIT）

- 仓库：https://github.com/Renly1994/xiaotang-daozai
- 许可证：MIT
- 取用方式：灵动岛的状态机、收放弹簧、内容槽与通知队列从上游移植（见 `crates/isle-core/src/island.rs` 文件头注释）；
  上游动效曲线与时长逐条标注了来源文件与行号。视觉形态、圆角、材质一律以本仓库 `design/` token 为准，不复刻上游界面。

---

## 许可证全文（MIT，Muelle / stage-manager / xiaotang-daozai 同口径）

```
MIT License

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

> 各上游 MIT 许可证的版权署名以其仓库内 `LICENSE` 原件为准（Muelle: Copyright (c) 2026 Muelle
> contributors；stage-manager-for-windows: Copyright (c) 2026 Renkai；xiaotang-daozai: 见其仓库 LICENSE）。
