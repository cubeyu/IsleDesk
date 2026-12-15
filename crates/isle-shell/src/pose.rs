//! 三种验收姿态。命名与方案 A 对齐，方便并排比对。

/// 整屏姿态：
/// - `desktop`：默认一屏（岛收起、Dock 静止、访达窗打开）；
/// - `dock-hover`：指针停在第 4 个 Dock 图标，鱼眼放大 + tooltip；
/// - `island-open`：灵动岛展开态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pose {
    Desktop,
    DockHover,
    IslandOpen,
}

impl Pose {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "desktop" => Some(Self::Desktop),
            "dock-hover" => Some(Self::DockHover),
            "island-open" => Some(Self::IslandOpen),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::DockHover => "dock-hover",
            Self::IslandOpen => "island-open",
        }
    }

    /// Dock 悬停格下标（`dock-hover` 姿态用，第 4 个图标，0 基 = 3）。
    #[allow(dead_code)]
    pub const HOVER_INDEX: usize = 3;
}
