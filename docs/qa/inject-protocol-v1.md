# QA 注入协议 v1（`\\.\pipe\isledesk.qa`）

本文是 IsleDesk 表面/输入验收用的**进程内注入通道**契约。图标线、性能线和审计员
共用这一版；脚本与实现都必须对齐本文，不要各写一套。

## 0. 为什么要有它

像素探针（`tools/qa/surface-probe.ps1`）只会**读**屏幕，不会**造**输入。于是
"鼠标进第 N 格应放大" 这类断言只能用 `SetCursorPos` 撞运气：真实鼠标会被别人挪走，
别的窗口会抢焦点，机器一忙时序就漂。注入通道把"指针在哪"变成一条**确定性写操作**：
QA 脚本说贴哪一格，进程就收到贴那一格的消息，中间没有操作系统光标参与。

## 1. 启用条件（三重闸门，缺一不启）

| 条件 | 说明 |
| --- | --- |
| 环境变量 `ISLEDESK_QA=1` | 唯一开关。不设时**不创建**管道，零开销、零攻击面。 |
| 本机 | named pipe 天然只在本机（`\\.\pipe\` 命名空间不跨机器）。不接受远程实例。 |
| 目标进程自己调 `start()` | 库不自启；由宿主（dock / 验台）在窗口建好后显式调用。 |

不在 `ISLEDESK_QA=1` 时，任何对管道的连接尝试都会得到"不存在"，这本身是一个断言点。

## 2. 传输与消息格式

- 端名：`\\.\pipe\isledesk.qa`
- 模式：字节流，UTF-8，**一行一条 JSON**（`\n` 分隔，允许 `\r\n`）
- 一问一答：每个请求行 → 恰好一行响应。连接可以复用，也可以每条命令一个新连接。
- 单行上限 8 KiB，超长直接 `bad_json` 并断连。
- 数字均为**物理像素整数**（DPI 感知坐标，150% 缩放下不折算成 DIP）。
- `pointer.*` 的 `x` / `y` 是 **dock 窗口客户区像素**，不是屏幕坐标。

## 3. 命令表

### 3.1 `pointer.move`

```json
{"cmd":"pointer.move","x":120,"y":48}
```

向目标窗口投递 `PostMessageW(hwnd, WM_MOUSEMOVE=0x0200, 0, MAKELPARAM(x, y))`。

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `x` | int | 是 | 客户区 x，`0..=65535`，超出按 16 位截断 |
| `y` | int | 是 | 客户区 y，同上 |

响应：`{"ok":true,"cmd":"pointer.move","hwnd":"0x00120A3C","msg":"WM_MOUSEMOVE","lparam":3145840,"x":120,"y":48}`

### 3.2 `pointer.leave`

```json
{"cmd":"pointer.leave"}
```

投递 `WM_MOUSELEAVE=0x02A3`，`wParam=0`，`lParam=0`。

响应：`{"ok":true,"cmd":"pointer.leave","hwnd":"0x00120A3C","msg":"WM_MOUSELEAVE"}`

### 3.3 `pointer.click`

```json
{"cmd":"pointer.click","x":120,"y":48,"button":"left"}
```

按下 + 抬起两条消息，**同一坐标**，中间不停顿（QA 关心的是命中，不是双击间隔）。

| `button` | 按下 | 抬起 |
| --- | --- | --- |
| `left`（默认） | `WM_LBUTTONDOWN=0x0201`，`wParam=MK_LBUTTON=0x0001` | `WM_LBUTTONUP=0x0202`，`wParam=0` |
| `right` | `WM_RBUTTONDOWN=0x0204`，`wParam=MK_RBUTTON=0x0002` | `WM_RBUTTONUP=0x0205`，`wParam=0` |

响应：`{"ok":true,"cmd":"pointer.click","button":"left","hwnd":"0x00120A3C","msgs":["WM_LBUTTONDOWN","WM_LBUTTONUP"],"lparam":3145840,"x":120,"y":48}`

### 3.4 `window.rect`

```json
{"cmd":"window.rect"}
```

响应：

```json
{"ok":true,"cmd":"window.rect","hwnd":"0x00120A3C",
 "rect":{"x":555,"y":718,"w":1506,"h":132},
 "client":{"w":1506,"h":132},
 "workArea":{"x":0,"y":0,"w":2560,"h":1400},
 "dpi":144}
```

`rect` 为 `GetWindowRect`（屏幕物理像素，含阴影/边距），`client` 为 `GetClientRect`，
`workArea` 为 `SystemParametersInfoW(SPI_GETWORKAREA)`，`dpi` 为窗口所在显示器 DPI。

### 3.5 `surface.dump`

```json
{"cmd":"surface.dump","path":"C:\\tmp\\dock-surface.png"}
```

触发**一次**表面导出，复用既有 `ISLEDESK_DOCK_DUMP` 那条路（同一份编码器、同一套
像素来源），避免出现"QA 专用导出"这种能和真实产物分叉的第二实现。

- `path` 可省：省略时用宿主默认导出路径。
- 导出是**同步**的：响应返回时文件已落盘。

响应：`{"ok":true,"cmd":"surface.dump","path":"C:\\tmp\\dock-surface.png","bytes":524288}`

### 3.6 `ping`（探活，非业务命令）

```json
{"cmd":"ping"}
```

`{"ok":true,"cmd":"ping","proto":1,"pid":41436}`

脚本用来等待服务就绪（替代 `Start-Sleep` 猜时间），也是协议版本协商位：`proto` 不等于
本文版本时脚本应拒绝继续。

## 4. 失败响应与错误码

```json
{"ok":false,"cmd":"pointer.move","err":"bad_args","msg":"x 必须是整数"}
```

| 错误码 | 触发条件 |
| --- | --- |
| `bad_json` | 行不是合法 JSON，或顶层不是对象 |
| `bad_cmd` | 缺 `cmd` 字段，或命令名未知 |
| `bad_args` | 字段缺失/类型不符/取值越界（如 `button:"middle"`） |
| `no_hwnd` | 目标窗口句柄已失效（`IsWindow(hwnd)==false`） |
| `post_failed` | `PostMessageW` 返回 0（队列满或窗口已销毁） |
| `dump_failed` | 表面导出失败（含 `path` 不可写） |
| `unsupported` | 命令名已预留但本版本未实现 |
| `io_error` | 管道读写失败 |

**逐条响应，不因为一条命令失败就断连**；只有 `bad_json`（流已失步）才断。

## 5. 语义纪律

1. **不做副作用收敛**：注入就是投递消息，不做 `SetCursorPos`、不抢焦点、不改 Z 序。
   因此注入的可用性取决于宿主是否**从消息 lParam 取指针**（见第 7 节）。
2. **确定性**：同样的命令序列 → 同样的消息序列 → 同样的画面。脚本可以在两条命令之间
   只等 `ping` 而不 sleep。
3. **幂等**：`pointer.move` 到同一坐标两次，第二次不产生可观测的像素变化（宿主应把
   "坐标未变" 视作无操作）。这条是 `surface-probe.ps1` 的 P9 判定依据。
4. **可审计**：响应里带 `hwnd` / `msg` / `lparam`，日志能复原每一条注入，不靠推断。

## 6. 脚本侧用法（`surface-probe.ps1`）

```powershell
# 注入：指针移到客户区 (120,48)，然后断言图标区有像素变化
pwsh -NoProfile -File tools\qa\surface-probe.ps1 `
     -Region '555,718,1506,132' -Inject 'pointer.move@(120,48)' `
     -InjectLeave -ExpectIcons 7 -DumpPng target\qa-probe

# 只验几何，不注入
pwsh -NoProfile -File tools\qa\run-surface.ps1 -WindowClass IsleDesk.GlassBench -ExpectRect '527,618,1506,132' -Static
```

新增断言：

| 编号 | 判定 | 说明 |
| --- | --- | --- |
| P7 | 注入后图标区像素差 ≥ `-MinInjectDiff` | 证明"消息真的进去了并且画面变了" |
| P8 | 注入 `pointer.leave` 后回落到注入前（差 ≤ `-MinInjectDiff`） | 证明离开态不是粘住的 |
| P9 | 同一条 `pointer.move` 连发两次，第二次画面零变化 | 幂等，证明不是随机抖动碰对的 |

`-Inject` 语法：`<cmd>@(<arg>,<arg>)`，逗号分隔，例 `pointer.move@(120,48)`、
`pointer.click@(120,48,left)`。管道不可用（未设 `ISLEDESK_QA=1` / 没起服务）时，
P7~P9 一律 **SKIP + 原因**，绝不 PASS。

## 7. 给集成方（`bins/isled/src/dock.rs`）的接线点

注入只投递消息，**不会**改变 `GetCursorPos`。当前 `isle_win32::input::poll()` 是从
`GetCursorPos` 取指针的，所以：

1. 建窗口之后加一处：
   ```rust
   if isle_win32::qa_pipe::enabled() {
       isle_win32::qa_pipe::start(hwnd, dump_surface_closure);
   }
   ```
2. 消息循环里，`WM_MOUSEMOVE` 分支把 lParam 交给
   `isle_win32::input::PointerInput::from_client_lparam(lparam)`（本协议配套新增），
   与 `poll()` 的 `GetCursorPos` 结果**二选一**：有消息用消息坐标，没消息才回退光标
   位置。`WM_MOUSELEAVE` 分支把 hover 置空并标脏 + `PostMessage(WM_DOCK_FRAME)`。

不接第 2 步时，`pointer.*` 依然会返回 `ok:true`（消息确实投递成功），但 dock 画面不会
变 —— 这属于"接线缺失"，不是协议失败。审计时请以 `surface-probe.ps1` 的 P7 为准。

## 8. 版本

`proto: 1`。破坏性变更（删字段、改语义）必须升到 2 并保留 1 的兼容期；只增字段不升版。