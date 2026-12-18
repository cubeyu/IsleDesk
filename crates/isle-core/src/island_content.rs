//! 岛内容的布局：给定胶囊尺寸、DPI 与两组读数的文本宽度，算出每个元素该落在哪。
//!
//! 这里**只出矩形**：不画任何东西、不碰 DIB、不碰窗口、不知道玻璃是什么颜色。绘制
//! （电池壳、正极、填充、闪电、喇叭锥面、静音打叉）在本机回归后接上来，接的时候只需要
//! 读这些矩形，不需要重新算一遍几何。
//!
//! 两条设计约束决定了这套算法：
//!
//! 1. **挤不下就返回 `None`**，不许压字、不许溢出胶囊。192 px 收起态装不下 `82%` + `40%`
//!    两组带百分号的读数 —— 这不是可调参数，是布局函数必须如实回答「放不下」；
//! 2. 长度单位全部来自 [`crate::tokens::size`]（DIP），这里只做 `DIP × dpi / 96` 的换算，
//!    不出现任何写死的像素。

use crate::layout::Rect;
use crate::tokens::size as s;

/// DIP → 物理像素（四舍五入）。
pub fn px(dip: i32, dpi: u32) -> i32 {
    (dip as f32 * dpi as f32 / 96.0).round() as i32
}

/// 文本宽度（像素）。
///
/// 分箱与取整规则都在 [`crate::textfit`]（按字符分类给 em、逐字符取整），这里只是布局侧的
/// 别名：**度量只有一份**，布局与截断不会各算一套。它仍然是**估算**、不是 GDI 真度量；
/// Windows 侧要真值时走 [`crate::textfit::fit_with`] 注入测量器。
pub fn text_width_px(text: &str, font_px: i32) -> i32 {
    crate::textfit::estimate_width_px(text, font_px)
}

/// 收起态布局：`[电池壳 正极] 电量数字 …… 音量数字 [喇叭]`，整行垂直居中。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapsuleLayout {
    /// 内边距（像素），左右各一份。
    pub pad: i32,
    /// 电池壳（不含正极）。
    pub battery: Rect,
    /// 电池正极（在壳右侧，紧贴）。
    pub battery_tip: Rect,
    /// 电量数字的文本盒（盒子宽度 = 传入的文本宽，右对齐画）。
    pub power_text: Rect,
    /// 喇叭图标。
    pub speaker: Rect,
    /// 音量数字的文本盒。
    pub volume_text: Rect,
    /// 数字字号（像素）。
    pub value_font: i32,
}

/// 收起态：`w × h` 的胶囊、`dpi` 缩放、两组读数的文本宽度。挤不下返回 `None`。
///
/// 电量组从左边内边距起排（电池 → 正极 → 数字），音量组从右边内边距倒排（喇叭 → 数字），
/// 两组之间至少留 `group_gap`；差值不够就 `None`。
pub fn capsule_layout(
    w: i32,
    h: i32,
    dpi: u32,
    power_text_w: i32,
    volume_text_w: i32,
) -> Option<CapsuleLayout> {
    let pad = px(s::ISLAND_PAD, dpi);
    let icon_gap = px(s::ISLAND_ICON_GAP, dpi);
    let group_gap = px(s::ISLAND_GROUP_GAP, dpi);
    let font = px(s::ISLAND_VALUE_FONT, dpi);

    let battery_w = px(s::ISLAND_BATTERY_W, dpi);
    let battery_h = px(s::ISLAND_BATTERY_H, dpi).min(h - 2 * pad);
    let tip_w = px(s::ISLAND_BATTERY_TIP_W, dpi);
    // 正极最多占壳高减 2 DIP×2，别把壳的上下边吃掉
    let tip_h = px(s::ISLAND_BATTERY_TIP_H, dpi).min(battery_h - 4);
    let speaker_w = px(s::ISLAND_SPEAKER_W, dpi);
    let speaker_h = px(s::ISLAND_SPEAKER_H, dpi).min(h - 2 * pad);

    // 胶囊本身都装不下内边距 / 图形时，明确放弃
    if w < 2 * pad || h < 2 * pad || battery_h < 4 || tip_h < 2 || speaker_h < 4 {
        return None;
    }
    if power_text_w < 0 || volume_text_w < 0 {
        return None;
    }

    let power_x = pad + battery_w + tip_w + icon_gap;
    let volume_right = w - pad - speaker_w - icon_gap;

    // 两组之间留不出 group_gap：如实回答「放不下」
    if power_x + power_text_w + group_gap > volume_right - volume_text_w {
        return None;
    }

    Some(CapsuleLayout {
        pad,
        battery: Rect::new(pad, (h - battery_h) / 2, battery_w, battery_h),
        battery_tip: Rect::new(pad + battery_w, (h - tip_h) / 2, tip_w, tip_h),
        power_text: Rect::new(power_x, 0, power_text_w, h),
        speaker: Rect::new(
            w - pad - speaker_w,
            (h - speaker_h) / 2,
            speaker_w,
            speaker_h,
        ),
        volume_text: Rect::new(volume_right - volume_text_w, 0, volume_text_w, h),
        value_font: font,
    })
}

/// 展开态布局：`● [电池壳 正极] 电量 82% …… 音量 96% [喇叭]`。
///
/// 展开态多一个「固定展开」状态点（收起态那一角让给音量数字），其余与收起态同序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpandedLayout {
    pub pad: i32,
    /// 「固定展开」状态点（直径 = 2×r 的外接方框）。
    pub dot: Rect,
    pub battery: Rect,
    pub battery_tip: Rect,
    /// 电量组的小字标签（「电量」）。
    pub power_label: Rect,
    /// 电量读数。
    pub power_value: Rect,
    /// 音量组的小字标签（「音量」）。
    pub volume_label: Rect,
    /// 音量读数。
    pub volume_value: Rect,
    pub speaker: Rect,
    /// 读数字号（像素）。
    pub value_font: i32,
    /// 标签字号（像素）。
    pub label_font: i32,
}

/// 展开态：`w × h` 的胶囊、`dpi` 缩放、两组的「标签宽 + 读数宽」。
///
/// 标签与读数分开传，是因为两者字号不同（[`s::ISLAND_LABEL_FONT`] 与
/// [`s::ISLAND_VALUE_FONT`]），合成一个宽度就把「谁占多少」丢在了函数外面。
pub fn expanded_layout(
    w: i32,
    h: i32,
    dpi: u32,
    power_label_w: i32,
    power_value_w: i32,
    volume_label_w: i32,
    volume_value_w: i32,
) -> Option<ExpandedLayout> {
    let pad = px(s::ISLAND_PAD, dpi);
    let icon_gap = px(s::ISLAND_ICON_GAP, dpi);
    let group_gap = px(s::ISLAND_GROUP_GAP, dpi);
    let value_font = px(s::ISLAND_VALUE_FONT, dpi);
    let label_font = px(s::ISLAND_LABEL_FONT, dpi);

    let battery_w = px(s::ISLAND_BATTERY_W, dpi);
    let battery_h = px(s::ISLAND_BATTERY_H, dpi).min(h - 2 * pad);
    let tip_w = px(s::ISLAND_BATTERY_TIP_W, dpi);
    let tip_h = px(s::ISLAND_BATTERY_TIP_H, dpi).min(battery_h - 4);
    let speaker_w = px(s::ISLAND_SPEAKER_W, dpi);
    let speaker_h = px(s::ISLAND_SPEAKER_H, dpi).min(h - 2 * pad);

    if w < 2 * pad || h < 2 * pad || battery_h < 4 || tip_h < 2 || speaker_h < 4 {
        return None;
    }
    if [power_label_w, power_value_w, volume_label_w, volume_value_w]
        .iter()
        .any(|v| *v < 0)
    {
        return None;
    }

    // 状态点做成圆形：半径 ≥ 2 px，且不超过内边距的三分之一（不抢电池的视觉权重）
    let dot_r = (pad / 3).max(2);
    let dot_reserve = 2 * dot_r + icon_gap;

    let battery_x = pad + dot_reserve;
    let power_label_x = battery_x + battery_w + tip_w + icon_gap;
    let power_value_x = power_label_x + power_label_w + icon_gap;

    let speaker_x = w - pad - speaker_w;
    let volume_value_right = speaker_x - icon_gap;
    let volume_label_right = volume_value_right - volume_value_w - icon_gap;

    if power_value_x + power_value_w + group_gap > volume_label_right - volume_label_w {
        return None;
    }

    Some(ExpandedLayout {
        pad,
        dot: Rect::new(pad, (h - 2 * dot_r) / 2, 2 * dot_r, 2 * dot_r),
        battery: Rect::new(battery_x, (h - battery_h) / 2, battery_w, battery_h),
        battery_tip: Rect::new(battery_x + battery_w, (h - tip_h) / 2, tip_w, tip_h),
        power_label: Rect::new(power_label_x, 0, power_label_w, h),
        power_value: Rect::new(power_value_x, 0, power_value_w, h),
        volume_label: Rect::new(volume_label_right - volume_label_w, 0, volume_label_w, h),
        volume_value: Rect::new(volume_value_right - volume_value_w, 0, volume_value_w, h),
        speaker: Rect::new(speaker_x, (h - speaker_h) / 2, speaker_w, speaker_h),
        value_font,
        label_font,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 144 dpi 实测档位（本机 2560×1440 @150%）。
    const D144: u32 = 144;

    #[test]
    fn dip_换像素() {
        assert_eq!(px(10, D144), 15);
        assert_eq!(px(11, D144), 17);
        assert_eq!(px(13, D144), 20);
        assert_eq!(px(12, D144), 18);
        assert_eq!(px(22, D144), 33);
        assert_eq!(px(14, D144), 21);
        assert_eq!(px(3, D144), 5);
        assert_eq!(px(12, 96), 12);
        assert_eq!(px(22, 192), 44);
    }

    #[test]
    fn 文本宽度按字符分类() {
        assert_eq!(text_width_px("", 20), 0);
        assert_eq!(text_width_px("82", 20), 24);
        // `%` 比数字宽得多：按数字的宽度算右对齐那组会被裁
        assert_eq!(text_width_px("82%", 20), 42);
        assert_eq!(text_width_px("—", 20), 20);
        assert_eq!(text_width_px("电量", 17), 34);
        assert_eq!(text_width_px("音量 96%", 17), 75);
        // 字号非法时不返回负数
        assert_eq!(text_width_px("82%", 0), 0);
        assert_eq!(text_width_px("82%", -5), 0);
        // 与度量模块同一份口径（不是各算一套）
        assert_eq!(
            text_width_px("82%", 20),
            crate::textfit::estimate_width_px("82%", 20)
        );
    }

    #[test]
    fn 收起态_192_144dpi() {
        // 收起态数字不带 `%`（`value_compact`）：`82` / `38`
        let l = capsule_layout(192, 72, D144, 28, 28).expect("192 宽必须放得下两组读数");
        assert_eq!(l.pad, 15);
        assert_eq!(l.value_font, 20);
        assert_eq!(l.battery, Rect::new(15, 27, 33, 18));
        assert_eq!(l.battery_tip, Rect::new(48, 31, 5, 9));
        assert_eq!(l.power_text, Rect::new(62, 0, 28, 72));
        assert_eq!(l.speaker, Rect::new(156, 25, 21, 21));
        assert_eq!(l.volume_text, Rect::new(119, 0, 28, 72));
        // 两组都没越界，且中间真的留够 group_gap
        assert!(l.power_text.right() + px(12, D144) <= l.volume_text.x);
        assert!(l.speaker.right() <= 192 - l.pad);
        assert!(l.power_text.x >= l.battery_tip.right());
    }

    #[test]
    fn 收起态装不下带百分号的两组() {
        // 47 px 是 "82%" 在 20 px 字号下的估算宽度：192 胶囊装不下两组
        assert_eq!(capsule_layout(192, 72, D144, 47, 47), None);
        // 但一宽一窄（`82%` + `40`）能放下：证明拒的是「放不下」而不是「一律拒」
        assert!(capsule_layout(192, 72, D144, 42, 23).is_some());
    }

    #[test]
    fn 收起态窄胶囊与矮胶囊() {
        // 96 dpi 的 128×48 收起态（DIP 原尺寸）也要排得出来
        let l = capsule_layout(128, 48, 96, 15, 15).expect("128×48@96 必须排得出来");
        assert_eq!(l.battery, Rect::new(10, 18, 22, 12));
        assert_eq!(l.battery_tip, Rect::new(32, 21, 3, 6));
        assert_eq!(l.power_text, Rect::new(41, 0, 15, 48));
        assert_eq!(l.speaker, Rect::new(104, 17, 14, 14));
        assert_eq!(l.volume_text, Rect::new(83, 0, 15, 48));
        // 高度不足内边距两倍 / 宽度不足：明确 None，不返回负矩形
        assert_eq!(capsule_layout(192, 20, D144, 10, 10), None);
        assert_eq!(capsule_layout(20, 72, D144, 10, 10), None);
        assert_eq!(capsule_layout(192, 72, D144, -1, 28), None);
    }

    #[test]
    fn 展开态_480_144dpi() {
        let l = expanded_layout(480, 72, D144, 34, 42, 34, 42).expect("480 宽必须放得下");
        assert_eq!(l.pad, 15);
        assert_eq!(l.value_font, 20);
        assert_eq!(l.label_font, 17);
        // 状态点：r = max(pad/3, 2) = 5 → 10 px 外接方框，垂直居中
        assert_eq!(l.dot, Rect::new(15, 31, 10, 10));
        // 电池紧跟在状态点让位之后（直径 10 + icon_gap 9 = 19）
        assert_eq!(l.battery, Rect::new(34, 27, 33, 18));
        assert_eq!(l.battery_tip, Rect::new(67, 31, 5, 9));
        assert_eq!(l.power_label, Rect::new(81, 0, 34, 72));
        assert_eq!(l.power_value, Rect::new(124, 0, 42, 72));
        // 音量组从右边倒排：喇叭 → 读数 → 标签
        assert_eq!(l.speaker, Rect::new(444, 25, 21, 21));
        assert_eq!(l.volume_value, Rect::new(393, 0, 42, 72));
        assert_eq!(l.volume_label, Rect::new(350, 0, 34, 72));
        // 不变量：状态点不与电池重叠、两组之间留够 group_gap、全部落在胶囊内
        assert!(l.dot.right() <= l.battery.x);
        assert!(l.power_value.right() + px(12, D144) <= l.volume_label.x);
        assert!(l.speaker.right() <= 480 - l.pad);
    }

    #[test]
    fn 展开态放不下就是_none() {
        assert_eq!(expanded_layout(260, 72, D144, 34, 42, 34, 42), None);
        assert_eq!(expanded_layout(480, 20, D144, 34, 42, 34, 42), None);
        assert_eq!(expanded_layout(480, 72, D144, 34, 42, -34, 42), None);
        // 同一组宽度换到窄胶囊才挤，说明判据跟着宽度走而不是写死
        assert!(expanded_layout(480, 72, D144, 34, 42, 34, 42).is_some());
        assert!(expanded_layout(400, 72, D144, 34, 42, 34, 42).is_some());
    }

    #[test]
    fn 四档_dpi_都不重叠() {
        for dpi in [96u32, 120, 144, 192] {
            let w = px(192, dpi);
            let h = px(72, dpi);
            let cap = capsule_layout(w, h, dpi, px(28, dpi), px(28, dpi))
                .unwrap_or_else(|| panic!("{dpi} dpi 收起态排不出来"));
            assert!(
                cap.battery.right() <= cap.power_text.x,
                "{dpi} dpi 电池压到数字"
            );
            assert!(
                cap.power_text.right() + px(12, dpi) <= cap.volume_text.x,
                "{dpi} dpi 两组数字贴在一起"
            );
            assert!(cap.speaker.right() <= w - cap.pad, "{dpi} dpi 喇叭出界");

            let we = px(480, dpi);
            let exp = expanded_layout(
                we,
                h,
                dpi,
                px(34, dpi),
                px(42, dpi),
                px(34, dpi),
                px(42, dpi),
            )
            .unwrap_or_else(|| panic!("{dpi} dpi 展开态排不出来"));
            assert!(exp.dot.right() <= exp.battery.x, "{dpi} dpi 状态点压到电池");
            assert!(
                exp.power_value.right() + px(12, dpi) <= exp.volume_label.x,
                "{dpi} dpi 两组文字贴在一起"
            );
            assert!(exp.speaker.right() <= we - exp.pad, "{dpi} dpi 喇叭出界");
        }
    }
}
