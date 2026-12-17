//! Dock 表面的纯几何与状态机（跨平台，可在 Linux CI 上直接单测）。
//!
//! 这里只有数学与状态：DPI 换算、面板尺寸、图标格排布、鱼眼放大权重、
//! 命中测试、窗口落位、自动隐藏状态机。Win32 绘制在 `bins/isled`，
//! 配置结构在 `config::DockConfig`。
//!
//! 设计依据（`design/dock.html`、`docs/…/06-表面规格.md §6.1`）：
//! 100% DPI 下面板厚 64、图标 40、悬停 60、间距 10、内边距 8、
//! 距屏幕边缘 16、指示点 8、液态玻璃圆角 18。

use serde::{Deserialize, Serialize};

/// 停靠边。v0.0.3 只实现 `Bottom`；`Top`/`Left`/`Right` 在配置校验时**显式拒绝**
/// 并回退到底部（同时记入 `E_CONFIG_UNSUPPORTED` 与 `DockConfig::rejected_position`，
/// `--diagnose` 与启动日志都会报出来，不允许静默当 bottom 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl DockEdge {
    /// v0.0.3 真正支持的停靠边集合（目前只有底部）。
    pub const SUPPORTED: [DockEdge; 1] = [DockEdge::Bottom];

    /// 人读的支持清单，写进错误消息与 `--diagnose`。
    pub const SUPPORTED_LIST: &'static str = "bottom";

    pub fn as_str(self) -> &'static str {
        match self {
            DockEdge::Bottom => "bottom",
            DockEdge::Top => "top",
            DockEdge::Left => "left",
            DockEdge::Right => "right",
        }
    }

    /// 这个值当前是否真的被实现（false 的都会被校验层拒绝并回退）。
    pub fn supported(self) -> bool {
        Self::SUPPORTED.contains(&self)
    }
}

/// 底板材质，对应设计稿四种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DockMaterial {
    /// 液态玻璃（默认主角）：半透明底 + 描边 + 顶部高光 + 斜向 sheen。
    #[default]
    LiquidGlass,
    /// 亚克力：更暗的半透明底 + 细描边。
    Acrylic,
    /// 轻拟物：实心底 + 双影。
    Neumorph,
    /// 像素方块：实心底 + 硬描边 + 硬阴影，圆角 0。
    Pixel,
}

impl DockMaterial {
    pub fn as_str(self) -> &'static str {
        match self {
            DockMaterial::LiquidGlass => "liquid-glass",
            DockMaterial::Acrylic => "acrylic",
            DockMaterial::Neumorph => "neumorph",
            DockMaterial::Pixel => "pixel",
        }
    }
}

/// DIP → 物理像素，四舍五入。
pub fn px(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

/// 矩形（左上角 + 宽高）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

/// 悬停态：悬停格索引 + 进度（0 = 完全收起，1 = 完全放大）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hover {
    pub index: usize,
    /// 已应用缓动的进度，0–1
    pub t: f32,
    /// 指针在窗口内的 x（窗口坐标）。`None` 时退回"悬停格静止时的中心"，
    /// 供自检 / 无指针的来源使用。
    pub pointer: Option<f64>,
}

impl Hover {
    pub fn new(index: usize, t: f32) -> Self {
        Self {
            index,
            t: t.clamp(0.0, 1.0),
            pointer: None,
        }
    }

    /// 带真实指针位置的悬停（弹性带的拉伸中心就是它）。
    pub fn at(index: usize, t: f32, pointer_x: f64) -> Self {
        Self {
            index,
            t: t.clamp(0.0, 1.0),
            pointer: Some(pointer_x),
        }
    }
}

/// easeOutCubic：`1 - (1 - t)^3`。
pub fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// 欠阻尼弹簧闭式解（开发文档 §6.1.2 的落地实现）。
///
/// 状态是位置 `x` 与速度 `v`；每帧给一个 `dt` 和目标 `target`，直接用解析解一步推进，
/// 不做欧拉 / 龙格库塔积分。换目标时位置和速度都保留（"重定向保速"），
/// 所以指针从一格滑到另一格，图标是带着速度过去，而不是从 0 重新起。
///
/// 默认参数与文档一致：`omega = 22.0 rad/s`、`zeta = 0.80`。这组参数 180 ms 时到 99%，
/// 峰值超调 1.5% 出现在 ~240 ms，350 ms 内静止（由单测锁定，见 `spring_*`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub omega: f32,
    pub zeta: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self {
            x: 0.0,
            v: 0.0,
            omega: 22.0,
            zeta: 0.80,
        }
    }
}

impl Spring {
    /// 单帧 `dt` 上限：长帧（休眠唤醒、窗口站切换）不参与推进，避免一次跨过大段位移。
    pub const MAX_DT_S: f32 = 0.05;

    pub fn new() -> Self {
        Self::default()
    }

    /// 从当前位置直接落到目标（`reducedMotion` 或重置时用）。
    pub fn settle(&mut self, target: f32) {
        self.x = target;
        self.v = 0.0;
    }

    /// 推进一帧。`dt_s` 会被截断到 [`Self::MAX_DT_S`]；出现非有限值时丢弃本帧。
    pub fn step(&mut self, dt_s: f32, target: f32) {
        let dt = if dt_s.is_finite() {
            dt_s.clamp(0.0, Self::MAX_DT_S)
        } else {
            0.0
        };
        if dt <= 0.0 || !target.is_finite() {
            return;
        }
        let w = self.omega.max(0.001);
        let z = self.zeta.clamp(0.0, 1.0);
        let d0 = self.x - target;
        let v0 = self.v;
        let th = z * w;
        let omd = (w * w * (1.0 - z * z)).max(0.0).sqrt();

        let (x, v) = if omd < 1e-4 {
            // 临界 / 过阻尼退化：x(t) = (d0 + (v0 + th·d0)·t)·e^(-th·t)
            let e = (-th * dt).exp();
            let b = v0 + th * d0;
            (target + (d0 + b * dt) * e, (v0 - b * th * dt) * e)
        } else {
            let e = (-th * dt).exp();
            let (c, s) = ((omd * dt).cos(), (omd * dt).sin());
            let a = d0;
            let b = (v0 + th * d0) / omd;
            (
                target + e * (a * c + b * s),
                e * ((b * omd - th * a) * c - (a * omd + th * b) * s),
            )
        };

        if x.is_finite() && v.is_finite() {
            self.x = x;
            self.v = v;
        }
    }

    /// 与目标的距离小于 `eps` 且速度足够小，视为已静止。
    pub fn at_rest(&self, target: f32, eps: f32) -> bool {
        (self.x - target).abs() < eps && self.v.abs() < eps * 10.0
    }
}

/// 闭式解「弹性带」鱼眼（算法参考 `crafter-station/Muelle` 的
/// `crates/muelle-core/src/magnify.rs`，MIT；我们只搬算法，不搬它的产品形态）。
///
/// 和旧的「权重^距离」衰减写法不是一回事：
/// · 旧的是"给第 n 格乘一个权重再各自以**静止中心**为锚点长大" —— 邻居不位移，
///   而且权重 `0.34 / 0.116 / 0` 在 n≥3 处直接断崖，指针滑过去看着是断的；
/// · 新的是把整行当成绕指针拉伸的橡皮带：局部拉伸 `1 + a·f(d/R)`，
///   `f(d)=1−3d²+2d³`（反向 smoothstep，d 是到指针的距离/R）。
///
/// 因为 `f` 是多项式，累积位移有**闭式解**（`falloff_integral`），
/// 所以每个图标都能独立算出自己的左右边，不需要逐格累加、不会累积误差；
/// `map` 严格单调 ⇒ 相邻图标区间永不重叠，且位移连续（两端一阶导为 0，不折角）。
pub mod elastic {
    /// 反向 smoothstep：`f(0)=1`、`f(1)=0`，两端一阶导为 0（边界不折角）。
    pub fn falloff(u: f64) -> f64 {
        if !(0.0..=1.0).contains(&u) {
            return 0.0;
        }
        1.0 - 3.0 * u * u + 2.0 * u * u * u
    }

    /// `falloff` 的原函数：`F(u) = u − u³ + u⁴/2`（`F(1)=0.5`）。
    ///
    /// 这张闭式解就是"不打跳"的根源：位移 = `a·R·F(|x−指针|/R)`，一次算到位。
    pub fn falloff_integral(u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        u - u * u * u + 0.5 * u * u * u * u
    }

    /// 一条绕指针拉伸的弹性带。坐标是"图标行坐标"（从行左端算起，0..row_w）。
    #[derive(Clone, Copy, Debug)]
    pub struct Band {
        amp: f64,
        range: f64,
        anchor: f64,
        row_w: f64,
        /// 归一化系数：`row_w / 拉伸后的行宽`
        norm: f64,
        /// `offset(amp, 0)`：让 `map(0)` 严格等于 0（行左端不漂）
        base: f64,
    }

    impl Band {
        /// `row_w`：整行基准宽度；`anchor`：指针在行内的 x；`range`：影响半径。
        pub fn new(row_w: f64, anchor: f64, max_scale: f64, range: f64) -> Self {
            Self::with_focus(row_w, anchor, max_scale, range, None)
        }

        /// 带"被压住那一格"的版本：`focus = (基准左, 基准右)`。
        ///
        /// 为什么不只盯指针那一点：图标有宽度，指针可能落在格的边缘，
        /// 只补偿单点会得到"指针处 1.5×、这一格实际 1.35×"。有 `focus` 就直接
        /// 要求这一格的**格宽**正好等于 `基准宽 × max_scale`，肉眼看到的就是满格。
        pub fn with_focus(
            row_w: f64,
            anchor: f64,
            max_scale: f64,
            range: f64,
            focus: Option<(f64, f64)>,
        ) -> Self {
            let row_w = row_w.max(1.0);
            let range = range.max(1.0);
            let anchor = if anchor.is_finite() { anchor } else { 0.0 };
            let max_scale = max_scale.clamp(1.0, 8.0);
            let target = max_scale - 1.0;

            // 单点的累积位移（闭式解）。半径以外不再被拉伸，但位移**保留**：
            // 橡皮带被拉出去不会自己缩回来。这一点最容易写错——把 u≥1 的位移当成 0，
            // 边界处就出现断崖，映射立刻不单调，图标随即重叠。
            let offset = |amp: f64, x: f64| -> f64 {
                let d = x - anchor;
                let u = d.abs() / range;
                let disp = if u >= 1.0 {
                    amp * range * 0.5
                } else {
                    amp * range * falloff_integral(u)
                };
                if d >= 0.0 {
                    disp
                } else {
                    -disp
                }
            };

            // 行宽是固定的（面板不随悬停变宽），所以"这里拉伸"必须由"别处压缩"来付费。
            // 归一化系数 norm 就是那张账单：它会把倍率拉低一点点，
            // 于是用二分把 amp 反解出来，让目标格（或无 focus 时的指针处）真的到 max_scale。
            // 不做"归一化到固定行宽"：那等于让邻居掏钱，邻居反而被压小（实测 40→32）。
            // 行宽由底板吸收（底板跟着变宽、居中），所以这里 norm 恒为 1。
            let goal = |amp: f64| -> f64 {
                match focus {
                    Some((l, r)) => {
                        // 格宽在位移后 = (r+off(r)) − (l+off(l))（与行左端基准无关）
                        let w = (r + offset(amp, r)) - (l + offset(amp, l));
                        w - (r - l) * max_scale
                    }
                    None => 1.0 + amp - max_scale,
                }
            };

            let mut lo = 0.0_f64;
            let mut hi = (target * 4.0).max(0.5);
            // 上界不够就往外扩（指针贴在端点、range 又特别小时会用到）
            while goal(hi) < 0.0 && hi < 64.0 {
                hi *= 2.0;
            }
            for _ in 0..80 {
                let mid = 0.5 * (lo + hi);
                if goal(mid) < 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let amp = 0.5 * (lo + hi);
            let norm = 1.0;
            let base = offset(amp, 0.0);

            Self {
                amp,
                range,
                anchor,
                row_w,
                norm,
                base,
            }
        }

        /// 行坐标 → 位移后的行坐标。严格单调（导数 = `norm·(1+a·f) > 0`）。
        pub fn map(&self, x: f64) -> f64 {
            let d = x - self.anchor;
            let u = d.abs() / self.range;
            let disp = if u >= 1.0 {
                self.amp * self.range * 0.5
            } else {
                self.amp * self.range * falloff_integral(u)
            };
            let off = if d >= 0.0 { disp } else { -disp };
            self.norm * (x + off - self.base)
        }

        /// 该位置上的局部倍率（用于自检与取证：指针处的值应等于 `max_scale`）。
        pub fn local_scale(&self, x: f64) -> f64 {
            let u = (x - self.anchor).abs() / self.range;
            self.norm * (1.0 + self.amp * falloff(u))
        }

        /// 峰值倍率（指针处）。
        pub fn peak_scale(&self) -> f64 {
            self.local_scale(self.anchor)
        }

        /// 基准行宽。
        pub fn row_w(&self) -> f64 {
            self.row_w
        }
    }
}

// ---------------------------------------------------------------------------
// 外壳几何：真机上跑过的那套 Dock 外观，按「屏幕 + DPI」算
// ---------------------------------------------------------------------------

/// 外壳的 DIP 尺寸。每条都等于**冻结像素 ÷ 1.5**，所以 144 DPI 下逐值复原 M3/M5 实测。
///
/// 这是本 crate 里**唯一的 Dock 几何**；表面作者只该从这里拿数。
/// v0.0.3 应用内那块紧凑 Dock（40 DIP 图标、面板宽随图标数派生、带指示点与四边停靠）
/// 坐标模型不同，已收进 `bins/isled/src/dock_geom.rs`（`bins/*` 不被任何 crate 依赖），
/// 所以共享 crate 里不存在第二套 Dock 尺寸。
mod shell_dip {
    /// 底板宽（972 px @144）。比图标行宽，余量留给鱼眼把行推开。
    pub const PANEL_W: f64 = 648.0;
    /// 底板厚（96 px @144）。
    pub const PANEL_H: f64 = 64.0;
    /// 底板最宽（悬停满格，1012 px @144）。
    pub const PANEL_MAX_W: f64 = 674.666_7;
    /// 图标边长（90 px @144）。
    pub const ICON: f64 = 60.0;
    /// 悬停放大后的边长（112 px @144，约 1.244×）。
    pub const ICON_HOVER: f64 = 74.666_7;
    /// 图标间距（15 px @144）。
    pub const GAP: f64 = 10.0;
    /// 底板圆角（24 px @144）。
    pub const RADIUS: f64 = 16.0;
    /// 玻璃采样外扩（16 px @144）。
    pub const SAMPLE_BAND: f64 = 10.666_7;
    /// DIB 在底板之上/之下各留的余量（20 px @144）：图标放大向上溢出要地方。
    pub const PAD_Y: f64 = 13.333_3;
    /// 底板下沿到屏幕下沿的距离（30 px @144）。
    pub const EDGE_BOTTOM: f64 = 20.0;
    /// DIB 比底板最宽值两侧各多留的取整余量（4 px @144）。
    pub const DIB_PAD_X: f64 = 2.666_7;
    /// 鱼眼影响半径（135 px @144，与 `tokens::size::DOCK_MAGNIFY_RANGE` 同为 90 DIP）。
    pub const MAGNIFY_RANGE: f64 = 90.0;
}

/// Dock 的窗口 / 底板 / 图标行几何，全部由「实际主屏尺寸 + 实际 DPI」算出。
///
/// 存在的理由：`isle-dock` 原来把 144 DPI 的像素写成 `const`（`WIN_X=770`、
/// `DIB_W=1020`…），换块屏或换个 DPI 就全错。这里同一套数字用 DIP 重述，
/// 窗口落位改由屏幕尺寸决定，`isle-dock` 的窗口、命中矩形、玻璃采样板都从这里取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shell {
    pub dpi: u32,
    /// 底板宽（像素，静止态）
    pub panel_w: i32,
    pub panel_h: i32,
    /// 底板最宽（悬停满格）
    pub panel_max_w: i32,
    pub icon: i32,
    pub icon_hover: i32,
    pub gap: i32,
    pub radius: i32,
    /// 玻璃在底板外多采一圈
    pub sample_band: i32,
    /// 图标放大向上的溢出余量
    pub pad_y: i32,
    /// 命中矩形外扩（= 间距的一半，相邻格不重叠也不留死区）
    pub hit_pad: i32,
    /// 窗口（DIB）尺寸
    pub dib_w: i32,
    pub dib_h: i32,
    /// 底板在 DIB 内的 x（静止态居中）
    pub panel_x: i32,
    /// 窗口左上角（屏幕坐标）
    pub win_x: i32,
    pub win_y: i32,
    /// 底板左上角（屏幕坐标）= 窗口原点 + 板内偏移
    pub panel_screen_x: i32,
    pub panel_screen_y: i32,
    /// 图标行宽（3 格 + 2 间距）
    pub row_w: i32,
    /// 鱼眼影响半径（像素）
    pub magnify_range: i32,
}

impl Shell {
    /// 按主屏物理尺寸与 DPI 算一遍。
    ///
    /// 落位规则：水平居中；竖直时底板下沿离屏幕下沿 [`shell_dip::EDGE_BOTTOM`]。
    /// 退化屏（比窗口还窄/矮）一律**夹住**：窗口原点不小于 0，窗口不越出屏幕右下角，
    /// 底板永远落在 DIB 内 —— 宁可挤在角上，也不出负坐标或负尺寸。
    pub fn for_screen(screen_w: i32, screen_h: i32, dpi: u32) -> Self {
        let dpi = dpi.max(96);
        let icon = px(shell_dip::ICON, dpi).max(1);
        let icon_hover = px(shell_dip::ICON_HOVER, dpi).max(icon);
        let gap = px(shell_dip::GAP, dpi).max(0);
        let radius = px(shell_dip::RADIUS, dpi).max(0);
        let sample_band = px(shell_dip::SAMPLE_BAND, dpi).max(0);
        let pad_y = px(shell_dip::PAD_Y, dpi).max(0);
        let hit_pad = gap / 2;
        let panel_h = px(shell_dip::PANEL_H, dpi).max(1);
        let row_w = 3 * icon + 2 * gap;
        let panel_w = px(shell_dip::PANEL_W, dpi).max(row_w);
        let panel_max_w = px(shell_dip::PANEL_MAX_W, dpi).max(panel_w);
        let screen_w = screen_w.max(0);
        let screen_h = screen_h.max(0);
        // 退化屏（比内容还窄/矮）：窗口收缩到屏幕以内，「不越界」优先于「保留全部内容」，
        // 内容被窗口裁掉是可接受的降级；绝不允许窗口原点为负或尺寸为负。
        let dib_w = (panel_max_w + 2 * px(shell_dip::DIB_PAD_X, dpi).max(1)).min(screen_w.max(1));
        let dib_h = (panel_h + 2 * pad_y).min(screen_h.max(1));
        let panel_x = (dib_w - panel_w).max(0) / 2;

        // 水平居中；屏比窗还窄时贴左边，不出负 x
        let win_x = ((screen_w - dib_w) / 2).clamp(0, (screen_w - dib_w).max(0));
        // 底板下沿离屏幕下沿 EDGE_BOTTOM；屏太矮时夹住：板顶不低于 PAD_Y、
        // 窗口底不越过屏幕下沿
        let edge = px(shell_dip::EDGE_BOTTOM, dpi).max(0);
        let max_panel_y = (screen_h - dib_h + pad_y).max(pad_y);
        let panel_screen_y = (screen_h - edge - panel_h).clamp(pad_y, max_panel_y);
        let win_y = panel_screen_y - pad_y;

        Self {
            dpi,
            panel_w,
            panel_h,
            panel_max_w,
            icon,
            icon_hover,
            gap,
            radius,
            sample_band,
            pad_y,
            hit_pad,
            dib_w,
            dib_h,
            panel_x,
            win_x,
            win_y,
            panel_screen_x: win_x + panel_x,
            panel_screen_y,
            row_w,
            magnify_range: px(shell_dip::MAGNIFY_RANGE, dpi).max(1),
        }
    }

    /// 把「屏幕内坐标」平移成「多显示器桌面坐标」：上面所有计算都以主屏左上角为原点，
    /// 落在非主屏时加一次偏移即可，不用另算一套。
    pub const fn with_origin(self, dx: i32, dy: i32) -> Self {
        Self {
            win_x: self.win_x + dx,
            win_y: self.win_y + dy,
            panel_screen_x: self.panel_screen_x + dx,
            panel_screen_y: self.panel_screen_y + dy,
            ..self
        }
    }

    /// 窗口矩形（屏幕坐标）：`(x, y, w, h)`。
    pub const fn window_rect(&self) -> (i32, i32, i32, i32) {
        (self.win_x, self.win_y, self.dib_w, self.dib_h)
    }

    /// 底板矩形（屏幕坐标）。
    pub const fn panel_rect(&self) -> (i32, i32, i32, i32) {
        (
            self.panel_screen_x,
            self.panel_screen_y,
            self.panel_w,
            self.panel_h,
        )
    }

    /// 玻璃采样矩形（屏幕坐标）：以底板中心为中心、按「底板最宽 + 两侧外扩」取一整块。
    ///
    /// 它**故意比窗口更宽**（144 DPI 下 1044 px vs 窗口 1020 px）：玻璃要把板外的后景也采进来，
    /// 抓屏区域本来就不必落在窗口里。横向按最宽态取，是为了悬停时底板变宽不用重算采样板。
    pub const fn sample_rect(&self) -> (i32, i32, i32, i32) {
        let x = self.panel_screen_x + self.panel_w / 2 - self.panel_max_w / 2 - self.sample_band;
        let y = self.panel_screen_y - self.sample_band;
        (
            x,
            y,
            self.panel_max_w + 2 * self.sample_band,
            self.panel_h + 2 * self.sample_band,
        )
    }

    /// 图标行左端在底板内的 x（静止态：行在底板里居中）。
    pub const fn row_left(&self) -> i32 {
        if self.panel_w > self.row_w {
            (self.panel_w - self.row_w) / 2
        } else {
            0
        }
    }

    /// 峰值放大倍率（悬停格长到 `icon_hover`）。
    pub fn magnify_max_scale(&self) -> f64 {
        f64::from(self.icon_hover) / f64::from(self.icon.max(1))
    }
}

/// 自动隐藏状态机：只负责「该不该可见」，动效交给调用方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoHide {
    hidden: bool,
    idle_since_ms: i64,
}

impl AutoHide {
    pub fn new(hidden: bool, now_ms: i64) -> Self {
        Self {
            hidden,
            idle_since_ms: now_ms,
        }
    }

    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// 喂入一次采样，返回可见性是否发生翻转。
    ///
    /// - `hover_in_dock`：指针是否在 Dock（含放大溢出区）内
    /// - `hot_zone`：指针是否在触发区（屏幕底缘窄条 + Dock 横向范围）
    pub fn update(
        &mut self,
        hover_in_dock: bool,
        hot_zone: bool,
        now_ms: i64,
        delay_ms: i64,
    ) -> bool {
        if self.hidden {
            if hot_zone {
                self.hidden = false;
                self.idle_since_ms = now_ms;
                return true;
            }
            return false;
        }
        if hover_in_dock || hot_zone {
            self.idle_since_ms = now_ms;
            return false;
        }
        if now_ms - self.idle_since_ms >= delay_ms.max(0) {
            self.hidden = true;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_endpoints() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-9);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-9);
        assert!(ease_out_cubic(0.5) > 0.5, "easeOut 前段更快");
    }

    #[test]
    fn autohide_shows_on_hot_zone_and_hides_after_delay() {
        let mut a = AutoHide::new(true, 0);
        assert!(a.hidden());
        assert!(a.update(false, true, 100, 300));
        assert!(!a.hidden());

        // 指针离开：未到去抖时间不隐藏
        assert!(!a.update(false, false, 200, 300));
        assert!(!a.hidden());
        // 到点隐藏
        assert!(a.update(false, false, 500, 300));
        assert!(a.hidden());
    }

    #[test]
    fn autohide_does_not_hide_while_hovering() {
        let mut a = AutoHide::new(false, 0);
        for t in [100, 400, 900] {
            assert!(!a.update(true, false, t, 300));
            assert!(!a.hidden());
        }
    }

    /// 文档 §6.1.2 的收敛承诺：180 ms 到 99%，350 ms 内静止，超调 < 3%。
    fn run_spring(frames_ms: &[f32], target: f32) -> (f32, f32, f32) {
        let mut s = Spring::new();
        let mut peak: f32 = 0.0;
        for ms in frames_ms {
            s.step(ms / 1000.0, target);
            peak = peak.max(s.x);
        }
        (s.x, s.v, peak)
    }

    #[test]
    fn spring_reaches_86_percent_in_180ms() {
        // 按 4 ms 一帧推进（240 Hz 屏的实际节拍），累计到 180 ms。
        let frames = vec![4.0_f32; 45];
        let (x, _v, _peak) = run_spring(&frames, 1.0);
        assert!((x - 0.99).abs() < 0.02, "180 ms 应到 ~99%，实测 {x:.3}");
    }

    #[test]
    fn spring_settles_within_400ms_without_big_overshoot() {
        let frames = vec![16.0_f32; 25]; // 400 ms @ 60 Hz
        let (x, v, peak) = run_spring(&frames, 1.0);
        assert!((x - 1.0).abs() < 0.01, "400 ms 后应基本到位，实测 {x:.4}");
        assert!(v.abs() < 0.5, "400 ms 后速度应接近 0，实测 {v:.3}");
        assert!(peak < 1.03, "超调应 < 3%，实测峰值 {peak:.3}");
        assert!(peak > 1.0, "欠阻尼应当有过冲，实测峰值 {peak:.3}");
    }

    #[test]
    fn spring_retarget_keeps_velocity() {
        // 推到一半被反向：位置不跳、速度方向立刻反过来，而不是从 0 重新起。
        let mut s = Spring::new();
        for _ in 0..5 {
            s.step(0.016, 1.0);
        }
        let midway = s.x;
        assert!(
            midway > 0.3 && midway < 0.95,
            "中途位置应在区间内：{midway}"
        );
        let v_before = s.v;
        assert!(v_before > 0.0, "上行阶段速度为正向");
        s.step(0.016, 0.0);
        assert!(
            (s.x - midway).abs() < 0.2,
            "换目标时位置按当前速度连续推进，不得跳变：{midway} → {}",
            s.x
        );
        assert!(s.v < v_before, "换目标后速度立刻被拉回");
    }

    #[test]
    fn spring_dt_is_clamped_and_nonfinite_dropped() {
        let mut s = Spring::new();
        s.step(5.0, 1.0); // 5 s 的长帧按 50 ms 处理
        let after = s.x;
        assert!(after > 0.0 && after < 1.0, "长帧不能一步到位：{after}");
        let snapshot = (s.x, s.v);
        s.step(f32::NAN, 1.0);
        assert_eq!((s.x, s.v), snapshot, "非有限 dt 不得改变状态");
        s.settle(1.0);
        assert_eq!((s.x, s.v), (1.0, 0.0));
    }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    /// 冻结分辨率：外壳几何必须与 M3/M5 真机实测逐值相同。任何一位变了就是回归，
    /// 不许拿「更合理」改写基线。
    #[test]
    fn shell_matches_frozen_geometry_at_2560x1440_144dpi() {
        let s = Shell::for_screen(2560, 1440, 144);
        assert_eq!(s.dpi, 144);
        assert_eq!(s.window_rect(), (770, 1294, 1020, 136));
        assert_eq!(s.panel_rect(), (794, 1314, 972, 96));
        assert_eq!(s.panel_x, 24);
        assert_eq!(s.panel_max_w, 1012);
        assert_eq!((s.icon, s.icon_hover), (90, 112));
        assert_eq!((s.gap, s.radius), (15, 24));
        assert_eq!((s.pad_y, s.sample_band), (20, 16));
        assert_eq!(s.hit_pad, 7);
        assert_eq!((s.row_w, s.row_left()), (300, 336));
        assert_eq!(s.magnify_range, 135);
        assert_eq!(s.sample_rect(), (758, 1298, 1044, 128));
        assert!((s.magnify_max_scale() - 112.0 / 90.0).abs() < 1e-12);
    }

    /// 一组对比值：(窗口矩形, 底板矩形)。
    type Rects = ((i32, i32, i32, i32), (i32, i32, i32, i32));

    fn rect(screen_w: i32, screen_h: i32, dpi: u32) -> Rects {
        let s = Shell::for_screen(screen_w, screen_h, dpi);
        (s.window_rect(), s.panel_rect())
    }

    /// 同一个屏，四档 DPI：外壳按比例长，落位重算。
    #[test]
    fn shell_scales_with_dpi_at_2560x1440() {
        assert_eq!(
            rect(2560, 1440, 96),
            ((939, 1343, 681, 90), (955, 1356, 648, 64))
        );
        assert_eq!(
            rect(2560, 1440, 120),
            ((855, 1318, 849, 114), (874, 1335, 810, 80))
        );
        assert_eq!(
            rect(2560, 1440, 144),
            ((770, 1294, 1020, 136), (794, 1314, 972, 96))
        );
        assert_eq!(
            rect(2560, 1440, 192),
            ((600, 1245, 1359, 182), (631, 1272, 1296, 128))
        );
    }

    /// 同一档 DPI，四种屏：水平居中，竖直仍贴下沿同样的物理边距。
    #[test]
    fn shell_centers_across_screen_sizes_at_144dpi() {
        assert_eq!(
            rect(1920, 1080, 144),
            ((450, 934, 1020, 136), (474, 954, 972, 96))
        );
        assert_eq!(
            rect(2560, 1440, 144),
            ((770, 1294, 1020, 136), (794, 1314, 972, 96))
        );
        assert_eq!(
            rect(3440, 1440, 144),
            ((1210, 1294, 1020, 136), (1234, 1314, 972, 96))
        );
        assert_eq!(
            rect(3840, 2160, 144),
            ((1410, 2014, 1020, 136), (1434, 2034, 972, 96))
        );
    }

    /// 宽高比不同的屏：底板底边离屏幕底边恒为 20 DIP 的像素值。
    #[test]
    fn shell_keeps_bottom_gap_on_odd_aspects() {
        // 5:4
        assert_eq!(
            rect(1280, 1024, 144),
            ((130, 878, 1020, 136), (154, 898, 972, 96))
        );
        // 4:3 @96
        assert_eq!(
            rect(1600, 1200, 96),
            ((459, 1103, 681, 90), (475, 1116, 648, 64))
        );
    }

    /// 屏幕比内容还窄/还矮：窗口收缩进屏幕，原点不为负、宽高不为负。
    #[test]
    fn shell_clamps_on_screens_smaller_than_the_dock() {
        // 底板 972 px 已经比 640 还宽：窗口收到 640，贴左边
        let s = Shell::for_screen(640, 480, 144);
        assert_eq!(s.window_rect(), (0, 334, 640, 136));
        assert_eq!(s.panel_rect(), (0, 354, 972, 96));
        // 320x240 @192：窗口 1359x182 缩到 320x182
        let s = Shell::for_screen(320, 240, 192);
        assert_eq!(s.window_rect(), (0, 45, 320, 182));
        // 800x600 @96：只是略窄，仍居中
        assert_eq!(rect(800, 600, 96), ((59, 503, 681, 90), (75, 516, 648, 64)));
        // 极端：屏高只有 100 px
        let s = Shell::for_screen(100, 100, 192);
        assert_eq!(s.window_rect(), (0, 0, 100, 100));
    }

    /// 落在非主屏：整体平移，尺寸不变（主屏原点是 0,0 时逐值不变）。
    #[test]
    fn shell_shifts_with_monitor_origin() {
        let primary = Shell::for_screen(2560, 1440, 144);
        let on_second = primary.with_origin(2560, 0);
        assert_eq!(on_second.window_rect(), (3330, 1294, 1020, 136));
        assert_eq!(on_second.panel_rect(), (3354, 1314, 972, 96));
        assert_eq!(on_second.dib_w, primary.dib_w);
        // 同一块屏加 (0,0) 偏移必须逐值不变
        assert_eq!(primary.with_origin(0, 0), primary);
    }

    /// 不变量：DPI × 分辨率全矩阵下窗口不出屏、不出负数。
    #[test]
    fn shell_never_leaves_the_screen() {
        for dpi in [96_u32, 120, 144, 192] {
            for (sw, sh) in [
                (1920_i32, 1080_i32),
                (2560, 1440),
                (3440, 1440),
                (3840, 2160),
                (1280, 800),
                (1024, 600),
                (640, 480),
                (320, 240),
            ] {
                let (x, y, w, h) = Shell::for_screen(sw, sh, dpi).window_rect();
                assert!(
                    x >= 0 && y >= 0,
                    "dpi={dpi} screen={sw}x{sh} origin=({x},{y})"
                );
                assert!(w > 0 && h > 0, "dpi={dpi} screen={sw}x{sh} size=({w},{h})");
                assert!(x + w <= sw, "dpi={dpi} screen={sw}x{sh} right={}", x + w);
                assert!(y + h <= sh, "dpi={dpi} screen={sw}x{sh} bottom={}", y + h);
            }
        }
    }

    /// 命中矩形、采样板、图标行都随 DPI 走，不再有 144 常量的影子。
    #[test]
    fn shell_hit_and_sample_follow_dpi() {
        let base = Shell::for_screen(2560, 1440, 144);
        let small = Shell::for_screen(2560, 1440, 96);

        // 图标行：3 格 + 2 间距
        assert_eq!(base.row_w, 3 * base.icon + 2 * base.gap);
        assert_eq!(small.row_w, 3 * small.icon + 2 * small.gap);
        assert_eq!(small.row_w, 200);
        // 行在板内居中
        assert_eq!(base.row_left(), (base.panel_w - base.row_w) / 2);
        assert_eq!(small.row_left(), (small.panel_w - small.row_w) / 2);
        // 采样板：以底板中心为中心，比板最宽态每侧多 sample_band
        let (sx, sy, sw, sh) = base.sample_rect();
        assert_eq!(sx + sw / 2, base.panel_screen_x + base.panel_w / 2);
        assert_eq!(sw, base.panel_max_w + 2 * base.sample_band);
        assert_eq!(sh, base.panel_h + 2 * base.sample_band);
        assert_eq!(sy, base.panel_screen_y - base.sample_band);
        // 96 DPI 下同一套关系成立
        let (sx96, _, sw96, sh96) = small.sample_rect();
        assert_eq!(sx96 + sw96 / 2, small.panel_screen_x + small.panel_w / 2);
        assert_eq!(sh96, small.panel_h + 2 * small.sample_band);
    }

    /// 守门：Dock 几何在本 crate 里只有 [`Shell::for_screen`] 这一条入口，
    /// 每个字段都必须等于「常量 → DIP → 像素」重算出来的值。
    ///
    /// 这条能真实失效：把任一派生改回硬编码（例如 panel_w 固定 972、hit_pad 固定 7、
    /// 纵向落位不按 EDGE_BOTTOM 夹取），或让某个字段脱离对应常量，都会在这里红。
    /// 换屏 / 换 DPI 的实机验证仍是「待验（只有单测覆盖）」，这条只是把单测面铺满。
    #[test]
    fn shell_is_the_only_dock_geometry_entry() {
        let screens = [
            (1280, 720),
            (1920, 1080),
            (2560, 1440),
            (3440, 1440),
            (3840, 2160),
        ];
        for &(sw, sh) in &screens {
            for dpi in [96u32, 120, 144, 168, 192] {
                let s = Shell::for_screen(sw, sh, dpi);
                let q = |dip: f64| px(dip, s.dpi);
                let at = format!("{sw}x{sh}@{}dpi", s.dpi);

                let icon = q(shell_dip::ICON).max(1);
                let icon_hover = q(shell_dip::ICON_HOVER).max(icon);
                let gap = q(shell_dip::GAP).max(0);
                let sample_band = q(shell_dip::SAMPLE_BAND).max(0);
                let pad_y = q(shell_dip::PAD_Y).max(0);
                let panel_h = q(shell_dip::PANEL_H).max(1);
                let row_w = 3 * icon + 2 * gap;
                let panel_w = q(shell_dip::PANEL_W).max(row_w);
                let panel_max_w = q(shell_dip::PANEL_MAX_W).max(panel_w);
                let sw = sw.max(0);
                let sh = sh.max(0);
                let dib_w = (panel_max_w + 2 * q(shell_dip::DIB_PAD_X).max(1)).min(sw.max(1));
                let dib_h = (panel_h + 2 * pad_y).min(sh.max(1));
                let panel_x = (dib_w - panel_w).max(0) / 2;
                let win_x = ((sw - dib_w) / 2).clamp(0, (sw - dib_w).max(0));
                let edge = q(shell_dip::EDGE_BOTTOM).max(0);
                let max_panel_y = (sh - dib_h + pad_y).max(pad_y);
                let panel_screen_y = (sh - edge - panel_h).clamp(pad_y, max_panel_y);

                assert_eq!((s.icon, s.icon_hover), (icon, icon_hover), "{at} 图标");
                assert_eq!((s.gap, s.hit_pad), (gap, gap / 2), "{at} 间距与命中余量");
                assert_eq!(s.radius, q(shell_dip::RADIUS).max(0), "{at} 圆角");
                assert_eq!(
                    (s.sample_band, s.pad_y),
                    (sample_band, pad_y),
                    "{at} 采样外扩"
                );
                assert_eq!((s.panel_h, s.panel_w), (panel_h, panel_w), "{at} 底板");
                assert_eq!(s.panel_max_w, panel_max_w, "{at} 底板最宽");
                assert_eq!(
                    s.row_left(),
                    if panel_w > row_w {
                        (panel_w - row_w) / 2
                    } else {
                        0
                    },
                    "{at} 图标行左端"
                );
                assert_eq!((s.dib_w, s.dib_h), (dib_w, dib_h), "{at} DIB");
                assert_eq!(
                    (s.panel_x, s.panel_screen_x),
                    (panel_x, win_x + panel_x),
                    "{at} 板内偏移"
                );
                assert_eq!(
                    (s.win_x, s.win_y),
                    (win_x, panel_screen_y - pad_y),
                    "{at} 窗口原点"
                );
                assert_eq!(s.panel_screen_y, panel_screen_y, "{at} 板下沿");
                assert_eq!(
                    s.magnify_range,
                    q(shell_dip::MAGNIFY_RANGE).max(1),
                    "{at} 鱼眼半径"
                );
                assert_eq!(
                    s.window_rect(),
                    (win_x, panel_screen_y - pad_y, dib_w, dib_h),
                    "{at} 窗口矩形"
                );
                assert_eq!(
                    s.panel_rect(),
                    (win_x + panel_x, panel_screen_y, panel_w, panel_h),
                    "{at} 底板矩形"
                );
                assert_eq!(s.row_w, row_w, "{at} 图标行宽");
                assert_eq!(
                    s.sample_rect(),
                    (
                        win_x + panel_x + panel_w / 2 - panel_max_w / 2 - sample_band,
                        panel_screen_y - sample_band,
                        panel_max_w + 2 * sample_band,
                        panel_h + 2 * sample_band
                    ),
                    "{at} 采样板"
                );
            }
        }
    }
}
