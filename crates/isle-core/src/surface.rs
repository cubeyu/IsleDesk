//! 外观总线：`太阳高度角 -> luminance(0..1) -> 材质实例 -> 一帧一份 `Appearance``。
//!
//! 这一层存在的理由只有一个：**同一帧里所有表面必须用同一份外观**。
//! v0.0.2 的毛病是"托盘算一次主题、Dock 自己再猜一次亮暗、面板和指示点各取各的颜色"，
//! 于是同一块玻璃上会出现两种亮度。现在收口成三步：
//!
//! 1. `tokens::luminance::from_sun_altitude(alt)` 得到连续亮度 0..1（0 = 正午最亮，1 = 夜里最暗）；
//! 2. [`Appearance::resolve`] 把"材质 × 亮度"解析成一份不可变的 [`Appearance`]，含具体材质实例与强调色；
//! 3. 一帧内所有绘制入口（面板底、渐变罩、描边、指示点）都只读这一份，不再各自调用解析。
//!
//! [`Appearance::signature`] 是对外可观测的一致性凭证：`isled.log` 的每一条 `present`
//! 都带上它，`--selftest` 与 `dock-probe.ps1` 据此断言"同帧所有表面同源"。

use crate::dock::DockMaterial;
use crate::tokens::{self, Color, Material, MaterialKind};

/// 一帧一份的外观快照。
#[derive(Clone, Copy, Debug)]
pub struct Appearance {
    /// 连续亮度 0..1（0 = 正午最亮，1 = 夜里最暗）
    pub luminance: f32,
    /// 是否使用深色实例（`.mat--ink`）
    pub ink: bool,
    /// 材质种类
    pub kind: MaterialKind,
    /// 解析后的材质参数（静态表，按 `kind × ink` 查）
    pub material: &'static Material,
    /// 强调色（指示点、焦点环）
    pub accent: Color,
}

impl Appearance {
    /// 由"材质 + 亮度"解析。亮度越界会被夹到 0..1。
    pub fn resolve(kind: MaterialKind, luminance: f32) -> Self {
        let luminance = if luminance.is_finite() {
            luminance.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ink = tokens::luminance::wants_ink(luminance);
        Self {
            luminance,
            ink,
            kind,
            material: kind.material(ink),
            accent: tokens::color::ACCENT_1,
        }
    }

    /// 由太阳高度角直接解析（内部先走亮度曲线）。
    pub fn from_altitude(kind: MaterialKind, alt_deg: f32) -> Self {
        Self::resolve(kind, tokens::luminance::from_sun_altitude(alt_deg))
    }

    /// 主题量化结果：亮度跨过阈值即深色主题。
    pub fn is_dark(&self) -> bool {
        self.ink
    }

    /// 一致性凭证：同一份外观得到同一个数，任何参数变动都会改变它。
    ///
    /// 用于"同帧所有表面同源"的可观测断言（日志 / 自检 / 冒烟脚本），
    /// 不用于持久化，也不保证跨版本稳定。
    pub fn signature(&self) -> u32 {
        let mut h: u32 = 0x811c_9dc5; // FNV-1a 32
        let mut push = |b: u8| {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        };
        push(match self.kind {
            MaterialKind::Acrylic => 1,
            MaterialKind::Neumorph => 2,
            MaterialKind::LiquidGlass => 3,
            MaterialKind::Pixel => 4,
        });
        push(u8::from(self.ink));
        push((self.luminance * 255.0).round() as u8);
        for c in [
            self.material.fill,
            self.material.fill_2,
            self.material.border.color,
            self.accent,
        ] {
            push(c.r);
            push(c.g);
            push(c.b);
            push((c.a * 255.0).round() as u8);
        }
        push(self.material.radius as u8);
        h
    }
}

/// 配置里的材质枚举 -> token 里的材质枚举。
pub fn kind_of(material: DockMaterial) -> MaterialKind {
    MaterialKind::from_name(material.as_str()).unwrap_or(MaterialKind::LiquidGlass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 亮度跨阈值切换深色实例() {
        let day = Appearance::resolve(MaterialKind::LiquidGlass, 0.2);
        let night = Appearance::resolve(MaterialKind::LiquidGlass, 0.8);
        assert!(!day.ink && night.ink);
        assert_ne!(day.signature(), night.signature());
        assert!(night.material.fill.a >= day.material.fill.a);
    }

    #[test]
    fn 同一帧同一亮度得到同一凭证() {
        let a = Appearance::from_altitude(MaterialKind::LiquidGlass, -30.0);
        let b = Appearance::resolve(MaterialKind::LiquidGlass, 1.0);
        assert_eq!(a.signature(), b.signature());
        assert_eq!(a.material as *const _, b.material as *const _);
    }

    #[test]
    fn 亮度越界被夹紧() {
        assert_eq!(
            Appearance::resolve(MaterialKind::Acrylic, 9.0).signature(),
            Appearance::resolve(MaterialKind::Acrylic, 1.0).signature()
        );
        assert_eq!(
            Appearance::resolve(MaterialKind::Acrylic, -9.0).signature(),
            Appearance::resolve(MaterialKind::Acrylic, 0.0).signature()
        );
        assert_eq!(
            Appearance::resolve(MaterialKind::Acrylic, f32::NAN).luminance,
            0.0
        );
    }

    #[test]
    fn 四种材质解析不串味() {
        let sigs: Vec<u32> = [
            MaterialKind::Acrylic,
            MaterialKind::Neumorph,
            MaterialKind::LiquidGlass,
            MaterialKind::Pixel,
        ]
        .iter()
        .map(|k| Appearance::resolve(*k, 0.1).signature())
        .collect();
        let mut uniq = sigs.clone();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), 4, "四种材质必须解析出四份不同的外观");
    }

    #[test]
    fn 配置枚举映射到材质种类() {
        assert_eq!(
            kind_of(DockMaterial::LiquidGlass),
            MaterialKind::LiquidGlass
        );
        assert_eq!(kind_of(DockMaterial::Acrylic), MaterialKind::Acrylic);
        assert_eq!(kind_of(DockMaterial::Neumorph), MaterialKind::Neumorph);
        assert_eq!(kind_of(DockMaterial::Pixel), MaterialKind::Pixel);
    }
}
