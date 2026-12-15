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

### 移植原则

- **只搬算法与 API 用法**，不搬产品形态、不搬其 UI 布局与文案；
- 上游代码里的 agent 生成痕迹较重（冗余抽象、注释与实现不同步），落进本仓库时按本项目风格重写外壳，算法与常量保持等价；
- 许可证为 MIT，故本仓库整体仍以 MIT 分发，义务仅为保留上述版权与许可声明。

### 与 MyDockFinder / Seelen 的关系

- MyDockFinder：闭源，**不参考、不反编译、不复制**；
- Seelen UI：AGPL-3.0，**一行都不引入**（会把整个仓库传染成 AGPL），只在架构讨论里做思路对照。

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