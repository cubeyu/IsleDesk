//! 媒体曲目（正在播放）的显示逻辑：**只吃已经取到的数据**。
//!
//! 取数那侧是 WinRT 的 `GlobalSystemMediaTransportControlsSessionManager`（只能在 Windows 上跑），
//! 这里刻意不 import 任何 `windows` / COM 类型 —— 进这一层的只有三样东西：`Playback`（GSMTC 的
//! 播放状态）、`Track`（标题 / 艺人 / 专辑）和两个秒数（位置、时长）。所以它在 Linux 上能测，
//! 而 Windows 侧的接线只剩「取到值 → 填进去」。
//!
//! 三条规矩：
//!
//! 1. **降级规则逐条定死**（见 [`track_view`]）：标题空 / 全空白、艺人缺失、专辑也缺失、
//!    艺人恰是系统占位文案（`Unknown Artist`），每种情况都要有确定的输出，不能靠「大概能显示」；
//! 2. **时长 0 不画进度**：直播流的 `EndTime == StartTime`，`ratio` 返回 `None`。画一根满格
//!    进度条等于告诉用户「已经播完」，是错的；
//! 3. **文本组装走 [`crate::textfit`]**，不另起一套宽度估算 —— 标题超宽就按字形簇截断补 `…`。
//!    第二行没内容时 `rows == 1`，布局不留空槽。

use crate::island_content::px;
use crate::layout::Rect;
use crate::textfit::{fit_with, format_duration, Estimate, Fitted, Measurer};
use crate::tokens::size as s;

/// 播放状态（GSMTC `GlobalSystemMediaTransportControlsSessionPlaybackStatus` 的四个可见态）。
///
/// `Stopped` 与 `Closed` 在**显示上等价**（都不留播放控件、都写「未在播放」），但状态分开留着：
/// 日志里能分清「会话还在但停了」和「会话已经关了」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    /// 正在播放
    Playing,
    /// 暂停（保留曲目与进度）
    Paused,
    /// 会话在、播放已停
    Stopped,
    /// 会话已关闭 / 没有会话
    Closed,
}

impl Playback {
    /// GSMTC 的枚举码 → 本枚举。唯一解读处，Windows 侧只负责把 `i32` 递进来。
    ///
    /// `0 Closed / 1 Opened / 2 Changing / 3 Stopped / 4 Playing / 5 Paused`；
    /// `Opened`、`Changing` 是过渡态，按「已停」处理（**不画三角**：过渡态画播放图标会闪）；
    /// 契约外的码同样按「已停」处理 —— 宁可少画控件，也不画一个假的播放态。
    pub fn from_status(code: i32) -> Self {
        match code {
            4 => Self::Playing,
            5 => Self::Paused,
            0 => Self::Closed,
            _ => Self::Stopped,
        }
    }

    /// 状态词（小写 token）。屏上画的是三角 / 双竖条，不画词 —— 词只进对账文件与日志。
    ///
    /// 词表在这里定死，`verify-rig` 与 `media_log` 都调它：判定侧不许另写一套拼写。
    pub fn word(self) -> &'static str {
        match self {
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
            Self::Closed => "closed",
        }
    }

    /// 词 → 状态。只认 [`Playback::word`] 写出去的四个词：大小写不同、别名一律当不认识
    /// （宁可未核实，也不把别的程序写的词当自己的读数）。
    pub fn from_word(word: &str) -> Option<Self> {
        match word.trim() {
            "playing" => Some(Self::Playing),
            "paused" => Some(Self::Paused),
            "stopped" => Some(Self::Stopped),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }

    /// 曲目区该画什么图标。
    pub fn glyph(self) -> Glyph {
        match self {
            Self::Playing => Glyph::Triangle,
            Self::Paused => Glyph::Pause,
            Self::Stopped | Self::Closed => Glyph::None,
        }
    }

    /// 是否还有「正在播的东西」（决定写曲名还是写「未在播放」）。
    pub fn has_track(self) -> bool {
        matches!(self, Self::Playing | Self::Paused)
    }
}

/// 曲目区的图标语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// 播放中：实心三角
    Triangle,
    /// 暂停：双竖条
    Pause,
    /// 停止 / 关闭：不留播放控件
    None,
}

/// 一条曲目。字段全按 GSMTC 的原样进来，`None` 与空串同义（都当「没有」）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    /// 标题
    pub title: String,
    /// 艺人
    pub artist: Option<String>,
    /// 专辑
    pub album: Option<String>,
}

/// 标题为空时的占位（还在播 / 暂停）。
pub const PLACEHOLDER_TITLE: &str = "未命名曲目";
/// 停止 / 关闭时的占位。
pub const PLACEHOLDER_IDLE: &str = "未在播放";

/// 系统占位文案（GSMTC 在元数据缺失时常给这些，视同空）。
const UNKNOWN_ARTIST: [&str; 5] = [
    "unknown artist",
    "unknown",
    "various artists",
    "未知艺术家",
    "未知艺人",
];
const UNKNOWN_ALBUM: [&str; 4] = ["unknown album", "unknown", "未知专辑", "未知"];

fn nonblank(s: Option<&str>) -> Option<&str> {
    let t = s?.trim();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn is_placeholder(value: &str, list: &[&str]) -> bool {
    list.iter().any(|p| value.eq_ignore_ascii_case(p))
}

/// 组装好的显示内容（文本已经按 `max_px` 截断）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackView {
    /// 第一行（标题，或占位文案）。
    pub line1: String,
    /// 第二行（艺人，或艺人缺失时的专辑）；没有就是 `None`。
    pub line2: Option<String>,
    /// 第一行宽度（像素）。
    pub line1_w: i32,
    /// 第二行宽度（像素），没有第二行时是 0。
    pub line2_w: i32,
    /// 实际行数：1 或 2。**没有空槽** —— 1 就是 1。
    pub rows: u8,
    /// 曲目区图标。
    pub glyph: Glyph,
    /// 任一行被截断。
    pub truncated: bool,
}

/// 曲目视图。`max_px` 是文本可用宽度（两行同一个上限），`dpi` 决定字号。
///
/// 降级规则（逐条对应单测）：
///
/// | 情况 | 第一行 | 第二行 |
/// |---|---|---|
/// | 停止 / 关闭 | `未在播放` | 无（不显示过期元数据） |
/// | 标题空或全空白 | `未命名曲目` | 照常按下面的规则取艺人 / 专辑 |
/// | 艺人有值 | 标题 | 艺人 |
/// | 艺人缺失或等于占位（`Unknown Artist` / `未知艺术家` …） | 标题 | 专辑 |
/// | 专辑也缺失或等于占位（`Unknown Album` / `未知专辑` …） | 标题 | 无（`rows == 1`） |
///
/// 标题与艺人同时缺失时，第二行仍按规则给（标题占位、艺人照填）—— 元数据缺一半比全丢有用。
///
/// 还有一条：第二行按宽度连**一个原字**都放不下（只剩 `…` 或空）时不留这一行 —— 一行只有一个
/// 省略号等于占位噪声，`rows` 退回 1。
pub fn track_view(track: &Track, playback: Playback, max_px: i32, dpi: u32) -> TrackView {
    track_view_with(track, playback, max_px, dpi, &Estimate)
}

/// 与 [`track_view`] 同一条规则链，但宽度由传进来的 [`Measurer`] 给。
///
/// Windows 侧注入 `GdiMeasurer`（`GetTextExtentPoint32W`）：岛是居左排的，估窄了右边白一片、
/// 估宽了字会压到进度条之外，所以真值要真量。截断逻辑仍然是 `textfit::fit_with` 那一份，
/// 不存在「估算一套、截断一套」。
pub fn track_view_with(
    track: &Track,
    playback: Playback,
    max_px: i32,
    dpi: u32,
    measurer: &dyn Measurer,
) -> TrackView {
    let title_font = px(s::ISLAND_VALUE_FONT, dpi);
    let sub_font = px(s::ISLAND_LABEL_FONT, dpi);

    let (line1_raw, line2_raw) = if playback.has_track() {
        let artist =
            nonblank(track.artist.as_deref()).filter(|v| !is_placeholder(v, &UNKNOWN_ARTIST));
        let album = nonblank(track.album.as_deref()).filter(|v| !is_placeholder(v, &UNKNOWN_ALBUM));
        let title = nonblank(Some(track.title.as_str())).unwrap_or(PLACEHOLDER_TITLE);
        (title.to_string(), artist.or(album).map(str::to_string))
    } else {
        (PLACEHOLDER_IDLE.to_string(), None)
    };

    // 第一行用岛的值字号（13 DIP），第二行用标签字号（11 DIP）；都走 textfit
    let f1 = tidy(
        fit_with(measurer, &line1_raw, max_px, title_font),
        title_font,
        measurer,
    );
    let f2 = match line2_raw.as_deref() {
        Some(t) => tidy(fit_with(measurer, t, max_px, sub_font), sub_font, measurer),
        None => Fitted {
            text: String::new(),
            width_px: 0,
            truncated: false,
        },
    };

    // 第二行只剩省略号（一个原字都没放下）等于没内容：不留空槽/噪声行
    let line2 = if f2.text.is_empty() || f2.text == "…" {
        None
    } else {
        Some(f2.text.clone())
    };
    let line2_w = line2.as_ref().map_or(0, |_| f2.width_px);
    let rows = if line2.is_some() { 2 } else { 1 };

    TrackView {
        line1: f1.text.clone(),
        line2,
        line1_w: f1.width_px,
        line2_w,
        rows,
        glyph: playback.glyph(),
        truncated: f1.truncated || f2.truncated,
    }
}

/// 截断点正好落在空格上时去掉那个空格（`"周杰伦 / …"` → `"周杰伦 /…"`），宽度按**同一个**测量器重算。
///
/// 只动「被截断」的结果：没截断的串原样返回。去掉空格只会让宽度变小，所以不会破坏
/// `width_px <= max_px`。
fn tidy(f: Fitted, font_px: i32, measurer: &dyn Measurer) -> Fitted {
    if !f.truncated {
        return f;
    }
    let Some(body) = f.text.strip_suffix('…') else {
        return f;
    };
    let trimmed = body.trim_end();
    if trimmed.len() == body.len() {
        return f;
    }
    let text = format!("{trimmed}…");
    Fitted {
        width_px: measurer.width_px(&text, font_px),
        text,
        truncated: true,
    }
}

/// 两行文本的矩形（**只出矩形**，绘制在本机回归后接）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackRows {
    /// 第一行
    pub line1: Rect,
    /// 第二行；`rows == 1` 时是 `None`，不留空槽
    pub line2: Option<Rect>,
    /// 第一行字号（像素）
    pub title_font: i32,
    /// 第二行字号（像素）
    pub sub_font: i32,
}

/// 在 `area` 里排行：一行居中占满；两行各占一半（上标题、下副标题）。
///
/// `rows` 只接受 1 / 2（其它值与 `area` 非法一律 `None`，不猜）。
pub fn track_rows(area: Rect, dpi: u32, rows: u8) -> Option<TrackRows> {
    if area.w <= 0 || area.h <= 0 {
        return None;
    }
    let title_font = px(s::ISLAND_VALUE_FONT, dpi);
    let sub_font = px(s::ISLAND_LABEL_FONT, dpi);
    match rows {
        1 => Some(TrackRows {
            line1: area,
            line2: None,
            title_font,
            sub_font,
        }),
        2 => {
            if area.h < 2 {
                return None;
            }
            let half = area.h / 2;
            Some(TrackRows {
                line1: Rect::new(area.x, area.y, area.w, half),
                line2: Some(Rect::new(area.x, area.y + half, area.w, area.h - half)),
                title_font,
                sub_font,
            })
        }
        _ => None,
    }
}

/// 媒体态（有在播曲目时取代电量 / 音量）的矩形。
///
/// 布局形状：`[⏮ ▶ ⏭] 标题 / 副标题 ……………… ●`＋底部一条进度条。左边三枚按钮是**命中区**
/// （见 [`media_hit`]），右边让出「固定展开」状态点的位置（岛表面在右端画那个点）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaLayout {
    /// 内边距（左右各一份）
    pub pad: i32,
    /// 上一首（命中区 = 这个矩形）
    pub prev: Rect,
    /// 播放 / 暂停（命中区）
    pub toggle: Rect,
    /// 下一首（命中区）
    pub next: Rect,
    /// 文本区：两行共用这个宽度上限（截断也用它）
    pub text: Rect,
    /// 进度条轨道（整条）；`ratio` 为 `None` 时整块没有 —— 直播流不画条
    pub progress: Option<Rect>,
    /// 这次排布用的 DPI：`rows()` 用它换算字号
    pub dpi: u32,
}

impl MediaLayout {
    /// 按视图给的行数（1 / 2）取两行矩形；其它行数不猜。
    pub fn rows(&self, rows: u8) -> Option<TrackRows> {
        track_rows(self.text, self.dpi, rows)
    }
}

/// 展开态媒体布局。`ratio` 只决定**有没有**进度条（`None` = 直播流 / 时长未知 = 不画），
/// 有值时条的位置与宽度由 [`progress_fill`] 按比例给 —— 文本块在两种情况下占同一块地方，
/// 条出现 / 消失都不让文字重排。
///
/// 放不下（宽度连按钮和一段字都留不出、高度装不下两行 + 条）就 `None`：调用方按
/// [`TrackView`] 的规则退回电量 / 音量排布，不压字、不溢出胶囊。
pub fn media_layout(w: i32, h: i32, dpi: u32, ratio: Option<f32>) -> Option<MediaLayout> {
    let pad = px(s::ISLAND_PAD, dpi);
    let pad_y = px(s::ISLAND_MEDIA_PAD_Y, dpi);
    let icon_gap = px(s::ISLAND_ICON_GAP, dpi);
    let btn = px(s::ISLAND_MEDIA_BTN, dpi);
    let btn_gap = px(s::ISLAND_MEDIA_BTN_GAP, dpi);
    let bar_h = px(s::ISLAND_MEDIA_BAR_H, dpi);
    let bar_gap = px(s::ISLAND_MEDIA_BAR_GAP, dpi);

    // 右端让位给「固定展开」状态点：直径 2r 再留一个图标间隙（与岛表面画点的口径同一个公式）
    let dot_r = (pad / 3).max(2);
    let dot_reserve = 2 * dot_r + icon_gap;

    // 高度连按钮都装不下（按钮会落到负 y）就是放不下：不返回「半个在胶囊外」的矩形
    if w < 2 * pad || h < btn || h < 2 * pad_y + bar_h + bar_gap || btn < 2 || bar_h < 1 {
        return None;
    }
    // 文本块：从按钮右边一个间隙起，到右边状态点让位之前
    let text_x = pad + 3 * btn + 2 * btn_gap + icon_gap;
    let text_w = w - pad - dot_reserve - text_x;
    let text_h = h - 2 * pad_y - bar_gap - bar_h;
    // 文本区至少留 40 DIP：连一段可读的字都排不下就不算「有媒体态」，别摆三个按钮配一条空带
    if text_w < px(40, dpi) || text_h < 2 {
        return None;
    }
    let btn_y = (h - btn) / 2;
    Some(MediaLayout {
        pad,
        prev: Rect::new(pad, btn_y, btn, btn),
        toggle: Rect::new(pad + btn + btn_gap, btn_y, btn, btn),
        next: Rect::new(pad + 2 * (btn + btn_gap), btn_y, btn, btn),
        text: Rect::new(text_x, pad_y, text_w, text_h),
        progress: ratio.map(|_| Rect::new(text_x, pad_y + text_h + bar_gap, text_w, bar_h)),
        dpi,
    })
}

/// 进度条的已播段：轨道宽度 × 比例，四舍五入到整像素（`ratio` 越界 / 非数一律当 0）。
pub fn progress_fill(track: Rect, ratio: f32) -> Rect {
    let k = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let w = ((track.w as f32) * k).round() as i32;
    Rect::new(track.x, track.y, w.clamp(0, track.w.max(0)), track.h)
}

/// 媒体态的命中目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaHit {
    /// 上一首
    Prev,
    /// 播放 / 暂停
    Toggle,
    /// 下一首
    Next,
}

/// 命中哪枚按钮。`None` = 没有媒体态（没在播 / 排不下），此时**一枚都不命中** ——
/// 屏上没有按钮，点空白处就不该触发播放控制。
///
/// 矩形按半开区间 `[x, x+w) × [y, y+h)` 判：右边界与下边界属于外面（相邻两枚按钮贴在一起时
/// 不会有「一格算两次」）。
pub fn media_hit(layout: Option<&MediaLayout>, x: i32, y: i32) -> Option<MediaHit> {
    let l = layout?;
    let inside = |r: Rect| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
    if inside(l.prev) {
        Some(MediaHit::Prev)
    } else if inside(l.toggle) {
        Some(MediaHit::Toggle)
    } else if inside(l.next) {
        Some(MediaHit::Next)
    } else {
        None
    }
}

/// 播放进度比：位置秒数 / 时长秒数。///
/// - `NaN` / `±∞` 任一进来 → `None`（读不到就是读不到，不猜 0）；
/// - `duration <= 0` → `None`：**直播流不画进度条**（画满格等于说「已播完」）；
/// - `position < 0` 夹到 0（客户端偶尔给负数，那不是「倒退」而是时钟没对齐）；
/// - `position > duration` 夹到 1.0（典型是播放器已切下一首但位置还没归零）。
pub fn ratio(position: f64, duration: f64) -> Option<f32> {
    if !position.is_finite() || !duration.is_finite() {
        return None;
    }
    if duration <= 0.0 {
        return None;
    }
    Some((position / duration).clamp(0.0, 1.0) as f32)
}

/// 已播时长的显示文本：按**整秒四舍五入**走 [`format_duration`]（`75.4 → "01:15"`）。
pub fn elapsed_text(position_secs: f64) -> String {
    let secs = if position_secs.is_finite() && position_secs > 0.0 {
        position_secs.round() as u64
    } else {
        0
    };
    format_duration(secs)
}

/// 「要不要重绘」的判定。判据与 [`crate::status::ChangeWatch`] 一致：**比屏上画出来的东西**。
///
/// 键 = (第一行, 第二行, 播放状态, 整秒位置)。所以：
///
/// - 同一秒内的位置抖动（`12.1 → 12.9`）不重绘，跨秒（`12.9 → 13.0`）才重绘；
/// - 停止 / 关闭时位置上根本不参与比较（那时没有进度条，`position` 停在旧值也不该重绘）；
/// - 专辑 / 艺人换人但截断后屏上字一样 → 不重绘（屏上像素确实一样，重绘是白费）。
#[derive(Debug, Default)]
pub struct MediaWatch {
    last: Option<(String, Option<String>, Playback, u64)>,
}

impl MediaWatch {
    /// 与上次相比屏上会变吗；首次恒 `true`（同 `ChangeWatch`）。
    pub fn changed(&mut self, view: &TrackView, position_secs: f64) -> bool {
        self.changed_with(view, position_secs, true)
    }

    /// 带「屏上有没有进度条」的版本。
    ///
    /// `has_progress == false`（[`ratio`] 给 `None`：直播流 / 时长未知）时**位置不进键** ——
    /// 那时屏上根本没有条，位置每秒都在动却什么都不会变，放它进键就是拿 1 Hz 重画陪跑。
    pub fn changed_with(
        &mut self,
        view: &TrackView,
        position_secs: f64,
        has_progress: bool,
    ) -> bool {
        let secs = if view.glyph == Glyph::None
            || !has_progress
            || !position_secs.is_finite()
            || position_secs <= 0.0
        {
            0
        } else {
            position_secs.floor() as u64
        };
        let key = (
            view.line1.clone(),
            view.line2.clone(),
            playback_of(view.glyph),
            secs,
        );
        if self.last.as_ref() == Some(&key) {
            return false;
        }
        self.last = Some(key);
        true
    }
}

/// 由图标反推状态：`MediaWatch` 只需要「屏上有没有控件 / 是三角还是双竖条」，不必再传一次状态。
fn playback_of(glyph: Glyph) -> Playback {
    match glyph {
        Glyph::Triangle => Playback::Playing,
        Glyph::Pause => Playback::Paused,
        Glyph::None => Playback::Stopped,
    }
}

// ---------------------------------------------------------------------------
// 传输结果：让「会话到底接不接受」可判定
// ---------------------------------------------------------------------------
//
// 第八批接线时 `control()` 返回 `bool`，调用方只能打「已排队」。`bool` 把四种情况压成一个
// `false`：会话拒绝、HRESULT 失败、异步没等到、以及「压根没有会话」。日志里因此分不清
// 「播放器不动」和「指令根本没送到」—— 验收 B 在日志层面无从判定。这里把结论拆开，
// 失败带**原始 HRESULT**，不翻译成模糊话。

/// 控制指令的等待上限（毫秒）。`wait_strict` 与日志文案共用这一个数。
pub const CONTROL_WAIT_MS: u64 = 400;

/// 媒体传输指令（三手）。
///
/// 定在 core 而不是 `isle-win32`：它一个 WinRT 类型都不带，却要被**三处**共用 —— Windows 侧
/// 发指令（`isle-win32::media::control`）、岛与 `isled.exe` 发完记日志、`verify-rig` 判 ②。
/// 放在 win32 里，另外两处就得各写一套「Prev / Previous」的映射，那正是词表漂移的开始。
/// `isle-win32::media` 用 `pub use` 把它原样转出去，调用点的写法不变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// 播放 / 暂停
    TogglePlayPause,
    /// 下一首
    Next,
    /// 上一首
    Previous,
}

/// 一次传输指令的结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportOutcome {
    /// `TryXxxAsync` 完成，会话返回 `true`
    Accepted,
    /// `TryXxxAsync` 完成，会话返回 `false`：会话收到了，但它不收这一手
    Rejected,
    /// 调用失败：`stage` 是失败的那一步，`hr` 是原始 HRESULT（负数，日志按 `0x…` 写）
    Failed { stage: &'static str, hr: i32 },
    /// 400 ms 内没走到 `Completed`（已 `Cancel`）：**没有结论**，既不是接受也不是拒绝
    Pending,
    /// 没有会话（`GetCurrentSession` 返回空）：指令没送到任何播放器
    NoSession,
}

impl TransportOutcome {
    /// 会话真的收下了。`Rejected` / `Failed` / `Pending` / `NoSession` 全都不是。
    pub fn is_accepted(self) -> bool {
        matches!(self, Self::Accepted)
    }

    /// 日志那一句。**唯一出处**：五种结论各说各的，不带「大概 / 可能 / 待验」。
    pub fn describe(self) -> String {
        match self {
            Self::Accepted => "会话接受（TryXxxAsync 完成，返回 true）".to_string(),
            Self::Rejected => "会话拒绝（TryXxxAsync 完成，返回 false）".to_string(),
            Self::Failed { stage, hr } => {
                format!("失败 HRESULT={}（{stage}）", hresult_hex(hr))
            }
            Self::Pending => {
                format!("未完成（{CONTROL_WAIT_MS} ms 内没到 Completed，已取消）→ 无结论")
            }
            Self::NoSession => {
                "没有会话（GetCurrentSession 返回空）→ 指令没送到任何播放器".to_string()
            }
        }
    }
}

/// 三段原始结果 → 一种结论（纯函数）。Windows 侧只负责按阶段把料递进来。
///
/// - `hr`：失败的那一步与它的 HRESULT（成功时 `None`）
/// - `timed_out`：是否在期限内地等不到 `Completed`
/// - `accepted`：完成后的会话答复（没完成 / 没答复时 `None`）
///
/// 判定次序：**失败 > 未完成 > 答复**。缺证据时报「无结论」（`Pending`），
/// 绝不在拿不到答复时报接受 —— 这条是验收 B 能不能信日志的前提。
pub fn transport_outcome(
    hr: Option<(&'static str, i32)>,
    timed_out: bool,
    accepted: Option<bool>,
) -> TransportOutcome {
    if let Some((stage, code)) = hr {
        return TransportOutcome::Failed { stage, hr: code };
    }
    if timed_out {
        return TransportOutcome::Pending;
    }
    match accepted {
        Some(true) => TransportOutcome::Accepted,
        Some(false) => TransportOutcome::Rejected,
        None => TransportOutcome::Pending,
    }
}

/// `HRESULT` → `0x…`：日志里 `0x80004005` 能直接查，`-2147467259` 不能。
pub fn hresult_hex(code: i32) -> String {
    format!("0x{:08X}", code as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 状态词四向互转且别名不认() {
        for p in [
            Playback::Playing,
            Playback::Paused,
            Playback::Stopped,
            Playback::Closed,
        ] {
            assert_eq!(Playback::from_word(p.word()), Some(p));
        }
        assert_eq!(Playback::from_word("Playing"), None);
        assert_eq!(Playback::from_word("play"), None);
        assert_eq!(Playback::from_word(""), None);
    }

    const D144: u32 = 144;

    fn track(title: &str, artist: Option<&str>, album: Option<&str>) -> Track {
        Track {
            title: title.to_string(),
            artist: artist.map(str::to_string),
            album: album.map(str::to_string),
        }
    }

    #[test]
    fn 状态码映射与图标语义() {
        assert_eq!(Playback::from_status(4), Playback::Playing);
        assert_eq!(Playback::from_status(5), Playback::Paused);
        assert_eq!(Playback::from_status(3), Playback::Stopped);
        assert_eq!(Playback::from_status(0), Playback::Closed);
        // 过渡态 Opened(1) / Changing(2) 与契约外码都按「已停」：不画假播放图标
        assert_eq!(Playback::from_status(1), Playback::Stopped);
        assert_eq!(Playback::from_status(2), Playback::Stopped);
        assert_eq!(Playback::from_status(99), Playback::Stopped);
        assert_eq!(Playback::from_status(-1), Playback::Stopped);

        assert_eq!(Playback::Playing.glyph(), Glyph::Triangle);
        assert_eq!(Playback::Paused.glyph(), Glyph::Pause);
        assert_eq!(Playback::Stopped.glyph(), Glyph::None);
        assert_eq!(Playback::Closed.glyph(), Glyph::None);

        assert!(Playback::Playing.has_track());
        assert!(Playback::Paused.has_track());
        assert!(!Playback::Stopped.has_track());
        assert!(!Playback::Closed.has_track());
    }

    #[test]
    fn 进度比的具体值() {
        assert_eq!(ratio(0.0, 0.0), None); // 直播流：时长 0
        assert_eq!(ratio(5.0, 0.0), None);
        assert_eq!(ratio(0.0, -3.0), None);
        assert_eq!(ratio(f64::NAN, 10.0), None);
        assert_eq!(ratio(0.0, f64::NAN), None);
        assert_eq!(ratio(f64::INFINITY, 10.0), None);
        assert_eq!(ratio(0.0, f64::INFINITY), None);
        assert_eq!(ratio(5.0, 4.0), Some(1.0)); // 位置超过时长 → 夹到 1
        assert_eq!(ratio(3.0, 10.0), Some(0.3));
        assert_eq!(ratio(0.0, 10.0), Some(0.0));
        assert_eq!(ratio(-3.0, 10.0), Some(0.0)); // 负数夹到 0
        assert_eq!(ratio(10.0, 10.0), Some(1.0));
    }

    #[test]
    fn 已播时长取整秒() {
        assert_eq!(elapsed_text(0.0), "00:00");
        assert_eq!(elapsed_text(75.4), "01:15");
        assert_eq!(elapsed_text(75.6), "01:16");
        assert_eq!(elapsed_text(-2.0), "00:00");
        assert_eq!(elapsed_text(f64::NAN), "00:00");
        assert_eq!(elapsed_text(3725.0), "1:02:05");
    }

    #[test]
    fn 正常曲目两行() {
        let v = track_view(
            &track("晴天", Some("周杰伦"), Some("叶惠美")),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v.line1, "晴天");
        assert_eq!(v.line1_w, 40); // 2 个汉字 × 20 px
        assert_eq!(v.line2.as_deref(), Some("周杰伦"));
        assert_eq!(v.line2_w, 51); // 3 个汉字 × 17 px
        assert_eq!(v.rows, 2);
        assert_eq!(v.glyph, Glyph::Triangle);
        assert!(!v.truncated);
    }

    #[test]
    fn 标题为空用占位文案() {
        let v = track_view(
            &track("   ", Some("周杰伦"), None),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v.line1, PLACEHOLDER_TITLE);
        assert_eq!(v.line1_w, 100); // 5 个汉字 × 20 px
                                    // 标题缺了，艺人仍然显示 —— 缺一半比全丢有用
        assert_eq!(v.line2.as_deref(), Some("周杰伦"));
        assert_eq!(v.rows, 2);
    }

    #[test]
    fn 艺人缺失改显示专辑() {
        let v = track_view(
            &track("晴天", None, Some("叶惠美")),
            Playback::Paused,
            600,
            D144,
        );
        assert_eq!(v.line2.as_deref(), Some("叶惠美"));
        assert_eq!(v.line2_w, 51);
        assert_eq!(v.glyph, Glyph::Pause);
    }

    #[test]
    fn 系统占位文案视同空() {
        // "Unknown Artist" → 走专辑
        let v = track_view(
            &track("晴天", Some("Unknown Artist"), Some("叶惠美")),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v.line2.as_deref(), Some("叶惠美"));
        // 大小写不敏感
        let v2 = track_view(
            &track("晴天", Some("UNKNOWN artist"), Some("叶惠美")),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v2.line2.as_deref(), Some("叶惠美"));
        // 中文占位同样视同空
        let v3 = track_view(
            &track("晴天", Some("未知艺术家"), Some("叶惠美")),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v3.line2.as_deref(), Some("叶惠美"));
        // 占位专辑 → 没有第二行
        let v4 = track_view(
            &track("晴天", Some("  "), Some("Unknown Album")),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v4.line2, None);
        assert_eq!(v4.line2_w, 0);
        assert_eq!(v4.rows, 1);
    }

    #[test]
    fn 两行都没有时只留一行() {
        let v = track_view(&track("晴天", None, None), Playback::Playing, 600, D144);
        assert_eq!(v.line1, "晴天");
        assert_eq!(v.line2, None);
        assert_eq!(v.line2_w, 0);
        assert_eq!(v.rows, 1);
    }

    #[test]
    fn 停止与关闭不显示过期元数据() {
        for state in [Playback::Stopped, Playback::Closed] {
            let v = track_view(
                &track("晴天", Some("周杰伦"), Some("叶惠美")),
                state,
                600,
                D144,
            );
            assert_eq!(v.line1, PLACEHOLDER_IDLE);
            assert_eq!(v.line1_w, 80); // 4 个汉字 × 20 px
            assert_eq!(v.line2, None);
            assert_eq!(v.rows, 1);
            assert_eq!(v.glyph, Glyph::None);
        }
    }

    #[test]
    fn 长标题按像素截断() {
        // "晴天 (Live 现场版)" 在 20 px 下逐字宽：20 20 6 7 14 10 10 10 6 20 20 20 7
        // 前缀 6（"晴天 (L"）= 67、前缀 7（"晴天 (Li"）= 77；max 100 → 留 7 个簇：77 + 20 = 97
        let v = track_view(
            &track("晴天 (Live 现场版)", Some("周杰伦 / 费玉清"), None),
            Playback::Playing,
            100,
            D144,
        );
        assert_eq!(v.line1, "晴天 (Li…");
        assert_eq!(v.line1_w, 97);
        assert!(v.truncated);
        // 第二行同为 100 px 上限、17 px 字号：截断点落在末尾空格上，去掉后 "周杰伦 /"（62）+ "…"(17) = 79
        assert_eq!(v.line2.as_deref(), Some("周杰伦 /…"));
        assert_eq!(v.line2_w, 79);
    }

    #[test]
    fn 副标题也按像素截断() {
        // 17 px 下 max 80：留到 "周杰伦 /"（62）+ "…"(17) = 79
        let v = track_view(
            &track("晴天", Some("周杰伦 / 费玉清"), None),
            Playback::Playing,
            600,
            D144,
        );
        assert_eq!(v.line2.as_deref(), Some("周杰伦 / 费玉清"));
        let v2 = track_view(
            &track("晴天", Some("周杰伦 / 费玉清"), None),
            Playback::Playing,
            80,
            D144,
        );
        assert_eq!(v2.line2.as_deref(), Some("周杰伦 /…"));
        assert_eq!(v2.line2_w, 79);
        assert!(v2.truncated);
        assert_eq!(v2.rows, 2);
    }

    #[test]
    fn 极窄宽度只剩省略号或空() {
        let v = track_view(
            &track("晴天", Some("周杰伦"), None),
            Playback::Playing,
            19,
            D144,
        );
        // 第一行连 20 px 的 "…" 都放不下 → 空串（不返回半截字）
        assert_eq!(v.line1, "");
        assert_eq!(v.line1_w, 0);
        // 第二行在 17 px 下只放得下 "…"（一个原字都没放下）→ 不留这行
        assert_eq!(v.line2, None);
        assert_eq!(v.rows, 1);
        assert!(v.truncated);
    }

    #[test]
    fn 行矩形不留空槽() {
        let area = Rect::new(15, 0, 450, 72);
        let one = track_rows(area, D144, 1).expect("一行");
        assert_eq!(one.line1, Rect::new(15, 0, 450, 72));
        assert_eq!(one.line2, None);
        assert_eq!(one.title_font, 20);
        assert_eq!(one.sub_font, 17);

        let two = track_rows(area, D144, 2).expect("两行");
        assert_eq!(two.line1, Rect::new(15, 0, 450, 36));
        assert_eq!(two.line2, Some(Rect::new(15, 36, 450, 36)));

        // 非法入参不猜
        assert_eq!(track_rows(area, D144, 0), None);
        assert_eq!(track_rows(area, D144, 3), None);
        assert_eq!(track_rows(Rect::new(15, 0, 0, 72), D144, 1), None);
        assert_eq!(track_rows(Rect::new(15, 0, 450, 0), D144, 1), None);
    }

    #[test]
    fn 行矩形与视图行数对齐() {
        for (title, artist, expect_rows) in [("晴天", Some("周杰伦"), 2u8), ("晴天", None, 1u8)]
        {
            let v = track_view(&track(title, artist, None), Playback::Playing, 600, D144);
            assert_eq!(v.rows, expect_rows);
            let rows = track_rows(Rect::new(15, 0, 450, 72), D144, v.rows).expect("行数合法");
            assert_eq!(rows.line2.is_some(), v.line2.is_some());
        }
    }

    #[test]
    fn 同一秒内位置抖动不重绘() {
        let v = track_view(
            &track("晴天", Some("周杰伦"), None),
            Playback::Playing,
            600,
            D144,
        );
        let mut w = MediaWatch::default();
        assert!(w.changed(&v, 12.1), "首次必重绘");
        assert!(!w.changed(&v, 12.4));
        assert!(!w.changed(&v, 12.9), "同一秒内抖动不重绘");
        assert!(w.changed(&v, 13.0), "跨秒重绘");
        assert!(!w.changed(&v, 13.9));
    }

    #[test]
    fn 标题状态第二行变化才重绘() {
        let mut w = MediaWatch::default();
        let a = track_view(
            &track("晴天", Some("周杰伦"), None),
            Playback::Playing,
            600,
            D144,
        );
        assert!(w.changed(&a, 0.0));
        assert!(!w.changed(&a, 0.0));

        // 标题变
        let b = track_view(
            &track("夜曲", Some("周杰伦"), None),
            Playback::Playing,
            600,
            D144,
        );
        assert!(w.changed(&b, 0.0));

        // 播放状态变（三角 ↔ 双竖条）
        let c = track_view(
            &track("夜曲", Some("周杰伦"), None),
            Playback::Paused,
            600,
            D144,
        );
        assert!(w.changed(&c, 0.0));

        // 第二行出现 / 消失
        let d = track_view(&track("夜曲", None, None), Playback::Paused, 600, D144);
        assert!(w.changed(&d, 0.0));
        assert!(!w.changed(&d, 0.0));
    }

    #[test]
    fn 停止状态位置不参与比较() {
        let v = track_view(
            &track("晴天", Some("周杰伦"), None),
            Playback::Stopped,
            600,
            D144,
        );
        let mut w = MediaWatch::default();
        assert!(w.changed(&v, 0.0));
        // 停止时屏上没有进度条，位置停在旧值 / 乱跳都不重绘
        assert!(!w.changed(&v, 42.0));
        assert!(!w.changed(&v, 999.0));
    }

    #[test]
    fn 截断后屏上字相同时不重绘() {
        // 两首不同的长标题，截断后都是 "晴天 (L…"：屏上像素一样，重绘是白费
        let a = track_view(
            &track("晴天 (Live 现场版)", None, None),
            Playback::Playing,
            100,
            D144,
        );
        let b = track_view(
            &track("晴天 (Live 演唱会)", None, None),
            Playback::Playing,
            100,
            D144,
        );
        assert_eq!(a.line1, b.line1);
        let mut w = MediaWatch::default();
        assert!(w.changed(&a, 0.0));
        assert!(!w.changed(&b, 0.0));
    }

    // ---- 第八批：媒体态布局 / 进度条 / 命中 / 真度量截断 ----

    /// 注入式度量器：每个字符固定 10 px（与字号无关），用来证明「用的是外面给的那个测量器」。
    struct Mono;

    impl Measurer for Mono {
        fn width_px(&self, text: &str, _font_px: i32) -> i32 {
            text.chars().count() as i32 * 10
        }
    }

    #[test]
    fn 媒体布局_480_144dpi() {
        let l = media_layout(480, 72, D144, Some(0.3)).expect("480×72 必须排得出来媒体态");
        assert_eq!(l.pad, 15);
        // 三枚 24 px 按钮、间隙 9，从左边内边距起排，垂直居中
        assert_eq!(l.prev, Rect::new(15, 24, 24, 24));
        assert_eq!(l.toggle, Rect::new(48, 24, 24, 24));
        assert_eq!(l.next, Rect::new(81, 24, 24, 24));
        // 文本区：按钮右边一个间隙起，右边让出状态点（2×5 + 9 = 19）
        assert_eq!(l.text, Rect::new(114, 3, 332, 56));
        // 进度条：文本块下方，厚度 5
        assert_eq!(l.progress, Some(Rect::new(114, 64, 332, 5)));
        // 两行各占一半，字号 20 / 17
        let two = l.rows(2).expect("两行");
        assert_eq!(two.line1, Rect::new(114, 3, 332, 28));
        assert_eq!(two.line2, Some(Rect::new(114, 31, 332, 28)));
        assert_eq!(two.title_font, 20);
        assert_eq!(two.sub_font, 17);
        let one = l.rows(1).expect("一行");
        assert_eq!(one.line1, Rect::new(114, 3, 332, 56));
        assert_eq!(one.line2, None);
        assert_eq!(l.rows(3), None);

        // 直播流：位置和宽度都不变，只是没有条
        let live = media_layout(480, 72, D144, None).expect("没有条也要排得出来");
        assert_eq!(live.progress, None);
        assert_eq!(live.text, l.text);
        assert_eq!(live.toggle, l.toggle);
    }

    #[test]
    fn 媒体布局窄宽度与矮高度是_none() {
        // 左边三枚按钮 + 右边状态点让位占了 133 px，文本区还要至少 40 DIP（60 px）：
        // 所以 212 px 是这条判据的门槛（212 - 148 = 64 ≥ 60），200 px 只剩 52 px
        assert_eq!(media_layout(200, 72, D144, None), None);
        assert!(media_layout(212, 72, D144, None).is_some());
        assert_eq!(media_layout(480, 20, D144, Some(0.5)), None);
        assert_eq!(media_layout(20, 72, D144, None), None);
        // 同一组数字换宽一点就能排：说明判据跟着宽度走，不是写死
        assert!(media_layout(360, 72, D144, None).is_some());
        assert!(media_layout(480, 72, D144, None).is_some());
    }

    #[test]
    fn 进度条填充按比例取整() {
        let track = Rect::new(114, 64, 332, 5);
        assert_eq!(progress_fill(track, 0.0), Rect::new(114, 64, 0, 5));
        assert_eq!(progress_fill(track, 1.0), Rect::new(114, 64, 332, 5));
        assert_eq!(progress_fill(track, 0.3), Rect::new(114, 64, 100, 5)); // 99.6 → 100
        assert_eq!(progress_fill(track, 0.5), Rect::new(114, 64, 166, 5));
        // 越界与非数夹到端点，不出负宽 / 越界宽
        assert_eq!(progress_fill(track, -2.0).w, 0);
        assert_eq!(progress_fill(track, 7.5).w, 332);
        // 非数 / 无穷当「不知道」：画 0，不猜满格
        assert_eq!(progress_fill(track, f32::NAN).w, 0);
        assert_eq!(progress_fill(track, f32::INFINITY).w, 0);
    }

    #[test]
    fn 媒体命中只看三枚按钮且半开区间() {
        let l = media_layout(480, 72, D144, Some(0.25)).expect("媒体态");
        // 三枚按钮的左上角算命中；右边界 / 下边界算外面
        assert_eq!(media_hit(Some(&l), 15, 24), Some(MediaHit::Prev));
        assert_eq!(media_hit(Some(&l), 48, 24), Some(MediaHit::Toggle));
        assert_eq!(media_hit(Some(&l), 81, 24), Some(MediaHit::Next));
        assert_eq!(media_hit(Some(&l), 38, 47), Some(MediaHit::Prev)); // 39-1, 48-1
        assert_eq!(media_hit(Some(&l), 39, 24), None); // 上一首的右边界属于空隙
        assert_eq!(media_hit(Some(&l), 15, 48), None); // 下边界
        assert_eq!(media_hit(Some(&l), 14, 24), None); // 左边界之外
        assert_eq!(media_hit(Some(&l), 480, 24), None); // 胶囊右外侧
                                                        // 文本区、进度条、状态点都不算按钮
        assert_eq!(media_hit(Some(&l), 300, 30), None);
        assert_eq!(media_hit(Some(&l), 200, 66), None);
        assert_eq!(media_hit(Some(&l), 458, 36), None);
        // 没有媒体态：一枚都不命中
        assert_eq!(media_hit(None, 15, 24), None);
    }

    #[test]
    fn 没在播时三枚按钮都不命中() {
        // 停止 / 关闭在表面层会让媒体态整体不存在（退回电量 / 音量），
        // 所以「点空白处触发播放控制」这条走不到。
        for state in [Playback::Stopped, Playback::Closed] {
            let v = track_view(&track("晴天", Some("周杰伦"), None), state, 332, D144);
            assert_eq!(v.glyph, Glyph::None);
            assert!(!state.has_track());
        }
        assert_eq!(media_hit(None, 15, 24), None);
        assert_eq!(media_hit(None, 48, 36), None);
        assert_eq!(media_hit(None, 92, 36), None);
    }

    #[test]
    fn 真度量参与截断() {
        // Mono 每个字 10 px：max 40 → 只放得下 3 个字 + "…"（40），截断点落在空格上要去掉
        let v = track_view_with(
            &track("晴天 (Live 现场版)", None, None),
            Playback::Playing,
            40,
            D144,
            &Mono,
        );
        // 二进制搜索留下 3 个簇（"晴" "天" " "）+ "…" = 40 px；截断点落在空格上，
        // tidy 把那个空格去掉后重算成 30 px（同一个测量器，不是估算器）
        assert_eq!(v.line1, "晴天…");
        assert_eq!(v.line1_w, 30);
        assert!(v.truncated);
        // 同一场景走估算：CJK 20 px / 空格 6 px，宽度与真度量不同 —— 两条路确实是两套宽度
        let est = track_view(
            &track("晴天 (Live 现场版)", None, None),
            Playback::Playing,
            40,
            D144,
        );
        assert_ne!(est.line1_w, v.line1_w);
        assert!(est.line1_w <= 40);
        // 够宽时真度量给的宽就是整串的宽（不是估算）
        let wide = track_view_with(
            &track("晴天", None, None),
            Playback::Playing,
            332,
            D144,
            &Mono,
        );
        assert_eq!(wide.line1, "晴天");
        assert_eq!(wide.line1_w, 20);
        // 连 "…" 都放不下（max < 10）→ 空串，不返回半截
        let tiny = track_view_with(
            &track("晴天", None, None),
            Playback::Playing,
            9,
            D144,
            &Mono,
        );
        assert_eq!(tiny.line1, "");
        assert_eq!(tiny.line1_w, 0);
    }

    #[test]
    fn 直播流位置不进键() {
        let v = track_view(
            &track("电台", Some("某台"), None),
            Playback::Playing,
            332,
            D144,
        );
        let mut w = MediaWatch::default();
        assert!(w.changed_with(&v, 12.1, false), "首次必重绘");
        // 没有进度条：位置乱跳都不重绘
        assert!(!w.changed_with(&v, 13.0, false));
        assert!(!w.changed_with(&v, 999.0, false));
        // 有进度条时同一秒内不重绘、跨秒重绘（与 changed 一致）
        let mut w2 = MediaWatch::default();
        assert!(w2.changed_with(&v, 3.0, true));
        assert!(!w2.changed_with(&v, 3.9, true));
        assert!(w2.changed_with(&v, 4.0, true));
    }

    #[test]
    fn 传输结论五种各走一条() {
        // 完成 + 会话返回 true / false：这是唯一能说「控制住 / 没控制住」的两态
        assert_eq!(
            transport_outcome(None, false, Some(true)),
            TransportOutcome::Accepted
        );
        assert_eq!(
            transport_outcome(None, false, Some(false)),
            TransportOutcome::Rejected
        );
        // HRESULT 失败：原始码原样留着
        let e_fail = 0x8000_4005u32 as i32;
        assert_eq!(
            transport_outcome(Some(("TrySkipNextAsync", e_fail)), false, None),
            TransportOutcome::Failed {
                stage: "TrySkipNextAsync",
                hr: e_fail
            }
        );
        // 没等到 Completed
        assert_eq!(
            transport_outcome(None, true, None),
            TransportOutcome::Pending
        );
        // 没有会话不是「拒绝」，也不是「失败」：它是「没送到」
        assert!(!TransportOutcome::NoSession.is_accepted());
        // 只有 Accepted 算接受
        assert!(TransportOutcome::Accepted.is_accepted());
        for o in [
            TransportOutcome::Rejected,
            TransportOutcome::Failed { stage: "x", hr: 1 },
            TransportOutcome::Pending,
            TransportOutcome::NoSession,
        ] {
            assert!(!o.is_accepted(), "{o:?} 不该算接受");
        }
    }

    #[test]
    fn 传输结论判定次序是失败先于未完成先于答复() {
        // 既带失败码又说超时：报失败（原始证据优先）
        assert!(matches!(
            transport_outcome(Some(("GetCurrentSession", 1)), true, Some(true)),
            TransportOutcome::Failed { .. }
        ));
        // 说超时又带着答复：仍报「无结论」，不拿答复覆盖「没等到」
        assert_eq!(
            transport_outcome(None, true, Some(true)),
            TransportOutcome::Pending
        );
        // 完成了但拿不到答复：没有结论，绝不报接受
        assert_eq!(
            transport_outcome(None, false, None),
            TransportOutcome::Pending
        );
    }

    #[test]
    fn 传输结论的日志照原文写() {
        assert_eq!(
            TransportOutcome::Accepted.describe(),
            "会话接受（TryXxxAsync 完成，返回 true）"
        );
        assert!(TransportOutcome::Rejected.describe().contains("返回 false"));
        let f = TransportOutcome::Failed {
            stage: "TryTogglePlayPauseAsync",
            hr: 0x8007_0057u32 as i32,
        }
        .describe();
        // 失败句必须带 0x… 原始码与失败的那一步，不能只说「失败」了事
        assert!(f.contains("0x80070057"), "{f}");
        assert!(f.contains("TryTogglePlayPauseAsync"), "{f}");
        assert!(TransportOutcome::Pending.describe().contains("400 ms"));
        assert!(TransportOutcome::Pending.describe().contains("无结论"));
        assert!(TransportOutcome::NoSession.describe().contains("没有会话"));
        assert_eq!(hresult_hex(0x8000_4005u32 as i32), "0x80004005");
        assert_eq!(hresult_hex(0), "0x00000000");
    }
}
