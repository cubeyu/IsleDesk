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

### B.7 DirectComposition 细化、无重定向位图组合与桌面捕获

> 本节为基座合成与玻璃背景采样的补充 API；条目均为已文档化接口，参数编号以 SDK 与 Microsoft Learn 公开文档为准。

#### B.7.1 DirectComposition 设备、目标与视觉提交

| API | 用途 | 约束 | 失败模式 |
| --- | --- | --- | --- |
| `DCompositionCreateDevice` | 创建 DComp 设备并绑定渲染设备 | 设备归属 render 线程；先绑定 D3D11 设备再创建设备；设备引用计数随表面释放 | 设备创建失败即中止该表面合成，按 §5.7 降级；不静默换用 GDI 绘制路径 |
| `IDCompositionDevice::CreateTargetForHwnd` | 将 DComp 视觉树绑定到目标顶层窗口句柄 | 每个 HWND 对应一个合成目标；HWND 须为已创建的顶层窗口；目标窗口与设备线程归属一致 | 绑定失败按 `apply` 失败处理，表面进入 `Suspended`；不挂空视觉树 |
| `IDCompositionDevice::CreateVisual` | 创建视觉节点并挂入视觉树 | 视觉由所属设备创建；未绑定内容的视觉为空节点，不产生像素 | 创建失败计健康告警；不向树中插入未初始化视觉 |
| `IDCompositionVisual::SetContent` | 为视觉节点绑定位图、交换链或纹理内容 | 内容接口须与设备兼容；换绑前确认旧内容释放；坐标与缩放按物理像素 | 绑定失败保留上一帧内容并记 `health` 告警；不显示黑帧 |
| `IDCompositionDevice::Commit` | 提交整棵视觉树的帧变更 | 一次 `Commit` 对应一帧；提交前几何与内容变更必须就位；提交后不回改本帧节点 | 提交失败 render 线程记录错误，表面转 `Suspended`；连续失败触发安全模式 |

#### B.7.2 无重定向位图与扩展样式组合取舍

| API / 样式 | 用途 | 约束 | 失败模式 |
| --- | --- | --- | --- |
| `WS_EX_NOREDIRECTIONBITMAP` | 顶层窗口不分配重定向位图，由 DComp 直挂视觉 | 与 DComp 容器配套；禁止同时走分层窗口位图绘制路径 | 样式与绘制路径不匹配时画面不显示，按配置错误回查；不静默降级为普通分层窗口 |
| `WS_EX_LAYERED` | 分层窗口透明度与位图更新 | 与 `WS_EX_NOREDIRECTIONBITMAP` 不在同一条绘制路径混用；选分层窗口路径即走分层窗口更新，不挂 DComp 视觉树 | 两者混用导致合成结果不确定，视为配置错误，拒绝启动该表面 |
| `WS_EX_TOOLWINDOW` | 工具窗口样式，不出现在任务栏与切换列表 | 与无重定向位图路径兼容；用于 Dock、顶栏、岛等装饰性表面 | 误用于可前台交互表面时，在 reserve 阶段校验焦点策略 |
| `WS_EX_NOACTIVATE` | 禁止窗口被点击激活 | 配合 `NeverFocus` 表面使用；不抢焦点、不触发激活事件 | 与 `CanFocus` / `StealFocus` 策略冲突时 reserve `Rejected` |

> 组合取舍：`WS_EX_NOREDIRECTIONBITMAP` + DirectComposition 为默认基座路径；`WS_EX_LAYERED` 仅作为不使用 DComp 时的备选路径，两条路径不得混用同一条绘制流程。

#### B.7.3 桌面捕获（玻璃背景采样）

| API | 用途 | 约束 | 失败模式 |
| --- | --- | --- | --- |
| `GraphicsCaptureSession.IsSupported` | 判断当前系统是否支持屏幕捕获 | 启动捕获前先查询；不支持时不创建帧池与会话 | 不支持则玻璃背景回退为纯色或材质兜底，不报错崩溃 |
| `Direct3D11CaptureFramePool.Create` / `CreateFreeThreaded` | 创建帧池并分配可着色捕获帧 | 绑定 D3D11 设备；`CreateFreeThreaded` 供非事件线程场景；帧池按捕获项创建；帧数按性能预算上限 | 帧池创建失败不启动会话；设备不兼容时降级为无玻璃背景 |
| `GraphicsCaptureItem` / `CreateForWindow` / `CreateForMonitor` | 创建捕获目标（指定窗口或显示器） | 窗口目标须仍存活；显示器目标按显示器句柄；捕获项生命周期与会话绑定 | 目标窗口关闭或显示器移除即停止会话、回收帧池，并记健康事件 |
| `GraphicsCaptureSession.StartCapture` | 启动捕获帧投递 | 帧池与捕获项就位后再启动；启动前设置光标捕获开关 | 启动失败释放会话与帧池；权限不足走降级路径 |
| `Direct3D11CaptureFrame::Surface` | 取当前帧表面纹理，喂给 D3D11 着色器做背景采样 | 帧表面仅在帧回调有效期内有效；跨帧引用需拷贝；DRM 保护内容按降级策略处理 | 取表面失败跳过该帧，不渲染残影 |
| `GraphicsCaptureSession.IsCursorCaptureEnabled` | 开关光标是否进入捕获帧 | 玻璃背景默认关闭光标捕获；仅明确需要时开启 | 属性设置失败不影响会话本身，记健康告警 |

#### B.7.4 模糊背景兜底

| API | 用途 | 约束 | 失败模式 |
| --- | --- | --- | --- |
| `DwmEnableBlurBehindWindow` | DWM 窗口背景模糊 | **不作为玻璃背景来源**，不承担真实折射与背景色采样；仅在桌面捕获不可用或权限受限时做兜底模糊 | 兜底路径下模糊效果受限，材质须标注为降级态 |
