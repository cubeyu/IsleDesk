//! 表面重排（ADR-013 的 R2–R4）：表面开关变了之后，台前调度该落在哪。
//!
//! 这个模块只做一件纯几何的事：按开关算出"可用垂直带"，再让舞台按"带宽中心移动多少，
//! 我就移动多少"平移。之所以抽成纯函数、不写进 Win32 消息循环，是因为它是 M6 里唯一
//! 能脱离屏幕验证的部分——**全开组合必须与 M5 实测一字不差**，这条只能靠"喂真实矩形、
//! 断言输出同一个矩形"来钉住，不能靠公式推一遍觉得应该一样。
//!
//! **输入输出都是物理像素**。DIP→px 的 `dpi / 96` 换算在调用方（`isle-win32`），
//! 本模块不猜 DPI，也不读注册表。
//!
//! 边界（写清楚免得后来者以为漏了）：
//!
//! - R1（顶栏中段按岛让位、让位处可点穿）是命中测试，归 `isle-bar`，不在本模块；
//! - 停用组合的输出是**规则推演**，M6 验收 C 必须在真屏上复核；只有全开组合是实测恒等；
//! - 横向一律不动：舞台只随可用带在垂直方向平移，x 与宽度保持基准值。
//!
//! 半像素：带中心由 `top + bottom` 的整数和表示，差值除以 2 会向零截断，因此平移量
//! 最大偏 1 px。这个量级不影响观感，也不值得为它引入浮点。

use crate::components::{Components, Surface};

/// 物理像素矩形。与 `isle-win32` 的 `RECT` 字段一一对应，可无损互转。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn top(self) -> i32 {
        self.y
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    /// 只改垂直位置，横向原样返回。
    pub const fn shifted_y(self, dy: i32) -> Self {
        Self {
            y: self.y + dy,
            ..self
        }
    }
}

/// 屏幕物理像素尺寸。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

impl Size {
    pub const fn new(w: i32, h: i32) -> Self {
        Self { w, h }
    }
}

/// 可用垂直带：上沿是顶栏下沿（顶栏停用则屏幕顶），下沿是 Dock 上沿（Dock 停用则屏高减边距）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub top: i32,
    pub bottom: i32,
}

impl Band {
    pub const fn new(top: i32, bottom: i32) -> Self {
        Self { top, bottom }
    }

    /// 中心的两倍。用整数和避免半像素，比较与相减都在这个尺度上做。
    pub const fn center_x2(self) -> i32 {
        self.top + self.bottom
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// 全开状态下的四个表面矩形，取自 M5 实测（`docs/进度.md`）。
///
/// 这是重排的参照系：只要开关没变，输出就该是它自己。
#[derive(Clone, Copy, Debug)]
pub struct Baseline {
    pub bar: Rect,
    pub dock: Rect,
    pub island: Rect,
    pub stage: Rect,
}

/// 一次重排的结果。停用的表面是 `None`，调用方据此停线程或 `DestroyWindow`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub bar: Option<Rect>,
    pub dock: Option<Rect>,
    pub island: Option<Rect>,
    pub stage: Option<Rect>,
}

/// 按当前开关算可用垂直带。
///
/// `pad_px` 是屏幕边距，取 `tokens::bar::BAR_SCREEN_MARGIN_X` 乘 DPI 后的像素值（144 DPI 下为 18）。
pub fn available_band(screen: Size, bar: Option<Rect>, dock: Option<Rect>, pad_px: i32) -> Band {
    let top = match bar {
        Some(r) => r.bottom(),
        None => 0,
    };
    let bottom = match dock {
        Some(r) => r.top(),
        None => screen.h - pad_px,
    };
    Band::new(top, bottom)
}

/// 从全开带到当前带，舞台该移动多少像素。正数向下。
///
/// 带塌陷（下沿跑到上沿之上，正常组合不会出现）时返回 0，宁可不动也不把窗口扔到屏外。
pub fn stage_shift(full: Band, now: Band) -> i32 {
    if now.bottom <= now.top {
        return 0;
    }
    (now.center_x2() - full.center_x2()) / 2
}

/// 核心入口：给基准与开关，算出四个表面各自该在哪。
///
/// 顶栏、Dock、岛都只做"留不留下"，位置不变；只有舞台随可用带平移（R2）。
/// 岛停用不影响舞台（R3）；顶栏停用把带上沿上移、舞台随之上移（R4）。
pub fn reflow(
    baseline: &Baseline,
    components: &Components,
    screen: Size,
    pad_px: i32,
) -> Placement {
    let full = available_band(screen, Some(baseline.bar), Some(baseline.dock), pad_px);

    let bar = components.enabled(Surface::Bar).then_some(baseline.bar);
    let dock = components.enabled(Surface::Dock).then_some(baseline.dock);
    let island = components
        .enabled(Surface::Island)
        .then_some(baseline.island);

    let now = available_band(screen, bar, dock, pad_px);
    let stage = components
        .enabled(Surface::Stage)
        .then(|| baseline.stage.shifted_y(stage_shift(full, now)));

    Placement {
        bar,
        dock,
        island,
        stage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M5 实测几何，2560×1440 @150%。
    fn m5() -> Baseline {
        Baseline {
            bar: Rect::new(18, 18, 2524, 54),
            dock: Rect::new(770, 1294, 1020, 136),
            island: Rect::new(1184, 12, 192, 72),
            stage: Rect::new(572, 198, 1416, 285),
        }
    }

    const SCREEN: Size = Size::new(2560, 1440);
    /// `BAR_SCREEN_MARGIN_X` = 12 DIP × 1.5 = 18 px。
    const PAD: i32 = 18;

    fn all_off_except(keep: &[Surface]) -> Components {
        let mut c = Components::all_enabled();
        for s in Surface::ALL {
            if !keep.contains(&s) {
                match s {
                    Surface::Bar => c.bar.enabled = false,
                    Surface::Dock => c.dock.enabled = false,
                    Surface::Island => c.island.enabled = false,
                    Surface::Stage => c.stage.enabled = false,
                    Surface::Widgets => c.widgets.enabled = false,
                }
            }
        }
        c
    }

    #[test]
    fn 全开组合与_m5_实测一字不差() {
        let b = m5();
        let p = reflow(&b, &Components::all_enabled(), SCREEN, PAD);
        assert_eq!(p.bar, Some(b.bar));
        assert_eq!(p.dock, Some(b.dock));
        assert_eq!(p.island, Some(b.island));
        assert_eq!(p.stage, Some(b.stage), "全开时舞台必须原地不动");
        assert_eq!(
            p.stage.unwrap(),
            Rect::new(572, 198, 1416, 285),
            "与 M5 实测基线必须逐值相同"
        );
    }

    #[test]
    fn 可用带全开时是顶栏下沿到_dock_上沿() {
        let b = m5();
        let band = available_band(SCREEN, Some(b.bar), Some(b.dock), PAD);
        assert_eq!(band, Band::new(72, 1294));
        assert_eq!(band.height(), 1222);
    }

    #[test]
    fn 关顶栏把带上沿移到屏幕顶() {
        let b = m5();
        let band = available_band(SCREEN, None, Some(b.dock), PAD);
        assert_eq!(band, Band::new(0, 1294));
    }

    #[test]
    fn 关_dock_把带下沿移到屏高减边距() {
        let b = m5();
        let band = available_band(SCREEN, Some(b.bar), None, PAD);
        assert_eq!(band, Band::new(72, 1422));
    }

    #[test]
    fn 关顶栏舞台按带上移_36_像素() {
        let b = m5();
        let p = reflow(
            &b,
            &all_off_except(&[Surface::Dock, Surface::Island, Surface::Stage]),
            SCREEN,
            PAD,
        );
        assert_eq!(p.bar, None);
        assert_eq!(p.stage, Some(Rect::new(572, 162, 1416, 285)));
        // 带高 1294，中心 647，比全开中心 683 高 36
        assert_eq!(stage_shift(Band::new(72, 1294), Band::new(0, 1294)), -36);
    }

    #[test]
    fn 关_dock_舞台按带下移_64_像素() {
        let b = m5();
        let p = reflow(
            &b,
            &all_off_except(&[Surface::Bar, Surface::Island, Surface::Stage]),
            SCREEN,
            PAD,
        );
        assert_eq!(p.dock, None);
        assert_eq!(p.stage, Some(Rect::new(572, 262, 1416, 285)));
        assert_eq!(stage_shift(Band::new(72, 1294), Band::new(72, 1422)), 64);
    }

    #[test]
    fn 顶栏与_dock_都关舞台下移_28_像素() {
        let b = m5();
        let p = reflow(
            &b,
            &all_off_except(&[Surface::Island, Surface::Stage]),
            SCREEN,
            PAD,
        );
        assert_eq!(p.stage, Some(Rect::new(572, 226, 1416, 285)));
    }

    #[test]
    fn 关岛不影响舞台() {
        let b = m5();
        let full = reflow(&b, &Components::all_enabled(), SCREEN, PAD);
        let no_island = reflow(
            &b,
            &all_off_except(&[Surface::Bar, Surface::Dock, Surface::Stage]),
            SCREEN,
            PAD,
        );
        assert_eq!(no_island.island, None);
        assert_eq!(no_island.stage, full.stage, "R3：岛停用不该动舞台");
    }

    #[test]
    fn 关舞台输出_none_其余不动() {
        let b = m5();
        let p = reflow(
            &b,
            &all_off_except(&[Surface::Bar, Surface::Dock, Surface::Island]),
            SCREEN,
            PAD,
        );
        assert_eq!(p.stage, None);
        assert_eq!(p.bar, Some(b.bar));
        assert_eq!(p.dock, Some(b.dock));
        assert_eq!(p.island, Some(b.island));
    }

    #[test]
    fn 顶栏和_dock_停用不改自己的矩形之外的东西() {
        let b = m5();
        let p = reflow(&b, &Components::all_enabled(), SCREEN, PAD);
        for r in [
            p.bar.unwrap(),
            p.dock.unwrap(),
            p.island.unwrap(),
            p.stage.unwrap(),
        ] {
            assert_eq!(
                (r.w, r.h),
                match r {
                    r if r == b.bar => (2524, 54),
                    r if r == b.dock => (1020, 136),
                    r if r == b.island => (192, 72),
                    _ => (1416, 285),
                }
            );
        }
        // 横向一律不动：所有组合下 x 与 w 都与基准相同
        let combos = [
            all_off_except(&[Surface::Bar, Surface::Dock, Surface::Island, Surface::Stage]),
            all_off_except(&[Surface::Island, Surface::Stage]),
            all_off_except(&[Surface::Bar, Surface::Stage]),
            all_off_except(&[Surface::Stage]),
        ];
        let bases = [b.bar, b.dock, b.island, b.stage];
        for c in combos {
            let p = reflow(&b, &c, SCREEN, PAD);
            for (got, want) in [p.bar, p.dock, p.island, p.stage].iter().zip(bases.iter()) {
                if let Some(g) = got {
                    assert_eq!((g.x, g.w), (want.x, want.w), "只许垂直平移");
                }
            }
        }
    }

    #[test]
    fn 带塌陷时不把舞台扔出屏幕() {
        // 当前带塌陷：宁可不动
        assert_eq!(stage_shift(Band::new(0, 1000), Band::new(500, 400)), 0);
        assert_eq!(stage_shift(Band::new(0, 1000), Band::new(500, 500)), 0);
    }

    #[test]
    fn 平移量按带中心等量() {
        // 带高增加 200，中心下移 100
        assert_eq!(stage_shift(Band::new(100, 300), Band::new(100, 500)), 100);
        // 带上沿上移 100，中心上移 50
        assert_eq!(stage_shift(Band::new(100, 900), Band::new(0, 900)), -50);
    }
}
