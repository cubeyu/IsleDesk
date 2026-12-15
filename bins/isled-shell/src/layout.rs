//! 规格常量 —— 与 `docs/macshell-b/spec.svg` 逐条对齐（物理像素，2560×1440）。
//!
//! 坐标系就是 SVG 画布坐标（1 DIP = 1.5 px，SVG 里已是物理像素值）。
//! 改坐标先改 `spec.svg`，再同步本文件；出图自检数字以这里为准。

use isle_core::dock::Rect;

/// 画面尺寸。
pub const W: i32 = 2560;
pub const H: i32 = 1440;

/// 深墨色 `#1b2430`（顶栏 / 组件文字）。
pub const INK: (u8, u8, u8) = (27, 36, 48);
/// 强调暖金 `#f2c48a`（当前窗描边 / 波形 / 日程条）。
pub const ACCENT: (u8, u8, u8) = (242, 196, 138);

// ---- 顶栏（一整条浅色玻璃）----

/// `<rect x="12" y="12" width="2536" height="54" rx="27">`。
pub const BAR: Rect = Rect::new(12, 12, 2536, 54);
pub const BAR_RADIUS: i32 = 27;
pub const LOGO_CX: i32 = 52;
pub const LOGO_CY: i32 = 39;
pub const LOGO_R: i32 = 15;
pub const MENU_Y: i32 = 44;
/// 菜单项：(文案, x, 是否加粗)。`访达` 600，其余 78% 不透明。
pub const MENU: [(&str, i32, bool); 7] = [
    ("访达", 88, true),
    ("文件", 140, false),
    ("编辑", 192, false),
    ("显示", 244, false),
    ("前往", 296, false),
    ("窗口", 348, false),
    ("帮助", 400, false),
];
pub const DATE_X: i32 = 2444;
pub const DATE_Y: i32 = 44;
pub const TIME_X: i32 = 2532;
pub const TIME_Y: i32 = 44;

// ---- 灵动岛 ----

/// 收起态 192×72，x=1184。
pub const ISLAND_COLLAPSED: Rect = Rect::new(1184, 8, 192, 72);
/// 展开态 480×72，x=1040，y=8，rx=36。
pub const ISLAND_OPEN: Rect = Rect::new(1040, 8, 480, 72);
pub const ISLAND_RADIUS: i32 = 36;
/// 收起态：小封面 28×28，右侧电量圆点半径 5。
pub const ISLAND_COVER_SM: i32 = 28;
pub const ISLAND_DOT_R: i32 = 5;
/// 封面 56×56 rx14。
pub const ISLAND_ART: Rect = Rect::new(1056, 16, 56, 56);
pub const ISLAND_TITLE_X: i32 = 1126;
pub const ISLAND_TITLE_Y: i32 = 40;
pub const ISLAND_SUB_X: i32 = 1126;
pub const ISLAND_SUB_Y: i32 = 60;
pub const ISLAND_PLAY_CX: i32 = 1478;
pub const ISLAND_PLAY_CY: i32 = 44;
pub const ISLAND_PLAY_R: i32 = 14;
/// 面板外沿下方进度条：y=76，高 4；轨道宽 480，已播 188。
pub const ISLAND_PROGRESS_TRACK: Rect = Rect::new(1040, 76, 480, 4);
pub const ISLAND_PROGRESS_W: i32 = 188;

// ---- 台前调度 ----

pub const STAGE_TITLE_X: i32 = 52;
pub const STAGE_TITLE_Y: i32 = 352;
/// 当前窗（Finder）312×196。
pub const CARD_FINDER: Rect = Rect::new(52, 376, 312, 196);
/// Safari 300×190。
pub const CARD_SAFARI: Rect = Rect::new(40, 586, 300, 190);
/// Terminal 300×190。
pub const CARD_TERMINAL: Rect = Rect::new(40, 792, 300, 190);
/// 当前窗强调描边：320×204 rx16，#f2c48a 3px。
pub const FINDER_RING: Rect = Rect::new(48, 372, 320, 204);

// ---- 右侧组件 ----

/// 天气卡 340×200 rx28。
pub const WEATHER: Rect = Rect::new(2140, 330, 340, 200);
/// 今天卡 340×200 rx28。
pub const TODAY: Rect = Rect::new(2140, 558, 340, 200);

// ---- Dock ----

/// 面板 972×96 rx24，原点 (794, 1314)。
pub const DOCK: Rect = Rect::new(794, 1314, 972, 96);
pub const DOCK_RADIUS: i32 = 24;
/// 桌面态图标基准 90px（60 DIP），间距 15px（10 DIP），内边距 18px（12 DIP）。
pub const ICON_BASE: i32 = 90;
pub const ICON_GAP: i32 = 15;
#[allow(dead_code)]
pub const ICON_PAD: i32 = 18;

/// Dock 字形编号（与 SVG 路径一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// 播放三角。
    Play,
    /// 圆角方框。
    Square,
    /// 光圈 + 圆心。
    Aperture,
    /// 横线列表。
    Lines,
    /// 心形。
    Heart,
    /// 窗口框。
    Window,
    /// 卡片 + 圆点。
    Card,
    /// 2×2 网格（Finder 一类浅色图标）。
    Grid,
}

/// 一枚 Dock 图标：几何 + 渐变上下色 + 字形。
pub struct DockSlot {
    pub rect: Rect,
    pub top: (u8, u8, u8),
    pub bottom: (u8, u8, u8),
    pub glyph: Glyph,
}

/// 悬停态逐格几何（照抄 SVG：中心 135、左右邻 113/100，底部对齐面板上沿抬升）。
pub const DOCK_HOVER: [DockSlot; 8] = [
    DockSlot { rect: Rect::new(812, 1317, 90, 90), top: (127, 178, 255), bottom: (47, 99, 220), glyph: Glyph::Play },
    DockSlot { rect: Rect::new(917, 1307, 100, 100), top: (157, 139, 255), bottom: (92, 58, 222), glyph: Glyph::Square },
    DockSlot { rect: Rect::new(1032, 1294, 113, 113), top: (102, 216, 205), bottom: (31, 157, 150), glyph: Glyph::Aperture },
    DockSlot { rect: Rect::new(1160, 1268, 135, 135), top: (255, 192, 138), bottom: (239, 122, 57), glyph: Glyph::Lines },
    DockSlot { rect: Rect::new(1310, 1294, 113, 113), top: (142, 230, 148), bottom: (38, 163, 79), glyph: Glyph::Heart },
    DockSlot { rect: Rect::new(1438, 1307, 100, 100), top: (170, 184, 202), bottom: (108, 123, 145), glyph: Glyph::Window },
    DockSlot { rect: Rect::new(1553, 1317, 90, 90), top: (240, 196, 137), bottom: (201, 144, 63), glyph: Glyph::Card },
    DockSlot { rect: Rect::new(1658, 1317, 90, 90), top: (232, 238, 247), bottom: (198, 212, 230), glyph: Glyph::Grid },
];

// ---- 窗口预览弹窗（悬停第 4 枚图标正上方）----

pub const POPUP: Rect = Rect::new(1082, 966, 300, 212);
/// 指向 Dock 的小三角：`M1232 1178 l14 22 h-28 z`。
pub const POPUP_TRI: [(f32, f32); 3] = [(1232.0, 1178.0), (1246.0, 1200.0), (1218.0, 1200.0)];
