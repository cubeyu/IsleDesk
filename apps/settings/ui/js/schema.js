/* ============================================================================
 * 设置台字段 schema —— 严格对齐开发文档 §7.2.1–7.2.10。
 * 字段、类型、默认值、取值范围、生效方式、config key 一律以 §7 为准，不自创。
 * effect: '即时' | '重启内核' | '—'
 * ========================================================================== */

"use strict";

/* 内置默认值（§7.2 各表「默认值」列；lat/lon 未设置为 null） */
const DEFAULT_CONFIG = {
  appearance: {
    location_mode: "manual",
    lat: null,
    lon: null,
    manual_time: "",
    sample_period_s: 10,
    light_filter_tau_s: 60,
    emit_delta: 0.002,
    time_travel: { enabled: false, h_deg: 0.0 },
  },
  dock: {
    enabled: true,
    position: "bottom",
    auto_hide: false,
    icon_size_dip: 40,
    magnify_max: 1.5,
    show_running_indicator: true,
    edge_priority: 3,
  },
  topbar: {
    enabled: true,
    height_dip: 36,
    auto_hide_fullscreen: true,
    fullscreen_debounce_ms: 800,
    edge_priority: 1,
  },
  island: {
    enabled: true,
    position: "top-center",
    focus_policy: "NeverFocus",
    allow_media: true,
  },
  stage: {
    enabled: true,
    render_mode: "full",
    card_limit: 12,
    group_rule: "by-monitor",
    edge_priority: 2,
  },
  wallpaper: {
    mode: "image",
    image_path: "",
    crossfade_s: 2.5,
    monitor_policy: "primary",
    max_decode_px: 4096,
  },
  nightlight: {
    enabled: false,
    k_max: 6500,
    k_min: 3400,
    ramp_min: 20,
    follow_luminance: true,
  },
  titlebar: {
    tier: "A",
    tier_c_proxy_limit: 6,
    overrides: {},
    overrides_inherit: true,
  },
  hotkeys: {
    bindings: {
      // §4.5.5 默认热键表
      "toggle-dock": { modifiers: ["Alt", "Win"], key: "KeyD", label: "Alt+Win+D" },
      "toggle-topbar": { modifiers: ["Alt", "Win"], key: "KeyT", label: "Alt+Win+T" },
      "toggle-stage": { modifiers: ["Alt", "Win"], key: "KeyS", label: "Alt+Win+S" },
      "toggle-nightlight": { modifiers: ["Alt", "Win"], key: "KeyN", label: "Alt+Win+N" },
      "toggle-island": { modifiers: ["Alt", "Win"], key: "KeyI", label: "Alt+Win+I" },
    },
  },
  advanced: {
    autostart: true,
    watchdog_heartbeat_s: 3,
    watchdog_dead_s: 15,
    hook_budget_ms: 2,
    safe_mode: false,
    log_retention_count: 5,
    log_max_size_mb: 10,
    diag_enabled: false,
    telemetry: false,
  },
};

/* §4.5.6 系统键黑名单 */
const HOTKEY_BLACKLIST = [
  { modifiers: ["Win"], key: "Space", label: "Win+Space" },
  { modifiers: ["Alt"], key: "Tab", label: "Alt+Tab" },
  { modifiers: ["Ctrl", "Alt"], key: "Del", label: "Ctrl+Alt+Del" },
];

/* 十一页：顺序与命名严格按 §7.2 信息架构表 */
const PAGES = [
  {
    id: "appearance",
    nav: "外观",
    section: "[appearance]",
    docRef: "§7.2.1",
    desc: "位置来源、经纬度、手动时钟、采样与滤波、时间旅行预览。",
    groups: [
      {
        title: "位置与时钟",
        fields: [
          {
            key: "appearance.location_mode",
            label: "位置来源",
            desc: "手动经纬度；auto 走 Windows 定位 API（TODO(待验证)）。",
            type: "enum",
            options: [
              { value: "manual", label: "手动经纬度" },
              { value: "auto", label: "系统定位（待验证）" },
            ],
            effect: "即时",
          },
          {
            key: "appearance.lat",
            label: "纬度 lat",
            desc: "未设置时按日间模式运行且不联动日落；manual 模式下必须提供合法经纬度。",
            type: "number",
            min: -90.0,
            max: 90.0,
            step: 0.01,
            unit: "°",
            effect: "即时",
            allowEmpty: true,
          },
          {
            key: "appearance.lon",
            label: "经度 lon",
            desc: "取值范围 [-180.0, 180.0]。",
            type: "number",
            min: -180.0,
            max: 180.0,
            step: 0.01,
            unit: "°",
            effect: "即时",
            allowEmpty: true,
          },
          {
            key: "appearance.manual_time",
            label: "手动时钟",
            desc: "RFC3339 时间串；留空使用系统时钟。",
            type: "string",
            placeholder: "YYYY-MM-DDTHH:mm:ss+08:00",
            effect: "即时",
            allowEmpty: true,
          },
        ],
      },
      {
        title: "采样与滤波",
        fields: [
          {
            key: "appearance.sample_period_s",
            label: "采样周期",
            desc: "外观内核采样间隔。",
            type: "number",
            min: 1,
            max: 300,
            step: 1,
            unit: "s",
            effect: "重启内核",
          },
          {
            key: "appearance.light_filter_tau_s",
            label: "低通时间常数 τ",
            desc: "一阶 IIR 滤波时间常数。",
            type: "number",
            min: 1,
            max: 600,
            step: 1,
            unit: "s",
            effect: "重启内核",
          },
          {
            key: "appearance.emit_delta",
            label: "事件抑制阈值",
            desc: "亮度变化小于该值不广播事件。",
            type: "number",
            min: 0.0,
            max: 0.05,
            step: 0.001,
            effect: "重启内核",
          },
        ],
      },
      {
        title: "时间旅行预览",
        fields: [
          {
            key: "appearance.time_travel.enabled",
            label: "启用时间旅行",
            desc: "预览期间全部写操作 dry-run：不落壁纸、不切主题、不改色温。",
            type: "bool",
            effect: "即时",
            dryRun: true,
          },
          {
            key: "appearance.time_travel.h_deg",
            label: "预览太阳高度角 h",
            desc: "范围 [-18.0, +18.0]，UI 10 档；拖动时间轴在 WebView 内预演全天外观曲线。",
            type: "number",
            min: -18.0,
            max: 18.0,
            step: 0.1,
            unit: "°",
            effect: "即时",
            dryRun: true,
            special: "time-travel",
          },
        ],
      },
    ],
  },
  {
    id: "dock",
    nav: "Dock",
    section: "[dock]",
    docRef: "§7.2.2",
    desc: "开关、位置、自动隐藏、图标尺寸与运行指示。",
    groups: [
      {
        title: "Dock 表面",
        fields: [
          { key: "dock.enabled", label: "启用 Dock", desc: "关闭后 Dock 表面不挂载。", type: "bool", effect: "即时" },
          {
            key: "dock.position",
            label: "停靠位置",
            desc: "沿屏幕边缘吸附；席位经 appbar-arbiter 仲裁。",
            type: "enum",
            options: [
              { value: "bottom", label: "底部" },
              { value: "left", label: "左侧" },
              { value: "right", label: "右侧" },
            ],
            effect: "即时",
          },
          { key: "dock.auto_hide", label: "自动隐藏", desc: "空闲时贴缘隐藏，悬停恢复。", type: "bool", effect: "即时" },
          {
            key: "dock.icon_size_dip",
            label: "图标尺寸",
            desc: "未悬停态基础图标尺寸。",
            type: "number",
            min: 36,
            max: 96,
            step: 1,
            unit: "DIP",
            effect: "即时",
          },
          {
            key: "dock.magnify_max",
            label: "悬停最大倍率",
            desc: "鱼眼放大上限，相对基础尺寸。",
            type: "number",
            min: 1.0,
            max: 2.0,
            step: 0.1,
            unit: "×",
            effect: "即时",
          },
          { key: "dock.show_running_indicator", label: "运行中指示点", desc: "运行应用图标靠边缘一侧显示指示点。", type: "bool", effect: "即时" },
          {
            key: "dock.edge_priority",
            label: "AppBar 优先级",
            desc: "固定席位优先级，不可改。",
            type: "readonly",
            fixed: true,
            effect: "—",
          },
        ],
      },
    ],
  },
  {
    id: "topbar",
    nav: "顶栏",
    section: "[topbar]",
    docRef: "§7.2.3",
    desc: "开关、高度、全屏自动隐藏。",
    groups: [
      {
        title: "顶栏表面",
        fields: [
          { key: "topbar.enabled", label: "启用顶栏", desc: "关闭后顶栏表面不挂载。", type: "bool", effect: "即时" },
          {
            key: "topbar.height_dip",
            label: "高度",
            desc: "通栏条垂直高度。",
            type: "number",
            min: 32,
            max: 44,
            step: 1,
            unit: "DIP",
            effect: "即时",
          },
          { key: "topbar.auto_hide_fullscreen", label: "全屏自动隐藏", desc: "前台窗口全屏时隐藏顶栏。", type: "bool", effect: "即时" },
          {
            key: "topbar.fullscreen_debounce_ms",
            label: "全屏判定去抖",
            desc: "全屏状态判定防抖时长。",
            type: "number",
            min: 200,
            max: 3000,
            step: 50,
            unit: "ms",
            effect: "重启内核",
          },
          {
            key: "topbar.edge_priority",
            label: "AppBar 优先级",
            desc: "固定席位优先级，不可改。",
            type: "readonly",
            fixed: true,
            effect: "—",
          },
        ],
      },
    ],
  },
  {
    id: "island",
    nav: "岛",
    section: "[island]",
    docRef: "§7.2.4",
    desc: "开关、位置、展开态焦点策略。",
    groups: [
      {
        title: "岛表面",
        fields: [
          { key: "island.enabled", label: "启用岛", desc: "关闭后桌面岛不挂载。", type: "bool", effect: "即时" },
          {
            key: "island.position",
            label: "初始位置",
            desc: "常驻胶囊的屏幕顶部锚点。",
            type: "enum",
            options: [
              { value: "top-center", label: "顶部居中" },
              { value: "top-left", label: "顶部左侧" },
              { value: "top-right", label: "顶部右侧" },
            ],
            effect: "即时",
          },
          {
            key: "island.focus_policy",
            label: "焦点策略",
            desc: "NeverFocus：不抢焦点；FocusableOnExpand：展开态才可聚焦。",
            type: "enum",
            options: [
              { value: "NeverFocus", label: "NeverFocus" },
              { value: "FocusableOnExpand", label: "FocusableOnExpand" },
            ],
            effect: "即时",
          },
          { key: "island.allow_media", label: "允许媒体控制", desc: "展开态承载媒体标题与播放控制。", type: "bool", effect: "即时" },
        ],
      },
    ],
  },
  {
    id: "stage",
    nav: "台前调度",
    section: "[stage]",
    docRef: "§7.2.5",
    desc: "开关、渲染档（P4a 最小卡片 / P4b 材质对齐）、卡片上限。",
    groups: [
      {
        title: "台前调度表面",
        fields: [
          { key: "stage.enabled", label: "启用台前调度", desc: "关闭后 Stage 表面不挂载。", type: "bool", effect: "即时" },
          {
            key: "stage.render_mode",
            label: "渲染档",
            desc: "minimal：P4a 逻辑 + 最小卡片；full：P4b 材质对齐。",
            type: "enum",
            options: [
              { value: "minimal", label: "minimal（P4a）" },
              { value: "full", label: "full（P4b）" },
            ],
            effect: "重启内核",
          },
          {
            key: "stage.card_limit",
            label: "单组卡片上限",
            desc: "每组分组内最多保留的卡片数。",
            type: "number",
            min: 1,
            max: 64,
            step: 1,
            unit: "张",
            effect: "即时",
          },
          {
            key: "stage.group_rule",
            label: "分组规则",
            desc: "按进程 / 按显示器 / 手动分组。",
            type: "enum",
            options: [
              { value: "by-process", label: "按进程" },
              { value: "by-monitor", label: "按显示器" },
              { value: "manual", label: "手动" },
            ],
            effect: "即时",
          },
          {
            key: "stage.edge_priority",
            label: "AppBar 优先级",
            desc: "固定席位优先级，不可改。",
            type: "readonly",
            fixed: true,
            effect: "—",
          },
        ],
      },
    ],
  },
  {
    id: "wallpaper",
    nav: "壁纸",
    section: "[wallpaper]",
    docRef: "§7.2.6",
    desc: "来源模式、交叉淡入时长、多屏策略。",
    groups: [
      {
        title: "壁纸表面",
        fields: [
          {
            key: "wallpaper.mode",
            label: "来源模式",
            desc: "image：本地图片；solid：纯色；dynamic-lerp：昼夜动态插值。",
            type: "enum",
            options: [
              { value: "image", label: "图片" },
              { value: "solid", label: "纯色" },
              { value: "dynamic-lerp", label: "动态插值" },
            ],
            effect: "即时",
          },
          {
            key: "wallpaper.image_path",
            label: "图片路径",
            desc: "本地合法路径；image 模式下必须提供且文件可读。",
            type: "string",
            placeholder: "C:\\Users\\…\\wallpaper.png",
            effect: "即时",
            allowEmpty: true,
          },
          {
            key: "wallpaper.crossfade_s",
            label: "交叉淡入时长",
            desc: "双层 buffer 线性交叉淡入。",
            type: "number",
            min: 0.5,
            max: 6.0,
            step: 0.1,
            unit: "s",
            effect: "重启内核",
          },
          {
            key: "wallpaper.monitor_policy",
            label: "多屏策略",
            desc: "primary：仅主屏；per-monitor：每显示器独立。",
            type: "enum",
            options: [
              { value: "primary", label: "仅主屏" },
              { value: "per-monitor", label: "每显示器" },
            ],
            effect: "即时",
          },
          {
            key: "wallpaper.max_decode_px",
            label: "解码尺寸上限",
            desc: "图片长边超过则降采样。",
            type: "number",
            min: 1920,
            max: 7680,
            step: 64,
            unit: "px",
            effect: "重启内核",
          },
        ],
      },
    ],
  },
  {
    id: "nightlight",
    nav: "夜灯",
    section: "[nightlight]",
    docRef: "§7.2.7",
    desc: "开关、色温上下限、ramp 时长。",
    groups: [
      {
        title: "夜灯表面",
        fields: [
          { key: "nightlight.enabled", label: "启用夜灯", desc: "关闭时退出写回标准 gamma ramp。", type: "bool", effect: "即时" },
          {
            key: "nightlight.k_max",
            label: "最高色温",
            desc: "日间色温上限；须 ≥ k_min。",
            type: "number",
            min: 4000,
            max: 6500,
            step: 100,
            unit: "K",
            effect: "重启内核",
          },
          {
            key: "nightlight.k_min",
            label: "最低色温",
            desc: "夜间色温下限；须 ≤ k_max，且落在 [2700, 6500]。",
            type: "number",
            min: 2700,
            max: 4000,
            step: 100,
            unit: "K",
            effect: "重启内核",
          },
          {
            key: "nightlight.ramp_min",
            label: "ramp 时长",
            desc: "色温独立 ramp，不与壁纸 / 主题同节奏。",
            type: "number",
            min: 1,
            max: 120,
            step: 1,
            unit: "min",
            effect: "重启内核",
          },
          { key: "nightlight.follow_luminance", label: "跟随亮度自动 ramp", desc: "按 appearance-core 亮度标量推进色温。", type: "bool", effect: "即时" },
        ],
      },
    ],
  },
  {
    id: "titlebar",
    nav: "标题栏",
    section: "[titlebar]",
    docRef: "§7.2.8",
    desc: "Tier A/B/C 全局选择、per-app 覆盖。",
    groups: [
      {
        title: "全局档位",
        fields: [
          {
            key: "titlebar.tier",
            label: "全局 Tier",
            desc: "A：DWM 属性染色，零注入；B：仅本方窗口自绘；C：覆盖层代理，不注入。",
            type: "enum",
            options: [
              { value: "A", label: "Tier A · 属性染色" },
              { value: "B", label: "Tier B · 本方自绘" },
              { value: "C", label: "Tier C · 覆盖代理" },
            ],
            effect: "重启内核",
          },
          {
            key: "titlebar.tier_c_proxy_limit",
            wire: "titlebar.tier_c.proxy_limit",
            label: "Tier C 同时代理上限",
            desc: "超出按窗口聚焦优先级淘汰最久未交互的代理层。",
            type: "number",
            min: 1,
            max: 16,
            step: 1,
            unit: "个",
            effect: "重启内核",
          },
          {
            key: "titlebar.overrides_inherit",
            label: "覆盖项继承全局",
            desc: "未列出的 exe 继承全局 Tier。",
            type: "bool",
            effect: "即时",
          },
        ],
      },
      {
        title: "per-app 覆盖表",
        fields: [
          {
            key: "titlebar.overrides",
            label: "覆盖表",
            desc: "键 = 可执行文件名；值 = A / B / C。",
            type: "map-tier",
            effect: "即时",
          },
        ],
      },
    ],
  },
  {
    id: "automation",
    nav: "自动化",
    section: "[hotkeys] / [advanced]",
    docRef: "§7.2.9",
    desc: "热键绑定、开机自启、看门狗参数。",
    groups: [
      {
        title: "启动与看门狗",
        fields: [
          { key: "advanced.autostart", label: "开机自启", desc: "写当前用户启动项（§11.5）。", type: "bool", effect: "即时" },
          {
            key: "advanced.watchdog_heartbeat_s",
            label: "看门狗心跳",
            desc: "心跳间隔；判挂时长必须大于心跳。",
            type: "number",
            min: 1,
            max: 10,
            step: 1,
            unit: "s",
            effect: "重启内核",
          },
          {
            key: "advanced.watchdog_dead_s",
            label: "看门狗判挂",
            desc: "无心跳超过该时长判定内核挂起并拉起。",
            type: "number",
            min: 5,
            max: 60,
            step: 1,
            unit: "s",
            effect: "重启内核",
          },
          {
            key: "advanced.hook_budget_ms",
            label: "钩子回调预算",
            desc: "单次回调耗时超预算记入 hook_overrun。",
            type: "number",
            min: 1,
            max: 10,
            step: 1,
            unit: "ms",
            effect: "重启内核",
          },
          { key: "advanced.safe_mode", label: "安全模式", desc: "只保留壁纸 + 夜灯；其余表面不挂载。", type: "bool", effect: "重启内核" },
        ],
      },
      {
        title: "全局热键绑定",
        fields: [
          {
            key: "hotkeys.bindings",
            label: "热键绑定表",
            desc: "动作 → 修饰键 + 主键；改写后经 HotkeyRegister 重新绑定。命中系统键黑名单拒绝。",
            type: "map-hotkey",
            effect: "即时",
          },
        ],
      },
    ],
  },
  {
    id: "advanced",
    nav: "高级",
    section: "[advanced]",
    docRef: "§7.2.10",
    desc: "日志、诊断、安全模式、便携模式提示。",
    groups: [
      {
        title: "日志与诊断",
        fields: [
          {
            key: "advanced.log_retention_count",
            label: "日志保留份数",
            desc: "滚动日志保留数量。",
            type: "number",
            min: 1,
            max: 20,
            step: 1,
            unit: "份",
            effect: "重启内核",
          },
          {
            key: "advanced.log_max_size_mb",
            label: "单日志大小上限",
            desc: "超过后滚动切分。",
            type: "number",
            min: 2,
            max: 50,
            step: 1,
            unit: "MB",
            effect: "重启内核",
          },
          { key: "advanced.diag_enabled", label: "诊断转储开关", desc: "开启后可导出状态 / 台账摘要 / 日志路径诊断包。", type: "bool", effect: "即时" },
          {
            key: "advanced.telemetry",
            label: "遥测",
            desc: "固定默认关闭（§11.4）；仅在显式开启后本地持久化，关闭即停止采集。",
            type: "bool",
            effect: "—",
          },
        ],
      },
      {
        title: "配置动作",
        fields: [
          { key: "action.export", label: "导出配置", desc: "生成当前 config.toml 副本。", type: "action", action: "export", effect: "—" },
          { key: "action.reset", label: "重置配置", desc: "恢复内置默认；需二次确认，重启内核后生效。", type: "action", action: "reset", effect: "重启内核", danger: true },
        ],
      },
    ],
  },
  {
    id: "about",
    nav: "关于",
    section: "—（只读）",
    docRef: "§7.2.10",
    desc: "版本、schema_version、内核健康、许可与致谢。",
    groups: [
      {
        title: "版本信息",
        fields: [
          { key: "about.kernel_version", label: "内核版本", desc: "来自 isled IPC 握手。", type: "readonly", effect: "—" },
          { key: "about.schema_version", label: "schema_version", desc: "当前配置结构版本；缺键按 v1 处理并回填。", type: "readonly", effect: "—" },
          { key: "about.webview2", label: "WebView2 运行时", desc: "present / missing。", type: "readonly", effect: "—" },
        ],
      },
      {
        title: "内核健康",
        fields: [
          { key: "about.surfaces", label: "表面健康", desc: "已注册表面 id、类型、z_band、健康状态。", type: "readonly-surfaces", effect: "—" },
        ],
      },
    ],
  },
];

/* 快捷取页 */
function getPage(id) {
  return PAGES.find((p) => p.id === id);
}

/* 遍历全部字段描述符 */
function forEachField(fn) {
  PAGES.forEach((page) => {
    page.groups.forEach((group) => {
      group.fields.forEach((f) => fn(f, page, group));
    });
  });
}
