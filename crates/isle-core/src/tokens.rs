// 由 tools/gen_tokens.py 从 design/tokens.json 生成。DO NOT EDIT。
//
// 这一层是"设计底座"的唯一入口：任何表面（Dock / 顶栏 / 岛 / 设置台）取尺寸、
// 取颜色、取材质，都必须走这里，不许在绘制代码里写字面量。

#![allow(clippy::approx_constant)]

/// 预乘前的直通颜色（线性 sRGB，0..=255 + alpha 0..=1）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// 用于 BGRA 预乘合成。
    pub fn premultiplied(self) -> [u8; 4] {
        let a = self.a.clamp(0.0, 1.0);
        let f = |c: u8| ((c as f32 * a).round().clamp(0.0, 255.0)) as u8;
        [f(self.b), f(self.g), f(self.r), (a * 255.0).round() as u8]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Shadow {
    pub dx: i32,
    pub dy: i32,
    pub blur: i32,
    pub color: Color,
}

#[derive(Clone, Copy, Debug)]
pub struct Border {
    pub width: f32,
    pub color: Color,
}

/// 一套材质参数。深色实例用 `ink` 后缀的常量。
#[derive(Debug)]
pub struct Material {
    pub radius: i32,
    pub fill: Color,
    pub fill_2: Color,
    pub blur: i32,
    pub saturate: f32,
    pub border: Border,
    pub shadow: &'static [Shadow],
    pub sheen_top_alpha: f32,
    pub sheen_mid_alpha: f32,
    pub sheen_glint_alpha: f32,
    pub inner_top_alpha: f32,
    pub inner_bottom_alpha: f32,
    pub inner_bottom_shade_alpha: f32,
    pub texture_alpha: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialKind {
    Acrylic,
    Neumorph,
    LiquidGlass,
    Pixel,
}

impl MaterialKind {
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "acrylic" => Some(Self::Acrylic),
            "neumorph" => Some(Self::Neumorph),
            "liquid-glaze" | "liquid_glass" | "liquid-glass" => Some(Self::LiquidGlass),
            "pixel" => Some(Self::Pixel),
            _ => None,
        }
    }

    /// `ink = true` 取深色壁纸实例。
    pub const fn material(self, ink: bool) -> &'static Material {
        match (self, ink) {
            (Self::Acrylic, false) => &MAT_ACRYLIC,
            (Self::Acrylic, true) => &MAT_ACRYLIC_INK,
            (Self::Neumorph, false) => &MAT_NEUMORPH,
            (Self::Neumorph, true) => &MAT_NEUMORPH_INK,
            (Self::LiquidGlass, false) => &MAT_LIQUID_GLASS,
            (Self::LiquidGlass, true) => &MAT_LIQUID_GLASS_INK,
            (Self::Pixel, false) => &MAT_PIXEL,
            (Self::Pixel, true) => &MAT_PIXEL, // 像素风没有深色实例
        }
    }
}

// ---- 尺寸（DIP，绘制前统一乘 DPI 缩放）----
pub mod size {
    pub const DOCK_THICKNESS: i32 = 64;
    pub const DOCK_ICON: i32 = 40;
    pub const DOCK_ICON_HOVER: i32 = 60;
    /// 闭式解鱼眼的峰值放大倍率（必须与 icon_hover/icon 同源，别另造一套）
    pub const DOCK_MAGNIFY_MAX_SCALE: f64 = 1.5;
    /// 闭式解鱼眼的影响半径（DIP，指针到图标的距离超过它就完全不放大）
    pub const DOCK_MAGNIFY_RANGE: i32 = 90;
    pub const DOCK_GAP: i32 = 10;
    pub const DOCK_PAD: i32 = 8;
    pub const DOCK_INDICATOR: i32 = 8;
    pub const DOCK_EDGE_MARGIN: i32 = 16;
    pub const DOCK_RADIUS: i32 = 16;
    pub const DOCK_SHADOW_MARGIN: i32 = 12;
    pub const DOCK_DOT_GAP: i32 = 3;
    pub const DOCK_HOT_ZONE: i32 = 4;

    pub const BAR_HEIGHT: i32 = 36;
    /// 顶栏窗口到屏幕左 / 右 / 上边缘的距离（DIP）。**只**管窗口落位。
    pub const BAR_SCREEN_MARGIN_X: i32 = 12;
    /// 段内左右内边距（DIP）：文字离段边、按钮贴段右边。**不**参与窗口落位。
    pub const BAR_PAD_X: i32 = 12;
    pub const BAR_SEG_GAP: i32 = 16;
    pub const BAR_RADIUS: i32 = 12;

    pub const ISLAND_H: i32 = 48;
    pub const ISLAND_W: i32 = 128;
    pub const ISLAND_W_EXPANDED: i32 = 320;
    pub const ISLAND_W_MULTI: i32 = 360;
    pub const ISLAND_PAD: i32 = 10;
    pub const ISLAND_RADIUS: i32 = 24;

    // ---- 岛内容（电量 / 音量）----
    /// 电池壳（不含正极）
    pub const ISLAND_BATTERY_W: i32 = 22;
    pub const ISLAND_BATTERY_H: i32 = 12;
    /// 电池正极：贴在壳右侧
    pub const ISLAND_BATTERY_TIP_W: i32 = 3;
    pub const ISLAND_BATTERY_TIP_H: i32 = 6;
    pub const ISLAND_SPEAKER_W: i32 = 14;
    pub const ISLAND_SPEAKER_H: i32 = 14;
    /// 图标与读数之间
    pub const ISLAND_ICON_GAP: i32 = 6;
    /// 电量组与音量组之间（两组各自贴着胶囊的一边）
    pub const ISLAND_GROUP_GAP: i32 = 12;
    /// 读数字号（13 DIP 在 144 dpi 下是 20 px）
    pub const ISLAND_VALUE_FONT: i32 = 13;
    /// 状态词 / 标签字号
    pub const ISLAND_LABEL_FONT: i32 = 11;

    // ---- 岛媒体态（曲目两行 + 进度条 + 三枚传输按钮）----
    /// 传输按钮方框边长（上一首 / 播放暂停 / 下一首同尺寸）
    pub const ISLAND_MEDIA_BTN: i32 = 16;
    /// 相邻两枚按钮之间的空隙
    pub const ISLAND_MEDIA_BTN_GAP: i32 = 6;
    /// 进度条厚度
    pub const ISLAND_MEDIA_BAR_H: i32 = 3;
    /// 副标题底边到进度条的空隙
    pub const ISLAND_MEDIA_BAR_GAP: i32 = 3;
    /// 文本块上下留白（文字本身由 draw_text 垂直居中）
    pub const ISLAND_MEDIA_PAD_Y: i32 = 2;

    pub const STAGE_CARD_W: i32 = 300;
    pub const STAGE_CARD_H: i32 = 190;
    pub const STAGE_CARD_GAP: i32 = 22;
    pub const STAGE_CARD_PAD: i32 = 10;
    pub const STAGE_CARD_RADIUS: i32 = 16;
    pub const STAGE_TITLE_H: i32 = 24;
    /// 舞台卡顶边到屏幕顶边的距离（DIP）
    pub const STAGE_TOP: i32 = 132;

    pub const RADIUS_SCALE: [i32; 13] = [0, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 28];
    pub const SPACING_SCALE: [i32; 13] = [2, 4, 6, 8, 10, 12, 16, 20, 24, 32, 40, 56, 72];
    pub const FONT_SCALE: [i32; 7] = [11, 12, 13, 15, 18, 24, 28];
}

// ---- 色板 ----
pub mod color {
    use super::Color;

    pub const INK_950: Color = Color::rgba(4, 6, 11, 1.0);
    pub const INK_900: Color = Color::rgba(7, 10, 18, 1.0);
    pub const INK_850: Color = Color::rgba(10, 14, 25, 1.0);
    pub const INK_800: Color = Color::rgba(13, 18, 31, 1.0);
    pub const INK_750: Color = Color::rgba(17, 23, 38, 1.0);
    pub const INK_700: Color = Color::rgba(22, 29, 46, 1.0);
    pub const INK_600: Color = Color::rgba(30, 39, 64, 1.0);
    pub const TEXT_1: Color = Color::rgba(237, 242, 250, 1.0);
    pub const TEXT_2: Color = Color::rgba(167, 179, 198, 1.0);
    pub const TEXT_3: Color = Color::rgba(108, 119, 137, 1.0);
    pub const TEXT_4: Color = Color::rgba(74, 84, 104, 1.0);
    pub const ACCENT_1: Color = Color::rgba(111, 227, 210, 1.0);
    pub const ACCENT_2: Color = Color::rgba(124, 140, 248, 1.0);
    pub const ACCENT_3: Color = Color::rgba(255, 182, 115, 1.0);
    pub const OK: Color = Color::rgba(99, 230, 166, 1.0);
    pub const WARN: Color = Color::rgba(255, 200, 107, 1.0);
    pub const DANGER: Color = Color::rgba(255, 107, 114, 1.0);
}

// ---- 材质 ----
/// 材质 acrylic
pub const MAT_ACRYLIC: Material = Material {
    radius: 16,
    fill: Color::rgba(22, 29, 46, 0.120),
    fill_2: Color::rgba(22, 29, 46, 0.300),
    blur: 30,
    saturate: 1.30,
    border: Border {
        width: 1.0,
        color: Color::rgba(255, 255, 255, 0.100),
    },
    shadow: &[Shadow {
        dx: 0,
        dy: 8,
        blur: 24,
        color: Color::rgba(0, 0, 0, 0.120),
    }],
    sheen_top_alpha: 0.100,
    sheen_mid_alpha: 0.030,
    sheen_glint_alpha: 0.000,
    inner_top_alpha: 0.000,
    inner_bottom_alpha: 0.000,
    inner_bottom_shade_alpha: 0.000,
    texture_alpha: 0.000,
};

/// 材质 acrylic（深色实例 .mat--ink 语义）
pub const MAT_ACRYLIC_INK: Material = Material {
    radius: 16,
    fill: Color::rgba(18, 24, 38, 0.550),
    fill_2: Color::rgba(22, 29, 46, 0.300),
    blur: 30,
    saturate: 1.18,
    border: Border {
        width: 1.0,
        color: Color::rgba(255, 255, 255, 0.100),
    },
    shadow: &[Shadow {
        dx: 0,
        dy: 8,
        blur: 24,
        color: Color::rgba(0, 0, 0, 0.300),
    }],
    sheen_top_alpha: 0.100,
    sheen_mid_alpha: 0.030,
    sheen_glint_alpha: 0.000,
    inner_top_alpha: 0.100,
    inner_bottom_alpha: 0.000,
    inner_bottom_shade_alpha: 0.000,
    texture_alpha: 0.000,
};

/// 材质 neumorph
pub const MAT_NEUMORPH: Material = Material {
    radius: 20,
    fill: Color::rgba(26, 34, 51, 1.000),
    fill_2: Color::rgba(30, 39, 64, 1.000),
    blur: 0,
    saturate: 1.00,
    border: Border {
        width: 0.0,
        color: Color::rgba(255, 255, 255, 0.000),
    },
    shadow: &[
        Shadow {
            dx: 6,
            dy: 6,
            blur: 12,
            color: Color::rgba(3, 6, 12, 0.550),
        },
        Shadow {
            dx: -6,
            dy: -6,
            blur: 12,
            color: Color::rgba(122, 142, 180, 0.100),
        },
    ],
    sheen_top_alpha: 0.070,
    sheen_mid_alpha: 0.000,
    sheen_glint_alpha: 0.000,
    inner_top_alpha: 0.180,
    inner_bottom_alpha: 0.000,
    inner_bottom_shade_alpha: 0.000,
    texture_alpha: 0.000,
};

/// 材质 neumorph（深色实例 .mat--ink 语义）
pub const MAT_NEUMORPH_INK: Material = Material {
    radius: 20,
    fill: Color::rgba(35, 44, 65, 1.000),
    fill_2: Color::rgba(30, 39, 64, 1.000),
    blur: 0,
    saturate: 1.00,
    border: Border {
        width: 0.0,
        color: Color::rgba(255, 255, 255, 0.000),
    },
    shadow: &[
        Shadow {
            dx: 6,
            dy: 6,
            blur: 14,
            color: Color::rgba(2, 4, 9, 0.720),
        },
        Shadow {
            dx: -5,
            dy: -5,
            blur: 12,
            color: Color::rgba(120, 140, 180, 0.130),
        },
    ],
    sheen_top_alpha: 0.070,
    sheen_mid_alpha: 0.000,
    sheen_glint_alpha: 0.000,
    inner_top_alpha: 0.180,
    inner_bottom_alpha: 0.000,
    inner_bottom_shade_alpha: 0.000,
    texture_alpha: 0.000,
};

/// 材质 liquid_glass
pub const MAT_LIQUID_GLASS: Material = Material {
    radius: 18,
    fill: Color::rgba(255, 255, 255, 0.180),
    fill_2: Color::rgba(255, 255, 255, 0.100),
    blur: 12,
    saturate: 1.60,
    border: Border {
        width: 1.5,
        color: Color::rgba(255, 255, 255, 0.300),
    },
    shadow: &[
        Shadow {
            dx: 0,
            dy: 4,
            blur: 16,
            color: Color::rgba(0, 0, 0, 0.200),
        },
        Shadow {
            dx: 0,
            dy: 1,
            blur: 2,
            color: Color::rgba(0, 0, 0, 0.140),
        },
    ],
    sheen_top_alpha: 0.170,
    sheen_mid_alpha: 0.055,
    sheen_glint_alpha: 0.120,
    inner_top_alpha: 0.400,
    inner_bottom_alpha: 0.060,
    inner_bottom_shade_alpha: 0.720,
    texture_alpha: 0.050,
};

/// 材质 liquid_glass（深色实例 .mat--ink 语义）
pub const MAT_LIQUID_GLASS_INK: Material = Material {
    radius: 18,
    fill: Color::rgba(9, 14, 24, 0.420),
    fill_2: Color::rgba(9, 14, 24, 0.300),
    blur: 12,
    saturate: 1.60,
    border: Border {
        width: 1.5,
        color: Color::rgba(255, 255, 255, 0.260),
    },
    shadow: &[
        Shadow {
            dx: 0,
            dy: 6,
            blur: 22,
            color: Color::rgba(0, 0, 0, 0.340),
        },
        Shadow {
            dx: 0,
            dy: 1,
            blur: 2,
            color: Color::rgba(0, 0, 0, 0.220),
        },
    ],
    sheen_top_alpha: 0.140,
    sheen_mid_alpha: 0.045,
    sheen_glint_alpha: 0.130,
    inner_top_alpha: 0.340,
    inner_bottom_alpha: 0.050,
    inner_bottom_shade_alpha: 0.850,
    texture_alpha: 0.050,
};

/// 材质 pixel
pub const MAT_PIXEL: Material = Material {
    radius: 0,
    fill: Color::rgba(18, 25, 42, 1.000),
    fill_2: Color::rgba(24, 33, 54, 1.000),
    blur: 0,
    saturate: 1.00,
    border: Border {
        width: 2.0,
        color: Color::rgba(44, 58, 87, 1.000),
    },
    shadow: &[Shadow {
        dx: 2,
        dy: 2,
        blur: 0,
        color: Color::rgba(0, 0, 0, 0.620),
    }],
    sheen_top_alpha: 0.000,
    sheen_mid_alpha: 0.000,
    sheen_glint_alpha: 0.000,
    inner_top_alpha: 0.000,
    inner_bottom_alpha: 0.000,
    inner_bottom_shade_alpha: 0.000,
    texture_alpha: 0.000,
};

// ---- 玻璃合成（isle-win32/src/glass.rs 消费）----
pub mod glass {
    /// 快照年龄上限（毫秒）：超过即过期，必须重采。
    pub const SNAPSHOT_MAX_AGE_MS: u64 = 2000;
    /// 两次重采之间的最小间隔（毫秒），防止事件风暴把 CPU 打满。
    pub const SNAPSHOT_MIN_INTERVAL_MS: u64 = 250;
    /// 采前隐藏窗口后等 DWM 合成一帧的时间，避免采到"正在消失"的自己。
    pub const DWM_SETTLE_MS: u64 = 24;
    /// 会触发重采的事件名（与 `glass::RefreshTrigger` 一一对应）。
    pub const REFRESH_ON: [&str; 7] = [
        "foreground",
        "wallpaper",
        "show",
        "hide",
        "move",
        "display",
        "dpi",
    ];

    /// 可分离高斯：sigma 以 DIP 计，实际像素 = sigma * dpi / 96。
    #[derive(Clone, Copy, Debug)]
    pub struct Blur {
        pub sigma_dip: f32,
        pub downsample: u32,
        pub passes: u32,
        pub edge_mode: &'static str,
    }
    pub const BLUR: Blur = Blur {
        sigma_dip: 6.0,
        downsample: 2,
        passes: 3,
        edge_mode: "extend",
    };

    /// 边缘折射：把边缘带内的采样点沿法线外推，做出"厚玻璃把背景推开"的错觉。
    #[derive(Clone, Copy, Debug)]
    pub struct Refraction {
        pub band_dip: f32,
        pub strength: f32,
        pub samples: u32,
        pub chromatic_dip: f32,
        pub curve: &'static str,
    }
    pub const REFRACTION: Refraction = Refraction {
        band_dip: 9.0,
        strength: 0.95,
        samples: 5,
        chromatic_dip: 0.9,
        curve: "smoothstep",
    };

    /// 上缘高光：macOS 液态玻璃靠这条 1px 线立住"实体感"。
    #[derive(Clone, Copy, Debug)]
    pub struct Highlight {
        pub top_px: i32,
        pub alpha: f32,
        pub fade_ratio: f32,
    }
    pub const HIGHLIGHT: Highlight = Highlight {
        top_px: 1,
        alpha: 0.52,
        fade_ratio: 0.10,
    };

    /// 内阴影：上缘压暗 + 下缘反光；缺了它面板会"浮在纸上"而不是"陷进玻璃"。
    #[derive(Clone, Copy, Debug)]
    pub struct InnerShadow {
        pub top_alpha: f32,
        pub bottom_alpha: f32,
        pub spread_dip: f32,
    }
    pub const INNER_SHADOW: InnerShadow = InnerShadow {
        top_alpha: 0.20,
        bottom_alpha: 0.10,
        spread_dip: 6.0,
    };

    /// 色调映射：对比 / 提亮 / gamma；深色实例再额外压暗。
    #[derive(Clone, Copy, Debug)]
    pub struct Tone {
        pub contrast: f32,
        pub lift: f32,
        pub gamma: f32,
        pub ink_darken: f32,
    }
    pub const TONE: Tone = Tone {
        contrast: 1.05,
        lift: 0.008,
        gamma: 0.96,
        ink_darken: 0.12,
    };

    /// 一套可切换候选（磨砂 / 折射边缘 / 全开）；倍数只作用于上面几组参数。
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Variant {
        pub name: &'static str,
        pub label: &'static str,
        pub blur_mult: f32,
        pub refraction_mult: f32,
        pub highlight_mult: f32,
        pub inner_mult: f32,
    }
    pub const VARIANTS: [Variant; 3] = [
        Variant {
            name: "frosted",
            label: "磨砂（纯模糊，重霜）",
            blur_mult: 1.80,
            refraction_mult: 0.00,
            highlight_mult: 0.45,
            inner_mult: 0.45,
        },
        Variant {
            name: "refract",
            label: "折射边缘（锐利+强透镜）",
            blur_mult: 0.70,
            refraction_mult: 1.80,
            highlight_mult: 0.80,
            inner_mult: 0.90,
        },
        Variant {
            name: "bloom",
            label: "高光+内阴影全开",
            blur_mult: 1.00,
            refraction_mult: 1.00,
            highlight_mult: 1.35,
            inner_mult: 1.25,
        },
    ];
    pub const DEFAULT_VARIANT: &str = "bloom";

    /// 按名字取候选；未知名字返回 `None`。
    pub fn variant(name: &str) -> Option<Variant> {
        match name {
            "frosted" => Some(VARIANTS[0]),
            "refract" => Some(VARIANTS[1]),
            "bloom" => Some(VARIANTS[2]),
            _ => None,
        }
    }

    /// 取候选，名字缺失/未知时退回 `DEFAULT_VARIANT`。
    pub fn variant_or_default(name: Option<&str>) -> Variant {
        name.and_then(variant)
            .or_else(|| variant(DEFAULT_VARIANT))
            .unwrap_or(VARIANTS[0])
    }
}

// ---- 动效 ----
pub mod motion {
    pub const PRESS_MS: i32 = 100;
    pub const HOVER_MS: i32 = 180;
    pub const HIDE_MS: i32 = 180;
    pub const MORPH_MS: i32 = 220;
    pub const MORPH_MULTI_MS: i32 = 260;
    pub const CARD_IN_MS: i32 = 260;
    pub const CARD_OUT_MS: i32 = 180;

    /// 自动隐藏：延迟多久收、轮询间隔、边缘热区（像素）
    pub const AUTO_HIDE_DELAY_MS: i64 = 320;
    pub const AUTO_HIDE_POLL_MS: u32 = 120;
    /// 鱼眼放大时邻居被带动的权重
    pub const NEIGHBOR_WEIGHT: f64 = 0.34;
    /// 玻璃底色的最长保鲜期（ms）：超过就重采，不许拿启动那一瞬的快照当一辈子
    pub const BACKDROP_MAX_AGE_MS: u64 = 1200;
    /// 固定步长推进频率（Hz）：高刷屏上也是这个粒度
    pub const STEP_HZ: f32 = 240.0;

    /// 弹簧定标值（v0.0.2 实测：180 ms 到 99%、峰值超调 ~1.5%、350 ms 静止）
    pub const SPRING_OMEGA: f32 = 22.0;
    pub const SPRING_ZETA: f32 = 0.8;
    pub const SPRING_SETTLE_MS: i32 = 350;
    pub const SPRING_OVERSHOOT_PCT: f32 = 1.5;

    /// 每帧预算 16.6 ms；dt 最多按 3 个帧周期截断（掉帧不补帧）
    pub const FRAME_BUDGET_MS: f32 = 16.6;
    pub const DT_CLAMP_FRAMES: i32 = 3;

    // ---- 灵动岛（M4，独立岛窗）----
    /// 岛展开的标称时长（ms）：192 → 480 px 要在这段时间内到位（与 `SPRING_SETTLE_MS` 同量级）。
    pub const ISLAND_EXPAND_MS: i32 = 340;
    /// 悬停进入延迟（ms）：指针在岛上停这么久才展开（macOS 手感，别做成立即）。
    pub const ISLAND_HOVER_DELAY_MS: u64 = 200;
    /// 离开延迟（ms）：指针离开后这么久收回，避免边缘抖动来回弹。
    pub const ISLAND_LEAVE_DELAY_MS: u64 = 120;
    /// 岛窗弹簧的定步长推进频率（Hz）：每帧按 1/480 s 子步推进，帧率再高也不改步长。
    pub const ISLAND_STEP_HZ: f32 = 480.0;

    // ---- 台前调度（M5，独立舞台窗）----
    /// 舞台卡缩略图的刷新周期（ms）：真缩略图要重抓，但绝不能每帧抓
    pub const STAGE_REFRESH_MS: u32 = 1000;
}

// ---- 透明度与比例（不随主题变，但也不许写死在绘制代码里）----
pub mod opacity {
    /// 指示点：静止 / 悬停
    pub const INDICATOR_IDLE: f32 = 0.700;
    pub const INDICATOR_HOVER: f32 = 1.000;
    /// 悬停格背板
    pub const HOVER_PILL: f32 = 0.060;
    /// 顶部高光带的厚度占面板高度的比例
    pub const SHEEN_BAND_RATIO: f32 = 0.340;
    /// 自动隐藏收起后的窄条厚度（DIP）
    pub const COLLAPSED_SLIVER_DIP: f32 = 6.0;
    /// 玻璃底色模糊半径（DIP，乘 DPI 后才是像素）
    pub const BACKDROP_BLUR_DIP: f32 = 12.0;
    /// 悬停背板圆角占格宽的比例
    pub const ICON_PILL_RATIO: f32 = 0.200;
    /// 指示点外发光半径相对点半径的倍数
    pub const INDICATOR_GLOW: f32 = 1.60;
}

// ---- 外观总线：太阳高度角 -> luminance 0..1 -> 主题 ----
pub mod luminance {
    /// 曲线锚点（高度角°，亮度）。0 = 正午最亮，1 = 夜里最暗。
    pub const CURVE_ALT_DEG: [f32; 3] = [20.0, 0.0, -20.0];
    pub const CURVE_LUMINANCE: [f32; 3] = [0.0, 0.5, 1.0];

    /// 连续亮度跨过 0.5 才切换主题，且需去抖
    pub const QUANTIZE_STEP: f32 = 0.5;
    pub const DEBOUNCE_MS: i32 = 8000;
    pub const THEME_THRESHOLD: f32 = 0.5;

    /// 对锚点做分段线性插值（输入越界自动夹到端点）。
    pub fn from_sun_altitude(alt_deg: f32) -> f32 {
        let (a, l) = (CURVE_ALT_DEG, CURVE_LUMINANCE);
        // 锚点按高度角降序排列（正午在前）
        if alt_deg >= a[0] {
            return l[0];
        }
        if alt_deg <= a[a.len() - 1] {
            return l[l.len() - 1];
        }
        for k in 0..a.len() - 1 {
            if alt_deg <= a[k] && alt_deg >= a[k + 1] {
                let t = (a[k] - alt_deg) / (a[k] - a[k + 1]);
                return l[k] + (l[k + 1] - l[k]) * t;
            }
        }
        l[l.len() - 1]
    }

    /// 是否该用深色实例（`.mat--ink`）：夜里、或亮度高于阈值。
    pub fn wants_ink(luminance: f32) -> bool {
        luminance >= THEME_THRESHOLD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 曲线端点与中点() {
        assert!((luminance::from_sun_altitude(20.0) - 0.0).abs() < 1e-6);
        assert!((luminance::from_sun_altitude(0.0) - 0.5).abs() < 1e-6);
        assert!((luminance::from_sun_altitude(-20.0) - 1.0).abs() < 1e-6);
        // 越界夹紧
        assert!((luminance::from_sun_altitude(70.0) - 0.0).abs() < 1e-6);
        assert!((luminance::from_sun_altitude(-70.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn 预乘不溢出() {
        let c = Color::rgba(200, 100, 50, 0.5);
        let [b, g, r, a] = c.premultiplied();
        assert_eq!((b, g, r, a), (25, 50, 100, 128));
    }

    #[test]
    fn 材质查表() {
        assert_eq!(
            MaterialKind::from_name("liquid-glass"),
            Some(MaterialKind::LiquidGlass)
        );
        let m = MaterialKind::LiquidGlass.material(true);
        assert!(m.fill.a < 0.5, "深色实例必须是墨色低透明度覆盖层");
    }
    #[test]
    fn 玻璃候选齐全() {
        assert_eq!(glass::VARIANTS.len(), 3, "A/B 至少要三套候选");
        assert!(glass::variant("refract").is_some());
        assert_eq!(
            glass::variant_or_default(Some("并不存在")).name,
            glass::DEFAULT_VARIANT
        );
        // 快照年龄上限是本轮的硬约束：必须 ≤ 2 s，否则又会"显示错层旧壁纸"
        // 经 black_box 读常量：避免 clippy::assertions_on_constants 把常量断言判红（CI 是 -D warnings）
        assert!(读(glass::SNAPSHOT_MAX_AGE_MS) <= 2000);
        assert!(读(glass::BLUR.passes) >= 2, "单遍盒式模糊不够，会露出方块");
    }

    /// 透一层 `black_box` 读常量，让断言条件在编译期不可折叠。
    fn 读<T>(v: T) -> T {
        std::hint::black_box(v)
    }
}
