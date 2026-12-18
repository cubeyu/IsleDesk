//! 岛的展开 / 收起状态机：纯逻辑，不碰窗口、不碰定时器。
//!
//! 为什么单独一层：这套判断原来散在窗口过程里——`WM_MOUSEMOVE` 里起一个悬停定时器、
//! `WM_MOUSELEAVE` 里再起一个离开定时器，两个定时器互相 `KillTimer`。结果「谁先到期」
//! 由消息到达顺序决定，`Enter` 早 1 ms 还是 `Leave` 早 1 ms 会给出不同形态，没法逐毫秒
//! 断言，改观感曲线时也说不清动了什么。这里把时间轴拉平：
//!
//! - **入参**是「现在几点」（绝对毫秒）和「发生了什么」（[`Event`]）；
//! - **出参**是「下一步做什么」（[`Action`]），窗口侧只剩三件事：按 [`Action::Wake`] 设
//!   一个定时器、定时器到期把 [`Event::Tick`] 喂回来、按 [`IslandHover::progress`] 算宽度。
//!
//! 三条行为是硬约束，单测逐毫秒钉住（改了就不是手感调整，是行为变更）：
//!
//! 1. **快速划过不展开**：指针停不满 `ISLAND_HOVER_DELAY_MS` 就离开，全程不出现
//!    [`Action::BeginExpand`]——否则鼠标从岛边上蹭过去岛就弹一下，等于噪声；
//! 2. **短暂划出不收起**：展开后离开不满 `ISLAND_LEAVE_DELAY_MS` 又回来，收起被取消——
//!    否则沿着岛边移动、或者手抖出界 10 px，岛就开始收，回来再展开，画面在抖；
//! 3. **展开中再进入不重启**：进度接着走，不回 0、不跳变——否则指针在动画期间抖一下，
//!    岛就从半宽跳回 192 再重新长，看起来像卡了一下。
//!
//! 所有延迟都取 `tokens::motion` 的现值，这里**不写第二份数字**：`ISLAND_HOVER_DELAY_MS`
//! （悬停多久才展开）、`ISLAND_LEAVE_DELAY_MS`（离开多久才收）、`ISLAND_EXPAND_MS`
//! （192 → 480 走多久）。`ISLAND_STEP_HZ` 是帧推进频率，由窗口侧的帧定时器用，本模块的
//! 曲线是**按毫秒解析**的，不受步长影响（同样的时刻喂进来，宽度一定一样）。

use crate::tokens::motion;

/// 指针事件 / 时钟推进。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// 指针进入岛（窗口侧：`WM_MOUSEMOVE` 且首次命中岛体）。
    Enter,
    /// 指针离开岛（窗口侧：`WM_MOUSELEAVE`）。
    Leave,
    /// 时钟推进到 `now_ms`：定时器到期，或被显式喂一次。
    Tick,
}

/// 状态机要求窗口做的事。`None` = 什么都不用做（不用设定时器、不用重画）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 什么都不用做。
    None,
    /// 到 `when_ms` 再喂一次 [`Event::Tick`]。`when_ms` 是与 `now_ms` 同一时钟的**绝对时刻**，
    /// 不是「还有多少毫秒」——窗口侧只管 `SetTimer(when - now)`，不用自己记起点。
    Wake(i64),
    /// 向展开走：从当前进度接着算，`ISLAND_EXPAND_MS` 内到 1.0。
    BeginExpand,
    /// 向收起走：从当前进度接着算，`ISLAND_EXPAND_MS` 内到 0.0。
    BeginCollapse,
}

/// 一段进度动画：从 `from` 走向 0 或 1，起点是绝对时刻。
///
/// 记 `from` 而不是「永远从 0 出发」，是「不重启、不跳变」的全部实现：反向时把
/// **当前位置**当新起点，宽度因此连续。
#[derive(Clone, Copy, Debug)]
struct Anim {
    start_ms: i64,
    /// 起点进度（0 = 收起，1 = 展开）
    from: f32,
    /// 目标：`true` = 展开
    to_expanded: bool,
}

/// 展开 / 收起状态机。
///
/// 用法（窗口侧）：
///
/// ```text
/// let action = hover.on_event(now_ms, Event::Enter);   // 或 Leave / Tick
/// match action {
///     Action::Wake(when) => SetTimer(hwnd, TIMER_WAKE, (when - now_ms) as u32, None),
///     Action::BeginExpand | Action::BeginCollapse => SetTimer(hwnd, TIMER_FRAME, 8, None),
///     Action::None => {}
/// }
/// let w = width_px(hover.progress(now_ms), 192, 480);
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct IslandHover {
    /// 指针此刻在不在岛上（喂进来的事实，不是推断）
    hovering: bool,
    /// 目标形态：`true` = 应该展开（动画朝这里走，到位后停在这）
    expanded: bool,
    /// 已排定的唤醒时刻（`None` = 没有待办）
    wake_at: Option<i64>,
    /// 正在跑的进度动画（`None` = 已在目标位置静止）
    anim: Option<Anim>,
}

impl IslandHover {
    /// 初始状态：收起、指针不在、没有待办。
    pub const fn new() -> Self {
        Self {
            hovering: false,
            expanded: false,
            wake_at: None,
            anim: None,
        }
    }

    /// 指针在不在岛上。
    pub fn hovering(&self) -> bool {
        self.hovering
    }

    /// 目标形态是不是展开（动画中即「正在往展开走」）。
    pub fn expanded(&self) -> bool {
        self.expanded
    }

    /// 有没有排定的唤醒时刻（诊断用）。
    pub fn wake_at(&self) -> Option<i64> {
        self.wake_at
    }

    /// 推送一个事件，得到下一步动作。
    pub fn on_event(&mut self, now_ms: i64, event: Event) -> Action {
        // 先把已经走完的动画收掉：否则「收起到位」之后 `anim` 还留着一段
        // `to_expanded=false` 的残影，下一次 `Enter` 会被当成「收起半路回来」直接反向
        // 展开，跳过悬停延迟。
        self.finish_anim(now_ms);
        match event {
            Event::Enter => {
                self.hovering = true;
                // 正处在「收起」的半路（目标已是收起、还在往回缩）：立即反向展开，
                // 起点取**当前进度**，宽度不跳。这一条必须排在 `expanded` 判断之前——
                // 收起动画一开始 `expanded` 就已经是 `false` 了，按收起态处理会把「在
                // 半路回来」误当成「刚进来」，先等 200 ms 再展开。
                if let Some(a) = self.anim {
                    if !a.to_expanded {
                        let from = self.progress(now_ms);
                        self.wake_at = None;
                        self.expanded = true;
                        self.anim = Some(Anim {
                            start_ms: now_ms,
                            from,
                            to_expanded: true,
                        });
                        return Action::BeginExpand;
                    }
                }
                if self.expanded {
                    // 已经展开 / 正在展开：取消「待收起」，动画原样继续（不重启）。
                    self.wake_at = None;
                    Action::None
                } else {
                    // 收起态：排一次「停够悬停延迟才展开」。已排就不再改——重复 Enter
                    // （`WM_MOUSEMOVE` 会来很多次）不该把延迟一直往后推。
                    match self.wake_at {
                        Some(_) => Action::None,
                        None => {
                            let when = now_ms + motion::ISLAND_HOVER_DELAY_MS as i64;
                            self.wake_at = Some(when);
                            Action::Wake(when)
                        }
                    }
                }
            }
            Event::Leave => {
                self.hovering = false;
                if !self.expanded {
                    // 还没展开：把「即将展开」直接撤掉 —— 快速划过不展开。
                    self.wake_at = None;
                    Action::None
                } else {
                    let when = now_ms + motion::ISLAND_LEAVE_DELAY_MS as i64;
                    self.wake_at = Some(when);
                    Action::Wake(when)
                }
            }
            Event::Tick => {
                let Some(when) = self.wake_at else {
                    return Action::None;
                };
                if now_ms < when {
                    // 早到了（定时器分辨率、消息延迟）：不提前动作，等下一次。
                    return Action::None;
                }
                self.wake_at = None;
                let from = self.progress(now_ms);
                if self.hovering {
                    self.expanded = true;
                    self.anim = Some(Anim {
                        start_ms: now_ms,
                        from,
                        to_expanded: true,
                    });
                    Action::BeginExpand
                } else {
                    self.expanded = false;
                    self.anim = Some(Anim {
                        start_ms: now_ms,
                        from,
                        to_expanded: false,
                    });
                    Action::BeginCollapse
                }
            }
        }
    }

    /// 动画走完就把 `anim` 清掉，状态退回「静止在某一端」。
    fn finish_anim(&mut self, now_ms: i64) {
        if let Some(a) = self.anim {
            if (now_ms - a.start_ms) >= motion::ISLAND_EXPAND_MS as i64 {
                self.anim = None;
            }
        }
    }

    /// 当前展开进度（0 = 收起宽，1 = 展开宽）。
    ///
    /// 静止时直接给目标（0 或 1，精确值）；动画中按起点 + 曲线插值。
    pub fn progress(&self, now_ms: i64) -> f32 {
        match self.anim {
            None => {
                if self.expanded {
                    1.0
                } else {
                    0.0
                }
            }
            Some(a) => {
                let eased = expand_progress(now_ms - a.start_ms);
                if a.to_expanded {
                    a.from + (1.0 - a.from) * eased
                } else {
                    a.from * (1.0 - eased)
                }
            }
        }
    }

    /// 是不是已经静止（没有待办的唤醒、没有未走完的动画）。
    ///
    /// 窗口侧靠它决定要不要再起一帧定时器：`false` 就必须继续喂 `Tick`。
    pub fn at_rest(&self, now_ms: i64) -> bool {
        if self.wake_at.is_some() {
            return false;
        }
        match self.anim {
            None => true,
            Some(a) => (now_ms - a.start_ms) >= motion::ISLAND_EXPAND_MS as i64,
        }
    }

    /// 直接给定形态（左键「固定展开」用），从当前进度平滑过去。
    ///
    /// 与 [`Self::on_event`] 的区别：不问指针、不看延迟，立即改目标。已经在该形态的
    /// 位置上的话只清待办（`Action::None`），不凭空起一段动画。
    pub fn force(&mut self, now_ms: i64, expanded: bool) -> Action {
        self.finish_anim(now_ms);
        self.wake_at = None;
        // 先取当前进度再改目标：顺序反了的话 `progress` 会按新目标给出 0/1，
        // 于是「从当前位置平滑过去」变成「瞬间跳过去」。
        let from = self.progress(now_ms);
        self.expanded = expanded;
        if (expanded && from >= 1.0) || (!expanded && from <= 0.0) {
            self.anim = None;
            return Action::None;
        }
        self.anim = Some(Anim {
            start_ms: now_ms,
            from,
            to_expanded: expanded,
        });
        if expanded {
            Action::BeginExpand
        } else {
            Action::BeginCollapse
        }
    }
}

/// 展开曲线：从 0 到 1 的 ease-out（三次），`ISLAND_EXPAND_MS` 处**严格等于 1.0**。
///
/// 为什么必须严格到 1.0：曲线只要永远差一点点（比如 `1 - e^{-5t}` 那种），宽度就永远
/// 到不了 480，`at_rest` 永远不成立，帧定时器永远在跑 —— 一个静止的岛按 125 Hz 重绘，
/// CPU 白烧，而且「展开到位」这件事永远不会被判定为发生。
///
/// 为什么是 ease-out 而不是线性：指针停留是有意图的动作，开头要快（立刻有回应），
/// 结尾要收（不撞到终点）。三次方在 1/4 时长处已走完 58%，视觉上「跟手」。
///
/// 边界：`<= 0` → `0.0`（负时间不产生负进度），`>= ISLAND_EXPAND_MS` → `1.0`。
pub fn expand_progress(elapsed_ms: i64) -> f32 {
    let dur = motion::ISLAND_EXPAND_MS as i64;
    if elapsed_ms <= 0 {
        return 0.0;
    }
    if elapsed_ms >= dur {
        return 1.0;
    }
    let t = elapsed_ms as f32 / dur as f32;
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// 进度 → 宽度（物理像素，两端由调用方给：收起 192 / 展开 480）。
///
/// 两端夹死：进度越界（浮点误差、外部乱喂）也不会算出比收起更窄、比展开更宽的窗口，
/// 否则 `present_rect` 会裁掉内容或露出 DIB 外的零像素。
pub fn width_px(progress: f32, w_capsule: i32, w_expanded: i32) -> i32 {
    if !progress.is_finite() {
        return w_capsule;
    }
    let p = progress.clamp(0.0, 1.0);
    let w = w_capsule as f32 + (w_expanded - w_capsule) as f32 * p;
    let px = w.round() as i32;
    px.clamp(w_capsule.min(w_expanded), w_capsule.max(w_expanded))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 悬停延迟（ms）——与 `tokens::motion` 同源，这里只做一次等价性锚定。
    const HOVER: i64 = motion::ISLAND_HOVER_DELAY_MS as i64;
    /// 离开延迟（ms）
    const LEAVE: i64 = motion::ISLAND_LEAVE_DELAY_MS as i64;
    /// 展开时长（ms）
    const DUR: i64 = motion::ISLAND_EXPAND_MS as i64;

    fn enter(h: &mut IslandHover, at: i64) -> Action {
        h.on_event(at, Event::Enter)
    }
    fn leave(h: &mut IslandHover, at: i64) -> Action {
        h.on_event(at, Event::Leave)
    }
    fn tick(h: &mut IslandHover, at: i64) -> Action {
        h.on_event(at, Event::Tick)
    }

    /// 把岛推进到「展开到位、静止」：`Enter@0` → 悬停到期 → 走完曲线。
    fn expand_and_settle(h: &mut IslandHover) {
        assert_eq!(enter(h, 0), Action::Wake(HOVER));
        assert_eq!(tick(h, HOVER), Action::BeginExpand);
        assert!(h.at_rest(HOVER + DUR), "曲线走完必须静止");
        assert_eq!(h.progress(HOVER + DUR), 1.0);
    }

    #[test]
    fn 延迟值就是_tokens_里那三个() {
        // 本模块一个延迟都不硬编码；这条钉住「以后 tokens 改了，断言跟着改」。
        assert_eq!(HOVER, 200, "ISLAND_HOVER_DELAY_MS");
        assert_eq!(LEAVE, 120, "ISLAND_LEAVE_DELAY_MS");
        assert_eq!(DUR, 340, "ISLAND_EXPAND_MS");
        assert_eq!(motion::ISLAND_STEP_HZ, 480.0, "ISLAND_STEP_HZ");
    }

    #[test]
    fn 进入后要到悬停延迟才展开() {
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        assert_eq!(h.wake_at(), Some(200));
        assert_eq!(tick(&mut h, 199), Action::None, "差 1 ms 都不许展开");
        assert_eq!(h.progress(199), 0.0);
        assert_eq!(tick(&mut h, 200), Action::BeginExpand);
        assert!(h.expanded());
        assert_eq!(h.wake_at(), None, "唤醒只能用一次");
        assert_eq!(h.progress(200), 0.0, "开始那一瞬宽度还是收起");
        assert_eq!(h.progress(200 + DUR), 1.0);
    }

    #[test]
    fn 重复进入不会把延迟往后推() {
        // `WM_MOUSEMOVE` 在岛上停留期间会来很多次，每次都必须还是原来那个时刻。
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        assert_eq!(enter(&mut h, 37), Action::None);
        assert_eq!(enter(&mut h, 180), Action::None);
        assert_eq!(h.wake_at(), Some(200));
        assert_eq!(tick(&mut h, 200), Action::BeginExpand);
    }

    #[test]
    fn 快速划过不展开() {
        // 指针 150 ms 就离开：全程不许出现 BeginExpand，也不许留下待办。
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        assert_eq!(leave(&mut h, 150), Action::None);
        assert_eq!(h.wake_at(), None, "待展开必须被撤掉");
        for t in [200, 320, 1000] {
            assert_eq!(tick(&mut h, t), Action::None, "t={t} 不该有动作");
        }
        assert!(!h.expanded());
        assert!(h.at_rest(1000));
        for t in 0..=1000 {
            assert_eq!(h.progress(t), 0.0, "t={t} 一直是收起宽");
        }
    }

    #[test]
    fn 短暂划出不收起() {
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(leave(&mut h, 1000), Action::Wake(1120));
        assert_eq!(tick(&mut h, 1119), Action::None);
        assert_eq!(h.progress(1119), 1.0, "等待期间宽度不动");
        assert_eq!(tick(&mut h, 1120), Action::BeginCollapse);
        assert!(!h.expanded());
    }

    #[test]
    fn 划出又回来_收起被取消且不回退() {
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(leave(&mut h, 1000), Action::Wake(1120));
        assert_eq!(
            enter(&mut h, 1100),
            Action::None,
            "回来就撤销收起，不重排悬停"
        );
        assert_eq!(h.wake_at(), None);
        assert_eq!(tick(&mut h, 1120), Action::None, "已撤销的唤醒不该再触发");
        assert!(h.expanded());
        assert_eq!(h.progress(1120), 1.0, "宽度不回退");
        assert_eq!(h.progress(2000), 1.0);
    }

    #[test]
    fn 展开中再进入不重启也不跳变() {
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        assert_eq!(tick(&mut h, 200), Action::BeginExpand);
        let mid = h.progress(300);
        assert!(mid > 0.0 && mid < 1.0, "300 ms 应该在路上，实际 {mid}");
        assert_eq!(enter(&mut h, 300), Action::None, "动画中进入不该重启");
        assert_eq!(h.progress(300), mid, "进度必须原地不动");
        assert!(h.progress(310) > mid, "之后继续往前走");
        assert_eq!(h.progress(200 + DUR), 1.0, "总时长仍是 340 ms");
    }

    #[test]
    fn 展开中离开_到位后按离开延迟收起() {
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        assert_eq!(tick(&mut h, 200), Action::BeginExpand);
        assert_eq!(leave(&mut h, 300), Action::Wake(420));
        let mid = h.progress(420);
        assert!(mid > 0.0 && mid < 1.0, "420 ms 时还没走满，实际 {mid}");
        assert_eq!(tick(&mut h, 420), Action::BeginCollapse);
        assert_eq!(h.progress(420), mid, "掉头不能跳变");
        assert_eq!(h.progress(420 + DUR), 0.0);
    }

    #[test]
    fn 收起半路再进入_反向展开且不跳变() {
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(leave(&mut h, 1000), Action::Wake(1120));
        assert_eq!(tick(&mut h, 1120), Action::BeginCollapse);
        let mid = h.progress(1200);
        assert!(mid > 0.0 && mid < 1.0, "1200 ms 应该缩到一半，实际 {mid}");
        assert_eq!(enter(&mut h, 1200), Action::BeginExpand, "半路进入要反向");
        assert_eq!(h.progress(1200), mid, "反向那一刻宽度不变");
        assert!(h.progress(1300) > mid);
        assert_eq!(h.progress(1200 + DUR), 1.0);
    }

    #[test]
    fn 收起到位后再进入_仍要等悬停延迟() {
        // 回归：收起到位后 `anim` 若还留着，`Enter` 会被当成「收起半路回来」直接展开，
        // 200 ms 悬停延迟被跳过（鼠标从边上蹭一下就弹开）。
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(leave(&mut h, 1000), Action::Wake(1120));
        assert_eq!(tick(&mut h, 1120), Action::BeginCollapse);
        assert_eq!(h.progress(1120 + DUR), 0.0);
        assert!(h.at_rest(1120 + DUR));
        assert_eq!(tick(&mut h, 1120 + DUR), Action::None, "到位后没有待办");
        assert_eq!(
            enter(&mut h, 2000),
            Action::Wake(2200),
            "重新进入要重新走悬停延迟"
        );
        assert_eq!(tick(&mut h, 2199), Action::None);
        assert_eq!(tick(&mut h, 2200), Action::BeginExpand);
    }

    #[test]
    fn 展开到位后再进入_不重排也不重启动画() {
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(enter(&mut h, 5000), Action::None);
        assert_eq!(h.wake_at(), None);
        assert_eq!(h.progress(5000), 1.0);
        assert!(h.at_rest(5000));
    }

    #[test]
    fn 早到的_tick_不提前动作() {
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(200));
        // 定时器分辨率 / 消息排队都可能让 Tick 早到 1~15 ms。
        for early in [1, 50, 120, 199] {
            assert_eq!(tick(&mut h, early), Action::None, "t={early}");
            assert_eq!(h.progress(early), 0.0);
        }
        assert_eq!(tick(&mut h, 200), Action::BeginExpand);
    }

    #[test]
    fn 固定展开_立即改目标且不凭空起动画() {
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        // 已经展开到位：再要求展开 → 什么都不用做（不白起一段动画）。
        assert_eq!(h.force(2000, true), Action::None);
        assert!(h.at_rest(2000));
        assert_eq!(h.force(2000, false), Action::BeginCollapse);
        assert_eq!(h.progress(2000), 1.0, "起点就是当前宽度");
        assert_eq!(h.progress(2000 + DUR), 0.0);
    }

    #[test]
    fn 固定展开后离开不收() {
        // 窗口侧在固定展开时不再把 Leave 交给状态机（等价于 force 回展开），这里直接验
        // 「force 会清掉待办」这条契约。
        let mut h = IslandHover::new();
        expand_and_settle(&mut h);
        assert_eq!(leave(&mut h, 1000), Action::Wake(1120));
        assert_eq!(h.force(1000, true), Action::None);
        assert_eq!(h.wake_at(), None);
        assert_eq!(tick(&mut h, 1120), Action::None);
        assert_eq!(h.progress(5000), 1.0);
    }

    #[test]
    fn 曲线在_340ms_严格到_1() {
        assert_eq!(expand_progress(0), 0.0);
        assert_eq!(expand_progress(-1), 0.0, "负时间不产生负进度");
        assert_eq!(expand_progress(-100_000), 0.0);
        assert!(expand_progress(1) > 0.0);
        // 三次曲线的尾巴很陡：339 ms 时 `1 - (1/340)³` 在 f32 里已四舍五入到 1.0
        // （差 2.5e-8，比 f32 在 1.0 处的半个 ulp 还小）。提前 1 ms 到 1.0 无害——
        // 曲线单调、不会越界；要钉的是「340 ms 之后不许还差一点」。
        assert_eq!(expand_progress(DUR - 1), 1.0);
        assert_eq!(expand_progress(DUR), 1.0, "340 ms 必须严格 1.0");
        assert_eq!(expand_progress(DUR + 1), 1.0);
        assert_eq!(expand_progress(100_000), 1.0);
    }

    #[test]
    fn 曲线单调且不越界() {
        let mut last = 0.0_f32;
        for t in 0..=DUR {
            let p = expand_progress(t);
            assert!((0.0..=1.0).contains(&p), "t={t} 进度越界：{p}");
            assert!(p >= last, "t={t} 进度回退：{last} → {p}");
            last = p;
        }
        assert_eq!(last, 1.0);
        // ease-out：前半段走得比线性多。
        assert!(expand_progress(DUR / 2) > 0.6, "中点应已过半");
    }

    #[test]
    fn 宽度插值两端夹死() {
        assert_eq!(width_px(0.0, 192, 480), 192);
        assert_eq!(width_px(1.0, 192, 480), 480);
        assert_eq!(width_px(0.5, 192, 480), 336);
        assert_eq!(width_px(-0.5, 192, 480), 192, "进度为负也不许比收起窄");
        assert_eq!(width_px(2.0, 192, 480), 480, "进度超 1 也不许比展开宽");
        assert_eq!(width_px(f32::NAN, 192, 480), 192);
        assert_eq!(width_px(f32::INFINITY, 192, 480), 192);
    }

    #[test]
    fn 一帧一帧推进也能在_340ms_到位() {
        // 帧定时器按 `ISLAND_STEP_HZ` 的粒度来（8 ms 一帧已比它粗，取两者折中：逐毫秒）。
        // 这条验的是：窗口侧每帧调 `progress(now)` 算宽度，帧落在哪儿都不会超过 480、
        // 也不会在 `ISLAND_EXPAND_MS` 之后还差一点。
        let mut h = IslandHover::new();
        assert_eq!(enter(&mut h, 0), Action::Wake(HOVER));
        assert_eq!(tick(&mut h, HOVER), Action::BeginExpand);
        let mut last_w = width_px(h.progress(HOVER), 192, 480);
        for t in (HOVER + 1)..=(HOVER + DUR) {
            let w = width_px(h.progress(t), 192, 480);
            assert!((192..=480).contains(&w), "t={t} 宽 {w} 越界");
            assert!(w >= last_w, "t={t} 宽回退 {last_w} → {w}");
            last_w = w;
        }
        assert_eq!(last_w, 480, "340 ms 这一帧必须正好 480");
        assert!(h.at_rest(HOVER + DUR), "到位即静止，帧定时器该停了");
    }
}
