# Vendored upstream: Seelen-UI (AGPL-3.0)

## 来源

- 上游仓库：<https://github.com/eythaann/Seelen-UI>
- 拉取时 commit：`5da75dd2e13f403afff74db1fb32f53636c1f9c3`
- 拉取日期：2026-12-16（本地浅克隆对照于 `C:\Users\cubeyu\DoubaoWork\isle-bench\Seelen-ref`）
- 许可证：GNU Affero General Public License v3.0（`vendor/seelen/LICENSE` 为上游原件，逐字节未改）

## 归档范围

| 目录 | 对应上游 | 内容 |
|---|---|---|
| `vendor/seelen/ui/` | `src/ui/` | React / Svelte / Vanilla 三套界面的组件、样式与类型定义 |
| `vendor/seelen/static/` | `src/static/` | 主题样式（themes）、图标、部件（widgets）模板、音效 |
| `vendor/seelen/LICENSE` | `LICENSE` | AGPL-3.0 许可证全文，未做任何改动 |

归档时排除：`.git/`、`node_modules/`、各类锁文件（`package-lock.json` / `yarn.lock` / `pnpm-lock.yaml`）。
本仓库**不编译** Seelen 本体（Tauri + Node 工具链太重）；`vendor/seelen/` 只作为样式数值与许可对照存档。

## 本分支改动与取用方式

- 从 `vendor/seelen/ui`、`vendor/seelen/static` 的 CSS / SCSS 中抄录真实数值（圆角、间距、色值、字体栈、阴影），
  转写进 Rust 绘制常量；每处取用在代码注释中标注来源文件，形如：
  `// 源自 Seelen-UI (AGPL-3.0) vendor/seelen/static/themes/default/styles/weg.scss — 见 vendor/seelen/LICENSE`。
- 取用的典型数值（对照上游）：
  - `--radius-l: 16px`（大容器圆角，`libs/core/styles/radius.css`；同口径在 `static/themes/default/styles/weg.scss`）
  - `--radius-m: 10px`（卡片 / 弹层圆角）
  - `--radius-s: 6px`（控件圆角）
  - `--spacing-2xs: 4px / --spacing-xs: 8px / --spacing-s: 12px / --spacing-m: 16px`
  - `--shadow-s / --shadow-m / --shadow-l`（1px 1px 2px / 2px 2px 8px / 8px 8px 24px，黑色不同透明度）
  - Dock 图标圆角 `calc(var(--config-item-size) * 0.25)`、图标内边距 `calc(var(--config-item-size) * 0.15)`（`weg.scss`）
  - 顶栏条目圆角 `calc(var(--config-item-size) * 0.3)`（`fancy-toolbar.scss`）
- **合规提示**：本分支（`spike/suite-a-seelen`）因包含 vendored 的 AGPL-3.0 代码，整体分发须遵循 AGPL-3.0。
  仓库根目录的 `LICENSE` 仍为 MIT，未被改动；若最终产品选用方案 A，需整仓转为 AGPL-3.0 并公开源码——该决定由产品负责人做出，不在本 spike 内执行。
