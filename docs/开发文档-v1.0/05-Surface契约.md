> 归属：《桌面美化套件（IsleDesk）开发文档 v1.0》（定稿 v1.0 按章拆分，正文未作改动）

## 5 Surface 契约

> 本章定义内核内全部表面（Dock、顶栏、岛、台前调度、壁纸、夜灯、标题栏）与内核之间的契约。契约成员名字逐字固定：`reserve` / `apply` / `hit_rects` / `health` / `edge_claims` / `z_band` / `focus_targets` / `on_window_event` / `park_intent`（前四个为"四方法"，后五个为"五属性/回调"，合称契约八项）。分组、卡片、叠层数、动画参数等产品 UX 不进契约（§5.5）。

### 5.1 契约八项总览

| 成员 | 语义 | 调用频率 | 谁调用 | 失败后果 |
| --- | --- | --- | --- | --- |
| `reserve` | 申请席位：声明边缘、叠层带、焦点策略、几何预算；仲裁返回 Accepted / Rejected / Degraded | 表面装配时一次；席位变更时再次调用 | 内核仲裁器 ↔ 表面 | `Rejected` 不进入合成；`Degraded` 按降级席位挂载 |
| `apply` | 应用已批准席位：提交几何、层级、命中测试；render 线程据此挂载 DComp 视觉 | 每次席位/几何变更 | 表面 → 内核 → render 线程 | 失败转 `Failed`（§5.7） |
| `hit_rects` | 返回当前命中测试矩形列表；坐标系为每显示器物理像素，附 DPI 缩放因子 | 每次命中测试与仲裁刷新时 | 内核命中测试层 → 表面 | 空列表视为不拦截点击；矩形非法按 `InvalidGeometry` |
| `health` | 上报健康状态 `Health{state, detail}` | 周期上报 + 状态变化即时上报 | 表面 → 内核监控 | `Failed` 触发 §5.7 降级矩阵 |
| `edge_claims` | 边缘席位声明（边、优先级、期望矩形）的只读快照 | reserve / 席位变更时 | 内核 appbar-arbiter 读取 | 冲突按 §5.4 仲裁；落选降 `Floating` |
| `z_band` | 叠层带声明（Z0–Z6） | reserve 时 | 内核 z-band 仲裁读取 | 越权即 `Rejected` |
| `focus_targets` | 焦点行为声明：是否允许/抢占焦点 | reserve 时 | 内核焦点仲裁读取 | 禁止抢焦点的表面违规声明 `StealFocus` 即 `Rejected` |
| `on_window_event` | 窗口事件派发回调：创建/销毁/几何变化/激活/topmost 变化等 | 事件到达时，按 §5.4 顺序派发 | 内核事件分发 → 表面 | 回调失败计入表面健康；队列满按背压策略丢弃 |
| `park_intent` | 停放意图：`Parked/Restoring/Restored/Stale`；供台账与回放使用 | 停放/找回/恢复时 | 内核 journal ↔ 表面 | 意图不一致按 `Stale` 处理；回放幂等 |

### 5.2 Rust trait 定义

```rust
use windows::core::Error;
use windows::Win32::Foundation::{RECT, HWND};
use chrono::{DateTime, Utc};

/// Surface 契约（§5.2）。实现者为内核内的表面实现；设置台不实现本 trait。
#[non_exhaustive]
pub trait Surface: Send + Sync {
    /// 申请席位：返回 Accepted / Rejected{cause} / Degraded
    fn reserve(&self, req: &ReserveRequest) -> Result<ReserveOutcome, SurfaceError>;

    /// 应用已批准的席位：提交几何、层级、命中测试
    fn apply(&self, plan: &AppliedPlan) -> Result<(), SurfaceError>;

    /// 当前命中测试矩形列表（每显示器物理像素，含 DPI 缩放因子）
    fn hit_rects(&self) -> &[HitRect];

    /// 健康上报
    fn health(&self) -> Health;

    /// 边缘席位声明（只读快照）
    fn edge_claims(&self) -> &[EdgeClaim];

    /// 叠层带声明
    fn z_band(&self) -> ZBand;

    /// 焦点行为声明
    fn focus_targets(&self) -> FocusPolicy;

    /// 窗口事件派发回调
    fn on_window_event(&self, ev: &WindowEvent) -> Result<(), SurfaceError>;

    /// 停放意图
    fn park_intent(&self) -> ParkIntent;
}

/// reserve 裁决结果
#[non_exhaustive]
pub enum ReserveOutcome {
    Accepted { plan: AppliedPlan },
    Rejected { cause: RejectCause },
    Degraded { plan: AppliedPlan, reason: DegradeReason },
}

#[non_exhaustive]
pub enum RejectCause {
    BandOverreach,
    FocusViolation,
    EdgeConflict,
    BlacklistedKey,
    InvalidGeometry,
    ContractViolation,
    Other(String),
}

#[non_exhaustive]
pub enum DegradeReason {
    LowerPriority,
    SecondaryMonitor,
    ResourcePressure,
    Other(String),
}

/// 命中测试矩形：坐标系为每显示器物理像素
#[non_exhaustive]
pub struct HitRect {
    pub surface_id: SurfaceId,
    pub monitor_id: u32,
    pub rect: RECT,
    /// 该显示器 DPI 缩放因子（如 1.0 / 1.25 / 1.5 / 2.0）
    pub dpi_scale: f32,
}

/// 健康状态
#[non_exhaustive]
pub struct Health {
    pub state: HealthState,
    pub detail: String,
}

#[non_exhaustive]
pub enum HealthState {
    Healthy,
    Degraded,
    Failed,
}

#[non_exhaustive]
pub struct EdgeClaim {
    pub edge: AppBarEdge,
    pub priority: u8,
    pub rect: RECT,
}

#[non_exhaustive]
pub enum FocusPolicy {
    NeverFocus,
    CanFocus,
    StealFocus,
}

#[non_exhaustive]
pub enum ParkIntent {
    Parked,
    Restoring,
    Restored,
    Stale,
}

#[non_exhaustive]
pub struct ReserveRequest {
    pub surface_id: SurfaceId,
    pub edge_claims: Vec<EdgeClaim>,
    pub z_band: ZBand,
    pub focus: FocusPolicy,
    pub bounds: RECT,
}

#[non_exhaustive]
pub struct AppliedPlan {
    pub surface_id: SurfaceId,
    pub edge: AppBarEdge,
    pub z_band: ZBand,
    pub focus: FocusPolicy,
    pub rect: RECT,
}

#[non_exhaustive]
pub struct WindowEvent {
    pub hwnd: HWND,
    pub kind: WindowEventKind,
    pub rect: Option<RECT>,
    pub timestamp: DateTime<Utc>,
}

#[non_exhaustive]
pub enum WindowEventKind {
    Created,
    Destroyed,
    Moved,
    Sized,
    Activated,
    Deactivated,
    TopmostChanged,
}

/// 契约错误类型
#[non_exhaustive]
pub enum SurfaceError {
    Io(Error),
    InvalidGeometry,
    ContractViolation,
    Timeout,
    Disposed,
    Other(String),
}

#[non_exhaustive]
pub struct SurfaceId(pub u64);

#[non_exhaustive]
pub enum ZBand {
    Z0, Z1, Z2, Z3, Z4, Z5, Z6,
}
```

> 坐标系约定：`hit_rects` 与 `bounds`/`rect` 一律使用每显示器物理像素；`dpi_scale` 随矩形一并上报，供仲裁与多显示器对齐换算。逻辑像素换算由表面实现内部完成，不进契约。

### 5.3 生命周期状态机

| 状态 | 含义 |
| --- | --- |
| `Created` | 表面实例已构造，尚未申请席位 |
| `Reserved` | `reserve` 返回 Accepted / Degraded，席位已批准，未提交几何 |
| `Applied` | `apply` 成功，表面已挂载 DComp 树并可命中测试 |
| `Suspended` | 临时挂起：席位保留但几何/命中测试暂停（如显示器移除、低功耗、仲裁降级观察期） |
| `Failed` | 健康上报 `Failed` 或致命错误；不再参与合成 |
| `Disposed` | 资源已释放，实例不再可用 |

**允许的转移**

| 从 | 到 | 触发条件 | 约束 |
| --- | --- | --- | --- |
| `Created` | `Reserved` | `reserve` 返回 Accepted / Degraded | 仅在 reserve 成功后进入 |
| `Created` | `Disposed` | 构造后放弃装配 | 释放已分配资源 |
| `Reserved` | `Applied` | `apply` 成功 | 席位与几何与 `AppliedPlan` 一致 |
| `Reserved` | `Created` | reserve 被拒 / 撤销申请 | 归还席位 |
| `Reserved` | `Suspended` | 仲裁降级观察 / 资源压力 | 席位挂起不释放 |
| `Applied` | `Suspended` | 显示器移除、低功耗、临时挂起 | 命中测试暂停，席位保留 |
| `Suspended` | `Applied` | 条件恢复，重新 `apply` | 几何按当前显示器重算 |
| `Applied` | `Failed` | `health = Failed` / 致命错误 | 立即从 DComp 树摘除 |
| `Suspended` | `Failed` | 挂起期间进入致命错误 | 摘除席位 |
| `Reserved` | `Failed` | 席位阶段致命错误 | 归还席位 |
| `Failed` | `Disposed` | 回收流程完成 | 释放设备资源与台账关联 |
| 任意状态 | `Disposed` | 显式释放 / 进程退出 | 关闭顺序见 §4.1.4 |

**禁止转移**

| 转移 | 原因 |
| --- | --- |
| `Failed` → `Applied` | 失败表面不复活；需重新装配新实例 |
| `Disposed` → 任意状态 | 已释放实例不可复用 |
| `Suspended` → `Reserved` | 挂起不回退到未批准席位；恢复走 `Applied` |

### 5.4 仲裁规则

#### 5.4.1 `edge_claims` 冲突

| 项 | 规则 |
| --- | --- |
| 仲裁归属 | 冲突一律提交 appbar-arbiter（§4.4） |
| 裁决依据 | 优先级 4 > 3 > 2 > 1；同优先级先到先得 |
| 落选动作 | 降级 `Floating`，不注册 AppBar、不改工作区 |
| 通知 | 裁决结果回写表面 `health.detail` 与事件推送 |

#### 5.4.2 `z_band` 冲突

| 项 | 规则 |
| --- | --- |
| 带间 | 按 Z0→Z6 层序；越权在 reserve 阶段 `Rejected` |
| 带内 | 按 `z_order: u16` 排序；重复值按注册时序 |
| 临时浮层 | Z5 不抢占 Z0–Z4 既有席位；Z6 正式版不启用 |

#### 5.4.3 `focus_targets` 冲突

| 策略 | 含义 | 允许范围 |
| --- | --- | --- |
| `NeverFocus` | 不接收焦点 | 装饰性/背景表面 |
| `CanFocus` | 被用户交互时可获得焦点 | 可交互表面 |
| `StealFocus` | 主动抢占焦点 | 仅明确需要的前台场景（清单 `TODO(待验证)`） |

| 表面 | 强制焦点策略 |
| --- | --- |
| Dock | `NeverFocus` |
| 顶栏（TopBar） | `NeverFocus` |
| 壁纸（Wallpaper） | `NeverFocus` |
| 夜灯（NightLight） | `NeverFocus` |

> 禁止抢焦点的表面清单见上表；其余表面的焦点策略在 reserve 阶段校验，违规声明 `StealFocus` 即 `Rejected`。

#### 5.4.4 `on_window_event` 派发顺序与背压

| 步骤 | 派发对象 | 说明 |
| --- | --- | --- |
| 1 | window-journal | 先落账/校验身份五项 |
| 2 | 仲裁层 | appbar-arbiter / z-band 据此更新席位 |
| 3 | 各表面 `on_window_event` | 按注册顺序派发；表面各自消费 |

| 背压项 | 规则 |
| --- | --- |
| 队列形态 | 每表面一条有界队列，容量 **64**（本文设计值） |
| 满员策略 | 满则丢弃最新事件并计数 `events_dropped`；不阻塞主线程 |
| 回调约束 | 回调内不做重 IO；长耗时处理转入表面自身工作线程 |
| 顺序保证 | 同一窗口的同类事件按到达顺序派发；跨窗口不保证顺序 |

#### 5.4.5 `park_intent` 幂等与超时

| 项 | 规则 |
| --- | --- |
| 幂等 | 同一记录重复恢复（`Restoring → Restored`）不产生副作用；重复停放不重复落账 |
| 超时 | `Restoring` 超过 **10 s**（本文设计值）未完成 → 标记 `Stale` |
| 一致性 | 表面实际状态与台账意图不一致时，以台账校验结果为准，置 `Stale` |
| 回放 | 回放派发 `Restoring`，成功后 `Restored`；失败/超时 `Stale` |

### 5.5 合规红线：产品 UX 不进契约

| 红线 | 说明 |
| --- | --- |
| 不进契约的内容 | 分组、卡片、叠层数、动画参数、圆角/间距/配色、表面内部布局等产品 UX 细节 |
| 契约边界 | 契约只暴露席位、几何预算、命中测试、健康、边缘、叠层带、焦点、事件、停放意图；视觉与交互由表面实现与风格包决定 |
| 变更原则 | 契约字段变更需升版本并走 §5.6 版本协商；UX 调整不改动契约 |

**反例表：被拒绝进契约的字段**

| 被拒字段/参数 | 类型 | 拒绝原因 |
| --- | --- | --- |
| 卡片分组数量 | 产品 UX | 形态设计，仲裁不需要 |
| 卡片圆角半径 | 材质/UX | 表面实现内部细节 |
| 动画时长与缓动曲线 | 动效参数 | 由表面与风格包决定；契约不约束帧节奏 |
| 同屏叠层视觉卡片数 | 产品 UX | 非席位仲裁需要 |
| 主题色值/配色 | 外观 | 归属 appearance-core 与风格包 |
| 表面内部布局间距 | UX | 命中测试只需 `hit_rects`，内部布局不暴露 |
| 卡片图标/文案 | 内容 | 表面资源，不进内核契约 |

### 5.6 IPC：设置台 ↔ 内核命名管道协议

#### 5.6.1 管道与连接

| 项 | 规则 |
| --- | --- |
| 管道名 | `\\.\pipe\isledesk-<sid>-v1`（`<sid>` 为对端用户 SID） |
| 进程边界 | `isle-settings`（Tauri v2）↔ `isled`；表面同进程不经本管道 |
| 连接模型 | 设置台作为客户端连接内核管道；内核为服务端；一对一连接 |

#### 5.6.2 消息信封

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `magic` | `u32` | 固定 `0x49534C44`（"ISLD"，本文设计值） |
| `version` | `u8` | 协议版本，`1`（本文设计值） |
| `seq` | `u32` | 请求序列号；响应/事件回带同一 `seq` |
| `type` | `u8` | `Request` / `Response` / `Event` |
| `len` | `u32` | payload 字节长度 |
| `payload` | 字节 | 消息体（JSON 或二进制 schema，schema 归属 `isle-ipc`） |
| `crc32` | `u32` | 覆盖头部 + payload 的 CRC32 |

#### 5.6.3 消息类别

| 类别 | 方向 | 说明 |
| --- | --- | --- |
| 请求-响应 | 设置台 → 内核；内核 → 设置台 | 配置下发、热键申请/释放、席位查询、健康查询；每请求对应一响应 |
| 事件推送 | 内核 → 设置台 | 外观事件、健康变化、席位裁决、台账恢复报告；不要求逐条响应 |

#### 5.6.4 版本协商与不兼容处理

| 项 | 规则 |
| --- | --- |
| 握手 | 连接建立后先交换版本号；双方比对 `version` |
| 兼容 | 主版本一致 → 协商通过 |
| 不兼容 | 版本不兼容 → 握手拒绝，关闭连接；对端记录 `protocol_mismatch` |
| 演进 | 向后兼容的字段新增走小版本；不兼容变更升主版本并保留过渡期 |

#### 5.6.5 鉴权

| 项 | 规则 |
| --- | --- |
| 用户同一性 | 校验连接对端与内核为同一用户 SID |
| 完整性级别 | 校验进程完整性级别（integrity level）；级别不符拒绝连接（具体查询接口 `TODO(待验证)`） |
| 拒绝动作 | 鉴权失败立即断开，不读取 payload |

#### 5.6.6 限流

| 项 | 规则 |
| --- | --- |
| 限流阈值 | 每秒 **200** 条消息（每条连接） |
| 超限动作 | 超出阈值断开当前连接，计数 `ipc_rate_limited` |
| 粒度 | 按连接计数；事件推送与请求合并计入同一限额 |

### 5.7 降级矩阵

#### 5.7.1 单表面失败行为

| 场景 | 系统整体行为 | 动作 |
| --- | --- | --- |
| 单表面 `health = Degraded` | 继续运行 | 保留席位；按 Degraded 方案挂载；`health.detail` 上报 |
| 单表面 `health = Failed` | 继续运行其余表面 | 关闭该表面：从 DComp 树摘除、归还席位、释放热键/边缘声明；台账标记 `Stale`；事件推送通知设置台 |
| 表面 `apply` 超时 | 该表面挂起 | 进入 `Suspended`；按待验证的重试策略重试（重试次数 `TODO(待验证)`）；仍失败转 `Failed` |
| 资源压力 | 非关键表面降载 | 按 z-band 从高到低评估挂起；壁纸/夜灯不参与降载 |

#### 5.7.2 安全模式

| 项 | 规则 |
| --- | --- |
| 进入条件 | **2 个**及以上表面 `Failed`（本文设计值），或关键合成（render/DComp）初始化失败 |
| 安全模式定义 | 只保留壁纸 + 夜灯；其余表面（Dock、顶栏、岛、Stage、标题栏）全部 `Disposed` |
| 席位状态 | 安全模式下仅 Z0 挂载；Z1–Z5 不注册 |
| 退出 | 设置台可手动退出安全模式；退出后按装配流程重建表面 |
| 上报 | 进入/退出安全模式均推送事件并写日志 |

#### 5.7.3 降级决策表

| 触发 | 判定依据 | 一级动作 | 二级动作 |
| --- | --- | --- | --- |
| 单表面 Failed | `health.state = Failed` | 关闭该表面 | 其余继续运行 |
| 多表面 Failed | ≥ 2 个 Failed（本文设计值） | 进入安全模式 | 仅保留壁纸 + 夜灯 |
| 合成设备失败 | render 设备初始化/提交失败 | 进入安全模式 | 必要时退出进程 |
| 全部表面不可用 | 安全模式下壁纸/夜灯亦 Failed | 保留内核空壳 | 写崩溃上报，等待看门狗拉起 |

### 5.8 可选扩展：`shape_mask`（逐像素覆盖率位图）

> 本节为**可选扩展项**，不改变 ADR-006「契约只含八项」的基线：八项（`reserve` / `apply` / `hit_rects` / `health` / `edge_claims` / `z_band` / `focus_targets` / `on_window_event` / `park_intent`）仍是必需项；`shape_mask` 缺省关闭，表面不提供时内核行为与未注册本扩展完全一致。

#### 5.8.1 定位与语义

| 项 | 规则 |
| --- | --- |
| 扩展性质 | 仅影响像素合成层的覆盖率，不进入仲裁、席位、命中测试与健康裁决的基线流程 |
| 职责划分 | 「哪些像素属于表面可见形状、覆盖率多少」由表面自己提供；内核与合成层不复算几何形状 |
| 入参 | `(w, h, radius, mix, scale)`：`w` / `h` 为位图宽高（物理像素），`radius` 为圆角半径，`mix ∈ [0,1]` 为胶囊态→展开态的插值（岛形变用），`scale` 为缩放因子 |
| 输出 | 逐像素覆盖率位图；覆盖率取值 `[0,1]`，由合成层按位图做像素级裁剪与混合 |
| 缓存键 | 缓存键即五元组 `(w, h, radius, mix, scale)`；键命中即复用既有位图 |
| 缓存内容 | 只重画几何、不保留内容：重绘时表面内容重新绘制，但覆盖率位图在五元组不变时可复用，不随内容一并重建 |

#### 5.8.2 约束与失败模式

| 项 | 约束 | 失败动作 |
| --- | --- | --- |
| 像素上限 | `w*h ≤ MaxPixels`；单维允许上限 **8192** | 越界一律拒绝并向上返回错误，不静默降级成矩形 |
| 有限性 | 全部入参必须 `isfinite`；不允许 `NaN`、`±∞` | 非有限值一律拒绝并向上返回错误，不静默降级成矩形 |
| 缺省行为 | 未提供 `shape_mask` 时，合成行为等价于「矩形 + 圆角」 | 不报错、不告警，按既有路径出图 |
| 错误传播 | 校验失败按 `SurfaceError::InvalidGeometry` 上报；健康计入当前表面 `health` | 不自动回退到另一种几何形状 |

#### 5.8.3 与既有八项的关系

| 关系项 | 规则 |
| --- | --- |
| 合成与命中分离 | `shape_mask` 只影响像素合成，不影响 hit-test 的最终裁决 |
| 权威来源 | `hit_rects` 仍是命中测试的唯一权威；两者覆盖范围不一致时，以 `hit_rects` 为准 |
| 不一致告警 | 覆盖率位图与 `hit_rects` 出现不一致时，记一次 `health` 告警（`Degraded`，`detail` 注明遮罩与命中矩形偏差），不摘除表面 |
| 不影响基线成员 | 扩展项不新增、不改写八项的语义、参数与失败后果 |

#### 5.8.4 基座方向（已被独立产品验证）

`WS_EX_NOREDIRECTIONBITMAP` + DirectComposition 视觉树 + 自绘圆角的表面基座方向，已被独立产品验证可行；桌面合成禁止用 WebView 承载，与 ADR-001 一致。

> 来源：§参考-Lume-Desktop-解剖.md 第 3.4/3.5 节。本节仅参考行为与算法参数，不复制其任何源码；涉及的 API 名称以 Microsoft Learn 公开文档为准。
