//! 文本度量与截断（纯逻辑）。
//!
//! 岛内容要在一颗 192 px 的胶囊里排两组读数，媒体曲目那一轮还要把真曲名塞进固定宽度 ——
//! 这两件事都先要回答「这段字有多宽」，而**宽度在 Linux 上没有真值**（没有 GDI、没有字体度量）。
//! 所以这里给两层：
//!
//! 1. [`Estimate`]：按字符分箱的**估算**（em 倍率 × 字号）。它是估算，不是 GDI 真度量，
//!    别把它的数字当实测引用；它的用处是「在不同平台、不同机器上给出同一个、可断言的宽度」。
//! 2. [`Measurer`] 可注入：Windows 侧实现一个用 `GetTextExtentPoint32W` 的测量器传进
//!    [`fit_with`]，**同一段截断代码**既吃估算也吃真值，估算与真实渲染不会各走一套逻辑而长期
//!    分叉。Linux 测试继续用 [`Estimate`] 跑（CI 没有 GDI，这不是妥协，是唯一可行）。
//!
//! 截断规则（[`fit`] / [`fit_with`]）：超宽就按**字形簇**从尾部截、补一个 `…`，
//! 返回的 `width_px` 是**最终这串字**的宽度且保证 `<= max_px`：
//!
//! - 不切半个 UTF-8 字符（全程按 `char_indices` 走）；
//! - 不把组合符号（`e` + U+0301）、变体选择符、肤色修饰、keycap、ZWJ 表情序列、国旗（两个
//!   Regional Indicator）拆开；
//! - 连 `…` 都放不下就返回空串（`width_px == 0`），由调用方决定显示什么 —— 不返回半截。
//!
//! 这里**不做**完整 UAX #29 分词：只覆盖上面列的这几类「拆开就出错」的情况，够本项目的输入用。

use crate::island_content::px;
use crate::tokens::size as s;

/// 字符宽度分箱。倍率单位是 em（1 em = 一个字号高）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    /// 中日韩全角、谚文、全角标点：1.0 em
    Cjk,
    /// emoji（含符号区、区域指示符）：1.0 em
    Emoji,
    /// 破折号与省略号（`—` `–` `…`）：1.0 em
    Dash,
    /// 百分号：0.92 em —— 它比数字宽得多，按数字估会把右对齐那组挤出胶囊
    Percent,
    /// ASCII 大写：0.68 em
    Upper,
    /// ASCII 小写：0.52 em
    Lower,
    /// ASCII 数字：0.58 em
    Digit,
    /// 空格：0.28 em
    Space,
    /// ASCII 标点：0.34 em
    Punct,
    /// 组合符号 / 变体选择符 / 零宽连接符 / 肤色修饰 / keycap：0 em（不占前进宽度）
    ZeroWidth,
    /// 其它（带音标拉丁、西里尔、希腊、符号……）：0.62 em
    Other,
}

impl Bin {
    /// 这一箱的 em 倍率。
    pub fn em(self) -> f32 {
        match self {
            Self::Cjk | Self::Emoji | Self::Dash => 1.0,
            Self::Percent => 0.92,
            Self::Upper => 0.68,
            Self::Digit => 0.58,
            Self::Lower => 0.52,
            Self::Punct => 0.34,
            Self::Space => 0.28,
            Self::Other => 0.62,
            Self::ZeroWidth => 0.0,
        }
    }
}

/// 把一个字符分箱。
pub fn bin_of(ch: char) -> Bin {
    if is_zero_width(ch) {
        return Bin::ZeroWidth;
    }
    match ch {
        '%' => Bin::Percent,
        '0'..='9' => Bin::Digit,
        'A'..='Z' => Bin::Upper,
        'a'..='z' => Bin::Lower,
        ' ' | '\t' => Bin::Space,
        '!'..='/' | ':'..='@' | '['..='`' | '{'..='~' => Bin::Punct,
        '\u{2013}' | '\u{2014}' | '\u{2026}' => Bin::Dash,
        _ if is_emoji(ch) => Bin::Emoji,
        _ if is_cjk(ch) => Bin::Cjk,
        _ => Bin::Other,
    }
}

/// 单个字符在这个字号下的前进宽度（像素，四舍五入）。
///
/// 逐字符取整（而不是整串求和后取整一次）是为了让 `width(前缀) + width(下一个字) ==
/// width(前缀 + 下一个字)`：截断要按前缀逐个比较，这个可加性必须成立。
pub fn char_px(ch: char, font_px: i32) -> i32 {
    if font_px <= 0 {
        return 0;
    }
    (bin_of(ch).em() * font_px as f32).round() as i32
}

/// 一个文本测量器。像素口径，字号由调用方按 DPI 换算好传进来。
pub trait Measurer {
    /// `text` 以 `font_px` 像素字号渲染时占多宽。
    fn width_px(&self, text: &str, font_px: i32) -> i32;
}

/// 默认测量器：按 [`Bin`] 分箱估算。**不是 GDI 真度量**。
#[derive(Clone, Copy, Debug, Default)]
pub struct Estimate;

impl Measurer for Estimate {
    fn width_px(&self, text: &str, font_px: i32) -> i32 {
        estimate_width_px(text, font_px)
    }
}

/// 估算宽度（像素）。`font_px <= 0` 给 0。
pub fn estimate_width_px(text: &str, font_px: i32) -> i32 {
    if font_px <= 0 {
        return 0;
    }
    text.chars().map(|ch| char_px(ch, font_px)).sum()
}

/// 截断结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fitted {
    /// 实际要画的字符串（可能带尾部 `…`；连 `…` 都放不下时是空串）。
    pub text: String,
    /// `text` 的宽度（像素，用产生它的那个测量器算的），恒 `<= max_px`。
    pub width_px: i32,
    /// 是否发生了截断。
    pub truncated: bool,
}

/// 按岛的读数字号（`ISLAND_VALUE_FONT`）截断：`dpi` 只用来把 DIP 字号换成像素。
pub fn fit(text: &str, max_px: i32, dpi: u32) -> Fitted {
    fit_px(text, max_px, px(s::ISLAND_VALUE_FONT, dpi))
}

/// 估算 + 指定像素字号。
pub fn fit_px(text: &str, max_px: i32, font_px: i32) -> Fitted {
    fit_with(&Estimate, text, max_px, font_px)
}

/// 指定测量器截断。Windows 侧把 `GetTextExtentPoint32W` 的测量器传进来即可，截断逻辑不换。
pub fn fit_with(measurer: &dyn Measurer, text: &str, max_px: i32, font_px: i32) -> Fitted {
    if text.is_empty() {
        return Fitted {
            text: String::new(),
            width_px: 0,
            truncated: false,
        };
    }
    let full = measurer.width_px(text, font_px);
    if full <= max_px {
        return Fitted {
            text: text.to_string(),
            width_px: full,
            truncated: false,
        };
    }

    const ELLIPSIS: &str = "…";
    let ell_w = measurer.width_px(ELLIPSIS, font_px);
    // 连省略号都放不下：给空串，不返回半截字
    if max_px < ell_w {
        return Fitted {
            text: String::new(),
            width_px: 0,
            truncated: true,
        };
    }

    let clusters = clusters(text);
    // 最长可行前缀簇数：假设宽度随前缀单调不减做二分；测量器不单调时下面的终检负责兜住
    let (mut lo, mut hi) = (0usize, clusters.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate = String::from(&text[..clusters[mid - 1].1]);
        candidate.push_str(ELLIPSIS);
        if measurer.width_px(&candidate, font_px) <= max_px {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let end = if lo == 0 { 0 } else { clusters[lo - 1].1 };
    let mut candidate = String::from(&text[..end]);
    candidate.push_str(ELLIPSIS);
    let width = measurer.width_px(&candidate, font_px);
    if width <= max_px {
        Fitted {
            text: candidate,
            width_px: width,
            truncated: true,
        }
    } else {
        // 测量器不单调（真值偶尔会这样）：退到只有省略号，保证硬不变量
        Fitted {
            text: ELLIPSIS.to_string(),
            width_px: ell_w,
            truncated: true,
        }
    }
}

/// 字形簇的字节区间表（`(start, end)`），按出现顺序。
///
/// 只处理「拆开就画错」的组合：组合符号与变体选择符跟上一个字、ZWJ 与其后一个字连成一体、
/// 肤色修饰与 keycap 跟上一个字、两个 Regional Indicator 配成一面旗。
pub fn clusters(text: &str) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut prev: Option<char> = None;
    let mut ri_run = 0usize; // 当前簇末尾连续 Regional Indicator 的个数
    for (i, ch) in text.char_indices() {
        let end = i + ch.len_utf8();
        let joins = match prev {
            None => false,
            Some(p) => {
                is_zero_width(ch)
                    || p == '\u{200d}'
                    || (is_regional(ch) && is_regional(p) && ri_run % 2 == 1)
            }
        };
        if joins {
            if let Some(last) = out.last_mut() {
                last.1 = end;
            }
        } else {
            out.push((i, end));
        }
        ri_run = if is_regional(ch) { ri_run + 1 } else { 0 };
        prev = Some(ch);
    }
    out
}

/// 零宽 / 必须跟在上一个字后面的字符。
fn is_zero_width(ch: char) -> bool {
    matches!(ch,
        '\u{0300}'..='\u{036F}'   // 组合符号（含 U+0301 重音）
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{200D}'              // ZWJ
        | '\u{20D0}'..='\u{20FF}' // 含 U+20E3 keycap
        | '\u{FE00}'..='\u{FE0F}' // 变体选择符
        | '\u{FE20}'..='\u{FE2F}'
        | '\u{E0100}'..='\u{E01EF}' // 变体选择符补充
        | '\u{1F3FB}'..='\u{1F3FF}' // 肤色修饰
    )
}

fn is_regional(ch: char) -> bool {
    matches!(ch, '\u{1F1E6}'..='\u{1F1FF}')
}

fn is_emoji(ch: char) -> bool {
    matches!(ch,
        '\u{1F000}'..='\u{1FAFF}' // 含区域指示符 U+1F1E6–1F1FF
        | '\u{2600}'..='\u{27BF}'
        | '\u{2B00}'..='\u{2BFF}'
    )
}

fn is_cjk(ch: char) -> bool {
    matches!(ch,
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{303E}'
        | '\u{3041}'..='\u{33FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A000}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{20000}'..='\u{3FFFD}'
    )
}

/// 百分比文本：`82%`。
pub fn format_percent(percent: u8) -> String {
    format!("{percent}%")
}

/// 体积文本：1024 进制，一位小数；不到 1 GB 走 MB。
///
/// `1_572_864 → "1.5 MB"`、`5_368_709_120 → "5.0 GB"`、`0 → "0.0 MB"`。
pub fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GB", b / GIB)
    } else {
        format!("{:.1} MB", b / MIB)
    }
}

/// 时长文本：不到一小时 `mm:ss`，到一小时 `h:mm:ss`（小时不补零）。
///
/// `75 → "01:15"`、`3599 → "59:59"`、`3600 → "1:00:00"`、`7325 → "2:02:05"`。
pub fn format_duration(seconds: u64) -> String {
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 固定每字 10 px 的测量器：用来证明「截断逻辑吃的是注入值，不是估算器」。
    struct FixedTen;

    impl Measurer for FixedTen {
        fn width_px(&self, text: &str, _font_px: i32) -> i32 {
            text.chars().count() as i32 * 10
        }
    }

    #[test]
    fn 分箱倍率() {
        assert_eq!(bin_of('电'), Bin::Cjk);
        assert_eq!(bin_of('。'), Bin::Cjk);
        assert_eq!(bin_of('0'), Bin::Digit);
        assert_eq!(bin_of('%'), Bin::Percent);
        assert_eq!(bin_of('A'), Bin::Upper);
        assert_eq!(bin_of('a'), Bin::Lower);
        assert_eq!(bin_of(' '), Bin::Space);
        assert_eq!(bin_of('.'), Bin::Punct);
        assert_eq!(bin_of('—'), Bin::Dash);
        assert_eq!(bin_of('…'), Bin::Dash);
        assert_eq!(bin_of('😀'), Bin::Emoji);
        assert_eq!(bin_of('\u{0301}'), Bin::ZeroWidth);
        assert_eq!(bin_of('ß'), Bin::Other);

        assert_eq!(Bin::Cjk.em(), 1.0);
        assert_eq!(Bin::Percent.em(), 0.92);
        assert_eq!(Bin::Digit.em(), 0.58);
        assert_eq!(Bin::Upper.em(), 0.68);
        assert_eq!(Bin::Lower.em(), 0.52);
        assert_eq!(Bin::Space.em(), 0.28);
        assert_eq!(Bin::Punct.em(), 0.34);
        assert_eq!(Bin::Other.em(), 0.62);
        assert_eq!(Bin::ZeroWidth.em(), 0.0);
    }

    #[test]
    fn 逐字符宽度取整() {
        // 0.58 × 20 = 11.6 → 12
        assert_eq!(char_px('8', 20), 12);
        // 0.92 × 20 = 18.4 → 18
        assert_eq!(char_px('%', 20), 18);
        assert_eq!(char_px('—', 20), 20);
        assert_eq!(char_px('…', 20), 20);
        // 组合符号不占宽度
        assert_eq!(char_px('\u{0301}', 20), 0);
        // 字号非法一律 0，不返回负数
        assert_eq!(char_px('电', 0), 0);
        assert_eq!(char_px('电', -3), 0);
    }

    #[test]
    fn 估算宽度具体值() {
        assert_eq!(estimate_width_px("", 20), 0);
        assert_eq!(estimate_width_px("82", 20), 24);
        assert_eq!(estimate_width_px("82%", 20), 42);
        assert_eq!(estimate_width_px("—", 20), 20);
        assert_eq!(estimate_width_px("电量", 17), 34);
        // 17 + 17 + 5(空格) + 10 + 10 + 16(%) = 75
        assert_eq!(estimate_width_px("音量 96%", 17), 75);
        // 14 + 10 + 10 + 10 + 10
        assert_eq!(estimate_width_px("Hello", 20), 54);
        // 组合符号不改变宽度
        assert_eq!(estimate_width_px("e\u{0301}", 20), 10);
        assert_eq!(estimate_width_px("电", 0), 0);
    }

    #[test]
    fn 放得下就不截() {
        let f = fit_px("82%", 42, 20);
        assert_eq!(f.text, "82%");
        assert_eq!(f.width_px, 42);
        assert!(!f.truncated);
        // 空串永远不截
        let e = fit_px("", 100, 20);
        assert_eq!(e.text, "");
        assert_eq!(e.width_px, 0);
        assert!(!e.truncated);
    }

    #[test]
    fn 差一像素就截并加省略号() {
        // 41 px 放不下 "82%"（42），前缀 "8"(12) + "…"(20) = 32 放得下
        let f = fit_px("82%", 41, 20);
        assert_eq!(f.text, "8…");
        assert_eq!(f.width_px, 32);
        assert!(f.truncated);
    }

    #[test]
    fn 中文按字截断() {
        // 7 个汉字 × 17 = 119；max 100，省略号 17 → 只能留 4 个字（68 + 17 = 85）
        let f = fit_px("正在播放：晴天", 100, 17);
        assert_eq!(f.text, "正在播放…");
        assert_eq!(f.width_px, 85);
        assert!(f.truncated);
        // 刚好放得下整串：119 给 119 不截
        assert!(!fit_px("正在播放：晴天", 119, 17).truncated);
    }

    #[test]
    fn 组合符号不跟基字拆开() {
        // "éeeee" = 5 个字形簇各 10 px；max 35 → 只能留 "é"（10）+ "…"(20) = 30
        let f = fit_px("e\u{0301}eeee", 35, 20);
        assert_eq!(f.text, "e\u{0301}…");
        assert_eq!(f.width_px, 30);
        // 截出来的串里不许出现「孤零零的重音」
        assert!(!f.text.starts_with('\u{0301}'));
    }

    #[test]
    fn zwj_表情整簇不拆() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"; // 👨‍👩‍👧
        assert_eq!(clusters(family).len(), 1);
        assert_eq!(estimate_width_px(family, 20), 60);
        // 50 px 只放得下省略号：整簇塞不进去，宁可只留「…」
        let f = fit_px(family, 50, 20);
        assert_eq!(f.text, "…");
        assert_eq!(f.width_px, 20);
        assert!(f.truncated);
        // 放得下就原样返回
        assert_eq!(fit_px(family, 60, 20).text, family);
    }

    #[test]
    fn 国旗两个区域指示符成一面() {
        let flag = "\u{1F1E8}\u{1F1F3}"; // 🇨🇳
        assert_eq!(clusters(flag).len(), 1);
        assert_eq!(estimate_width_px(flag, 20), 40);
        let two = format!("{flag}{flag}");
        assert_eq!(clusters(&two).len(), 2);
        // 80 放不下两面对旗，60 恰好放得下「一面旗 + 省略号」
        let f = fit_px(&two, 60, 20);
        assert_eq!(f.text, format!("{flag}…"));
        assert_eq!(f.width_px, 60);
    }

    #[test]
    fn 极窄与负数宽度() {
        // 连「…」都放不下 → 空串，不返回半截
        let f = fit_px("abc", 19, 20);
        assert_eq!(f.text, "");
        assert_eq!(f.width_px, 0);
        assert!(f.truncated);
        let z = fit_px("abc", 0, 20);
        assert_eq!(z.text, "");
        assert_eq!(z.width_px, 0);
        assert!(z.truncated);
        let n = fit_px("abc", -50, 20);
        assert_eq!(n.width_px, 0);
        assert!(n.truncated);
    }

    #[test]
    fn 注入测量器走同一段截断() {
        // 固定 10 px/字：10 个字 = 100，max 95 → 留 8 字（80）+「…」(10) = 90
        let f = fit_with(&FixedTen, "abcdefghij", 95, 20);
        assert_eq!(f.text, "abcdefgh…");
        assert_eq!(f.width_px, 90);
        assert!(f.truncated);
        // 同一个串用估算器：小写 0.52×20 → 10 px/字，结论一致（不是为了断言巧合，是为了对齐）
        assert_eq!(estimate_width_px("abcdefghij", 20), 100);
        // 刚好放得下：不截
        assert!(!fit_with(&FixedTen, "abcdefghij", 100, 20).truncated);
    }

    #[test]
    fn fit_按岛读数字号() {
        // 13 DIP 在 144 dpi 下是 20 px；与 fit_px(…, 20) 必须一致
        let a = fit("82%", 100, 144);
        let b = fit_px("82%", 100, 20);
        assert_eq!(a, b);
        assert_eq!(a.width_px, 42);
        // 96 dpi 下 13 DIP = 13 px：0.58×13 = 7.54 → 8，两个数字 16 px
        let c = fit("82", 100, 96);
        assert_eq!(c.width_px, 16);
    }

    #[test]
    fn 任意输入都不越界() {
        let samples = [
            "",
            "a",
            "82%",
            "正在播放：晴天",
            "e\u{0301}e\u{0301}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F1E8}\u{1F1F3}\u{1F1FA}\u{1F1F8}",
            "1234567890123456789012345",
            "Song Title — (Remix) [2026]",
            "——————",
            "😀😀😀😀😀",
            "\u{4E00}\u{0301}\u{4E01}",
        ];
        for text in samples {
            for max_px in [-5i32, 0, 1, 7, 20, 41, 42, 80, 120, 200, 1000] {
                for font in [11i32, 13, 17, 20] {
                    let f = fit_px(text, max_px, font);
                    assert!(
                        f.width_px <= max_px.max(0),
                        "{text:?} max={max_px} font={font} → {:?} 越界 {}",
                        f.text,
                        f.width_px
                    );
                    assert!(f.width_px >= 0, "{text:?} 宽度为负");
                    if !f.truncated {
                        assert_eq!(f.text, text, "未截断却不是原串");
                        assert_eq!(f.width_px, estimate_width_px(text, font));
                        continue;
                    }
                    if f.text.is_empty() {
                        assert_eq!(f.width_px, 0);
                        continue;
                    }
                    // 截断后必须是「原串的一个字形簇前缀 + …」，且不以零宽字符收尾
                    let stripped = f.text.strip_suffix('…').expect("截断结果必须以 … 结尾");
                    assert!(text.starts_with(stripped), "截断结果不是原串前缀");
                    let ends: Vec<usize> = clusters(text).iter().map(|c| c.1).collect();
                    assert!(
                        stripped.is_empty() || ends.contains(&stripped.len()),
                        "{stripped:?} 不是字形簇边界"
                    );
                    assert!(!stripped.ends_with('\u{200d}'), "截断后留下孤立 ZWJ");
                    assert!(!f.text.starts_with('\u{0301}'), "截断后留下孤立组合符号");
                }
            }
        }
    }

    #[test]
    fn 数字格式化() {
        assert_eq!(format_percent(0), "0%");
        assert_eq!(format_percent(82), "82%");
        assert_eq!(format_percent(100), "100%");

        assert_eq!(format_bytes(0), "0.0 MB");
        assert_eq!(format_bytes(100 * 1024), "0.1 MB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(format_bytes(1_572_864), "1.5 MB");
        assert_eq!(format_bytes(1_073_741_824), "1.0 GB");
        assert_eq!(format_bytes(1_610_612_736), "1.5 GB");
        assert_eq!(format_bytes(5_368_709_120), "5.0 GB");

        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(9), "00:09");
        assert_eq!(format_duration(75), "01:15");
        assert_eq!(format_duration(599), "09:59");
        assert_eq!(format_duration(3599), "59:59");
        assert_eq!(format_duration(3600), "1:00:00");
        assert_eq!(format_duration(7325), "2:02:05");
        assert_eq!(format_duration(36000), "10:00:00");
    }
}
