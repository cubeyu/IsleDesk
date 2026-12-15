> 归属：《桌面美化套件（IsleDesk）开发文档 v1.0》（定稿 v1.0 按章拆分，正文未作改动）

## 附录 C 参考仓库利用表

> 本表只约束"能碰什么、不能碰什么"。许可一律以仓库实际 LICENSE 为准（2026-12-15 复核），不信"看起来开源"的印象。

| # | 参考仓库/产品 | 语言与规模 | 许可（2026-12-15 复核） | 可借鉴 | 明确不借鉴 | 对应章节 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 岛仔 `Renly1994/xiaotang-daozai` | **Rust**、1,278 文件 / 552 个 `.rs`（源码约 12MB）、**2,624★** | **MIT**（可读实现、可引用片段，须保留版权声明） | **功能面按用户决定全量对齐**：胶囊/展开/多任务/通知聚合/媒体控制/日历时钟待办/拖拽吸附/快捷键唤起，逐条进 §6.3 验收；**同栈 Rust，实现可读**（分层窗口、图标获取、多窗口布局） | 截屏模糊渲染、796MB 常驻内存模型、界面形态与参数（视觉一律以 `design/` token 为准） | §6.3、§10.4 |
| 2 | MacDock（C++）`wanghcongcong-lulu/MacDock` | C++、356★、88MB | **MIT** | Dock 放大曲线、运行指示点、拖拽重排交互 | 代码结构与资源管理方式 | §6.1 |
| 3 | MacDock（C#）`178903734-netizen/MacDock` | C#、1★、5.8MB | **NOASSERTION（Other，不可辨）** | 多显示器策略、设置项划分（只看行为） | 托管内存模型、WinForms/WPF 合成方式；代码不复用 | §6.1、§7.2 |
| 4 | MiniDock `wang01116/MiniDock` | C、370★、10MB | **无 LICENSE（默认保留所有权利）** | 极小体积实现路径（窗口枚举、图标缓存的最小闭环）——只读观察 | 任何代码复用；纯 C 工程组织 | §6.1、§10.4 |
| 5 | WinMacStyle | PowerShell、806 行 | 待核实（无公开仓库地址入册） | "零注入能改到什么程度"的边界样本（属性染色/主题切换上限） | 脚本化分发方式 | §6.7 Tier A |
| 6 | `e1roy/stage-manager-for-windows` | Go + MyGo、20,924 行、80 文件、5.8k 行测试、42★ | **MIT** | **台前调度的行为规格**：分组规则、窗口生命周期、边界用例（其测试即验收清单） | 不引入 Go/MyGo 作表面实现 | §6.4、§10.3 |
| 7 | Lume Desktop `HloongDev/Lumedesktop`（原 `haloweem/lume-desktop`） | C++、1,401★、166MB；快照 1.1.7 / commit `f1711d7`：dock 6,285 行、dynamic_island 6,175 行、material 4,792 行 | **AGPL-3.0** | **同路线最强样本**：per-display vblank 帧时钟、欠阻尼弹簧闭式解（重定向保速）、WGC 采桌面做玻璃、岛形遮罩几何缓存、`WS_EX_NOREDIRECTIONBITMAP` + DComp 基座 | 不复制任何 `.cpp/.h`（**AGPL 传染**）；不跟随 Windhawk 注入式最小化动画；不 vendor 其 TranslucentTB/Folia/Mineradio 子树 | §6.1、§6.3、§6.8、§10 |
| 8 | GlassDesk `everlosttime/glassdesk-open-source`（1.8.8 源码快照） | C#、165★、46MB | **分层：历史部分 Apache-2.0 + 本快照新增改动 PolyForm Noncommercial 1.0.0**（非商业） | **功能面直接对标**：玻璃 Dock、启动台、信息栏、农历日历、控制中心、外设电量、附近传输；**Win11 亚克力/blur 的实际参数区间**（读参数、自己复现） | 不复制 PolyForm 覆盖的新增代码；不继承第三方授权子树；不照搬信息栏信息密度 | §6.1、§6.5、§6.7 |
| 9 | Seelen-UI `eythaann/Seelen-UI` | Rust + Tauri、**18,976★**、91MB | **AGPL-3.0** | 同技术栈最大样本：常驻托盘 + Dock + 顶栏 + 平铺窗口管理的进程/线程结构、配置与主题模型、多显示器与热重载 | 不复制任何 `.rs`；不采用其 Web 承载表面的做法（与"不用 WebView 承载合成"冲突） | §5 进程拓扑、§6.5、§7 |
| 10 | DeskMakeover `nicepkg/deskmakeover` | Rust + Tauri、194★、68MB | **MIT** | 图标风格 token 化、壁纸分区（wallpaper zones）、实时预览 + 一键还原；设置台"改动即所见/可回滚"模型 | 不沿用其 Tauri 前端承载；图标素材自制 | §6.7、§8 设置台 |
| 11 | Muelle `crafter-station/Muelle` | **Rust**、`windows` 0.62、123,753 行、v0.1.40、957 个单测 | **MIT**（可引用留声明；代码可读但**不作为工程质量标杆**——仓库有强 agent 生成痕迹：`.claude/`、`.agents/`、`skills-lock.json`、204 KB CHANGELOG） | **同域最强的 MIT 参考**：DComp 宿主背景刷做真实时玻璃、**闭式解鱼眼**（`f(d)=1−3d²+2d³` 弹性带，本项目 §6.1 已按此重写 `isle-core::dock::elastic`）、DWM 缩略图做窗口预览 | **不照抄其产品形态**（它接管并替代系统任务栏，这条已按 ADR-012 单独处理，不走其实现）；不整文件复制，只搬算法与 API 用法 | §6.1、§6.3、ADR-012 |

**许可四档（能不能碰代码，按此判）**

1. **MIT**（岛仔、MacDock C++、stage-manager、DeskMakeover、Muelle）= 实现可读、片段可引用，保留版权声明即可。
2. **Apache-2.0**（GlassDesk 历史部分）= 可复用，须保留 NOTICE 与修改声明。
3. **AGPL-3.0**（Lume、Seelen-UI）= 只读重写，复制即传染，本项目维持 MIT 就不能碰。
4. **无许可 / 不可辨**（MiniDock 无 LICENSE、MacDock C# 为 Other、GlassDesk 的 PolyForm 部分）= 只能读行为，代码一行都不进仓库；PolyForm 另有"非商业"限制，进商业分发路径也不行。

**利用原则**：① 先看许可再读代码，许可不清按第 4 档处理；② 只取"输入→输出"的行为描述，数字进文档必须标「待复测」；③ 精确 API 名以 Microsoft Learn 为准，不以参考仓库为准；④ 参考仓库里的未文档化 API 用法一律不继承。

**变更记录**

- 2026-12-15：**修正两处许可误判**——岛仔实为 **MIT + Rust**（此前误记为"闭源"），GlassDesk 实为 **Apache-2.0 + PolyForm Noncommercial 分层**（此前误记为"许可不明 NOASSERTION 即不可碰"）；Lume 仓库已转至 `HloongDev/Lumedesktop`；补入 GlassDesk、Seelen-UI、DeskMakeover 三条；把原来 4 条"`TODO(待验证)`"的许可全部核实填实。
- 2026-12-15（晚）：补第 11 条 **Muelle**（MIT，`crafter-station/Muelle`），来源是"接管并替代系统任务栏"方向的同域参考；同时落地其闭式解鱼眼（`isle-core::dock::elastic`，`f(d)=1−3d²+2d³`）。提醒：该仓库 agent 生成痕迹重，只搬算法与 API 用法，不整文件复制、不当质量标杆。