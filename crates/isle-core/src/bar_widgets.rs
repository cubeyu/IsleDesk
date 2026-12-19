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

//! 第十七批之后右段有七枚读数（电量 / 音量 / Wi-Fi / 蓝牙 / 亮度 / CPU / 内存），排布口径的
//! 真值表只有一张：[`SYSTEM_ROWS`]，顺序与优先级不许在第二个地方再写一遍。
//! **没有硬件的蓝牙不进排布**（[`BluetoothSlot::Absent`] → [`pre_dropped`]）；
//! 「有硬件但读不到」（`Unknown`）/「亮度读不到」/「CPU 读不到」照样占位显示 `—` ——
//! 读不到不等于没有这一路。分工是：[`crate::status`] 与 [`crate::sysctl`] 说「值是什么」，
//! 这里只说「这个字放不放在段里、放不下丢谁」。

use crate::island_content::px;
use crate::layout::Rect;
use crate::status::{PowerView, Volume, Wifi};
use crate::sysctl::{Bluetooth, Brightness};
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
/// 见 [`ID_POWER`]。
pub const ID_BLUETOOTH: &str = "bluetooth";
/// 见 [`ID_POWER`]。
pub const ID_BRIGHTNESS: &str = "brightness";
/// 见 [`ID_POWER`]。
pub const ID_CPU: &str = "cpu";
/// 见 [`ID_POWER`]。
pub const ID_MEM: &str = "mem";

/// 读不到时屏上那个字。只在这里写一次（`status` / `sysctl` 各自也各有一份，但它们说的是
/// 「读数是什么」，这里说的是「排布时文本取什么」—— 两边都必须是同一个字，见单测）。
pub const DASH: &str = "—";

/// 顶栏右段三枚挂件的显示文本，**降级已经做完**：读不到的写 `—`。
///
/// 为什么单独一层：`Widget.text` 借 `&str`，而读数是运行时 `String`；把「值 → 文本」
/// 收成一件事，排布就只剩几何。降级规则（没电池 `—` / 静音 `—` / 没有无线网卡 `—`）
/// 全在这里，窗口侧不能再有第二条分支 —— 两处各写一遍必然分叉。
/// 蓝牙这一路怎么参与排布（这里说的是**排布意图**，蓝牙读数本身在 [`crate::sysctl`]）。
///
/// 三态必须在类型上分开：「没提供这一路」「提供了但没有硬件」「有硬件、有文本」是三种
/// 不同的排布意图 —— 第一个不产挂件也不进丢弃清单，第二个进丢弃清单（**不占位**），
/// 第三个占位。压成一个 `Option<String>` 就分不出前两种了。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BluetoothSlot {
    /// 这一路没提供（不产挂件、不进丢弃清单）。
    #[default]
    NotProvided,
    /// 提供了但**没有蓝牙硬件**（[`Bluetooth::Absent`]）：不进排布，记进 [`pre_dropped`]。
    Absent,
    /// 有硬件：文本已算好（`2` / `开` / `关` / `—`），照常占位。
    Text(String),
}

impl BluetoothSlot {
    /// 从 [`Bluetooth`] 映射 —— 唯一映射点，`Absent` 在这里被摘出来。
    pub fn from_bluetooth(bluetooth: Bluetooth) -> Self {
        match bluetooth {
            Bluetooth::Absent => Self::Absent,
            other => Self::Text(other.text()),
        }
    }

    /// 参与排布时的文本：`Absent` 与 `NotProvided` 都是 `None`（不产挂件）。
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            Self::Absent | Self::NotProvided => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemTexts {
    /// 电量：`82` / `—`（无电池、读不到都给 `—`，且**不画**电池图形）
    pub power: String,
    /// 音量：`45` / `—`（静音与读不到都给 `—`）
    pub volume: String,
    /// Wi-Fi：`连` / `断` / `—`
    pub wifi: String,
    /// 蓝牙：默认 [`BluetoothSlot::NotProvided`]（这一路没提供）
    pub bluetooth: BluetoothSlot,
    /// 屏亮度：`None` = 没提供；`Some("—")` = 提供了但读不到（**占位**）
    pub brightness: Option<String>,
    /// CPU / 内存：`None` = 没提供；`Some((cpu, mem))` 各自 `None` = 读不到（**占位** `—`）
    pub monitor: Option<(Option<String>, Option<String>)>,
}

impl SystemTexts {
    /// 三个读数一起取文本。`value_compact()` 是岛订阅的那两个（不带 `%`）。
    ///
    /// 新加的四路走 builder（[`Self::with_bluetooth`] / [`Self::with_brightness`] /
    /// [`Self::with_monitor`]）逐个补：**不把七样塞成一个长参数表** —— 那一层债前几批刚清完。
    pub fn new(power: PowerView, volume: Volume, wifi: Wifi) -> Self {
        Self {
            power: power.value_compact(),
            volume: volume.value_compact(),
            wifi: wifi.text().to_string(),
            ..Self::default()
        }
    }

    /// 补蓝牙这一路。`Absent` 会变成 [`BluetoothSlot::Absent`]（不占位、进丢弃清单）。
    pub fn with_bluetooth(mut self, bluetooth: Bluetooth) -> Self {
        self.bluetooth = BluetoothSlot::from_bluetooth(bluetooth);
        self
    }

    /// 补屏亮度这一路。读不到（`percent == None`）就是 `—`，但**照样占位**。
    pub fn with_brightness(mut self, brightness: Brightness) -> Self {
        self.brightness = Some(brightness.text());
        self
    }

    /// 补系统监控这两路。传 [`crate::sysctl::cpu_percent`] / [`crate::sysctl::mem_percent`]
    /// 的结果即可；`None` 表示这一路读不到（占位 `—`）。整路都不要就**别调**这个方法 ——
    /// 「没提供」与「读不到」在两批接线之间必须分得开。
    pub fn with_monitor(mut self, cpu: Option<f64>, mem: Option<f64>) -> Self {
        self.monitor = Some((percent_digits(cpu), percent_digits(mem)));
        self
    }
}

/// 百分比 → 屏上那两个数字：取整到整数（四舍五入），不带 `%`（与电量 / 音量同口径）。
///
/// 越界（`< 0` / `> 100`）与非有限值一律当读不到（`None`）：[`crate::sysctl::cpu_percent`]
/// 本来就不会给出这种值，这里只是不让坏输入在屏上变成 `255`。
fn percent_digits(percent: Option<f64>) -> Option<String> {
    match percent {
        Some(x) if x.is_finite() && (0.0..=100.0).contains(&x) => {
            Some(format!("{}", x.round() as u8))
        }
        _ => None,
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

/// 右段七枚的顺序与优先级：**列表顺序 = 从右往左**（第一枚紧挨「刷新」），`priority` 越大越难丢。
///
/// 这一张表是本文件里**唯一**的真值源：顺序、优先级、谁先被丢，全从它来。老的
/// [`system_widgets`] 保持 `3 / 2 / 1` 不动（`isle-bar` 现在按它排），它与本表**同序**，
/// 由单测钉住 —— 不允许再出现第二张顺序表。
///
/// 从右到左越来越次要的理由：
///
/// 1. 电量：唯一会自己恶化的读数；
/// 2. 音量：会误触，得看得见；
/// 3. Wi-Fi：断了立刻影响做事；
/// 4. 蓝牙：影响的是外设（鼠标 / 耳机），知道了但很少当场动手；
/// 5. 亮度：开着就不常改，改也是键盘上的事；
/// 6. CPU：偶发高峰，天天盯着会麻木；
/// 7. 内存：慢变量，看趋势该去岛里看。
pub const SYSTEM_ROWS: [(&str, u8); 7] = [
    (ID_POWER, 7),
    (ID_VOLUME, 6),
    (ID_WIFI, 5),
    (ID_BLUETOOTH, 4),
    (ID_BRIGHTNESS, 3),
    (ID_CPU, 2),
    (ID_MEM, 1),
];

/// 某枚挂件的优先级（查 [`SYSTEM_ROWS`]）。查不到返回 0 —— 比任何真挂件都先丢。
pub fn priority_of(id: &str) -> u8 {
    SYSTEM_ROWS
        .iter()
        .find(|(k, _)| *k == id)
        .map_or(0, |(_, p)| *p)
}

/// 七枚挂件：顺序与优先级全部取自 [`SYSTEM_ROWS`]，这里只负责把文本接上去。
///
/// - 蓝牙 `Absent`（没有硬件）**不产挂件**，也不在这里假装它被丢弃 —— 见 [`pre_dropped`]；
/// - 亮度 `Some("—")`、CPU / 内存 `None` **照样产挂件**（占位）：读不到不等于没有这一路；
/// - 整路没提供（`brightness == None` / `monitor == None` / [`BluetoothSlot::NotProvided`]）
///   就不产那一枚 —— 「没提供」与「读不到」是两件事。
///
/// `icon_dip` 仍为 0：图标留到外观那轮，理由同 [`system_widgets`]。
pub fn system_widgets_ext(texts: &SystemTexts) -> Vec<Widget<'_>> {
    let text_of = |id: &str| -> Option<&str> {
        match id {
            ID_POWER => Some(texts.power.as_str()),
            ID_VOLUME => Some(texts.volume.as_str()),
            ID_WIFI => Some(texts.wifi.as_str()),
            ID_BLUETOOTH => texts.bluetooth.text(),
            ID_BRIGHTNESS => texts.brightness.as_deref(),
            ID_CPU => texts
                .monitor
                .as_ref()
                .map(|(cpu, _)| cpu.as_deref().unwrap_or(DASH)),
            ID_MEM => texts
                .monitor
                .as_ref()
                .map(|(_, mem)| mem.as_deref().unwrap_or(DASH)),
            _ => None,
        }
    };
    SYSTEM_ROWS
        .iter()
        .filter_map(|(id, priority)| {
            text_of(id).map(|text| Widget {
                id,
                priority: *priority,
                icon_dip: 0,
                text: Some(text),
            })
        })
        .collect()
}

/// 排布前就已经被丢掉的挂件：现在只有「提供了、但没有蓝牙硬件」这一种。
///
/// 返回的条目要**接在** [`BarWidgets::dropped`] 前面 —— 它比任何容量压力都先发生，
/// 顺序上排第一。这样「蓝牙没出现在屏上」在诊断里能查到原因，而不是悄悄消失。
pub fn pre_dropped(texts: &SystemTexts) -> Vec<DroppedWidget<'static>> {
    if let BluetoothSlot::Absent = texts.bluetooth {
        vec![DroppedWidget {
            id: ID_BLUETOOTH,
            priority: priority_of(ID_BLUETOOTH),
        }]
    } else {
        Vec::new()
    }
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

    /// 岛让位矩形（附录 A）：右段挂件一律不许压到这里去。
    const ISLAND_RESERVE: (i32, i32) = (1022, 1502);

    fn hits_island(rect: Rect) -> bool {
        rect.right() > ISLAND_RESERVE.0 && rect.x < ISLAND_RESERVE.1
    }

    /// 不越界之一：按钮与挂件全部落在右段 Rect 内。
    fn assert_in_seg(tag: &str, seg: Rect, r: &BarWidgets<'_>) {
        for b in [r.refresh, r.exit].into_iter().flatten() {
            assert!(inside(b, seg), "{tag} 按钮越界 {b:?} seg {seg:?}");
        }
        for p in &r.placed {
            assert!(inside(p.rect, seg), "{tag} 挂件越界 {p:?} seg {seg:?}");
        }
    }

    /// 不越界之二：与岛让位矩形 `[1022,1502)` 不相交。
    fn assert_clear_of_island(tag: &str, r: &BarWidgets<'_>) {
        for p in &r.placed {
            assert!(!hits_island(p.rect), "{tag} 挂件压到岛让位 {p:?}");
        }
        for b in [r.refresh, r.exit].into_iter().flatten() {
            assert!(!hits_island(b), "{tag} 按钮压到岛让位 {b:?}");
        }
    }

    /// 不越界之三：同一 dpi 下排进去的挂件彼此不重叠、也不压按钮。
    fn assert_no_overlap(tag: &str, r: &BarWidgets<'_>) {
        let mut rs: Vec<Rect> = r.placed.iter().map(|p| p.rect).collect();
        rs.extend([r.refresh, r.exit].into_iter().flatten());
        for (i, a) in rs.iter().enumerate() {
            for b in rs.iter().skip(i + 1) {
                assert!(!overlap(*a, *b), "{tag} {a:?} 与 {b:?} 重叠");
            }
        }
    }

    fn seven() -> [Widget<'static>; 7] {
        [
            Widget {
                id: ID_POWER,
                priority: 7,
                icon_dip: 14,
                text: Some("82"),
            },
            Widget {
                id: ID_VOLUME,
                priority: 6,
                icon_dip: 14,
                text: Some("45"),
            },
            Widget {
                id: ID_WIFI,
                priority: 5,
                icon_dip: 14,
                text: Some("连"),
            },
            Widget {
                id: ID_BLUETOOTH,
                priority: 4,
                icon_dip: 14,
                text: Some("2"),
            },
            Widget {
                id: ID_BRIGHTNESS,
                priority: 3,
                icon_dip: 14,
                text: Some("42%"),
            },
            Widget {
                id: ID_CPU,
                priority: 2,
                icon_dip: 14,
                text: Some("37"),
            },
            Widget {
                id: ID_MEM,
                priority: 1,
                icon_dip: 14,
                text: Some("61"),
            },
        ]
    }

    #[test]
    fn 七枚乘四档dpi乘四种段宽的矩阵不越界不重叠不碰岛() {
        let ws = seven();
        for dpi in [96u32, 120, 144, 192] {
            for w in [998, 700, 420, 200] {
                // 段高随 dpi 走（36 DIP），宽度按场景给：四种宽度就是「段被压缩」的四档
                let seg = Rect::new(1526, px(12, dpi), w, px(36, dpi));
                let r = layout_with(seg, dpi, &ws, WidgetRules::default(), &Estimate);
                let tag = format!("dpi={dpi} w={w}");

                // 每个挂件要么排进去要么进丢弃清单，一枚都不许凭空消失
                assert_eq!(r.placed.len() + r.dropped.len(), 7, "{tag}");

                if r.overflow {
                    assert!(r.placed.is_empty(), "{tag} 降级时不许画挂件");
                }
                if r.refresh.is_none() {
                    assert!(r.overflow, "{tag} 没按钮只能是因为放不下");
                    assert_clear_of_island(&tag, &r);
                    continue;
                }
                let refresh = r.refresh.expect("有");
                let exit = r.exit.expect("有");
                // 三条不越界断言：段内 / 不碰岛 / 互不重叠
                assert_in_seg(&tag, seg, &r);
                assert_clear_of_island(&tag, &r);
                assert_no_overlap(&tag, &r);
                // 挂件只在按钮左侧，且不压按钮
                for p in &r.placed {
                    assert!(p.rect.right() <= refresh.x, "{tag} 挂件压到按钮 {p:?}");
                }
                // 144 dpi 满宽段：按钮与冻结值逐值相等（七枚在场也不许挤动它们）
                if dpi == D144 && w == 998 {
                    assert_eq!(refresh, Rect::new(2338, 18, 72, 54), "{tag}");
                    assert_eq!(exit, Rect::new(2434, 18, 72, 54), "{tag}");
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
            ..SystemTexts::default()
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

        // 同序：老的三枚就是七枚表的前三行 —— 顺序不许有第二个版本
        assert_eq!(SYSTEM_ROWS.len(), 7);
        for (i, w) in ws.iter().enumerate() {
            assert_eq!(w.id, SYSTEM_ROWS[i].0, "第 {i} 枚与 SYSTEM_ROWS 不同序");
        }
    }

    fn full_texts() -> SystemTexts {
        use crate::sysctl::{Bluetooth, Brightness};
        texts("82", "45", "连")
            .with_bluetooth(Bluetooth::On { connected: 2 })
            .with_brightness(Brightness::new(Some(42)))
            .with_monitor(Some(37.4), Some(61.2))
    }

    #[test]
    fn 七枚的顺序与优先级只写一张表() {
        let t = full_texts();
        let ws = system_widgets_ext(&t);
        assert_eq!(ws.len(), 7);
        // 顺序 = SYSTEM_ROWS 顺序 = 从右往左；优先级严格递减 7..=1
        for (i, w) in ws.iter().enumerate() {
            assert_eq!(w.id, SYSTEM_ROWS[i].0);
            assert_eq!(w.priority, SYSTEM_ROWS[i].1);
            assert_eq!(w.priority, priority_of(w.id));
            assert_eq!(w.priority, 7 - i as u8);
            if i > 0 {
                assert!(ws[i - 1].priority > w.priority, "优先级必须严格递减");
            }
        }
        // 文本接得对：亮度带 %，监控取整不带 %
        assert_eq!(ws[0].text, Some("82"));
        assert_eq!(ws[3].text, Some("2"));
        assert_eq!(ws[4].text, Some("42%"));
        assert_eq!(ws[5].text, Some("37"));
        assert_eq!(ws[6].text, Some("61"));
        // 查不到的 id 优先级为 0（比任何真挂件都先丢）
        assert_eq!(priority_of("不存在的挂件"), 0);
    }

    #[test]
    fn 蓝牙没有硬件不产挂件但要进预丢清单() {
        use crate::sysctl::Bluetooth;
        let t = texts("82", "45", "连").with_bluetooth(Bluetooth::Absent);
        let ws = system_widgets_ext(&t);
        assert_eq!(ws.len(), 3, "没硬件就只有三枚老读数");
        assert!(!ws.iter().any(|w| w.id == ID_BLUETOOTH));
        // 但「没出现在屏上」要能查到原因
        let d = pre_dropped(&t);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].id, ID_BLUETOOTH);
        assert_eq!(d[0].priority, 4);
        assert_eq!(d[0].priority, priority_of(ID_BLUETOOTH));
        // 它压根没进排布，所以 layout 的 dropped 里也不该有它
        let r = layout_with(seg_full(), D144, &ws, WidgetRules::bar(), &Estimate);
        assert!(!r.dropped.iter().any(|x| x.id == ID_BLUETOOTH));
        assert_eq!(r.placed.len(), 3);

        // 「整路没提供」第三种情况：既不产挂件，也不进预丢清单
        let t2 = texts("82", "45", "连");
        assert_eq!(system_widgets_ext(&t2).len(), 3);
        assert!(pre_dropped(&t2).is_empty());
    }

    #[test]
    fn 蓝牙有硬件读不到仍然占位() {
        use crate::sysctl::Bluetooth;
        for (b, want) in [
            (Bluetooth::Unknown, DASH),
            (Bluetooth::Off, "关"),
            (Bluetooth::On { connected: 0 }, "开"),
            (Bluetooth::On { connected: 2 }, "2"),
        ] {
            let t = texts("82", "45", "连").with_bluetooth(b);
            let ws = system_widgets_ext(&t);
            assert_eq!(ws.len(), 4, "{b:?} 三枚老读数 + 蓝牙就得占位");
            assert_eq!(ws[3].id, ID_BLUETOOTH, "{b:?}");
            assert_eq!(ws[3].text, Some(want), "{b:?}");
            assert!(pre_dropped(&t).is_empty(), "{b:?} 有硬件就不该进预丢");
        }
    }

    #[test]
    fn 亮度与监控读不到仍然占位() {
        use crate::sysctl::Brightness;
        let t = texts("82", "45", "连")
            .with_brightness(Brightness::new(None))
            .with_monitor(None, None);
        let ws = system_widgets_ext(&t);
        assert_eq!(ws.len(), 6, "蓝牙没提供：三枚老读数 + 亮度 + CPU + 内存");
        assert_eq!(ws[3].text, Some(DASH), "亮度读不到仍占位");
        assert_eq!(ws[4].text, Some(DASH), "CPU 读不到仍占位");
        // 越界读数也不许在屏上变成 255
        assert_eq!(percent_digits(Some(100.6)), None);
        assert_eq!(percent_digits(Some(-1.0)), None);
        assert_eq!(percent_digits(Some(f64::NAN)), None);
        assert_eq!(percent_digits(Some(0.0)), Some("0".to_string()));
        assert_eq!(percent_digits(Some(100.0)), Some("100".to_string()));
        assert_eq!(percent_digits(Some(37.4)), Some("37".to_string()));
        assert_eq!(percent_digits(Some(61.6)), Some("62".to_string()));
        assert_eq!(percent_digits(None), None);
    }

    #[test]
    fn 读不到的破折号三处是同一个字() {
        use crate::sysctl::{Bluetooth, Brightness};
        assert_eq!(DASH, "—");
        assert_eq!(Bluetooth::Unknown.text(), DASH);
        assert_eq!(Brightness::new(None).text(), DASH);
    }

    /// 144 dpi、998 段下的三道真实占用数字。**都是 `Estimate` 估算度量**：
    /// `GdiMeasurer` 在 Windows 侧（`isle-win32`），Linux 上量不到 —— 这一节的数字**待真机核实**。
    #[test]
    fn 七枚在_144_下的三种情形占用() {
        let rules = WidgetRules::bar();
        let gap = px(rules.item_gap, D144);
        let measurer = Estimate;

        // 固定开销：两端 pad 18×2 + 按钮 72×2 + 按钮缝 24 + 挂件与按钮那道缝 12 = 216 px
        let (refresh, _exit) = frozen_buttons(seg_full(), D144, rules).expect("998 放得下按钮");
        let band_left = seg_full().x + px(rules.pad, D144);
        let band_w = refresh.x - gap - band_left;
        assert_eq!(band_w, 782, "带宽 782 px（998 − 216）");

        // 情形一：七枚全宽（文本全在）
        let t = full_texts();
        let ws = system_widgets_ext(&t);
        let full: Vec<i32> = ws
            .iter()
            .map(|w| measure(w, D144, rules, &measurer).0)
            .collect();
        let full_sum: i32 = full.iter().sum();
        assert_eq!(full, vec![24, 24, 20, 12, 42, 24, 24]);
        assert_eq!(full_sum, 170);
        assert_eq!(full_sum + gap * 6, 242, "全宽含缝 242 px");
        assert_eq!(band_w - (full_sum + gap * 6), 540, "全宽余 540 px");

        // 情形二：全纯图标（当前 `icon_dip` 全是 0 ⇒ 「纯图标态」就是「只剩六道缝」）
        let icon: i32 = ws
            .iter()
            .map(|w| measure(&Widget { text: None, ..*w }, D144, rules, &measurer).0)
            .sum();
        assert_eq!(icon, 0, "七枚都没有图标位");
        assert_eq!(icon + gap * 6, 72);
        assert_eq!(band_w - (icon + gap * 6), 710);

        // 情形二补：若图标按现有三枚读数的 14 DIP 推演 —— 21×7 = 147 + 72 = 219
        let icon14: i32 = ws
            .iter()
            .map(|w| {
                measure(
                    &Widget {
                        icon_dip: 14,
                        text: None,
                        ..*w
                    },
                    D144,
                    rules,
                    &measurer,
                )
                .0
            })
            .sum();
        assert_eq!(icon14, 147);
        assert_eq!(icon14 + gap * 6, 219);
        assert_eq!(band_w - (icon14 + gap * 6), 563);

        // 情形三：混合降级（段被压缩时真的开始丢，从 mem 起）
        let r998 = layout_with(seg_full(), D144, &ws, rules, &measurer);
        assert_eq!(r998.placed.len(), 7, "998 段七枚全放得下");
        assert_eq!(
            r998.placed[6].rect,
            Rect::new(2084, 18, 24, 54),
            "最左一枚（内存）落在 x=2084，距带左 1544 还空 540 px"
        );
        let narrow = |w: i32| layout_with(Rect::new(1526, 18, w, 54), D144, &ws, rules, &measurer);
        let r420 = narrow(420);
        assert_eq!(r420.band.map(|b| b.w), Some(204));
        assert_eq!(r420.placed.len(), 5);
        assert_eq!(
            r420.placed.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![ID_POWER, ID_VOLUME, ID_WIFI, ID_BLUETOOTH, ID_BRIGHTNESS]
        );
        assert_eq!(
            r420.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec![ID_MEM, ID_CPU],
            "先丢内存、再丢 CPU"
        );
        let r300 = narrow(300);
        assert_eq!(r300.placed.len(), 2);
        assert_eq!(
            r300.dropped.iter().map(|d| d.id).collect::<Vec<_>>(),
            vec![ID_MEM, ID_CPU, ID_BRIGHTNESS, ID_BLUETOOTH, ID_WIFI]
        );
        // 只剩地板那一枚电量；再窄到带 4 px 就把文本削成纯图标（宽 0）
        let r260 = narrow(260);
        assert_eq!(r260.placed.len(), 1);
        assert_eq!(r260.placed[0].id, ID_POWER);
        assert_eq!(r260.placed[0].rect.w, 24);
        let r220 = narrow(220);
        assert_eq!(r220.placed.len(), 1);
        assert_eq!(r220.placed[0].id, ID_POWER);
        assert_eq!(
            r220.placed[0].rect.w, 0,
            "地板削成纯图标：没有图标位就是宽度 0"
        );

        // 真度量比估算宽一倍时（每枚 40 px 文本）也仍放得下：280 + 72 = 352
        let r40 = layout_with(seg_full(), D144, &ws, rules, &Fixed(40));
        assert_eq!(r40.placed.len(), 7);
        assert_eq!(r40.placed.iter().map(|p| p.rect.w).sum::<i32>(), 280);
        assert_eq!(280 + gap * 6, 352);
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
