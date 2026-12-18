#!/usr/bin/env python3
"""design/tokens.json -> crates/isle-core/src/tokens.rs

唯一真源是 design/tokens.json。CSS 原型（design/tokens.css）与本生成物都从它派生。
改数值只改 tokens.json，然后：

    python3 tools/gen_tokens.py            # 生成 Rust
    python3 tools/gen_tokens.py --check    # 只校验，不写盘（CI 用）

约束：生成的 tokens.rs 顶部有 DO NOT EDIT，手写补丁会在下次生成时丢失。
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys

# GitHub 的 Windows runner 上 Python 默认 stdout 是 cp1252，打印中文会
# UnicodeEncodeError（v0.0.4 的 CI 就是这么红的：--check 逻辑正确，但最后一行
# 「tokens.rs 与 tokens.json 一致」把进程 print 崩了）。统一改成 UTF-8。
for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8", errors="replace")
    except (AttributeError, ValueError):
        pass
import tempfile
from pathlib import Path

# Windows 的 CI runner 上 stdout 默认是 cp1252，中文 print 会抛 UnicodeEncodeError，
# 于是 --check 明明通过也会被判红（windows job 长期失败就是这个原因）。
# 统一钉成 UTF-8，不依赖平台 locale。
for _stream in (sys.stdout, sys.stderr):
    if hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "design" / "tokens.json"
OUT = ROOT / "crates" / "isle-core" / "src" / "tokens.rs"


def hex_rgb(h: str) -> tuple[int, int, int]:
    h = h.lstrip("#")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def color(c: dict) -> str:
    r, g, b = hex_rgb(c["hex"])
    return f"Color::rgba({r}, {g}, {b}, {c.get('alpha', 1.0):.3f})"


def shadow_list(items: list[dict]) -> str:
    parts = []
    for s in items:
        r, g, b = hex_rgb(s["hex"])
        parts.append(
            f"Shadow {{ dx: {s['x']}, dy: {s['y']}, blur: {s['blur']}, "
            f"color: Color::rgba({r}, {g}, {b}, {s['alpha']:.3f}) }}"
        )
    return "&[" + ", ".join(parts) + "]"


def material(variant: str, m: dict, ink: bool) -> str:
    d = m
    if ink:
        merged = dict(m)
        merged.update(m.get("ink") or {})
        d = merged
    name = variant.upper()
    suffix = "_INK" if ink else ""
    border = d.get("border", m["border"])
    return f"""/// 材质 {variant}{"（深色实例 .mat--ink 语义）" if ink else ""}
pub const MAT_{name}{suffix}: Material = Material {{
    radius: {d['radius']},
    fill: {color(d['fill'])},
    fill_2: {color(d['fill_2'] if 'fill_2' in d else m['fill_2'])},
    blur: {d['blur']},
    saturate: {d['saturate']:.2f},
    border: Border {{ width: {border['width']:.1f}, color: {color(border)} }},
    shadow: {shadow_list(d['shadow'])},
    sheen_top_alpha: {d['sheen_top_alpha']:.3f},
    sheen_mid_alpha: {d['sheen_mid_alpha']:.3f},
    sheen_glint_alpha: {d.get('sheen_glint_alpha', 0.0):.3f},
    inner_top_alpha: {d['inner_top_alpha']:.3f},
    inner_bottom_alpha: {d.get('inner_bottom_alpha', 0.0):.3f},
    inner_bottom_shade_alpha: {d.get('inner_bottom_shade_alpha', 0.0):.3f},
    texture_alpha: {d['texture_alpha']:.3f},
}};
"""


def glass_block(g: dict) -> str:
    """`glass` 段 -> Rust `pub mod glass`。只描述合成做法，颜色仍取 material。"""
    snap = g["snapshot"]
    bl, rf = g["blur"], g["refraction"]
    hi, ins, tn = g["highlight"], g["inner_shadow"], g["tone"]
    on = ", ".join(f'"{s}"' for s in snap["refresh_on"])
    variants = []
    for name, v in g["variants"].items():
        variants.append(
            "    Variant {\n"
            f'        name: "{name}",\n'
            f'        label: "{v["label"]}",\n'
            f'        blur_mult: {v["blur_mult"]:.2f},\n'
            f'        refraction_mult: {v["refraction_mult"]:.2f},\n'
            f'        highlight_mult: {v["highlight_mult"]:.2f},\n'
            f'        inner_mult: {v["inner_mult"]:.2f},\n'
            "    },"
        )
    arms = "\n".join(
        f'            "{name}" => Some(VARIANTS[{i}]),'
        for i, name in enumerate(g["variants"])
    )
    default = g.get("default_variant") or next(iter(g["variants"]))
    nl = chr(10)
    return f'''
// ---- 玻璃合成（isle-win32/src/glass.rs 消费）----
pub mod glass {{
    /// 快照年龄上限（毫秒）：超过即过期，必须重采。
    pub const SNAPSHOT_MAX_AGE_MS: u64 = {snap['max_age_ms']};
    /// 两次重采之间的最小间隔（毫秒），防止事件风暴把 CPU 打满。
    pub const SNAPSHOT_MIN_INTERVAL_MS: u64 = {snap['min_interval_ms']};
    /// 采前隐藏窗口后等 DWM 合成一帧的时间，避免采到"正在消失"的自己。
    pub const DWM_SETTLE_MS: u64 = {snap['dwm_settle_ms']};
    /// 会触发重采的事件名（与 `glass::RefreshTrigger` 一一对应）。
    pub const REFRESH_ON: [&str; {len(snap['refresh_on'])}] = [{on}];

    /// 可分离高斯：sigma 以 DIP 计，实际像素 = sigma * dpi / 96。
    #[derive(Clone, Copy, Debug)]
    pub struct Blur {{
        pub sigma_dip: f32,
        pub downsample: u32,
        pub passes: u32,
        pub edge_mode: &'static str,
    }}
    pub const BLUR: Blur = Blur {{
        sigma_dip: {float(bl['sigma_dip']):.1f},
        downsample: {bl['downsample']},
        passes: {bl['passes']},
        edge_mode: "{bl['edge_mode']}",
    }};

    /// 边缘折射：把边缘带内的采样点沿法线外推，做出"厚玻璃把背景推开"的错觉。
    #[derive(Clone, Copy, Debug)]
    pub struct Refraction {{
        pub band_dip: f32,
        pub strength: f32,
        pub samples: u32,
        pub chromatic_dip: f32,
        pub curve: &'static str,
    }}
    pub const REFRACTION: Refraction = Refraction {{
        band_dip: {float(rf['band_dip']):.1f},
        strength: {rf['strength']:.2f},
        samples: {rf['samples']},
        chromatic_dip: {float(rf['chromatic_dip']):.1f},
        curve: "{rf['curve']}",
    }};

    /// 上缘高光：macOS 液态玻璃靠这条 1px 线立住"实体感"。
    #[derive(Clone, Copy, Debug)]
    pub struct Highlight {{
        pub top_px: i32,
        pub alpha: f32,
        pub fade_ratio: f32,
    }}
    pub const HIGHLIGHT: Highlight = Highlight {{
        top_px: {hi['top_px']},
        alpha: {hi['alpha']:.2f},
        fade_ratio: {hi['fade_ratio']:.2f},
    }};

    /// 内阴影：上缘压暗 + 下缘反光；缺了它面板会"浮在纸上"而不是"陷进玻璃"。
    #[derive(Clone, Copy, Debug)]
    pub struct InnerShadow {{
        pub top_alpha: f32,
        pub bottom_alpha: f32,
        pub spread_dip: f32,
    }}
    pub const INNER_SHADOW: InnerShadow = InnerShadow {{
        top_alpha: {ins['top_alpha']:.2f},
        bottom_alpha: {ins['bottom_alpha']:.2f},
        spread_dip: {float(ins['spread_dip']):.1f},
    }};

    /// 色调映射：对比 / 提亮 / gamma；深色实例再额外压暗。
    #[derive(Clone, Copy, Debug)]
    pub struct Tone {{
        pub contrast: f32,
        pub lift: f32,
        pub gamma: f32,
        pub ink_darken: f32,
    }}
    pub const TONE: Tone = Tone {{
        contrast: {tn['contrast']:.2f},
        lift: {tn['lift']:.3f},
        gamma: {tn['gamma']:.2f},
        ink_darken: {tn['ink_darken']:.2f},
    }};

    /// 一套可切换候选（磨砂 / 折射边缘 / 全开）；倍数只作用于上面几组参数。
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Variant {{
        pub name: &'static str,
        pub label: &'static str,
        pub blur_mult: f32,
        pub refraction_mult: f32,
        pub highlight_mult: f32,
        pub inner_mult: f32,
    }}
    pub const VARIANTS: [Variant; {len(g['variants'])}] = [
{nl.join(variants)}
    ];
    pub const DEFAULT_VARIANT: &str = "{default}";

    /// 按名字取候选；未知名字返回 `None`。
    pub fn variant(name: &str) -> Option<Variant> {{
        match name {{
{arms}
            _ => None,
        }}
    }}

    /// 取候选，名字缺失/未知时退回 `DEFAULT_VARIANT`。
    pub fn variant_or_default(name: Option<&str>) -> Variant {{
        name.and_then(variant)
            .or_else(|| variant(DEFAULT_VARIANT))
            .unwrap_or(VARIANTS[0])
    }}
}}
'''


def generate(t: dict) -> str:
    g, p, mo, lu = t["geometry"], t["palette"], t["motion"], t["luminance"]
    op = t["opacity"]
    out: list[str] = []
    out.append(
        """// 由 tools/gen_tokens.py 从 design/tokens.json 生成。DO NOT EDIT。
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
"""
    )

    # 尺寸
    d, b, i = g["dock"], g["bar"], g["island"]
    ic = i["content"]
    md = i["media"]
    st = g["stage"]
    out.append(
        f"""
// ---- 尺寸（DIP，绘制前统一乘 DPI 缩放）----
pub mod size {{
    pub const DOCK_THICKNESS: i32 = {d['thickness']};
    pub const DOCK_ICON: i32 = {d['icon']};
    pub const DOCK_ICON_HOVER: i32 = {d['icon_hover']};
    /// 闭式解鱼眼的峰值放大倍率（必须与 icon_hover/icon 同源，别另造一套）
    pub const DOCK_MAGNIFY_MAX_SCALE: f64 = {d['magnify_max_scale']};
    /// 闭式解鱼眼的影响半径（DIP，指针到图标的距离超过它就完全不放大）
    pub const DOCK_MAGNIFY_RANGE: i32 = {d['magnify_range']};
    pub const DOCK_GAP: i32 = {d['gap']};
    pub const DOCK_PAD: i32 = {d['pad']};
    pub const DOCK_INDICATOR: i32 = {d['indicator']};
    pub const DOCK_EDGE_MARGIN: i32 = {d['edge_margin']};
    pub const DOCK_RADIUS: i32 = {d['radius']};
    pub const DOCK_SHADOW_MARGIN: i32 = {d['shadow_margin']};
    pub const DOCK_DOT_GAP: i32 = {d['dot_gap']};
    pub const DOCK_HOT_ZONE: i32 = {d['hot_zone']};

    pub const BAR_HEIGHT: i32 = {b['height']};
    /// 顶栏窗口到屏幕左 / 右 / 上边缘的距离（DIP）。**只**管窗口落位。
    pub const BAR_SCREEN_MARGIN_X: i32 = {b['screen_margin_x']};
    /// 段内左右内边距（DIP）：文字离段边、按钮贴段右边。**不**参与窗口落位。
    pub const BAR_PAD_X: i32 = {b['pad_x']};
    pub const BAR_SEG_GAP: i32 = {b['seg_gap']};
    pub const BAR_RADIUS: i32 = {b['radius']};

    pub const ISLAND_H: i32 = {i['h']};
    pub const ISLAND_W: i32 = {i['w']};
    pub const ISLAND_W_EXPANDED: i32 = {i['w_expanded']};
    pub const ISLAND_W_MULTI: i32 = {i['w_multi']};
    pub const ISLAND_PAD: i32 = {i['pad']};
    pub const ISLAND_RADIUS: i32 = {i['radius']};

    // ---- 岛内容（电量 / 音量）----
    /// 电池壳（不含正极）
    pub const ISLAND_BATTERY_W: i32 = {ic['battery_w']};
    pub const ISLAND_BATTERY_H: i32 = {ic['battery_h']};
    /// 电池正极：贴在壳右侧
    pub const ISLAND_BATTERY_TIP_W: i32 = {ic['battery_tip_w']};
    pub const ISLAND_BATTERY_TIP_H: i32 = {ic['battery_tip_h']};
    pub const ISLAND_SPEAKER_W: i32 = {ic['speaker_w']};
    pub const ISLAND_SPEAKER_H: i32 = {ic['speaker_h']};
    /// 图标与读数之间
    pub const ISLAND_ICON_GAP: i32 = {ic['icon_gap']};
    /// 电量组与音量组之间（两组各自贴着胶囊的一边）
    pub const ISLAND_GROUP_GAP: i32 = {ic['group_gap']};
    /// 读数字号（13 DIP 在 144 dpi 下是 20 px）
    pub const ISLAND_VALUE_FONT: i32 = {ic['value_font']};
    /// 状态词 / 标签字号
    pub const ISLAND_LABEL_FONT: i32 = {ic['label_font']};

    // ---- 岛媒体态（曲目两行 + 进度条 + 三枚传输按钮）----
    /// 传输按钮方框边长（上一首 / 播放暂停 / 下一首同尺寸）
    pub const ISLAND_MEDIA_BTN: i32 = {md['btn']};
    /// 相邻两枚按钮之间的空隙
    pub const ISLAND_MEDIA_BTN_GAP: i32 = {md['btn_gap']};
    /// 进度条厚度
    pub const ISLAND_MEDIA_BAR_H: i32 = {md['bar_h']};
    /// 副标题底边到进度条的空隙
    pub const ISLAND_MEDIA_BAR_GAP: i32 = {md['bar_gap']};
    /// 文本块上下留白（文字本身由 draw_text 垂直居中）
    pub const ISLAND_MEDIA_PAD_Y: i32 = {md['pad_y']};

    pub const STAGE_CARD_W: i32 = {st['card_w']};
    pub const STAGE_CARD_H: i32 = {st['card_h']};
    pub const STAGE_CARD_GAP: i32 = {st['card_gap']};
    pub const STAGE_CARD_PAD: i32 = {st['card_pad']};
    pub const STAGE_CARD_RADIUS: i32 = {st['card_radius']};
    pub const STAGE_TITLE_H: i32 = {st['title_h']};
    /// 舞台卡顶边到屏幕顶边的距离（DIP）
    pub const STAGE_TOP: i32 = {st['top']};

    pub const RADIUS_SCALE: [i32; {len(g['radius_scale'])}] = {g['radius_scale']};
    pub const SPACING_SCALE: [i32; {len(g['spacing_scale'])}] = {g['spacing_scale']};
    pub const FONT_SCALE: [i32; {len(g['font_scale'])}] = {g['font_scale']};
}}
"""
    )

    # 色板
    lines = []
    for k, v in p.items():
        r, gg, bb = hex_rgb(v)
        lines.append(f"    pub const {k.upper()}: Color = Color::rgba({r}, {gg}, {bb}, 1.0);")
    out.append("\n// ---- 色板 ----\npub mod color {\n    use super::Color;\n\n" + "\n".join(lines) + "\n}\n")

    # 材质
    mats = []
    names = {"liquid_glass": "LIQUID_GLASS"}
    for variant, m in t["material"].items():
        key = names.get(variant, variant.upper())
        mats.append(material(variant, m, ink=False).replace(variant.upper(), key))
        if m.get("ink"):
            mats.append(material(variant, m, ink=True).replace(variant.upper(), key))
    out.append("\n// ---- 材质 ----\n" + "\n".join(mats))

    # 玻璃合成段（可缺省：老 tokens.json 没有 glass 段时整段不生成，保持向下兼容）
    if "glass" in t:
        out.append(glass_block(t["glass"]))

    # 动效 / 亮度
    sp = mo["spring"]
    alt_s = ", ".join(f"{float(v):.1f}" for v in lu["curve"]["sun_alt_deg"])
    lum_s = ", ".join(f"{float(v):.1f}" for v in lu["curve"]["luminance"])
    out.append(
        f"""
// ---- 动效 ----
pub mod motion {{
    pub const PRESS_MS: i32 = {mo['press_ms']};
    pub const HOVER_MS: i32 = {mo['hover_ms']};
    pub const HIDE_MS: i32 = {mo['hide_ms']};
    pub const MORPH_MS: i32 = {mo['morph_ms']};
    pub const MORPH_MULTI_MS: i32 = {mo['morph_multi_ms']};
    pub const CARD_IN_MS: i32 = {mo['card_in_ms']};
    pub const CARD_OUT_MS: i32 = {mo['card_out_ms']};

    /// 自动隐藏：延迟多久收、轮询间隔、边缘热区（像素）
    pub const AUTO_HIDE_DELAY_MS: i64 = {mo['auto_hide_delay_ms']};
    pub const AUTO_HIDE_POLL_MS: u32 = {mo['auto_hide_poll_ms']};
    /// 鱼眼放大时邻居被带动的权重
    pub const NEIGHBOR_WEIGHT: f64 = {mo['neighbor_weight']:.2f};
    /// 玻璃底色的最长保鲜期（ms）：超过就重采，不许拿启动那一瞬的快照当一辈子
    pub const BACKDROP_MAX_AGE_MS: u64 = {mo['backdrop_max_age_ms']};
    /// 固定步长推进频率（Hz）：高刷屏上也是这个粒度
    pub const STEP_HZ: f32 = {float(mo['step_hz']):.1f};

    /// 弹簧定标值（v0.0.2 实测：180 ms 到 99%、峰值超调 ~1.5%、350 ms 静止）
    pub const SPRING_OMEGA: f32 = {sp['omega']};
    pub const SPRING_ZETA: f32 = {sp['zeta']};
    pub const SPRING_SETTLE_MS: i32 = {sp['settle_ms']};
    pub const SPRING_OVERSHOOT_PCT: f32 = {sp['overshoot_pct']};

    /// 每帧预算 16.6 ms；dt 最多按 3 个帧周期截断（掉帧不补帧）
    pub const FRAME_BUDGET_MS: f32 = {mo['frame']['budget_ms']};
    pub const DT_CLAMP_FRAMES: i32 = {mo['frame']['dt_clamp_frames']};

    // ---- 灵动岛（M4，独立岛窗）----
    /// 岛展开的标称时长（ms）：192 → 480 px 要在这段时间内到位（与 `SPRING_SETTLE_MS` 同量级）。
    pub const ISLAND_EXPAND_MS: i32 = {mo['island']['expand_ms']};
    /// 悬停进入延迟（ms）：指针在岛上停这么久才展开（macOS 手感，别做成立即）。
    pub const ISLAND_HOVER_DELAY_MS: u64 = {mo['island']['hover_delay_ms']};
    /// 离开延迟（ms）：指针离开后这么久收回，避免边缘抖动来回弹。
    pub const ISLAND_LEAVE_DELAY_MS: u64 = {mo['island']['leave_delay_ms']};
    /// 岛窗弹簧的定步长推进频率（Hz）：每帧按 1/480 s 子步推进，帧率再高也不改步长。
    pub const ISLAND_STEP_HZ: f32 = {float(mo['island']['step_hz']):.1f};

    // ---- 台前调度（M5，独立舞台窗）----
    /// 舞台卡缩略图的刷新周期（ms）：真缩略图要重抓，但绝不能每帧抓
    pub const STAGE_REFRESH_MS: u32 = {mo['stage']['refresh_ms']};
}}

// ---- 透明度与比例（不随主题变，但也不许写死在绘制代码里）----
pub mod opacity {{
    /// 指示点：静止 / 悬停
    pub const INDICATOR_IDLE: f32 = {op['indicator_idle']:.3f};
    pub const INDICATOR_HOVER: f32 = {op['indicator_hover']:.3f};
    /// 悬停格背板
    pub const HOVER_PILL: f32 = {op['hover_pill']:.3f};
    /// 顶部高光带的厚度占面板高度的比例
    pub const SHEEN_BAND_RATIO: f32 = {op['sheen_band_ratio']:.3f};
    /// 自动隐藏收起后的窄条厚度（DIP）
    pub const COLLAPSED_SLIVER_DIP: f32 = {float(op['collapsed_sliver_dip']):.1f};
    /// 玻璃底色模糊半径（DIP，乘 DPI 后才是像素）
    pub const BACKDROP_BLUR_DIP: f32 = {float(op['backdrop_blur_dip']):.1f};
    /// 悬停背板圆角占格宽的比例
    pub const ICON_PILL_RATIO: f32 = {op['icon_pill_ratio']:.3f};
    /// 指示点外发光半径相对点半径的倍数
    pub const INDICATOR_GLOW: f32 = {op['indicator_glow']:.2f};
}}

// ---- 外观总线：太阳高度角 -> luminance 0..1 -> 主题 ----
pub mod luminance {{
    /// 曲线锚点（高度角°，亮度）。0 = 正午最亮，1 = 夜里最暗。
    pub const CURVE_ALT_DEG: [f32; 3] = [{alt_s}];
    pub const CURVE_LUMINANCE: [f32; 3] = [{lum_s}];

    /// 连续亮度跨过 0.5 才切换主题，且需去抖
    pub const QUANTIZE_STEP: f32 = {lu['quantize_step']};
    pub const DEBOUNCE_MS: i32 = {lu['debounce_ms']};
    pub const THEME_THRESHOLD: f32 = {lu['theme_threshold']};

    /// 对锚点做分段线性插值（输入越界自动夹到端点）。
    pub fn from_sun_altitude(alt_deg: f32) -> f32 {{
        let (a, l) = (CURVE_ALT_DEG, CURVE_LUMINANCE);
        // 锚点按高度角降序排列（正午在前）
        if alt_deg >= a[0] {{
            return l[0];
        }}
        if alt_deg <= a[a.len() - 1] {{
            return l[l.len() - 1];
        }}
        for k in 0..a.len() - 1 {{
            if alt_deg <= a[k] && alt_deg >= a[k + 1] {{
                let t = (a[k] - alt_deg) / (a[k] - a[k + 1]);
                return l[k] + (l[k + 1] - l[k]) * t;
            }}
        }}
        l[l.len() - 1]
    }}

    /// 是否该用深色实例（`.mat--ink`）：夜里、或亮度高于阈值。
    pub fn wants_ink(luminance: f32) -> bool {{
        luminance >= THEME_THRESHOLD
    }}
}}
"""
    )

    out.append(
        """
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
"""
    )
    return "".join(out)


def format_rust(src: str) -> str:
    """用 rustfmt 规整生成物，保证 CI 的 `cargo fmt --check` 不会因为生成代码报红。"""
    rustfmt = shutil.which("rustfmt") or str(Path.home() / ".cargo" / "bin" / "rustfmt")
    if not Path(rustfmt).exists():
        return src
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "tokens.rs"
        p.write_text(src, encoding="utf-8")
        subprocess.run(
            [rustfmt, "--edition", "2021", str(p)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return p.read_text(encoding="utf-8")


def main() -> int:
    tokens = json.loads(SRC.read_text(encoding="utf-8"))
    rust = format_rust(generate(tokens))
    # 生成物固定 CRLF：`Path.write_text` 的换行由平台决定（Windows 写 CRLF、Linux 写 LF），
    # 在云主机上重生成一次就是 678 行"全改"的假 diff。这里自己写字节，两个平台产出一致。
    want = rust.replace("\r\n", "\n").replace("\n", "\r\n").encode("utf-8")
    if "--check" in sys.argv:
        current = OUT.read_bytes() if OUT.exists() else b""
        if current != want:
            print("tokens.rs 与 tokens.json 不一致，请跑 python3 tools/gen_tokens.py")
            return 1
        print("tokens.rs 与 tokens.json 一致")
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(want)
    print(f"已生成 {OUT.relative_to(ROOT)}（{len(want)} 字节）")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())