# IsleDesk · 设置台 `apps/settings`

IsleDesk 唯一用户配置入口与预览载体（§7.1）。本目录包含两部分：

- `src-tauri/`：Tauri v2 骨架（Rust 侧 IPC 客户端结构与 command 签名占位，**不实现产品逻辑**）。
- `ui/`：纯 HTML / CSS / JS 设置台前端，零构建、零第三方库、零 CDN、零网络请求。

> 技术形态决策 D2：Tauri v2 + WebView2。设置台不参与桌面合成，不创建 DComp 视觉树、不持有 D3D11 设备（§7.1 职责边界）。

## 怎么跑

### 方式一：双击打开（file://，推荐用于审阅交互）

直接用浏览器打开：

```
apps/settings/ui/index.html
```

- 无需静态服务器、无需构建；hash 路由（`#/appearance` …）在 `file://` 下可用。
- 此时后端为 **MockBridge**（内存 + localStorage，约 300 ms 模拟延迟），全部十一页可点、可改、可回滚。

### 方式二：静态服务器（可选）

```
cd apps/settings/ui
python -m http.server 1420
# 浏览器访问 http://localhost:1420/
```

静态服务器仅用于避免个别浏览器对 `file://` 的本地文件限制；行为与双击打开一致。

### 方式三：Tauri 真机（骨架阶段不可编译）

`src-tauri/` 是独立 crate，**未挂入根 workspace**（根 `Cargo.toml` 由内核组统一维护，本目录不新增 workspace 成员，避免 CI 误触发）。云端无 Windows / WebView2，骨架不参与编译验证；命令体当前为占位返回，接入命名管道 IPC 后再走 `tauri dev` / `tauri build`。

## 目录结构

```
apps/settings/
├─ README.md
├─ src-tauri/
│  ├─ Cargo.toml              # 独立 crate：isle-settings（Tauri v2 依赖）
│  ├─ build.rs                # tauri-build 默认钩子
│  ├─ tauri.conf.json         # 窗口 / CSP / 前端产物引用 ../ui
│  ├─ capabilities/default.json  # §7.7 命令白名单，其余 command 默认拒绝
│  └─ src/
│     ├─ main.rs              # 入口
│     └─ lib.rs               # Backoff / IpcClient 骨架 + 11 个 command 签名占位
└─ ui/
   ├─ index.html              # 外壳：左侧导航 + 顶栏 + 内容区
   ├─ styles/
   │  ├─ tokens.css           # 尺寸 / 字号 / 色板令牌（复用 design/tokens.css 数值）
   │  ├─ base.css             # 重置、排版三档、焦点环、禁用态
   │  ├─ layout.css           # 外壳布局、液态玻璃材质、四套材质演示位
   │  └─ controls.css         # 开关 / 分段枚举 / 输入 / 徽标 / 表格 / 浮层 / toast
   ├─ js/
   │  ├─ schema.js            # 十一页字段描述符，严格对齐 §7.2.1–7.2.10
   │  ├─ state.js             # committed / draft 双层状态 + §7.3.4 校验
   │  ├─ bridge.js           # 唯一后端出口：MockBridge / TauriBridge
   │  ├─ router.js            # hash 路由
   │  ├─ app.js               # 渲染、800ms 防抖下发、失败回滚、浮层
   │  └─ pages/
   │     ├─ appearance.js     # 时间旅行预览（dry-run，24h 轴 → h → 整窗预演）
   │     ├─ titlebar.js      # per-app 覆盖表
   │     ├─ automation.js     # 全局热键绑定表
   │     ├─ advanced.js       # 配置导出 / 重置（二次确认）
   │     └─ about.js          # 版本 / schema / WebView2 / 表面健康
   └─ assets/                 # 本地静态资产（当前无外部位图，图标均为内联 SVG）
```

## 哪些是真的、哪些是 Mock

| 能力 | 状态 | 说明 |
| --- | --- | --- |
| 十一页字段渲染、排版层级、生效标记、config key 标注 | **真** | 字段 / 类型 / 默认值 / 范围 / 生效方式逐项对齐 §7.2 |
| 开关 / 枚举 / 数值 / 文本控件交互 | **真** | 改动写入草稿态 state，触发防抖下发流程 |
| 800 ms 防抖下发 | **真** | 字段改动 → 800 ms 防抖 → `bridge.setConfig` |
| 范围 / 互斥 / 依赖 / 冲突校验与标红 | **真** | 规则对齐 §7.3.4，错误码对齐 §7.5.3；越界即时标红并阻止下发 |
| 失败整窗回滚 + 错误码浮层 + 重试 / 撤销 | **真** | 两阶段可视化：「回滚中…」锁定控件 → 恢复提交态并重渲染 →「已回滚到上一版」，浮层列出逐键错误码 |
| 时间旅行预览（拖动 → 整窗背景 / 预览卡片 / 夜灯色温暗示联动） | **真（WebView 内 dry-run）** | 不写壁纸、不切主题、不改 gamma；松手 800 ms 回写草稿态 |
| 配置导出（TOML 副本下载） | **真（Mock 序列化）** | 产品化后走 `settings_export_diag` / `DiagDump` |
| 配置重置（二次确认） | **真（流程）** | Mock 下恢复内置默认；内核通道待接 |
| 内核管道连接 / 真实下发 / 健康推送 | **Mock** | TauriBridge 仅在检测到 `window.__TAURI__` 时启用，command 为占位签名 |
| 内核版本 / 表面健康列表 | **Mock 数据** | 来自 MockBridge `getHealth()`；真机走 `GetSurfaceHealth` / 事件推送 |
| 定位 API、热键真实注册、gamma ramp、壁纸落盘 | **未接** | 属内核职责，设置台只发草稿与预览（§7.1 边界） |

### 失败注入演示

高级流程内可武装一次失败用于演示回滚：MockBridge 提供 `mockArmFailure(code, keys)`（控制台调用）。模拟内核返回 `E_CONFIG_RANGE` 后，界面先进入「回滚中…」阶段（控件锁定、spinner），约 480 ms 后整窗恢复上一版值并重渲染，浮层显示错误码与「重试 / 撤销」。

## 字段与 §7 的对应

字段描述符集中在 `ui/js/schema.js`，每页 `key` 即 §7.2 表的「对应内核 key」；`effect` 取「即时 / 重启内核 / —」三档。十一页顺序与命名：

| # | 导航 | 配置节 | 文档 |
| --- | --- | --- | --- |
| 1 | 外观 | `[appearance]` | §7.2.1 |
| 2 | Dock | `[dock]` | §7.2.2 |
| 3 | 顶栏 | `[topbar]` | §7.2.3 |
| 4 | 岛 | `[island]` | §7.2.4 |
| 5 | 台前调度 | `[stage]` | §7.2.5 |
| 6 | 壁纸 | `[wallpaper]` | §7.2.6 |
| 7 | 夜灯 | `[nightlight]` | §7.2.7 |
| 8 | 标题栏 | `[titlebar]` | §7.2.8 |
| 9 | 自动化 | `[hotkeys]` / `[advanced]` | §7.2.9 |
| 10 | 高级 | `[advanced]` | §7.2.10 |
| 11 | 关于 | 只读 | §7.2.10 |

文档内部不一致处（默认值 / 范围 / 键名分歧）及取值理由见
`design/settings/fields-diff.md`，未回改开发文档。

## 质量约束落实情况

- **不假开关**：点击真改 state 并触发 `bridge.setConfig`；禁用态 `disabled` + `tabindex=-1` + `aria-disabled`。
- **键盘可达**：Tab 顺序按 DOM；Enter / Space 触发按钮与开关；Esc 关闭浮层；焦点环 2px 主题色。
- **文案**：全中文，术语用「表面」「跨表面」，不使用「组件」指代表面。
- **材质**：液态玻璃为多层结构（底色 18% + blur 12px saturate 160% + 顶部 1px 白 40% 内高光 + 两层 sheen + 底部暗边 + 内阴影 + 背景色晕）；像素方块为 0 圆角、2px 硬描边、2px 偏移硬影、无模糊，并附一处亮色变体。
- **离线**：无远程字体 / 图标 / 脚本；CSP 在 `tauri.conf.json` 中限定 `self`。

## 未做项与原因

- Rust 侧 IPC 通道未实现：云端无 Windows / WebView2，按任务要求只留结构与 command 签名，不尝试编译。
- 四套材质的内核参数一致性比对（aHash 阈值，§7.4.2）未落地：属 M6 内核接入后事项。
- 表面缩略图 / 真实桌面预览：设置台不参与合成（§7.1），预览仅 WebView CSS 复刻。
