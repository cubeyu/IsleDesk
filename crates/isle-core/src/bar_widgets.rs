//! 顶栏右段的挂件排布（纯几何 + 命中）：**不改冻结几何、不碰 `isle-bar`**。
//!
//! 右段的冻结事实（2560×1440@144，见附录 A）：段矩形 `998×54 @(1526,18)`，段内「刷新」72×54
//! 在 x=812、「退出」72×54 在 x=908，右边缘留 18 px。换算成绝对坐标就是「刷新」`(2338,18)`、
//! 「退出」`(2434,18)` —— 本模块在 144 dpi 下**逐值复现**这四个数字，别的 dpi 按 `dpi/144` 等比放大。
//!
//! 两条不能商量的规则：
//!
//! 1. **两枚按钮位置固定**：它们锚在段右边缘（`退出` 右对齐留 `pad`，`刷新` 在它左侧隔 `btn_gap`），
//!    新挂件只能占用 `[段左内边距, 刷新左侧 - item_gap)` 这段空间，**永远不会把按钮挤动**。
//!    段窄到连两枚按钮都放不下时返回 `refresh/exit = None`，而不是把按钮挪出界。
//! 2. **挤不下就按优先级从低到高丢弃**，丢弃顺序是返回值里的真实顺序（有单测逐条断言）；
//!    丢弃有地板：**至少留一枚**（全丢等于这块彻底空着，不如留最要紧的那个）。地板那一枚仍带
//!    文本放不下时**削成纯图标**重排；纯图标都放不下才 `overflow = true`（明确降级，不是画到出界）。
//!
//! 文本宽度一律走 [`crate::textfit`]，这里没有第二套估算。

use crate::island_content::px;
use crate::layout::Rect;
use crate::status::{PowerView, Volume, Wifi};
use crate::textfit::{fit_with, Estimate, Fitted, Measurer};
use crate::tokens::size;

/// 一个待排的挂件（列表顺序 = 从右往左，第一个最靠右、紧挨着按钮）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widget<'a> {
    /// 稳定标识（命中回执、丢弃清单都用它）
    pub id: &'a str,
    /// 优先级，越大越重要（挤不下时先丢小的）
    pub priority: u8,
    /// 图标宽度（DIP）
    pub icon_dip: i32,
    /// 可选文本（宽度由 `textfit` 量，超 `text_max` 就截断）
    pub text: Option<&'a str>,
}

/// 间距规则（DIP）。默认值与冻结几何对齐：`pad` 12 = `tokens::BAR_PAD_X`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetRules {
    /// 段内水平内边距：左边界与按钮右侧留白都用它
    pub pad: i32,
    /// 两枚冻结按钮之间的间距
    pub btn_gap: i32,
    /// 相邻挂件之间的间距
    pub item_gap: i32,
    /// 图标与自己的文本之间
    pub icon_text_gap: i32,
    /// 单个挂件文本的最大宽度（DIP），超出按 `textfit` 截断
    pub text_max: i32,
    /// 文本字号（DIP）
    pub font_dip: i32,
}

impl Default for WidgetRules {
    fn default() -> Self {
        Self {
            pad: 12,
            btn_gap: 16,
            item_gap: 8,
            icon_text_gap: 6,
            text_max: 120,
            font_dip: 11,
        }
    }
}

impl WidgetRules {
    /// 顶栏右段实际用的一套：内边距 / 按钮间距直接取顶栏令牌（`BAR_PAD_X` / `BAR_SEG_GAP`），
    /// 字号取 `FONT_SCALE[2]`（与「刷新」「退出」同一个字号）。
    ///
    /// 为什么 `text_max` 只要 48 DIP：挂件带里最长的读数是三位数（`100`）+ 一位 `—`，
    /// 48 DIP @ 13 DIP 字号放得下；再给多就是让「挤不下」这条判据失去意义。
    pub fn bar() -> Self {
        Self {
            pad: size::BAR_PAD_X,
            btn_gap: size::BAR_SEG_GAP,
            text_max: 48,
            font_dip: size::FONT_SCALE[2],
            ..Self::default()
        }
    }
}

/// 冻结按钮的两个像素尺寸：48×36 DIP（144 dpi 下 72×54）。
const BTN_W_DIP: i32 = 48;
const BTN_H_DIP: i32 = 36;

/// 排进段里的挂件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedWidget<'a> {
    /// 对应 [`Widget::id`]
    pub id: &'a str,
    /// 实际矩形（图标 + 文本整块，垂直居中）
    pub rect: Rect,
    /// 实际画出来的文本（截断后）；削成纯图标时是 `None`
    pub text: Option<String>,
}

/// 被丢弃的挂件（数组顺序就是丢弃顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DroppedWidget<'a> {
    /// 对应 [`Widget::id`]
    pub id: &'a str,
    /// 它的优先级（丢弃是先丢小的）
    pub priority: u8,
}

/// 命中结果：点在哪一格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// `placed` 里的下标
    Widget(usize),
    /// 冻结的「刷新」
    Refresh,
    /// 冻结的「退出」
    Exit,
}

/// 排布结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarWidgets<'a> {
    /// 「刷新」矩形；`None` = 段窄到连按钮都放不下
    pub refresh: Option<Rect>,
    /// 「退出」矩形；语义同 [`Self::refresh`]
    pub exit: Option<Rect>,
    /// 排进去的挂件，保持入参顺序（第一个最靠右）
    pub placed: Vec<PlacedWidget<'a>>,
    /// 被丢弃的挂件，**顺序即丢弃顺序**
    pub dropped: Vec<DroppedWidget<'a>>,
    /// 可用带（`[pad, 刷新左侧 - item_gap)` 与段高的交集）；没有空间时是 `None`
    pub band: Option<Rect>,
    /// 明确降级：连「一枚纯图标挂件」都放不进（或按钮都放不下）
    pub overflow: bool,
}

fn contains(rect: Rect, x: i32, y: i32) -> bool {
    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
}

/// 冻结按钮的落位：锚在段右边缘，与段宽无关地保持「退出右对齐留 `pad`、刷新在左隔 `btn_gap`」。
///
/// 段宽不够放下两枚按钮（或段尺寸非法）时返回 `None`。
pub fn frozen_buttons(seg: Rect, dpi: u32, rules: WidgetRules) -> Option<(Rect, Rect)> {
    if seg.w <= 0 || seg.h <= 0 {
        return None;
    }
    let pad = px(rules.pad, dpi);
    let gap = px(rules.btn_gap, dpi);
    let bw = px(BTN_W_DIP, dpi);
    let bh = px(BTN_H_DIP, dpi);
    if seg.w < 2 * pad + 2 * bw + gap || seg.h < bh {
        return None;
    }
    let y = seg.y + (seg.h - bh) / 2;
    let exit = Rect::new(seg.x + seg.w - pad - bw, y, bw, bh);
    let refresh = Rect::new(exit.x - gap - bw, y, bw, bh);
    Some((refresh, exit))
}

/// 单个挂件在当前规则下的宽度：图标 + 间距 + 截断后的文本。`text` 为 `None` 时是纯图标。
///
/// 宽度只由传进来的 [`Measurer`] 给：默认 [`Estimate`]（能在 Linux 上断言），
/// Windows 侧顶栏传 GDI 真度量（右对齐，估算把字裁掉过一次）。
fn measure(
    widget: &Widget<'_>,
    dpi: u32,
    rules: WidgetRules,
    measurer: &dyn Measurer,
) -> (i32, Option<Fitted>) {
    let icon_w = px(widget.icon_dip, dpi);
    // 没有图标就不留图标与文本之间那道缝（否则纯文本挂件会多出 9 px 空气，
    // 右对齐时表现为「字没贴边」）。
    let gap = if icon_w > 0 {
        px(rules.icon_text_gap, dpi)
    } else {
        0
    };
    let fitted = widget
        .text
        .map(|t| {
            fit_with(
                measurer,
                t,
                px(rules.text_max, dpi),
                px(rules.font_dip, dpi),
            )
        })
        // 文本被截成空串（连省略号都放不下）等于没有文本：按纯图标算
        .filter(|f| !f.text.is_empty() && f.text != "…");
    let w = match &fitted {
        Some(f) => icon_w + gap + f.width_px,
        None => icon_w,
    };
    (w, fitted)
}

/// 排布：把 `widgets` 塞进 `seg` 的左半，两枚冻结按钮固定在右侧。
///
/// 宽度用 [`Estimate`]（分箱估算）。**顶栏实际接线走 [`layout_with`] + GDI 真度量**：
/// 顶栏是右对齐，估算宽了会把文本挤出段外、窄了会在字上截断。
pub fn layout<'a>(
    seg: Rect,
    dpi: u32,
    widgets: &[Widget<'a>],
    rules: WidgetRules,
) -> BarWidgets<'a> {
    layout_with(seg, dpi, widgets, rules, &Estimate)
}

/// 同 [`layout`]，但文本宽度由调用方给的测量器量。
///
/// `widgets` 的借用生命周期与文本的生命周期分开：调用方常常是先算一批 `String`、
/// 当场组 `[Widget]` 局部数组再排布，`BarWidgets` 只借 `id`，不该被那批字符串的
/// 作用域绑住。
pub fn layout_with<'a>(
    seg: Rect,
    dpi: u32,
    widgets: &[Widget<'a>],
    rules: WidgetRules,
    measurer: &dyn Measurer,
) -> BarWidgets<'a> {
    let item_gap = px(rules.item_gap, dpi);
    let left = seg.x + px(rules.pad, dpi);

    let Some((refresh, exit)) = frozen_buttons(seg, dpi, rules) else {
        return BarWidgets {
            refresh: None,
            exit: None,
            placed: Vec::new(),
            dropped: widgets
                .iter()
                .map(|w| DroppedWidget {
                    id: w.id,
                    priority: w.priority,
                })
                .collect(),
            band: None,
            overflow: true,
        };
    };

    let right = refresh.x - item_gap;
    let band = if right > left {
        Some(Rect::new(left, seg.y, right - left, seg.h))
    } else {
        None
    };
    let capacity = band.map_or(0, |b| b.w);

    // 逐次丢弃：每次丢「优先级最低」的那一枚（同优先级丢列表靠后的，保住贴按钮的那几枚）
    let mut live: Vec<usize> = (0..widgets.len()).collect();
    let mut dropped: Vec<DroppedWidget<'a>> = Vec::new();

    let widths = |live: &[usize], with_text: bool| -> Vec<(i32, Option<Fitted>)> {
        live.iter()
            .map(|&i| {
                let w = &widgets[i];
                if with_text {
                    measure(w, dpi, rules, measurer)
                } else {
                    (px(w.icon_dip, dpi), None)
                }
            })
            .collect()
    };
    let total = |ws: &[(i32, Option<Fitted>)]| -> i32 {
        if ws.is_empty() {
            0
        } else {
            ws.iter().map(|(w, _)| *w).sum::<i32>() + item_gap * (ws.len() as i32 - 1)
        }
    };

    let mut with_text = true;
    loop {
        if live.is_empty() {
            break;
        }
        if total(&widths(&live, with_text)) <= capacity {
            break;
        }
        if live.len() == 1 {
            // 地板：最后一枚不许丢；带文本放不下就削成纯图标再试一次
            if with_text {
                with_text = false;
                continue;
            }
            break;
        }
        // 丢优先级最低的一枚（同优先级丢列表靠后的）
        let mut victim = 0;
        for k in 1..live.len() {
            let a = widgets[live[victim]];
            let b = widgets[live[k]];
            if b.priority < a.priority || (b.priority == a.priority && live[k] > live[victim]) {
                victim = k;
            }
        }
        let idx = live.remove(victim);
        dropped.push(DroppedWidget {
            id: widgets[idx].id,
            priority: widgets[idx].priority,
        });
    }

    let mut measured = widths(&live, with_text);
    let mut overflow = false;
    if total(&measured) > capacity {
        // 连纯图标都放不下：明确降级，一个都不画（不出界）
        for &i in &live {
            dropped.push(DroppedWidget {
                id: widgets[i].id,
                priority: widgets[i].priority,
            });
        }
        live.clear();
        measured.clear();
        overflow = true;
    }

    // 从右往左摆：第一个挂件最靠右，紧挨按钮
    let mut placed = Vec::with_capacity(live.len());
    let mut cursor = right;
    for (&i, (w, fitted)) in live.iter().zip(measured.iter()) {
        // 有图标：块高 = 图标高（图标与文本同高居中）；没有图标（`icon_dip == 0`）：
        // 块高 = 段高，于是「垂直居中」就是文字行居中，标注框也给得下整行。
        let block_h = if widgets[i].icon_dip > 0 {
            px(widgets[i].icon_dip, dpi).min(seg.h)
        } else {
            seg.h
        };
        let rect = Rect::new(cursor - *w, seg.y + (seg.h - block_h) / 2, *w, block_h);
        placed.push(PlacedWidget {
            id: widgets[i].id,
            rect,
            text: fitted.as_ref().map(|f| f.text.clone()),
        });
        cursor = rect.x - item_gap;
    }

    BarWidgets {
        refresh: Some(refresh),
        exit: Some(exit),
        placed,
        dropped,
        band,
        overflow,
    }
}

impl BarWidgets<'_> {
    /// 命中测试：先按钮、后挂件。挂在空白处或段外返回 `None`。
    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let rects: Vec<Rect> = self.placed.iter().map(|p| p.rect).collect();
        hit_rects(&rects, self.refresh, self.exit, x, y)
    }
}

/// 命中测试的**唯一实现**：`rects` 顺序与放置顺序一致（第一个最靠右）。
///
/// 窗口侧不一定留着 [`BarWidgets`]（它借 `id`，而表面那边只存一份自己拥有的
/// 矩形 + 文本副本），所以命中要能只拿矩形数组来做 —— 排布与命中不共享一个对象时
/// 也不会分叉成两套「点在不在里面」。
pub fn hit_rects(
    rects: &[Rect],
    refresh: Option<Rect>,
    exit: Option<Rect>,
    x: i32,
    y: i32,
) -> Option<Hit> {
    if let Some(r) = refresh {
        if contains(r, x, y) {
            return Some(Hit::Refresh);
        }
    }
    if let Some(e) = exit {
        if contains(e, x, y) {
            return Some(Hit::Exit);
        }
    }
    rects
        .iter()
        .position(|r| contains(*r, x, y))
        .map(Hit::Widget)
}

// ---------------------------------------------------------------------------
// 顶栏右段的读数：值 → 文本（降级在这里做完）→ Widget
// ---------------------------------------------------------------------------

/// 挂件 id：命中回执、丢弃清单、日志都用它，只在这里写一次。
pub const ID_POWER: &str = "power";
/// 见 [`ID_POWER`]。
pub const ID_VOLUME: &str = "volume";
/// 见 [`ID_POWER`]。
pub const ID_WIFI: &str = "wifi";

/// 顶栏右段三枚挂件的显示文本，**降级已经做完**：读不到的写 `—`。
///
/// 为什么单独一层：`Widget.text` 借 `&str`，而读数是运行时 `String`；把「值 → 文本」
/// 收成一件事，排布就只剩几何。降级规则（没电池 `—` / 静音 `—` / 没有无线网卡 `—`）
/// 全在这里，窗口侧不能再有第二条分支 —— 两处各写一遍必然分叉。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemTexts {
    /// 电量：`82` / `—`（无电池、读不到都给 `—`，且**不画**电池图形）
    pub power: String,
    /// 音量：`45` / `—`（静音与读不到都给 `—`）
    pub volume: String,
    /// Wi-Fi：`连` / `断` / `—`
    pub wifi: String,
}

impl SystemTexts {
    /// 三个读数一起取文本。`value_compact()` 是岛订阅的那两个（不带 `%`）。
    pub fn new(power: PowerView, volume: Volume, wifi: Wifi) -> Self {
        Self {
            power: power.value_compact(),
            volume: volume.value_compact(),
            wifi: wifi.text().to_string(),
        }
    }
}

/// 三枚挂件：**列表顺序 = 从右往左**（第一枚紧挨「刷新」），`priority` 越大越难被丢。
///
/// - 电量排最右、优先级最高：它是唯一会自己恶化的读数；
/// - 音量次之（会误触，得看得见）；
/// - Wi-Fi 最左、优先级最低：断网这条信息知道了也不动手，挤不下时先让它走。
///
/// `icon_dip` 现在是 0：本批只接**读数**，图标留到外观那轮（画一个假图标比空着更糟）。
/// 改成真宽度之后排布会自动给图标让位，判据不需要动。
pub fn system_widgets(texts: &SystemTexts) -> [Widget<'_>; 3] {
    [
        Widget {
            id: ID_POWER,
            priority: 3,
            icon_dip: 0,
            text: Some(&texts.power),
        },
        Widget {
            id: ID_VOLUME,
            priority: 2,
            icon_dip: 0,
            text: Some(&texts.volume),
        },
        Widget {
            id: ID_WIFI,
            priority: 1,
            icon_dip: 0,
            text: Some(&texts.wifi),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const D144: u32 = 144;

    /// 附录 A 的右段：2560×1440@144 下 `998×54 @(1526,18)`。
    fn seg_full() -> Rect {
        Rect::new(1526, 18, 998, 54)
    }

    fn widgets() -> [Widget<'static>; 3] {
        [
            // 列表顺序 = 从右往左：wifi 最靠右（紧挨「刷新」）
            Widget {
                id: "wifi",
                priority: 3,
                icon_dip: 14,
                text: None,
            },
            Widget {
                id: "battery",
                priority: 2,
                icon_dip: 14,
                text: Some("82%"),
            },
            Widget {
                id: "clock",
                priority: 1,
                icon_dip: 14,
                text: Some("14:32"),
            },
        ]
    }

    #[test]
    fn 冻结按钮在144下逐值复现() {
        let (refresh, exit) =
            frozen_buttons(seg_full(), D144, WidgetRules::default()).expect("998 段放得下两枚按钮");
        // 段内 812 / 908，绝对坐标 2338 / 2434 —— 与附录 A 的四个数字一字不差
        assert_eq!(refresh, Rect::new(2338, 18, 72, 54));
        assert_eq!(exit, Rect::new(2434, 18, 72, 54));
        assert_eq!(refresh.x - seg_full().x, 812);
        assert_eq!(exit.x - seg_full().x, 908);
        assert_eq!(exit.right(), 1526 + 998 - 18);
    }

    #[test]
    fn 段被压缩按钮也不被挤动() {
        // 段右边缘挪到哪，按钮就跟到哪；两枚相对位置恒定（间隔 24、右侧留 18）
        for w in [998, 700, 420, 260] {
            let seg = Rect::new(1526, 18, w, 54);
            let (refresh, exit) = frozen_buttons(seg, D144, WidgetRules::default()).expect("够宽");
            assert_eq!(exit.right(), seg.right() - 18, "右侧留白必须是 18，w={w}");
            assert_eq!(refresh.right() + 24, exit.x, "按钮间隔必须是 24，w={w}");
            assert_eq!(refresh.w, 72);
            assert_eq!(exit.w, 72);
        }
        // 200 px 连 18+72+24+72+18 = 204 都不够：明确不给按钮，而不是挪出界
        assert_eq!(
            frozen_buttons(Rect::new(1526, 18, 200, 54), D144, WidgetRules::default()),
            None
        );
        // 段高不足 54 同理
        assert_eq!(
            frozen_buttons(Rect::new(1526, 18, 998, 50), D144, WidgetRules::default()),
            None
        );
    }

    #[test]
    fn 全放得下时逐值落位() {
        let ws = widgets();
        let r = layout(seg_full(), D144, &ws, WidgetRules::default());
        assert_eq!(r.refresh, Some(Rect::new(2338, 18, 72, 54)));
        assert_eq!(r.exit, Some(Rect::new(2434, 18, 72, 54)));
        assert!(!r.overflow);
        assert!(r.dropped.is_empty());
        assert_eq!(r.band, Some(Rect::new(1544, 18, 782, 54)));

        // wifi：纯图标 21；battery：21 + 9 + "82%"36 = 66；clock：21 + 9 + "14:32"46 = 76
        assert_eq!(r.placed.len(), 3);
        assert_eq!(r.placed[0].id, "wifi");
        assert_eq!(r.placed[0].rect, Rect::new(2305, 34, 21, 21));
        assert_eq!(r.placed[0].text, None);
        assert_eq!(r.placed[1].id, "battery");
        assert_eq!(r.placed[1].rect, Rect::new(2227, 34, 66, 21));
        assert_eq!(r.placed[1].text.as_deref(), Some("82%"));
        assert_eq!(r.placed[2].id, "clock");
        assert_eq!(r.placed[2].rect, Rect::new(2139, 34, 76, 21));
        assert_eq!(r.placed[2].text.as_deref(), Some("14:32"));
    }

    #[test]
    fn 挤不下按优先级从低到高丢() {
        // 段 300：按钮 204，可用带只有 [18,102) = 84 px；三件共 187 px
        let seg = Rect::new(0, 0, 300, 54);
        let ws = widgets();
        let r = layout(seg, D144, &ws, WidgetRules::default());
        assert_eq!(r.band, Some(Rect::new(18, 0, 84, 54)));
        // clock(1) 先丢 → 仍放不下（21+12+66=99>84）→ battery(2) 再丢 → wifi 留下
        assert_eq!(
            r.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec!["clock", "battery"]
        );
        assert_eq!(r.placed.len(), 1);
        assert_eq!(r.placed[0].id, "wifi");
        assert_eq!(r.placed[0].rect, Rect::new(81, 16, 21, 21));
        assert_eq!(r.refresh, Some(Rect::new(114, 0, 72, 54)));
        assert_eq!(r.exit, Some(Rect::new(210, 0, 72, 54)));
    }

    #[test]
    fn 同优先级丢列表靠后的() {
        let ws = [
            Widget {
                id: "x1",
                priority: 2,
                icon_dip: 14,
                text: None,
            },
            Widget {
                id: "x2",
                priority: 2,
                icon_dip: 14,
                text: None,
            },
            Widget {
                id: "x3",
                priority: 5,
                icon_dip: 14,
                text: None,
            },
        ];
        // 段 276：可用带 [18,78) = 60 px；三枚纯图标 = 21*3+12*2 = 87 > 60，两枚 = 54
        let r = layout(Rect::new(0, 0, 276, 54), D144, &ws, WidgetRules::default());
        assert_eq!(r.band, Some(Rect::new(18, 0, 60, 54)));
        // 同等优先级里先丢列表靠后的 x2（离按钮最远的那头）
        assert_eq!(
            r.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec!["x2"]
        );
        assert_eq!(
            r.placed.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec!["x1", "x3"]
        );

        // 段 256：可用带只有 40 px，只放得下一枚 → 先丢 x2 再丢 x1，留下最要紧的 x3
        let r2 = layout(Rect::new(0, 0, 256, 54), D144, &ws, WidgetRules::default());
        assert_eq!(r2.band, Some(Rect::new(18, 0, 40, 54)));
        assert_eq!(
            r2.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec!["x2", "x1"]
        );
        assert_eq!(
            r2.placed.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec!["x3"]
        );
        assert_eq!(r2.placed[0].rect, Rect::new(37, 16, 21, 21));
    }

    #[test]
    fn 地板那一枚削成纯图标() {
        // 段 316：可用带 100 px；三件带文本各 120 px（21 + 9 + 文本 90）
        let ws = [
            Widget {
                id: "a",
                priority: 3,
                icon_dip: 14,
                text: Some("123456789"), // 17 px 下 9 个数字 = 90 px
            },
            Widget {
                id: "b",
                priority: 2,
                icon_dip: 14,
                text: Some("123456789"),
            },
            Widget {
                id: "c",
                priority: 1,
                icon_dip: 14,
                text: Some("123456789"),
            },
        ];
        let r = layout(Rect::new(0, 0, 316, 54), D144, &ws, WidgetRules::default());
        assert_eq!(r.band, Some(Rect::new(18, 0, 100, 54)));
        assert_eq!(
            r.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec!["c", "b"]
        );
        assert_eq!(r.placed.len(), 1);
        assert_eq!(r.placed[0].id, "a");
        // 削成纯图标：21 px 宽，不带文本
        assert_eq!(r.placed[0].rect, Rect::new(97, 16, 21, 21));
        assert_eq!(r.placed[0].text, None);
        assert!(!r.overflow);
    }

    #[test]
    fn 纯图标也放不下时明确降级() {
        // 段 210：按钮放得下（204），但可用带 [18,12) 是负的 —— 一枚图标（21）都塞不进
        let ws = widgets();
        let r = layout(Rect::new(0, 0, 210, 54), D144, &ws, WidgetRules::default());
        assert_eq!(r.band, None);
        assert!(r.overflow);
        assert!(r.placed.is_empty());
        assert_eq!(r.dropped.len(), 3);
        // 按钮照常在位（不被挤动，也不因为挂件降级而消失）
        assert_eq!(r.refresh, Some(Rect::new(24, 0, 72, 54)));
        assert_eq!(r.exit, Some(Rect::new(120, 0, 72, 54)));

        // 段 200：连按钮都放不下 —— 也不挪出界，直接给 None + overflow
        let r2 = layout(Rect::new(0, 0, 200, 54), D144, &ws, WidgetRules::default());
        assert_eq!(r2.refresh, None);
        assert_eq!(r2.exit, None);
        assert!(r2.overflow);
        assert!(r2.placed.is_empty());
        assert_eq!(r2.dropped.len(), 3);
    }

    #[test]
    fn 命中索引() {
        let ws = widgets();
        let r = layout(seg_full(), D144, &ws, WidgetRules::default());
        assert_eq!(r.hit(2374, 45), Some(Hit::Refresh));
        assert_eq!(r.hit(2470, 45), Some(Hit::Exit));
        assert_eq!(r.hit(2315, 44), Some(Hit::Widget(0)));
        assert_eq!(r.hit(2260, 44), Some(Hit::Widget(1)));
        assert_eq!(r.hit(2177, 44), Some(Hit::Widget(2)));
        // 空白处、段外、按钮右侧留白都不命中
        assert_eq!(r.hit(1700, 45), None);
        assert_eq!(r.hit(2315, 5), None);
        assert_eq!(r.hit(2510, 45), None);
        assert_eq!(r.hit(2337, 45), None); // 「刷新」左边界外一像素
    }

    #[test]
    fn 四档dpi乘四种段宽的矩阵不越界不重叠() {
        let ws = [
            Widget {
                id: "w1",
                priority: 4,
                icon_dip: 14,
                text: None,
            },
            Widget {
                id: "w2",
                priority: 3,
                icon_dip: 16,
                text: Some("82%"),
            },
            Widget {
                id: "w3",
                priority: 2,
                icon_dip: 12,
                text: Some("14:32"),
            },
            Widget {
                id: "w4",
                priority: 1,
                icon_dip: 14,
                text: Some("正在播放：晴天"),
            },
        ];
        for dpi in [96u32, 120, 144, 192] {
            for w in [998, 700, 420, 200] {
                // 段高随 dpi 走（36 DIP），宽度按场景给：四种宽度就是「段被压缩」的四档
                let seg = Rect::new(1526, px(12, dpi), w, px(36, dpi));
                let r = layout(seg, dpi, &ws, WidgetRules::default());
                let tag = format!("dpi={dpi} w={w}");

                // 每个挂件要么排进去要么进丢弃清单，一枚都不许凭空消失
                assert_eq!(r.placed.len() + r.dropped.len(), 4, "{tag}");

                if r.overflow {
                    assert!(r.placed.is_empty(), "{tag} 降级时不许画挂件");
                }
                if r.refresh.is_none() {
                    assert!(r.overflow, "{tag} 没按钮只能是因为放不下");
                    continue;
                }
                let refresh = r.refresh.expect("有");
                let exit = r.exit.expect("有");
                // 按钮互相不重叠，且都在段内
                assert!(!overlap(refresh, exit), "{tag} 按钮重叠");
                for b in [refresh, exit] {
                    assert!(inside(b, seg), "{tag} 按钮越界 {b:?}");
                }
                // 挂件：在段内、在按钮左侧、彼此不重叠、不压按钮
                for p in &r.placed {
                    assert!(inside(p.rect, seg), "{tag} 挂件越界 {p:?}");
                    assert!(p.rect.right() <= refresh.x, "{tag} 挂件压到按钮 {p:?}");
                    assert!(!overlap(p.rect, refresh), "{tag}");
                    assert!(!overlap(p.rect, exit), "{tag}");
                }
                for (i, a) in r.placed.iter().enumerate() {
                    for b in r.placed.iter().skip(i + 1) {
                        assert!(!overlap(a.rect, b.rect), "{tag} {a:?} 与 {b:?} 重叠");
                    }
                }
                // 挂件全部落在可用带里
                if let Some(band) = r.band {
                    for p in &r.placed {
                        assert!(
                            p.rect.x >= band.x && p.rect.right() <= band.right(),
                            "{tag} 挂件出带 {p:?} band {band:?}"
                        );
                    }
                }
                // 丢弃清单里不许出现仍然排进去的东西
                for d in &r.dropped {
                    assert!(
                        !r.placed.iter().any(|p| p.id == d.id),
                        "{tag} {d:?} 既排又丢"
                    );
                }
            }
        }
    }

    // ---- 第七批：顶栏右段三枚读数 ----

    /// 任何非空文本都量成固定宽度：证明排布**真的用了传进来的测量器**，
    /// 而不是悄悄退回 `Estimate`（右对齐时那会把字裁掉）。
    struct Fixed(i32);

    impl Measurer for Fixed {
        fn width_px(&self, text: &str, _font_px: i32) -> i32 {
            if text.is_empty() {
                0
            } else {
                self.0
            }
        }
    }

    fn texts(power: &str, volume: &str, wifi: &str) -> SystemTexts {
        SystemTexts {
            power: power.to_string(),
            volume: volume.to_string(),
            wifi: wifi.to_string(),
        }
    }

    #[test]
    fn 三枚挂件的顺序与优先级只写一处() {
        let t = texts("82", "45", "连");
        let ws = system_widgets(&t);
        assert_eq!(ws.len(), 3);
        // 顺序 = 从右往左：电量紧挨「刷新」，Wi-Fi 最左
        assert_eq!(ws[0].id, ID_POWER);
        assert_eq!(ws[1].id, ID_VOLUME);
        assert_eq!(ws[2].id, ID_WIFI);
        // 优先级严格递减：丢的时候从 Wi-Fi 开始
        assert!(ws[0].priority > ws[1].priority);
        assert!(ws[1].priority > ws[2].priority);
        // 文本就是传进来的那一份
        assert_eq!(ws[0].text, Some("82"));
        assert_eq!(ws[1].text, Some("45"));
        assert_eq!(ws[2].text, Some("连"));
        // 本批不画图标：图标位宽为 0，纯文本不占图标那道缝
        assert!(ws.iter().all(|w| w.icon_dip == 0));
    }

    #[test]
    fn 读不到就是破折号而不是空白() {
        // 台式机（没电池）+ 音量读不到 + 没无线网卡：三枚都必须是 `—`，不是空串
        let t = SystemTexts::new(
            PowerView::NoBattery { ac: Some(true) },
            Volume::new(None, None),
            Wifi::Unknown,
        );
        assert_eq!(t.power, "—");
        assert_eq!(t.volume, "—");
        assert_eq!(t.wifi, "—");
        // 读不到结构体也是 `—`
        let t2 = SystemTexts::new(
            PowerView::Unreadable,
            Volume::new(None, None),
            Wifi::Unknown,
        );
        assert_eq!(t2.power, "—");
        // 静音：音量位置只剩 `—`（192 px 的岛都不写「静音」两个字，顶栏更没地方）
        let t3 = SystemTexts::new(
            PowerView::Battery {
                percent: 82,
                charging: false,
                ac: Some(false),
            },
            Volume::new(Some(0.45), Some(true)),
            Wifi::Disconnected,
        );
        assert_eq!(t3.volume, "—");
        // 其余两个仍是真值，降级不许互相污染
        assert_eq!(t3.power, "82");
        assert_eq!(t3.wifi, "断");
        // 三枚都取不到真值时，屏上是三条破折号：不是整段空白
        assert_eq!(t.power, t.volume);
        assert_eq!(t.volume, t.wifi);
    }

    #[test]
    fn 真度量与估算排出来的宽不一样() {
        let t = texts("82", "45", "连");
        let ws = system_widgets(&t);
        let seg = Rect::new(1526, 0, 998, 54);
        // 注入测量器：每串字都按 40 px 算
        let real = layout_with(seg, D144, &ws, WidgetRules::bar(), &Fixed(40));
        assert_eq!(real.placed.len(), 3);
        for p in &real.placed {
            assert_eq!(p.rect.w, 40, "{} 的宽必须来自注入的测量器", p.id);
        }
        // 默认走估算：数字是 0.58 em × 19 px ≈ 11 px/字，与 40 不同
        let est = layout(seg, D144, &ws, WidgetRules::bar());
        assert_eq!(est.placed.len(), 3);
        assert_ne!(est.placed[0].rect.w, 40);
        // 两种口径下按钮都在同一处（挂件宽度不影响冻结几何）
        assert_eq!(real.refresh, est.refresh);
        assert_eq!(real.exit, est.exit);
    }

    #[test]
    fn 客户区口径与_geom_同源() {
        // 顶栏的 `BarGeom` 用客户区坐标（y 从 0 起）；这条把两边的数字钉在一起：
        // 段 `998×54 @(1526,0)` 排出来的按钮必须是「刷新」(2338,0) / 「退出」(2434,0)。
        let t0 = texts("82", "45", "连");
        let ws = system_widgets(&t0);
        let seg = Rect::new(1526, 0, 998, 54);
        let r = layout_with(seg, D144, &ws, WidgetRules::bar(), &Fixed(40));
        assert_eq!(r.refresh, Some(Rect::new(2338, 0, 72, 54)));
        assert_eq!(r.exit, Some(Rect::new(2434, 0, 72, 54)));
        // 挂件带就是「刷新左侧那 782 px」
        let band = r.band.expect("998 段一定有挂件带");
        assert_eq!(band.x, 1526 + 18);
        assert_eq!(band.w, 782);
        assert_eq!(band.right(), 2338 - 12);
        // 三枚 40 px 挂件 + 两道 12 px 缝 = 144，全部落在带内
        assert_eq!(r.placed.len(), 3);
        for p in &r.placed {
            assert!(inside(p.rect, band), "{:?} 越出挂件带", p.id);
        }
        assert!(!r.overflow);
        assert!(r.dropped.is_empty());
    }

    #[test]
    fn 挤不下时先丢_wifi_再丢音量_最后守电量() {
        let t = texts("82", "45", "连");
        let ws = system_widgets(&t);
        let r = layout_with(
            Rect::new(1526, 0, 330, 54),
            D144,
            &ws,
            WidgetRules::bar(),
            &Fixed(40),
        );
        // 带宽 = 段宽 - 216 = 114：三枚要 40×3 + 12×2 = 144 放不下，两枚要 92 放得下
        // → 只丢优先级最低的 Wi-Fi
        assert_eq!(
            r.placed.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![ID_POWER, ID_VOLUME]
        );
        assert_eq!(r.dropped.len(), 1);
        assert_eq!(r.dropped[0].id, ID_WIFI);

        // 再窄（带宽 64，只放得下一枚 40）：音量也走，地板留电量
        let r2 = layout_with(
            Rect::new(1526, 0, 280, 54),
            D144,
            &ws,
            WidgetRules::bar(),
            &Fixed(40),
        );
        assert_eq!(r2.placed.len(), 1);
        assert_eq!(r2.placed[0].id, ID_POWER);
        assert_eq!(
            r2.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec![ID_WIFI, ID_VOLUME]
        );
        assert!(!r2.overflow, "地板那一枚放得下，就不算 overflow");
    }

    #[test]
    fn 命中只看矩形且按钮优先() {
        let band = Rect::new(1544, 0, 782, 54);
        let rects = [
            Rect::new(2200, 12, 40, 30),
            Rect::new(2140, 12, 40, 30),
            Rect::new(2080, 12, 40, 30),
        ];
        let refresh = Some(Rect::new(2338, 0, 72, 54));
        let exit = Some(Rect::new(2434, 0, 72, 54));
        assert_eq!(
            hit_rects(&rects, refresh, exit, 2210, 20),
            Some(Hit::Widget(0))
        );
        assert_eq!(
            hit_rects(&rects, refresh, exit, 2150, 20),
            Some(Hit::Widget(1))
        );
        assert_eq!(
            hit_rects(&rects, refresh, exit, 2090, 20),
            Some(Hit::Widget(2))
        );
        assert_eq!(
            hit_rects(&rects, refresh, exit, 2370, 20),
            Some(Hit::Refresh)
        );
        assert_eq!(hit_rects(&rects, refresh, exit, 2460, 20), Some(Hit::Exit));
        // 挂件带内的空白不命中；纵向出界不命中
        assert_eq!(hit_rects(&rects, refresh, exit, 1600, 20), None);
        assert_eq!(hit_rects(&rects, refresh, exit, 2210, 60), None);
        // 挂件被丢光时（按钮都放不下）什么都不命中
        assert_eq!(hit_rects(&[], None, None, 2210, 20), None);
        let _ = band;
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    fn inside(inner: Rect, outer: Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
    }
}
