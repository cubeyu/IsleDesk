> 归属：《桌面美化套件（IsleDesk）开发文档 v1.0》（定稿 v1.0 按章拆分，正文未作改动）

## 附录 B 关键 Win32/DX API 清单

> 按模块分组。风险列区分「已文档化」（SDK/公开文档）与「未文档化」（内部行为，仅兜底使用，`TODO(待验证)`）。未文档化 API 不得进入默认路径。

### B.1 窗口骨架与 DirectComposition

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `WS_EX_NOREDIRECTIONBITMAP` | 顶层窗口扩展样式：不重定向位图，配合 DComp 直挂视觉 | `CreateWindowExW` `dwExStyle` | 已文档化 | 透明合成窗口基础样式；与 DComp 容器配套 |
| `DCompositionCreateDevice3` | 创建 DComp 设备（绑定渲染设备） | 渲染设备接口、`IID_IDCompositionDevice3`、设备输出 | 已文档化 | 设备归属 render 线程（§4.1） |
| `IDCompositionDevice` | DComp 设备：创建视觉、提交帧 | `CreateVisual`、`Commit` | 已文档化 | 视觉树提交入口 |
| `IDCompositionVisual` | 视觉节点：挂载父级、设置裁剪/内容/z 序 | `SetParent`、`SetContent`、`SetZIndex`、`SetClip` | 已文档化 | 对应 z-band 容器与子视觉（§4.6.4） |
| `IDCompositionEffect` | DComp 效果对象（效果链） | 效果参数接口 | 已文档化 | 材质/效果链归属 render 线程 |

### B.2 D3D11 与 DXGI

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `D3D11CreateDevice` | 创建 D3D11 设备与上下文 | 驱动类型 `D3D_DRIVER_TYPE_HARDWARE`、特性等级、`D3D11_CREATE_DEVICE_FLAG` | 已文档化 | 设备归属 render 线程 |
| `IDXGISwapChain` | 交换链 present | `DXGI_SWAP_EFFECT_FLIP_DISCARD` / `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` | 已文档化 | FLIP 系列模型；具体选用 `TODO(待验证)` |

### B.3 DWM、壁纸与夜灯

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `DwmSetWindowAttribute` | DWM 窗口属性 | `DWMWA_SYSTEMBACKDROP_TYPE`、`DWMWA_USE_IMMERSIVE_DARK_MODE`、`DWMWA_WINDOW_CORNER_PREFERENCE` | 已文档化 | Tier A 属性染色走本接口；属性值枚举编号以 SDK 为准 |
| `DwmRegisterThumbnail` | 注册 DWM 缩略图（Tier C 覆盖层代理用） | 目标窗口、源窗口、缩略图矩形 | 已文档化 | 标题栏 Tier C 几何 + 缩略图重画 |
| `IDesktopWallpaper` | 壁纸最终落盘 | `SetWallpaper`（显示器 id、路径） | 已文档化 | 壁纸表面 2.5 s 淡入结束后一次性调用 |
| `SetDeviceGammaRamp` | 显示器色温/伽马 ramp | 设备 DC、256 项 ramp 表 | 已文档化 | 夜灯 6500K→3400K ramp 落盘；是否为最佳色温接口 `TODO(待验证)` |

### B.4 AppBar 与热键

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `SHAppBarMessage` | AppBar 注册/位置/移除 | `ABM_NEW`、`ABM_SETPOS`、`ABM_REMOVE`；`APPBARDATA`、`uCallbackMessage = WM_ISLE_APPBAR` | 已文档化 | 150 ms 节流合并 `ABM_SETPOS` |
| `RegisterHotKey` | 全局热键注册 | `hWnd`、`id`、修饰键 `MOD_ALT/MOD_WIN/MOD_CONTROL`、虚拟键码 | 已文档化 | 唯一注册者为 `isled` 主线程 |
| `SetWindowsHookExW` | 低级键盘钩子 | `WH_KEYBOARD_LL`、回调、模块句柄、线程 id 0 | 已文档化 | 唯一持有；回调预算 ≤ 2 ms |
| `UnhookWindowsHookEx` | 摘除钩子 | 钩子句柄 | 已文档化 | 退出/重挂时调用 |

### B.5 台账、会话、进程与显示器

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `GetProcessTimes` | 取进程创建时间（身份五项之二） | `hProcess`、`CreationTime` | 已文档化 | 与 PID 复用判定配合 |
| `MoveFileExW` | 台账原子替换 | `MOVEFILE_REPLACE_EXISTING \| MOVEFILE_WRITE_THROUGH` | 已文档化 | `.tmp` → 正式文件 |
| `FlushFileBuffers` | 台账刷盘 | 文件句柄 | 已文档化 | 原子写协议第二步 |
| `WTSQuerySessionInformation` | 取会话 id | 会话类信息 `WTS_SESSION_INFO` | 已文档化 | 台账文件名 `<session>` 来源 |
| `MonitorFromWindow` | 取窗口所在显示器 | `MONITOR_DEFAULTTONEAREST` | 已文档化 | AppBar/多显示器归属 |
| `GetDpiForWindow` | 取窗口 DPI 缩放因子 | `HWND` | 已文档化 | 物理像素与 DPI 换算 |

### B.6 未文档化 API（兜底，受限使用）

| API | 用途 | 关键参数/标志 | 风险 | 备注 |
| --- | --- | --- | --- | --- |
| `SetWindowCompositionAttribute` | 窗口属性合成（亚克力/阴影等内部属性） | 窗口句柄、属性结构体 | **未文档化** | 仅 Tier C 兜底路径使用；`TODO(待验证)`；默认路径不依赖；随系统版本变化需复测 |

> 除上表外，任何未在公开 SDK 文档中列明的窗口合成接口，均不得进入默认实现；如需使用，先在 ADR 中登记风险并标注 `TODO(待验证)`。

