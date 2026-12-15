//! 方案 A 整屏布局常量表。
//!
//! 坐标 / 尺寸 / 圆角 / 色值全部逐条抄自规格 SVG（`docs/macshell-a/spec.svg`，
//! 2560×1440，1 DIP = 1.5 px）。本仓库画布就是物理像素，因此表里直接用 SVG 原始 px，
//! 便于与 SVG 逐数对账：改动 SVG 数值时先改这里，再改绘制代码。
//!
//! 配色来源：SVG `<defs>` 渐变停止点；材质：`glassDark` / `sheen` / 投影。
//! 样式数值口径参考 Seelen-UI（AGPL-3.0，见 `vendor/seelen/LICENSE`）。

/// 画布物理宽（与 SVG `width` 一致）。
pub const W: i32 = 2560;
/// 画布物理高（与 SVG `height` 一致）。
pub const H: i32 = 1440;

/// 壁纸渐变停止点（SVG `#wall`）。
pub mod wall {
    pub const TOP: (u8, u8, u8) = (0xdf, 0xe9, 0xf6);
    pub const MID: (u8, u8, u8) = (0xc2, 0xd6, 0xee);
    pub const BOT: (u8, u8, u8) = (0xa7, 0xc0, 0xe3);
    /// 蓝色飘带一（`#rib1`：#3d8bff → #0b3fbe）。
    pub const RIB1_A: (u8, u8, u8) = (0x3d, 0x8b, 0xff);
    pub const RIB1_B: (u8, u8, u8) = (0x0b, 0x3f, 0xbe);
    /// 蓝色飘带二（`#rib2`：#1f6fff → #062a86）。
    pub const RIB2_A: (u8, u8, u8) = (0x1f, 0x6f, 0xff);
    pub const RIB2_B: (u8, u8, u8) = (0x06, 0x2a, 0x86);
}

/// 顶栏四段深色玻璃胶囊（SVG y=12 h=54 rx=27）。
pub mod bar {
    pub const Y: i32 = 12;
    pub const H: i32 = 54;
    pub const RX: i32 = 27;
    /// 左段（图标 + 工作区 / 浏览器 / 编辑器 / 文件）。
    pub const LEFT: (i32, i32, i32) = (12, 520, 0);
    /// 时钟段（右缘被灵动岛截断）。
    pub const CLOCK: (i32, i32, i32) = (812, 356, 0);
    /// 正在播放段。
    pub const NOW: (i32, i32, i32) = (1392, 308, 0);
    /// 托盘段。
    pub const TRAY: (i32, i32, i32) = (2100, 448, 0);
    /// 玻璃深色渐变上 / 下（SVG `#glassDark`）。
    pub const DARK_TOP: (u8, u8, u8, f32) = (0x1b, 0x20, 0x30, 0.55);
    pub const DARK_BOT: (u8, u8, u8, f32) = (0x0f, 0x13, 0x1c, 0.72);
    /// 内描边：1.5px `#fff / 30%`（SVG stroke-opacity 0.30）。
    pub const STROKE_A: f32 = 0.30;
}

/// 灵动岛（SVG 收起 192×72 rx36；展开宽 480，高 72，内容收在 72px 内）。
pub mod island {
    #[allow(dead_code)]
    pub const FOLD_X: i32 = 1184;
    pub const FOLD_W: i32 = 192;
    pub const OPEN_W: i32 = 480;
    pub const H: i32 = 72;
    pub const Y: i32 = 8;
    pub const RX: i32 = 36;
    pub const BG: (u8, u8, u8) = (0x05, 0x07, 0x0b);
    /// 媒体缩略图 56×56 rx14（展开态）。
    pub const THUMB: i32 = 56;
    pub const THUMB_RX: i32 = 14;
}

/// 台前调度左栏卡片（SVG 380×240 rx18，x=40，y 340 / 610 / 880 竖排）。
pub mod stage {
    pub const X: i32 = 40;
    pub const W: i32 = 380;
    pub const H: i32 = 240;
    pub const RX: i32 = 18;
    pub const YS: [i32; 3] = [340, 610, 880];
    /// 组标题（卡片上方）。
    pub const TITLE: &str = "台前调度 · 3 组";
    pub const TITLE_Y: i32 = 294;
}

/// 右侧桌面组件（SVG 340×200，x=2140，右距 80 px）。
pub mod widget {
    pub const X: i32 = 2140;
    pub const W: i32 = 340;
    pub const H: i32 = 200;
    pub const RX: i32 = 28;
    pub const CLOCK_Y: i32 = 330;
    pub const SYS_Y: i32 = 558;
}

/// Dock（SVG 64DIP=96px 高，图标 60DIP=90px，间距 10DIP=15px，内边距 12DIP=18px，圆角 16DIP=24px）。
pub mod dock {
    pub const PANEL_Y: i32 = 1314;
    pub const PANEL_H: i32 = 96;
    pub const PANEL_W: i32 = 862;
    pub const PANEL_RX: i32 = 24;
    pub const ICON: i32 = 90;
    pub const ICON_RX: i32 = 22;
    #[allow(dead_code)]
    pub const GAP: i32 = 15;
    #[allow(dead_code)]
    pub const PAD: i32 = 18;
    /// 8 个图标的左缘 x（SVG 依次 867 / 972 / 1077 / 1182 / 1287 / 1392 / 1497 / 1602）。
    pub const ICON_X: [i32; 8] = [867, 972, 1077, 1182, 1287, 1392, 1497, 1602];
    /// 图标渐变（顶 → 底，按 SVG Dock 槽位顺序 A/B/E/C/D/G/F/H）。
    pub const ICON_GRAD: [((u8, u8, u8), (u8, u8, u8)); 8] = [
        ((0x6e, 0xa8, 0xff), (0x2b, 0x5f, 0xd9)), // A
        ((0x8f, 0x7b, 0xff), (0x5a, 0x3b, 0xdd)), // B
        ((0xff, 0x8f, 0xa8), (0xe0, 0x45, 0x6f)), // E
        ((0x5f, 0xd3, 0xc8), (0x1f, 0x9c, 0x95)), // C
        ((0xff, 0xb3, 0x7a), (0xef, 0x7b, 0x3a)), // D
        ((0x7f, 0xe0, 0x8a), (0x26, 0xa3, 0x4f)), // G
        ((0xa8, 0xb6, 0xc9), (0x6d, 0x7c, 0x92)), // F
        ((0xc9, 0xd3, 0xe2), (0x8b, 0x97, 0xa9)), // H
    ];
    /// 运行指示点圆心（SVG cy=1396，r=3.5，白色 0.75）。
    pub const DOT_CX: [i32; 4] = [912, 1017, 1227, 1332];
    pub const DOT_CY: i32 = 1396;
    pub const DOT_R: f32 = 3.5;
    /// 第二格红色角标点（悬停姿态外的常驻标记）。
    pub const BADGE_SLOT: usize = 1;
    /// 悬停窗口预览弹窗尺寸（px）。
    pub const PREVIEW_W: i32 = 300;
    pub const PREVIEW_H: i32 = 212;
}
