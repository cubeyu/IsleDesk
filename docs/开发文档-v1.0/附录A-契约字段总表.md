> 归属：《桌面美化套件（IsleDesk）开发文档 v1.0》（定稿 v1.0 按章拆分，正文未作改动）

## 附录 A 契约字段总表

> 口径说明：「进契约」指该字段属于 Surface 契约（§5）、模块间仲裁接口、台账/IPC 协议等跨边界稳定结构；「不进契约」指产品 UX、渲染内部或诊断细节，可随版本调整，不作为跨模块稳定接口。类型名与 §4、§5 保持一致；未在附录 D 中固化的具体整数位宽按本文设计值标注。

### A.1 Surface 契约结果与仲裁结构

| 来源章节 | 类型/结构体 | 字段 | 类型 | 单位/取值范围 | 谁写 | 谁读 | 是否进契约 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| §5.2 | `ReserveOutcome` | （变体 `Accepted`） | enum variant | — | 表面实现 | `isle-surface` 注册表 / appbar-arbiter | 进 | 席位与 z 带保留成功 |
| §5.2 | `ReserveOutcome` | （变体 `Rejected`） | enum variant | — | 表面实现 | 仲裁方 | 进 | 含 `cause` |
| §5.2 | `ReserveOutcome::Rejected` | `cause` | `RejectCause` | `EdgeBusy` / `ZBandConflict` / `FocusConflict` / `InvalidGeometry` | 仲裁方 | 表面实现 / 设置台 | 进 | 拒绝原因可回显 |
| §5.2 | `ReserveOutcome` | （变体 `Degraded`） | enum variant | — | 仲裁方 | 表面实现 | 进 | 冲突降级，如 Fixed → Floating |
| §5.2 | `SurfaceId` | `id` | u64（本文设计值） | 非零 | 注册表分配 | 全部跨边界调用方 | 进 | 表面唯一标识 |
| §4.6 / §5.4 | z-band | `z_band` | u8 | 0–60（Z0 0–9 … Z6 60） | 表面声明 | 注册表 / 渲染树 | 进 | 越权即 `Rejected` |
| §4.6 | z-band | `z_order` | u16 | 同带内排序 | 表面实现 | 渲染层 | 进 | 仅同带内有效 |
| §4.4 / §5.2 | `EdgeClaim` | `edge` | `Edge` | `Top` / `Bottom` / `Left` / `Right` | 表面实现 | appbar-arbiter | 进 | 四条边 |
| §4.4 | `EdgeClaim` | `priority` | u8 | 用户显式 4 > Dock 3 > 台前调度侧栏 2 > 顶栏 1 | 表面实现 | appbar-arbiter | 进 | 数值固定，不可被配置改 |
| §4.4 | `EdgeClaim` | `kind` | `SeatKind` | `Fixed` / `Floating` | 仲裁方 | 表面实现 | 进 | 低优先级降级为 Floating |
| §5.2 | `EdgeClaim` | `rect` | `Rect` | 每显示器物理像素 | 表面实现 | 仲裁方 / 渲染层 | 进 | 含 DPI 缩放口径 |
| §4.4 | `EdgeClaim` | `monitor_id` | u32 | 显示器枚举序号 | 表面实现 | 仲裁方 | 进 | 副屏只做 Floating |
| §5.2 | `HitRect` | `rect` | `Rect` | 物理像素 | 表面实现 | 输入派发层 | 进 | 命中矩形，按布局变化更新 |
| §5.2 | `HitRect` | `dpi_scale` | f32 | 该显示器缩放因子 | 表面实现 | 输入派发层 | 进 | 物理像素 ↔ DIP 换算 |
| §5.2 | `HitRect` | `target` | `HitTarget` | `Caption` / `ButtonMin` / `ButtonMax` / `ButtonClose` / `ProxyForward` / `PassThrough` | 表面实现 | 输入派发层 | 进 | Tier C 转发走 `ProxyForward` |
| §5.2 | `HitRect` | `surface_id` | `SurfaceId` | 非零 | 表面实现 | 输入派发层 | 进 | 命中归属 |
| §5.2 | `Health` | `state` | `HealthState` | `Healthy` / `Degraded` / `Failed` | 表面实现 | 注册表 / 设置台 | 进 | 健康快照 |
| §5.2 | `Health` | `detail` | `String` | 短文本，不含窗口标题 | 表面实现 | 设置台 / CLI | 进 | 脱敏后展示 |
| §5.2 | `Health` | `updated_at_ms` | u64 | Unix 毫秒 | 表面实现 | 设置台 | 进 | 快照时间戳 |
| §5.4 | `FocusPolicy` | `policy` | `FocusPolicy` | `NeverFocus` / `FocusableOnExpand` / `Stealable` | 表面声明 | 焦点仲裁 | 进 | Dock/顶栏/壁纸/夜灯必须 `NeverFocus` |
| §5.4 | `FocusPolicy` | `steal_allowed` | bool | `true` / `false` | 表面声明 | 焦点仲裁 | 进 | 是否允许抢焦点 |
| §4.3 / §5.2 | `ParkIntent` | `intent` | `ParkIntent` | `Parked` / `Restoring` / `Restored` / `Stale` | 表面 / 台账 | journal / 恢复流程 | 进 | 停放与找回状态 |
| §4.3 | `ParkIntent` | `restore_z` | u16 | 原 z 序 | journal | 恢复流程 | 进 | 按 z 序升序恢复 |
| §4.3 | `ParkIntent` | `reason` | `String` | 触发原因枚举文本 | 表面 / journal | 调试 / 回放 | 进 | 如 `session_end` |

### A.2 事件、台账与仲裁席位

| 来源章节 | 类型/结构体 | 字段 | 类型 | 单位/取值范围 | 谁写 | 谁读 | 是否进契约 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| §4.2 | `AppearanceEvent` | `luminance` | f32 | [0.0, 1.0] | isle-appearance | 全部表面 / 设置台 | 进 | 广播值为低通后 `L_out` |
| §4.2 | `AppearanceEvent` | `h_deg` | f32 | 太阳高度角，度 | isle-appearance | 表面 / 设置台 | 进 | 时间旅行预览时为手动 h |
| §4.2 | `AppearanceEvent` | `source` | `ClockSource` | `Real` / `Manual` | isle-appearance | 订阅方 | 进 | `Manual` 表示预览覆盖 |
| §4.2 | `AppearanceEvent` | `timestamp_ms` | u64 | Unix 毫秒 | isle-appearance | 订阅方 | 进 | 事件序时间戳 |
| §4.3 | `JournalRecord` | `pid` | u32 | 进程 ID | journal 采集 | 恢复校验 | 进 | 身份五项之一 |
| §4.3 | `JournalRecord` | `process_create_time` | `FileTime` | `GetProcessTimes` 创建时间 | journal 采集 | 恢复校验 | 进 | 身份五项之二 |
| §4.3 | `JournalRecord` | `exe_path` | `String` | 可执行文件规范全路径 | journal 采集 | 恢复校验 | 进 | 身份五项之三 |
| §4.3 | `JournalRecord` | `hwnd` | `HWND` | 窗口句柄 | journal 采集 | 恢复校验 | 进 | 身份五项之四 |
| §4.3 | `JournalRecord` | `class_name` | `String` | 窗口类名 | journal 采集 | 恢复校验 | 进 | 身份五项之五 |
| §4.3 | `JournalRecord` | `rect` | `Rect` | 原窗口几何，物理像素 | journal 采集 | 恢复流程 | 进 | 找回后还原位置 |
| §4.3 | `JournalRecord` | `monitor_id` | u32 | 显示器序号 | journal 采集 | 恢复流程 | 进 | 跨屏恢复依据 |
| §4.3 | `JournalRecord` | `z_order` | u16 | 原 z 序 | journal 采集 | 恢复流程 | 进 | 升序恢复 |
| §4.3 | `JournalRecord` | `topmost` | bool | `true` / `false` | journal 采集 | 恢复流程 | 进 | — |
| §4.3 | `JournalRecord` | `appbar_edge` | `Option<Edge>` | 四边之一或空 | journal 采集 | appbar-arbiter | 进 | 恢复席位依据 |
| §4.3 | `JournalRecord` | `park_intent` | `ParkIntent` | 见 A.1 | journal | 恢复流程 | 进 | — |
| §4.3 | `JournalRecord` | `recorded_at` | u64 | Unix 毫秒 | journal | 调试 / 回放 | 进 | 记录时间 |
| §4.3 | `JournalRecord` | `reason` | `String` | 如 `session_end` | journal | 调试 | 进 | 注销/关机刷盘标记 |
| §4.4 | `AppBarSeat` | `edge` | `Edge` | 四边之一 | appbar-arbiter | 仲裁内部 | 进 | 模块间仲裁契约 |
| §4.4 | `AppBarSeat` | `owner` | `SurfaceId` | 占位表面 | appbar-arbiter | 仲裁内部 | 进 | — |
| §4.4 | `AppBarSeat` | `kind` | `SeatKind` | `Fixed` / `Floating` | appbar-arbiter | 仲裁内部 | 进 | 每边最多 1 个 Fixed |
| §4.4 | `AppBarSeat` | `priority` | u8 | 4 / 3 / 2 / 1 | appbar-arbiter | 仲裁内部 | 进 | — |
| §4.4 | `AppBarSeat` | `reserved_rect` | `Rect` | 保留工作区矩形 | appbar-arbiter | 表面实现 | 进 | 150 ms 节流合并提交 |
| §4.4 | `AppBarSeat` | `registered` | bool | 是否已 `ABM_NEW` | appbar-arbiter | 看门狗代撤路径 | 进 | 崩溃后遗留注册清理 |
| §4.4 | `AppBarSeat` | `callback_msg` | `u32` | `WM_ISLE_APPBAR = WM_APP + 1` | appbar-arbiter | 窗口过程 | 进 | 自定义回调消息 ID |
| §4.5 | `HotkeyBinding` | `hotkey_id` | `HotkeyId(u32)` | broker 分配 | isle-hotkey | 申请方 / 设置台 | 进 | — |
| §4.5 | `HotkeyBinding` | `modifiers` | bit set | `Win` / `Ctrl` / `Alt` / `Shift` | 申请方 | broker | 进 | 系统键黑名单外 |
| §4.5 | `HotkeyBinding` | `key` | 虚拟键码 | Win32 VK 码 | 申请方 | broker | 进 | — |
| §4.5 | `HotkeyBinding` | `action` | `String` | 动作路由标识 | 申请方 | broker | 进 | 投递到对应表面 |
| §4.5 | `HotkeyBinding` | `owner` | `Option<SurfaceId>` | 表面或设置台 | 申请方 | broker | 进 | 释放时按归属注销 |
| §4.5 | `HotkeyBinding` | （错误分支）`AlreadyBound` | enum variant | 冲突返回 | broker | 申请方 / 设置台 | 进 | 冲突通知事件 `HotkeyConflict` |

### A.3 IPC 协议信封

| 来源章节 | 类型/结构体 | 字段 | 类型 | 单位/取值范围 | 谁写 | 谁读 | 是否进契约 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| §5.6 | 信封 `Envelope` | `magic` | `[u8; N]` | 固定魔数（长度 `TODO(待验证)`） | 发送方 | 接收方 | 进 | 不符即 `E_BAD_MAGIC` |
| §5.6 | 信封 `Envelope` | `version` | u16 | 协议版本 | 双方 | 双方 | 进 | 不兼容返回 `E_VERSION_MISMATCH` |
| §5.6 | 信封 `Envelope` | `seq` | u32 | 请求序号 | 发送方 | 接收方 | 进 | 请求-响应配对 |
| §5.6 | 信封 `Envelope` | `type` | `MessageType` | §7.5.2 消息表 | 发送方 | 接收方 | 进 | — |
| §5.6 | 信封 `Envelope` | `len` | u32 | 载荷字节数 | 发送方 | 接收方 | 进 | — |
| §5.6 | 信封 `Envelope` | `crc32` | u32 | 载荷 CRC32 | 发送方 | 接收方 | 进 | 不符即 `E_CRC` |
| §5.6 | 限流 | — | — | 每秒 200 条 | 内核服务端 | 设置台客户端 | 进 | 超限断开，客户端本地排队 |

### A.4 不进契约的字段（明确排除）

| 来源章节 | 类型/结构体 | 字段 | 类型 | 单位/取值范围 | 谁写 | 谁读 | 是否进契约 | 备注 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| §6.8 / §7.4.2 | DComp 材质参数 | `backdrop_blur_px` | f32 | 物理像素 | isle-render | 渲染内部 | 不进契约 | 设置台预览经 CSS 映射，见 §7.4.2 |
| §6.8 / §7.4.2 | DComp 材质参数 | `tint_rgba` | `[u8; 4]` | RGBA 0–255 | isle-render | 渲染内部 | 不进契约 | 同上 |
| §6.8 / §7.4.2 | DComp 材质参数 | `opacity` | f32 | [0.0, 1.0] | isle-render | 渲染内部 | 不进契约 | 同上 |
| §6.8 / §7.4.2 | DComp 材质参数 | `corner_radius_dip` | f32 | DIP | isle-render | 渲染内部 | 不进契约 | 同上 |
| §6.8 / §7.4.2 | DComp 材质参数 | `noise_amount` | f32 | [0.0, 1.0] | isle-render | 渲染内部 | 不进契约 | 像素方块风格对应量化纹理 |
| §6.8 / §7.4.2 | DComp 材质参数 | `stroke_px` | f32 | 物理像素 | isle-render | 渲染内部 | 不进契约 | 同上 |
| §6.4 / §7.2.5 | 分组参数 | `group_rule` | 枚举 | `by-process` / `by-monitor` / `manual` | stage / 用户配置 | stage 内部 | 不进契约 | 产品 UX，Surface 契约不暴露 |
| §6.4 | 卡片参数 | `card_size_dip` | u16 | DIP | stage 渲染 | stage 内部 | 不进契约 | 最小卡片/完整卡片尺寸 |
| §6.4 | 卡片参数 | `thumbnail_scale` | f32 | [0.0, 1.0] | stage 渲染 | stage 内部 | 不进契约 | 缩略图倍率 |
| §7.2.5 | 卡片参数 | `card_limit` | u16 | [1, 64] | 用户配置 | stage 内部 | 不进契约 | 单组上限，可随 UX 调整 |
| §6.4b | 动画参数 | `animation_duration_ms` | u32 | 毫秒 | isle-render / stage | 渲染内部 | 不进契约 | 飞入飞出时长 |
| §6.4b | 动画参数 | `easing` | 枚举 | 缓动曲线类型 | isle-render | 渲染内部 | 不进契约 | 如 easeInOutCubic，内部枚举 |
| §6.4b | 动画参数 | `stagger_ms` | u32 | 批量错峰毫秒 | stage 渲染 | 渲染内部 | 不进契约 | 卡片批量入场错峰 |
| §6 / §4.6 | 叠层数 | 表面内部视觉层数 | u8 | 表面自管 | 表面实现 | 渲染内部 | 不进契约 | 跨表面只用 z-band + z_order |
| §5.2 | 诊断内部指标 | `working_set_bytes` / 句柄数 / GDI 对象数 | u64 / u32 | 字节 / 个数 | 采集脚本 | CLI / 设置台诊断页 | 不进契约 | 性能观测用，不进表面接口 |

### A.5 排除反例对照

| 被排除项 | 排除理由 | 若未来要跨边界暴露 |
| --- | --- | --- |
| 材质模糊半径 / 着色 / 圆角 | 属渲染内部实现，随风格与硬件能力调整 | 经设置台参数映射表（§7.4.2）以风格枚举间接传递 |
| 分组规则 / 卡片尺寸 / 缩略图倍率 | 产品 UX，P4a/P4b 之间允许变化 | 先在 `isle-stage` 内部稳定，再评估是否进配置 schema |
| 动画时长 / 缓动 / 错峰 | 动效细节，受帧率与性能预算约束 | 归入 §6.8 材质与动效规范，不进 Surface trait |
| 表面内部叠层数 | 跨表面仲裁只认 z-band + z_order | 不开放 |
| 工作集 / 句柄 / GDI 诊断计数 | 观测指标，随采集口径变化 | 走 `DiagDump` 诊断通道，不进契约结构 |

