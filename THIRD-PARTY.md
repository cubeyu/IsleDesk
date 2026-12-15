# 第三方代码与参考仓库登记

本文件回答一件事：**仓库里到底有没有别人的代码，许可是什么，能不能进商业分发。**
口径与 `docs/开发文档-v1.0/附录C-参考仓库利用表.md`、`ADR-011-岛仔模块复用评估.md` 一致，四档：

| 档位 | 能做什么 | 落地要求 |
| --- | --- | --- |
| **MIT** | 读实现、引用片段 | 保留版权行与许可文本、本文登记仓库 / commit / 用途 |
| **Apache-2.0** | 复用代码 | 保留 `NOTICE`、标注修改过的文件 |
| **AGPL-3.0** | 只读，行为对照 | 代码不进仓库；衍生实现须独立完成 |
| **无许可 / 许可不可辨** | 只读行为 | 代码不进仓库 |

## 1. v0.0.3 仓库内的第三方代码：无

`cubeyu/IsleDesk` 的 `crates/` 与 `bins/` 全部为本项目自写。**没有任何参考仓库的代码被复制进来**，包括岛仔（MIT）——详见 ADR-011 第 8 节「落地现状」。

## 2. 参考仓库（只读对照，代码未引入）

| 仓库 | 许可 | 档位 | 本项目的用法 |
| --- | --- | --- | --- |
| `Renly1994/xiaotang-daozai`（岛仔） | MIT | MIT | 分层窗口基座、图标获取、多窗口排布、设置项组织的行为对照。ADR-011 判定"图标获取可复用（函数级 copy 片段）"，但 v0.0.3 实际未复制；将来复制须回来补登记 commit 与文件清单 |
| `everlosttime/glassdesk-open-source` | 分层：历史部分 Apache-2.0 + 1.8.8 快照新增改动 PolyForm Noncommercial 1.0.0 | Apache-2.0 / 非商业 | 只读 Win11 亚克力 / blur 参数区间，写入附录 D 并标「待复测」。**PolyForm 覆盖的新增代码一行不进仓库、不进商业分发路径**；要抄只能抄 Apache-2.0 部分并保留 NOTICE |
| `HloongDev/Lumedesktop`（原 `haloweem/lume-desktop`） | AGPL-3.0 | AGPL-3.0 | 只读，行为对照（帧时钟、弹簧、玻璃来源、岛形变遮罩） |
| `eythaann/Seelen-UI` | AGPL-3.0 | AGPL-3.0 | 只读，且不采用其 WebView 承载表面 |
| `wanghcongcong-lulu/MacDock`（C++ 版） | MIT | MIT | 只读行为；其 C# 版未能在 GitHub 检索到对应仓库，按「许可不可辨」处理，不引用 |
| MiniDock | 无 LICENSE 文件 | 无许可（默认保留所有权利） | 只读行为，代码不进仓库 |
| `deskmakeover` | MIT | MIT | 只读行为；图标素材一律自制，不搬运 |

其余条目（WinMacStyle、stage-manager 等）见附录 C，星数与文件数标「待复测」。

## 3. Rust 依赖

依赖的许可由 `Cargo.lock` 决定，逐次发行前用工具核对一次：

```powershell
# 需要 cargo-deny（cargo install cargo-deny）
cargo deny check licenses
```

主要直接依赖与其许可（均为宽松许可，可与 MIT 项目共存）：

| crate | 用途 | 许可 |
| --- | --- | --- |
| `windows-sys` 0.101 | raw Win32 绑定（全部表面与内核） | MIT OR Apache-2.0 |
| `windows` 0.62 | 仅 DXGI `WaitForVBlank` | MIT OR Apache-2.0 |
| `serde` 1.0.230 | 配置序列化 | MIT OR Apache-2.0 |
| `toml` 1.2.3 | 配置文件格式 | MIT OR Apache-2.0 |
| `thiserror` 2.0.21 | 错误类型 | MIT OR Apache-2.0 |
| `time` 0.3.55 | 日期与太阳高度角计算 | MIT OR Apache-2.0 |

## 4. 素材

图标来自系统（`ExtractIconEx` / `PrivateExtractIconsW` 读取本机已安装应用），不随仓库分发任何第三方图标文件。设计稿与 `design/` 下的 token 为本项目自有。

## 5. 许可

本项目为 MIT，见 [LICENSE](LICENSE)。