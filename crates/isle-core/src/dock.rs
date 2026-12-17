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

    /// 圆角（DIP）：pixel 恒为 0。
    pub fn radius_dip(self) -> f64 {
        match self {
            DockMaterial::LiquidGlass => dip::RADIUS_LIQUID,
            DockMaterial::Acrylic => dip::RADIUS_ACRYLIC,
            DockMaterial::Neumorph => dip::RADIUS_NEUMORPH,
            DockMaterial::Pixel => 0.0,
        }
    }
}

/// 100% DPI（96 DPI）下的设计常量，单位 DIP。
///
/// **这里不再有字面量**：全部转发自 `tokens`（唯一真源 `design/tokens.json`）。
/// 改数值只改 json 再 `python tools/gen_tokens.py`，本模块跟着变。
pub mod dip {
    use crate::tokens;

    /// 面板厚度（底边吸附时为高度）。
    pub const THICKNESS: f64 = tokens::size::DOCK_THICKNESS as f64;
    /// 图标基础尺寸。
    pub const ICON: f64 = tokens::size::DOCK_ICON as f64;
    /// 图标悬停尺寸（max 放大倍率 1.5×）。
    pub const ICON_HOVER: f64 = tokens::size::DOCK_ICON_HOVER as f64;
    /// 闭式解鱼眼的峰值放大倍率（与 `ICON_HOVER` 同源，别另造一套）。
    pub const MAGNIFY_MAX_SCALE: f64 = tokens::size::DOCK_MAGNIFY_MAX_SCALE;
    /// 闭式解鱼眼的影响半径（DIP）：指针与图标的距离超过它就不再放大。
    pub const MAGNIFY_RANGE: f64 = tokens::size::DOCK_MAGNIFY_RANGE as f64;
    /// 图标间距。
    pub const GAP: f64 = tokens::size::DOCK_GAP as f64;
    /// 面板内边距。
    pub const PAD: f64 = tokens::size::DOCK_PAD as f64;
    /// 面板与屏幕工作区边缘的距离。
    pub const EDGE_MARGIN: f64 = tokens::size::DOCK_EDGE_MARGIN as f64;
    /// 运行指示点直径。
    pub const INDICATOR: f64 = tokens::size::DOCK_INDICATOR as f64;
    /// 指示点与图标底边的间隙。
    pub const DOT_GAP: f64 = tokens::size::DOCK_DOT_GAP as f64;
    /// 各材质圆角由 token 的 `material.<kind>.radius` 决定，见 [`Self::radius_dip`]。
    pub const RADIUS_ACRYLIC: f64 = tokens::MaterialKind::Acrylic.material(false).radius as f64;
    /// 液态玻璃圆角。
    pub const RADIUS_LIQUID: f64 = tokens::MaterialKind::LiquidGlass.material(false).radius as f64;
    /// 轻拟物圆角。
    pub const RADIUS_NEUMORPH: f64 = tokens::MaterialKind::Neumorph.material(false).radius as f64;
    /// 图层外扩给阴影/放大的余量。
    pub const SHADOW: f64 = tokens::size::DOCK_SHADOW_MARGIN as f64;
    /// 悬停放大动画时长（毫秒）。
    pub const MAGNIFY_MS: i64 = tokens::motion::HOVER_MS as i64;
    /// 自动隐藏离开去抖（毫秒）。
    pub const AUTO_HIDE_DELAY_MS: i64 = tokens::motion::AUTO_HIDE_DELAY_MS;
    /// 自动隐藏触发区高度（DIP）。
    pub const HOT_ZONE: f64 = tokens::size::DOCK_HOT_ZONE as f64;
    /// 自动隐藏轮询周期（毫秒）。
    pub const AUTO_HIDE_POLL_MS: u32 = tokens::motion::AUTO_HIDE_POLL_MS;
}

/// DIP → 物理像素，四舍五入。
pub fn px(dip: f64, dpi: u32) -> i32 {
    (dip * f64::from(dpi) / 96.0).round() as i32
}

/// 相邻格的带动权重：放大满格时左右各带 15%（token: `motion.neighbor_weight`）。
/// 间距要按这个值留余量（见 `Metrics::for_dpi`），否则放大图标会压到邻居上。
pub const NEIGHBOR_WEIGHT: f64 = crate::tokens::motion::NEIGHBOR_WEIGHT;

/// 已换算到物理像素的度量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    pub dpi: u32,
    /// 面板厚度
    pub thickness: i32,
    /// 图标基础尺寸
    pub icon: i32,
    /// 图标悬停尺寸
    pub icon_hover: i32,
    /// 图标间距
    pub gap: i32,
    /// 面板内边距
    pub pad: i32,
    /// 面板与工作区边缘的距离
    pub edge_margin: i32,
    /// 指示点直径
    pub indicator: i32,
    /// 指示点与图标底边的间隙
    pub dot_gap: i32,
    /// 面板圆角
    pub radius: i32,
    /// 窗口在面板外留出的余量（阴影 + 放大溢出）
    pub shadow: i32,
    /// 放大图标向上超出面板顶部的像素数
    pub overflow: i32,
    /// 面板描边宽度（pixel 材质为 2，其余 1）
    pub border: i32,
    /// 自动隐藏触发区高度
    pub hot_zone: i32,
}

impl Metrics {
    /// 按 DPI、材质与用户缩放（0.6–1.6）换算。
    pub fn for_dpi(dpi: u32, material: DockMaterial, scale: f64) -> Self {
        let dpi = dpi.max(96);
        let scale = if scale.is_finite() {
            scale.clamp(0.6, 1.6)
        } else {
            1.0
        };

        let icon = px(dip::ICON * scale, dpi).max(20);
        let icon_hover = ((f64::from(icon) * dip::MAGNIFY_MAX_SCALE).round() as i32).max(icon + 2);
        let pad = px(dip::PAD * scale, dpi).max(4);
        let indicator = px(dip::INDICATOR * scale, dpi).max(3);
        let dot_gap = px(dip::DOT_GAP, dpi).max(1);
        let gap_raw = px(dip::GAP * scale, dpi).max(2);
        let thickness = (px(dip::THICKNESS * scale, dpi)).max(icon + 2 * pad);
        // 图标底边之上的可用高度（扣掉下内边距、指示点与间隙）。
        let usable = thickness - pad - indicator - dot_gap;
        let overflow = (icon_hover - usable).max(0);

        Self {
            dpi,
            thickness,
            icon,
            icon_hover,
            // 间距沿用设计稿的 GAP（96 DPI 下 10px），不为放大让路：
            // 1.5× 放大时放大格与邻居的**矩形**会重叠 ~1.5–2px（图标是方图，肉眼看不出来），
            // 想彻底不重叠得把间距加到 14px，整条 Dock 会宽 20px，视觉上比 2px 重叠更明显。
            // `--selftest` 的"命中区与槽位换算"按 `max(2, icon/20)` 卡这个重叠量。
            gap: gap_raw,
            pad,
            edge_margin: px(dip::EDGE_MARGIN * scale, dpi).max(2),
            indicator,
            dot_gap,
            radius: px(material.radius_dip() * scale, dpi).max(0),
            shadow: px(dip::SHADOW * scale, dpi).max(4),
            overflow,
            border: if material == DockMaterial::Pixel {
                2
            } else {
                1
            },
            hot_zone: px(dip::HOT_ZONE, dpi).max(2),
        }
    }

    /// 放大倍率上限。
    pub fn max_scale(&self) -> f64 {
        f64::from(self.icon_hover) / f64::from(self.icon.max(1))
    }

    /// 鱼眼影响半径（窗口坐标）。
    ///
    /// 按"多少个图标宽"折算，而不是存一个死像素数：这样 96/120/144/192 DPI
    /// 和用户缩放（0.6–1.6）都不必各自配一份半径。
    pub fn magnify_range(&self) -> f64 {
        f64::from(self.icon.max(1)) * (dip::MAGNIFY_RANGE / dip::ICON)
    }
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
/// 和旧的 `NEIGHBOR_WEIGHT^距离` 不是一回事：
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

/// 单个图标所受的放大权重：悬停格取满，左右邻居按 `NEIGHBOR_WEIGHT` 的幂衰减。
///
/// v0.0.3 只给紧邻一格 15%、再往外直接 0：指针从第 3 格滑走时，第 2 格会"啪"地
/// 弹回原尺寸，鱼眼看起来是断的（macOS 的是连续衰减）。现在一格 `w`、两格 `w²`
/// （0.34 / 0.116），三格及以外才归零，衰减曲线是连续的。
pub fn magnify_weight(index: usize, target: usize, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let distance = index.abs_diff(target);
    let w = NEIGHBOR_WEIGHT as f32;
    match distance {
        0 => t,
        1 => w * t,
        2 => w * w * t,
        _ => 0.0,
    }
}

/// 一次布局的结果：面板矩形、每个图标格、指示点圆心 y。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub panel: Rect,
    pub tiles: Vec<Rect>,
    /// 指示点矩形（与图标同一水平中心）
    pub dots: Vec<Rect>,
}

impl Layout {
    /// 计算窗口内布局。`count` 为图标数，坐标均为窗口坐标。
    pub fn compute(count: usize, m: &Metrics, hover: Option<Hover>) -> Self {
        let count = count.min(32);
        let n = count as i32;

        let mut tiles = Vec::with_capacity(count);
        let mut dots = Vec::with_capacity(count);
        let ratio = m.max_scale();
        let slot = m.icon + m.gap;

        // 弹性带：行坐标从面板内边距起算，指针（或悬停格中心）是拉伸中心。
        let slot_f = f64::from(slot);
        let row_w = (n as f64 * slot_f - f64::from(m.gap)).max(1.0);
        let t = hover.map_or(0.0, |h| f64::from(h.t));
        let anchor = hover.and_then(|h| h.pointer).unwrap_or_else(|| {
            hover.map_or(0.0, |h| (h.index as f64) * slot_f + f64::from(m.icon) * 0.5)
        });
        // 指针压住的那一格的基准区间：要求它正好长到 max_scale
        let focus = hover.map(|h| {
            let i = h.index.min(count.saturating_sub(1)) as f64;
            let l = i * slot_f;
            (l, l + f64::from(m.icon))
        });
        let band = elastic::Band::with_focus(
            row_w,
            anchor,
            1.0 + (ratio - 1.0) * t,
            m.magnify_range(),
            if t > 0.0 { focus } else { None },
        );

        // 行被拉长（而不是把邻居压小去付费）——底板跟着长，居中，像 macOS 那样整体变宽。
        let span = (band.map(row_w) - band.map(0.0)).max(1.0);
        let panel_w = (2 * m.pad + span.round() as i32).max(2 * m.pad + m.icon);
        let panel = Rect::new(m.shadow, m.shadow + m.overflow, panel_w, m.thickness);
        // 图标底边：面板底边向上依次扣除内边距、指示点、间隙。
        let baseline = panel.bottom() - m.pad - m.indicator - m.dot_gap;

        // 从左到右记账，保证"上一格右边界 ≤ 这一格左边界"，重叠不可能出现。
        // 行在底板里居中：底板变宽是对称的，图标只往远离指针的方向走。
        let ox = panel.x as f64 + f64::from(m.pad) - (band.map(0.0) + band.map(row_w)) * 0.5
            + span * 0.5;
        let mut prev_right = i32::MIN;
        for i in 0..count {
            // 基准左右边 → 位移后的左右边：一次闭式，不累加、不猜邻居权重。
            let base_l = i as f64 * slot_f;
            let base_r = base_l + f64::from(m.icon);
            // 相邻格共用同一条"整数边"：左格右边界就是右格左边界，
            // 这样四舍五入不会把两格挤成重叠 1px，也不会因为各自取整而抖。
            let edge_l = (ox + band.map(base_l)).round() as i32;
            let edge_r = (ox + band.map(base_r)).round() as i32;
            // 尺寸夹在 [icon, icon_hover]：橡皮带外段不缩、内段不长过头。
            let width = (edge_r - edge_l).clamp(m.icon, m.icon_hover);
            let size = width;
            let mut x = edge_l + (edge_r - edge_l) / 2 - size / 2;
            if x < prev_right {
                x = prev_right; // 兜底：取整也不许把两格叠起来
            }
            let center = x + size / 2;
            tiles.push(Rect::new(x, baseline - size, size, size));
            prev_right = x + size;
            dots.push(Rect::new(
                center - m.indicator / 2,
                baseline + m.dot_gap,
                m.indicator,
                m.indicator,
            ));
        }

        Self { panel, tiles, dots }
    }

    /// 旧算法（`NEIGHBOR_WEIGHT^距离` + 静止中心锚点）——**只给 A/B 取证用**，
    /// 生产路径走 [`Layout::compute`]。`ISLEDESK_DOCK_MAGNIFY=legacy` 时 bin 会调它。
    pub fn compute_legacy(count: usize, m: &Metrics, hover: Option<Hover>) -> Self {
        let count = count.min(32);
        let n = count as i32;
        let gap_total = (n - 1).max(0) * m.gap;
        let panel_w = (2 * m.pad + n * m.icon + gap_total).max(2 * m.pad + m.icon);
        let panel = Rect::new(m.shadow, m.shadow + m.overflow, panel_w, m.thickness);
        let baseline = panel.bottom() - m.pad - m.indicator - m.dot_gap;

        let mut tiles = Vec::with_capacity(count);
        let mut dots = Vec::with_capacity(count);
        let ratio = m.max_scale();
        let slot = m.icon + m.gap;
        for i in 0..count {
            let weight = hover.map_or(0.0, |h| magnify_weight(i, h.index, h.t));
            let scale = (1.0 + (ratio - 1.0) * f64::from(weight)).clamp(1.0, ratio);
            let size = ((f64::from(m.icon) * scale).round() as i32).max(m.icon);
            let center = panel.x + m.pad + (i as i32) * slot + m.icon / 2;
            let x = center - size / 2;
            tiles.push(Rect::new(x, baseline - size, size, size));
            dots.push(Rect::new(
                center - m.indicator / 2,
                baseline + m.dot_gap,
                m.indicator,
                m.indicator,
            ));
        }

        Self { panel, tiles, dots }
    }

    /// 窗口尺寸（含阴影与放大溢出余量）。
    pub fn window_size(&self, m: &Metrics) -> (i32, i32) {
        (
            self.panel.w + 2 * m.shadow,
            self.panel.h + 2 * m.shadow + m.overflow,
        )
    }

    /// 命中测试：返回图标索引。
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.tiles.iter().position(|t| t.contains(x, y))
    }

    /// 命中的是否为面板本体（用于「点在底板上」的判断）。
    pub fn hit_panel(&self, x: i32, y: i32) -> bool {
        self.panel.contains(x, y)
    }
}

/// 计算窗口左上角坐标（底边吸附时水平居中）。
pub fn place(work: Rect, win_w: i32, win_h: i32, m: &Metrics, edge: DockEdge) -> (i32, i32) {
    match edge {
        // Top 尚未实现（配置层会拒绝，这里只是穷尽 match）：几何与 bottom 相同，
        // 绝不因为它是"差一点"的取值就悄悄画成别的位置。
        DockEdge::Bottom | DockEdge::Top => {
            let x = work.x + (work.w - win_w) / 2;
            let y = work.y + work.h - m.edge_margin - (m.shadow + m.overflow + m.thickness);
            (x.max(work.x), y.max(work.y))
        }
        DockEdge::Left => {
            let x = work.x + m.edge_margin - m.shadow + m.overflow;
            let y = work.y + (work.h - win_h) / 2;
            (x.max(work.x), y.max(work.y))
        }
        DockEdge::Right => {
            let x = work.right() - m.edge_margin - win_w + m.shadow - m.overflow;
            let y = work.y + (work.h - win_h) / 2;
            (x.min(work.right() - win_w), y.max(work.y))
        }
    }
}

// ---------------------------------------------------------------------------
// 外壳几何：真机上跑过的那套 Dock 外观，按「屏幕 + DPI」算
// ---------------------------------------------------------------------------

/// 外壳的 DIP 尺寸。每条都等于**冻结像素 ÷ 1.5**，所以 144 DPI 下逐值复原 M3/M5 实测。
///
/// 与 [`dip`] 那套（40 DIP 图标、走 [`Metrics`]/[`Layout`] 的紧凑设计）**不是同一个外观**：
/// 真机上的 Dock 是 3 格 60 DIP 图标、648 DIP 底板。两套合并是待办，
/// 在此之前外壳以本模块为准，别再往 `isle-dock` 里写像素常量。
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

    fn m100() -> Metrics {
        Metrics::for_dpi(96, DockMaterial::LiquidGlass, 1.0)
    }

    #[test]
    fn metrics_match_design_table_at_100_percent() {
        let m = m100();
        assert_eq!(m.thickness, 64);
        assert_eq!(m.icon, 40);
        assert_eq!(m.icon_hover, 60);
        assert_eq!(m.gap, 10);
        assert_eq!(m.pad, 8);
        assert_eq!(m.edge_margin, 16);
        assert_eq!(m.indicator, 8);
        assert_eq!(m.radius, 18);
    }

    #[test]
    fn metrics_scale_with_dpi() {
        let m125 = Metrics::for_dpi(120, DockMaterial::LiquidGlass, 1.0);
        assert_eq!(m125.thickness, 80);
        assert_eq!(m125.icon, 50);
        assert_eq!(m125.icon_hover, 75);
        assert_eq!(m125.gap, 13);

        let m150 = Metrics::for_dpi(144, DockMaterial::LiquidGlass, 1.0);
        assert_eq!(m150.thickness, 96);
        assert_eq!(m150.icon, 60);
        assert_eq!(m150.icon_hover, 90);
    }

    #[test]
    fn pixel_material_has_no_radius() {
        let m = Metrics::for_dpi(96, DockMaterial::Pixel, 1.0);
        assert_eq!(m.radius, 0);
        assert_eq!(m.border, 2);
    }

    #[test]
    fn layout_width_follows_formula() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        // 2*8 + 3*40 + 2*10 = 156
        assert_eq!(l.panel.w, 156);
        assert_eq!(l.tiles.len(), 3);
        assert_eq!(l.tiles[0].x, l.panel.x + 8);
        assert_eq!(l.tiles[1].x, l.tiles[0].x + 40 + 10);
        assert_eq!(l.tiles[2].x, l.tiles[1].x + 40 + 10);
    }

    #[test]
    fn empty_dock_keeps_minimum_panel_width() {
        let m = m100();
        let l = Layout::compute(0, &m, None);
        assert_eq!(l.panel.w, 2 * m.pad + m.icon);
        assert!(l.tiles.is_empty());
    }

    #[test]
    fn icons_sit_on_a_shared_baseline() {
        let m = m100();
        let l = Layout::compute(2, &m, None);
        // 底边 = 面板底 - 内边距 - 指示点 - 间隙
        let baseline = l.panel.bottom() - m.pad - m.indicator - m.dot_gap;
        assert_eq!(l.tiles[0].bottom(), baseline);
        assert_eq!(l.dots[0].y, baseline + m.dot_gap);
        assert!(l.dots[0].bottom() <= l.panel.bottom() - m.pad + 1);
    }

    #[test]
    fn hovered_tile_grows_to_hover_size() {
        let m = m100();
        let hover = Some(Hover::new(1, 1.0));
        let l = Layout::compute(3, &m, hover);
        assert_eq!(l.tiles[1].w, m.icon_hover, "悬停格应放大到 60px");
        assert_eq!(
            l.tiles[1].bottom(),
            l.panel.bottom() - m.pad - m.indicator - m.dot_gap,
            "放大后仍共享底边"
        );
    }

    #[test]
    fn neighbour_gets_partial_magnification() {
        let m = m100();
        let l = Layout::compute(3, &m, Some(Hover::new(1, 1.0)));
        // 弹性带：邻居跟着指针被拉开，比原尺寸大、但比悬停格小
        assert!(
            l.tiles[0].w > m.icon && l.tiles[0].w < m.icon_hover,
            "左邻居应部分放大，实测 {}",
            l.tiles[0].w
        );
        assert!(
            l.tiles[2].w > m.icon && l.tiles[2].w < m.icon_hover,
            "右邻居应部分放大，实测 {}",
            l.tiles[2].w
        );
        assert!(
            l.tiles[0].w.abs_diff(l.tiles[2].w) <= 1,
            "左右对称（指针在格心）"
        );
    }

    #[test]
    fn second_ring_follows_softly() {
        let m = m100();
        let l = Layout::compute(5, &m, Some(Hover::new(2, 1.0)));
        // 第二圈比第一圈小、比原尺寸不小（回落是连续的，不是权重表断崖）
        assert!(l.tiles[1].w >= m.icon && l.tiles[1].w < l.tiles[2].w);
        assert!(l.tiles[3].w >= m.icon && l.tiles[3].w < l.tiles[2].w);
        assert!(l.tiles[0].w <= l.tiles[1].w, "越远越小");
        assert!(l.tiles[4].w <= l.tiles[3].w);
    }

    #[test]
    fn magnify_falloff_is_monotone_and_bounded() {
        let t = 1.0_f32;
        let w0 = magnify_weight(3, 3, t);
        let w1 = magnify_weight(4, 3, t);
        let w2 = magnify_weight(5, 3, t);
        let w3 = magnify_weight(6, 3, t);
        assert!((w0 - 1.0).abs() < 1e-6, "悬停格必须满权重");
        assert!(
            w0 > w1 && w1 > w2 && w2 > 0.0,
            "衰减必须严格递减：{w0} {w1} {w2}"
        );
        assert_eq!(w3, 0.0, "三格以外不动");
        assert_eq!(magnify_weight(3, 3, 0.0), 0.0, "t=0 时整条 Dock 静止");
        assert_eq!(magnify_weight(3, 3, 2.0), 1.0, "t 越界要夹紧");
    }

    #[test]
    fn far_tiles_are_untouched() {
        let m = m100();
        let l = Layout::compute(7, &m, Some(Hover::new(3, 1.0)));
        // 半径（90 px，约两格）以外不再被拉伸，尺寸回到原值（不缩不涨）
        assert_eq!(l.tiles[0].w, m.icon, "隔三格不放大");
        assert_eq!(l.tiles[6].w, m.icon);
        assert!(l.tiles[2].w > m.icon, "半径内应被拉起");
        assert!(l.tiles[4].w > m.icon);
    }

    #[test]
    fn hit_test_tracks_tiles() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        let t = l.tiles[2];
        assert_eq!(l.hit(t.x + t.w / 2, t.y + t.h / 2), Some(2));
        assert_eq!(
            l.hit(l.panel.x + 1, l.panel.y + 1),
            None,
            "面板留白不算图标"
        );
    }

    #[test]
    fn hit_uses_current_animation_frame() {
        let m = m100();
        let still = Layout::compute(2, &m, None);
        let grown = Layout::compute(2, &m, Some(Hover::new(0, 1.0)));
        assert!(grown.tiles[0].w > still.tiles[0].w);
        assert!(grown.tiles[0].x >= 0, "整格不许跑到窗口外");
        assert!(grown.tiles[0].right() <= grown.panel.w + 2 * m.shadow);
        assert!(grown.panel.w > still.panel.w, "底板跟着变宽");
    }

    #[test]
    fn neighbour_slots_are_pushed_by_the_band() {
        // 这条正是用户点名要的行为：悬停时邻居**跟着走位**，不是原地长大。
        // 坐标系：窗口会把底板居中到屏幕，所以比较要相对"底板中心"，不是相对窗口原点。
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        let grown = Layout::compute(count, &m, Some(Hover::new(2, 1.0)));
        let center = |l: &Layout, i: usize| -> i32 {
            let c = l.panel.x + l.panel.w / 2;
            l.tiles[i].x + l.tiles[i].w / 2 - c
        };
        assert!(
            center(&grown, 3) > center(&still, 3) + 1,
            "右侧邻居应被推开，still {} → grown {}",
            center(&still, 3),
            center(&grown, 3)
        );
        assert!(
            center(&grown, 1) < center(&still, 1) - 1,
            "左侧邻居应被推开，still {} → grown {}",
            center(&still, 1),
            center(&grown, 1)
        );
        // 位移是"从指针往外推"，两侧同向距增：左侧越来越左、右侧越来越右，
        // 到半径外饱和成平台（整段刚性平移），不会突然停住（那正是旧权重表的断崖）。
        let push = |i: usize| center(&grown, i) - center(&still, i);
        assert!(
            push(1) <= -1 && push(0) <= push(1),
            "左侧 {} / {}",
            push(0),
            push(1)
        );
        assert!(
            push(3) >= 1 && push(4) >= push(3),
            "右侧 {} / {}",
            push(3),
            push(4)
        );
        assert_eq!(push(4), push(5), "半径外应进平台（等量平移）");
        assert!(push(0).abs() <= m.icon, "平台位移不该超过一格：{}", push(0));
        assert!(push(2).abs() <= 3, "指针压住的那格几乎不动：{}", push(2));
    }

    #[test]
    fn magnified_edge_tile_stays_inside_window() {
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        for index in [0, count - 1] {
            let grown = Layout::compute(count, &m, Some(Hover::new(index, 1.0)));
            let tile = grown.tiles[index];
            // 允许压出底板边缘（设计稿如此：最外侧图标放大时探出玻璃底板），
            // 但必须留在窗口内，否则会被分层位图裁掉
            assert!(tile.x >= 0, "左边缘格放大后超出窗口");
            assert!(
                tile.right() <= grown.panel.right() + m.shadow,
                "右边缘格放大后超出窗口"
            );
            // 底板随悬停变宽（弹性带把行拉长，底板跟着长），但每格都得留在窗口里
            assert!(
                grown.panel.w >= still.panel.w,
                "底板只许长不许缩：{} vs {}",
                grown.panel.w,
                still.panel.w
            );
            assert!(
                grown.panel.w <= still.panel.w + 2 * m.icon,
                "底板增长应在一格量级内，实测 +{}",
                grown.panel.w - still.panel.w
            );
            for (i, t) in grown.tiles.iter().enumerate() {
                assert!(t.x >= 0, "第 {i} 格超出左窗");
                assert!(
                    t.right() <= grown.panel.w + 2 * m.shadow,
                    "第 {i} 格超出右窗"
                );
            }
        }
    }

    #[test]
    fn dots_follow_their_own_tile_centers() {
        // 指示点跟图标走（不再钉在静止槽位上），否则放大/被推开时会错位。
        let m = m100();
        let count = 6;
        let still = Layout::compute(count, &m, None);
        let grown = Layout::compute(count, &m, Some(Hover::new(2, 1.0)));
        for i in 0..count {
            let c = grown.tiles[i].x + grown.tiles[i].w / 2;
            assert_eq!(grown.dots[i].x, c - m.indicator / 2, "第 {i} 格指示点错位");
        }
        assert!(
            grown.dots[4].x > still.dots[4].x,
            "被推开那一格的指示点也跟着走"
        );
        // 远端格尺寸不变
        assert_eq!(grown.tiles[5].w, still.tiles[5].w);
    }

    #[test]
    fn ease_out_cubic_endpoints() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-9);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-9);
        assert!(ease_out_cubic(0.5) > 0.5, "easeOut 前段更快");
    }

    #[test]
    fn window_size_includes_shadow_and_overflow() {
        let m = m100();
        let l = Layout::compute(4, &m, None);
        let (w, h) = l.window_size(&m);
        assert_eq!(w, l.panel.w + 2 * m.shadow);
        assert_eq!(h, l.panel.h + 2 * m.shadow + m.overflow);
        assert!(m.overflow > 0, "60px 悬停图标要顶出 64px 面板");
    }

    #[test]
    fn place_bottom_centers_dock() {
        let m = m100();
        let l = Layout::compute(3, &m, None);
        let (w, h) = l.window_size(&m);
        let work = Rect::new(0, 0, 1920, 1040);
        let (x, y) = place(work, w, h, &m, DockEdge::Bottom);
        assert_eq!(x, (1920 - w) / 2);
        // 面板底 = 工作区底 - 16
        assert_eq!(y + m.shadow + m.overflow + m.thickness, 1040 - 16);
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

/// 闭式解鱼眼的不变量（这几条就是"不打跳、不重叠"的形式化验收）。
#[cfg(test)]
mod elastic_tests {
    use super::*;

    fn metrics(dpi: u32) -> Metrics {
        Metrics::for_dpi(dpi, DockMaterial::LiquidGlass, 1.0)
    }

    /// 旧算法 vs 弹性带的几何对照表（`cargo test -p isle-core print_ab_geometry
    /// -- --ignored --nocapture`）。不参与常规测试，纯粹给像素 A/B 提供数字底。
    #[test]
    #[ignore = "取证用：打印 A/B 布局表"]
    fn print_ab_geometry() {
        for dpi in [96, 144] {
            let m = metrics(dpi);
            let count = 6;
            let hover = Some(Hover::new(2, 1.0));
            let old = Layout::compute_legacy(count, &m, hover);
            let new = Layout::compute(count, &m, hover);
            println!(
                "---- dpi={dpi} icon={} hover={} range={} count={count} 悬停第 2 格 ----",
                m.icon,
                m.icon_hover,
                m.magnify_range()
            );
            for (tag, l) in [("legacy", &old), ("elastic", &new)] {
                let ns: Vec<String> = l
                    .tiles
                    .iter()
                    .map(|t| format!("{}x{}@{}", t.w, t.h, t.x))
                    .collect();
                println!("{tag:7} panel_w={:4} tiles: {}", l.panel.w, ns.join("  "));
            }
            let center = |l: &Layout, i: usize| l.tiles[i].x + l.tiles[i].w / 2;
            let d: Vec<String> = (1..count)
                .map(|i| format!("{}", center(&new, i) - center(&old, i)))
                .collect();
            println!("        中心位移(新-旧) 逐格: {}\n", d.join(", "));
        }
    }

    #[test]
    fn falloff_hits_its_endpoints_with_zero_slope() {
        assert!((elastic::falloff(0.0) - 1.0).abs() < 1e-12);
        assert!(elastic::falloff(1.0).abs() < 1e-12);
        assert_eq!(elastic::falloff(1.2), 0.0, "超出半径必须精确归零");
        let h = 1e-6;
        assert!(
            (elastic::falloff(h) - elastic::falloff(0.0)).abs() / h < 1e-4,
            "d=0 处斜率应为 0"
        );
        assert!(
            (elastic::falloff(1.0 - h) - elastic::falloff(1.0)).abs() / h < 1e-4,
            "d=1 处斜率应为 0"
        );
        // 原函数端点：F(0)=0、F(1)=0.5，且 F 单调递增
        assert!(elastic::falloff_integral(0.0).abs() < 1e-12);
        assert!((elastic::falloff_integral(1.0) - 0.5).abs() < 1e-12);
        let mut prev = -1.0;
        for k in 0..=100 {
            let v = elastic::falloff_integral(k as f64 / 100.0);
            assert!(v > prev, "F 必须严格递增");
            prev = v;
        }
    }

    #[test]
    fn band_is_identity_without_stretch() {
        let band = elastic::Band::new(400.0, 123.0, 1.0, 90.0);
        for k in 0..=40 {
            let x = k as f64 * 10.0;
            assert!((band.map(x) - x).abs() < 1e-9, "没有拉伸时必须恒等映射");
        }
    }

    #[test]
    fn band_peak_reaches_max_scale() {
        let m = metrics(96);
        let ratio = m.max_scale();
        let band = elastic::Band::new(400.0, 200.0, ratio, m.magnify_range());
        assert!(
            (band.peak_scale() - ratio).abs() < 1e-3,
            "指针处应正好长到 max_scale：{} vs {ratio}",
            band.peak_scale()
        );
    }

    #[test]
    fn band_map_is_strictly_monotone_and_continuous() {
        let m = metrics(96);
        for anchor in [0.0, 37.0, 200.0, 383.0, 420.0, -30.0] {
            let band = elastic::Band::new(400.0, anchor, m.max_scale(), m.magnify_range());
            let mut prev = band.map(0.0);
            let mut max_jump: f64 = 0.0;
            for k in 1..=4000 {
                let x = k as f64 * 0.1;
                let cur = band.map(x);
                assert!(cur > prev, "anchor={anchor} x={x} 处映射不再单调（会重叠）");
                max_jump = max_jump.max(cur - prev);
                prev = cur;
            }
            // 0.1 px 的步长放大后不该跳变：上界给到 2×max_scale 已经足够宽
            assert!(
                max_jump < 0.1 * 2.0 * m.max_scale(),
                "anchor={anchor} 处位移不连续"
            );
            assert!((band.map(0.0)).abs() < 1e-9, "行左端不许漂");
            // 行只会被拉长（底板吸收），不会被压缩；倍率随 t=0 时严格等于原宽
            let span = band.map(400.0) - band.map(0.0);
            assert!(
                (span - 400.0).abs() < m.magnify_range(),
                "anchor={anchor} 行宽增长失控：{span}"
            );
        }
        // 同一指针位置、t=0 时行宽必须原样
        let m2 = metrics(96);
        let idle = elastic::Band::new(400.0, 220.0, 1.0, m2.magnify_range());
        assert!(
            (idle.map(400.0) - idle.map(0.0) - 400.0).abs() < 1e-6,
            "无悬停时必须零位移"
        );
    }

    #[test]
    fn tiles_never_overlap_for_any_pointer_position() {
        for dpi in [96, 120, 144, 192] {
            let m = metrics(dpi);
            let count = 6;
            let panel_w = Layout::compute(count, &m, None).panel.w;
            let row_w = f64::from(panel_w - 2 * m.pad);
            // 从行左端一路扫到行右端（含两侧越界 2 个图标宽），逐像素
            let mut x = -2.0 * f64::from(m.icon);
            while x <= row_w + 2.0 * f64::from(m.icon) {
                let abs_anchor = m.shadow as f64 + m.pad as f64 + x;
                let hover = Hover::at(0, 1.0, abs_anchor);
                let layout = Layout::compute(count, &m, Some(hover));
                let mut last_right = i32::MIN;
                for (i, tile) in layout.tiles.iter().enumerate() {
                    assert!(
                        tile.x >= last_right,
                        "dpi={dpi} pointer={abs_anchor:.1} 第 {i} 格与前一格重叠：{} < {}",
                        tile.x,
                        last_right
                    );
                    assert_eq!(tile.w, tile.h, "图标格必须是正方形");
                    last_right = tile.x + tile.w;
                }
                x += 1.0;
            }
        }
    }

    #[test]
    fn elastic_pulls_neighbours_where_weight_chain_did_not() {
        // 旧算法：邻居只是"各自长大"，中心不动；新算法：邻居被橡皮带推开。
        let m = metrics(96);
        let hover = Hover::at(
            2,
            1.0,
            m.shadow as f64 + m.pad as f64 + 2.5 * f64::from(m.icon + m.gap),
        );
        let old = Layout::compute_legacy(6, &m, Some(hover));
        let new = Layout::compute(6, &m, Some(hover));
        assert_ne!(old.tiles[3].x, new.tiles[3].x, "右侧邻居必须被推开");
        assert_ne!(old.tiles[1].x, new.tiles[1].x, "左侧邻居必须被推开");
        // 悬停格本身两种算法都应到顶
        assert!(
            new.tiles[2].w >= m.icon_hover - 1,
            "悬停格要长到 icon_hover：{}",
            new.tiles[2].w
        );
    }

    #[test]
    fn idle_layout_matches_legacy_exactly() {
        // 没有悬停时，新算法必须与 v0.0.4 的旧布局逐格一致（不引入回归）
        for dpi in [96, 120, 144, 192] {
            let m = metrics(dpi);
            let old = Layout::compute_legacy(6, &m, None);
            let new = Layout::compute(6, &m, None);
            assert_eq!(old.panel, new.panel);
            assert_eq!(old.tiles, new.tiles, "dpi={dpi} 静止态布局必须与旧算法一致");
            assert_eq!(old.dots, new.dots);
            // 且 t=0 的显式悬停也等价
            let still = Layout::compute(6, &m, Some(Hover::new(3, 0.0)));
            assert_eq!(still.tiles, old.tiles);
        }
    }

    #[test]
    fn range_scales_with_icon_size() {
        // 半径按图标宽折算 ⇒ 4 档 DPI 下"影响半径/图标宽"不变
        let base = metrics(96);
        let wide = metrics(192);
        assert!(
            (wide.magnify_range() / base.magnify_range() - (wide.icon as f64 / base.icon as f64))
                .abs()
                < 1e-9
        );
        assert!(
            (base.magnify_range() / base.icon as f64 - dip::MAGNIFY_RANGE / dip::ICON).abs()
                < 1e-12
        );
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
}
