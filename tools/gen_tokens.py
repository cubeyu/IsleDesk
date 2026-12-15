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
    out.append(
        f"""
// ---- 尺寸（DIP，绘制前统一乘 DPI 缩放）----
pub mod size {{
    pub const DOCK_THICKNESS: i32 = {d['thickness']};
    pub const DOCK_ICON: i32 = {d['icon']};
    pub const DOCK_ICON_HOVER: i32 = {d['icon_hover']};
    pub const DOCK_GAP: i32 = {d['gap']};
    pub const DOCK_PAD: i32 = {d['pad']};
    pub const DOCK_INDICATOR: i32 = {d['indicator']};
    pub const DOCK_EDGE_MARGIN: i32 = {d['edge_margin']};
    pub const DOCK_RADIUS: i32 = {d['radius']};
    pub const DOCK_SHADOW_MARGIN: i32 = {d['shadow_margin']};
    pub const DOCK_DOT_GAP: i32 = {d['dot_gap']};
    pub const DOCK_HOT_ZONE: i32 = {d['hot_zone']};

    pub const BAR_HEIGHT: i32 = {b['height']};
    pub const BAR_PAD_X: i32 = {b['pad_x']};
    pub const BAR_SEG_GAP: i32 = {b['seg_gap']};
    pub const BAR_RADIUS: i32 = {b['radius']};

    pub const ISLAND_H: i32 = {i['h']};
    pub const ISLAND_W: i32 = {i['w']};
    pub const ISLAND_W_EXPANDED: i32 = {i['w_expanded']};
    pub const ISLAND_W_MULTI: i32 = {i['w_multi']};
    pub const ISLAND_PAD: i32 = {i['pad']};
    pub const ISLAND_RADIUS: i32 = {i['radius']};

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
    if "--check" in sys.argv:
        current = OUT.read_text(encoding="utf-8") if OUT.exists() else ""
        if current != rust:
            print("tokens.rs 与 tokens.json 不一致，请跑 python3 tools/gen_tokens.py")
            return 1
        print("tokens.rs 与 tokens.json 一致")
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(rust, encoding="utf-8")
    print(f"已生成 {OUT.relative_to(ROOT)}（{len(rust)} 字节）")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())