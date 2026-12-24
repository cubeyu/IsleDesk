//! 判定：**只吃数、不碰系统**。全部能在 Linux 上单测 —— 这是本 crate 唯一能自证的部分。
//!
//! 设计口径三条：
//! 1. **拿不到证据就说「未核实」**（[`Verdict::Unverified`]），不许降级成 Pass 或 Fail；
//! 2. 阈值**集中在上半部分成常量**，每个常量旁边写清数从哪来；
//! 3. 判「多条」时**全部报出来**，不许只取第一条。

use isle_core::readout::{Readout, BLANK, LOG_ENV};

/// 判「画面有活性」的像素数下限。
///
/// 来源：M1 实测玻璃活性 `changed_px = 11358`（见 `docs/进度.md` 的 M1 验收 B/C）。
/// 这里取实测值的 **1/8 = 1419**：同一次抓帧里抗锯齿、DPI 取整、压缩噪声都能让几百个像素
/// 无意义地抖动，取 12.5% 当下限，既不会被噪声骗过，也不会因为壁纸动静小一点就判死。
pub const ACTIVE_CHANGED_PX: u64 = 1419;

/// 判「画面有活性」的单像素通道差下限（0–255）。
///
/// 同一个 M1 记录里还留了个 `max_delta = 657` —— 它**超出 u8 量程**，说明当时那个数不是
/// 「单通道字节差」（可能是三通道求和或加权亮度），口径待核，**这里不复用**。
/// 本常量取 255 的 1/4 = 64：整块玻璃只差几级灰度的伪影不该算活性。
pub const ACTIVE_MAX_DELTA: u8 = 64;

/// 顶栏内存读数与任务管理器同一时刻值的允许偏差（百分点）。
///
/// **经验值**，不是标准：任务管理器自己按整数百分点显示，两次采样（我们一秒一拍、
/// 人手瞄的那一眼）之间系统内存本来就在动，±3 pp 内算「对得上」。超了就是没对上，
/// 不许往上加容差把红变绿。
pub const MEM_TOLERANCE_PP: f64 = 3.0;

/// 采样与定时器抖动的余量（毫秒）：25 ms 一拍，跨两拍 + 一点点系统定时器延迟。
pub const HOVER_SAMPLE_SLACK_MS: u32 = 60;

/// 岛「进入 → 到满宽」的物理规格：**悬停门槛 + 展开时长**，不含采样余量。
///
/// 原来的 500 ms 只算了动画（旧实测 344 ms 是悬停门槛引入前量的），于是采样从「指针进入」
/// 起算时，健康产品也要 200 + 340 = 540 ms 才到满宽 —— 预算比物理下限还小，判据永远判不过。
/// 这个错是 `timing` 的 golden（拿产品自己的状态机按 25 ms 拍出宽度）跑出来的，不是推导出来的。
pub const HOVER_EXPAND_SPEC_MS: u32 = isle_core::tokens::motion::ISLAND_HOVER_DELAY_MS as u32
    + isle_core::tokens::motion::ISLAND_EXPAND_MS as u32;

/// 岛「离开 → 回静息宽」的物理规格：离开门槛 + 收起时长。同理，原来的 400 ms 漏了
/// 120 ms 的离开门槛（120 + 340 = 460 > 400）。
pub const HOVER_COLLAPSE_SPEC_MS: u32 = isle_core::tokens::motion::ISLAND_LEAVE_DELAY_MS as u32
    + isle_core::tokens::motion::ISLAND_EXPAND_MS as u32;

/// 展开预算：规格 + 默认余量。默认余量只够盖住 25 ms 那一档采样，采得更粗时看
/// [`reach_outcome`]（它按实际采样间隔放宽，并在灰区判未核实）。
pub const HOVER_EXPAND_BUDGET_MS: u32 = HOVER_EXPAND_SPEC_MS + HOVER_SAMPLE_SLACK_MS;

/// 收回预算：规格 + 默认余量。
pub const HOVER_COLLAPSE_BUDGET_MS: u32 = HOVER_COLLAPSE_SPEC_MS + HOVER_SAMPLE_SLACK_MS;

/// 一条判定的说明文本。打印表与证据行共用同一份，别让两处各写一遍措辞。
pub fn detail(v: &Verdict) -> String {
    match v {
        Verdict::Pass => "判据满足".to_string(),
        Verdict::Fail { expected, actual } => format!("期望 {expected}；实得 {actual}"),
        Verdict::Unverified { why } => format!("未核实：{why}"),
    }
}

/// 「这次比上次多起了哪些进程」——**多条也要全报出来**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewPids {
    /// 没有新进程
    None,
    /// 恰好一条
    One(u32),
    /// 多条：按 PID 升序，全部列出（不取第一条糊弄过去）
    Many(Vec<u32>),
}

impl NewPids {
    /// 新起的 PID 条数。
    pub fn count(&self) -> usize {
        match self {
            Self::None => 0,
            Self::One(_) => 1,
            Self::Many(v) => v.len(),
        }
    }

    /// 新起的 PID 清单（升序）。
    pub fn ids(&self) -> Vec<u32> {
        match self {
            Self::None => Vec::new(),
            Self::One(pid) => vec![*pid],
            Self::Many(v) => v.clone(),
        }
    }
}

/// 前后两次进程快照做差：`after` 里出现、`before` 里没有的 PID。
///
/// 判据只看「集合差」，不管顺序；同一侧重复出现的 PID 会去重。
pub fn pid_diff(before: &[u32], after: &[u32]) -> NewPids {
    let mut fresh: Vec<u32> = after
        .iter()
        .copied()
        .filter(|pid| !before.contains(pid))
        .collect();
    fresh.sort_unstable();
    fresh.dedup();
    match fresh.len() {
        0 => NewPids::None,
        1 => NewPids::One(fresh[0]),
        _ => NewPids::Many(fresh),
    }
}

/// 一条验收的结论。**三态**，没有第四种，也不许把「没测到」折成前两种。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail {
        /// 按判据应该是什么
        expected: String,
        /// 实际量到什么
        actual: String,
    },
    Unverified {
        /// 为什么没测到（抓帧失败、外部值缺失、窗口没起来……）
        why: String,
    },
}

impl Verdict {
    /// 只在真的过了判据时才是 `true`；`Unverified` 一律 `false`。
    pub fn is_pass(&self) -> bool {
        matches!(self, Self::Pass)
    }

    /// 打印用的短标签。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Fail { .. } => "FAIL",
            Self::Unverified { .. } => "UNVERIFIED",
        }
    }

    /// 构造「未核实」。
    pub fn unverified(why: impl Into<String>) -> Self {
        Self::Unverified { why: why.into() }
    }

    /// 一行话把结论说全（CLI 层 `eprintln!` 用；报表层另有自己的格式）。
    pub fn why(&self) -> String {
        match self {
            Self::Pass => "PASS".to_string(),
            Self::Fail { expected, actual } => format!("FAIL：应为 {expected}，实际 {actual}"),
            Self::Unverified { why } => format!("UNVERIFIED：{why}"),
        }
    }
}

/// 两帧之间：变化像素数与单通道最大差。长度不一致（尺寸变了）返回 `None`。
pub fn frame_delta(a: &[u8], b: &[u8]) -> Option<(u64, u8)> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let mut changed: u64 = 0;
    let mut max: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        let d = x.abs_diff(*y);
        if d > 0 {
            changed += 1;
        }
        if d > max {
            max = d;
        }
    }
    Some((changed, max))
}

/// 「大面积且明显」才算有活性。
///
/// 两个下限都用 `AND`：只满足一个的情形各有各的假阳性 —— 整屏轻微抖动会让变化像素数爆表
/// 但每像素只差一两级；单个高亮像素跳变能让 `max_delta` 拉满但只动了一个点。
pub fn frame_active(changed_px: u64, max_delta: u8) -> bool {
    changed_px >= ACTIVE_CHANGED_PX && max_delta >= ACTIVE_MAX_DELTA
}

/// 活性判定：拿不到帧就是 `Unverified`（不是 Fail —— 我们没测到，不是东西坏了）。
pub fn activity_verdict(changed_px: Option<u64>, max_delta: Option<u8>) -> Verdict {
    match (changed_px, max_delta) {
        (Some(c), Some(d)) if frame_active(c, d) => Verdict::Pass,
        (Some(c), Some(d)) => Verdict::Fail {
            expected: format!(
                "changed_px >= {ACTIVE_CHANGED_PX} 且 max_delta >= {ACTIVE_MAX_DELTA}"
            ),
            actual: format!("changed_px = {c}、max_delta = {d}"),
        },
        _ => Verdict::unverified("抓帧失败或两帧尺寸不一致，拿不到像素差"),
    }
}

/// 一次按类名的窗口枚举能不能当证据 —— 枚举没走完就 `Some(未核实)`。
///
/// `EnumWindows` 返回 0 只有一种可能：枚举本身失败（回调一进一返都是 1，调用方从不主动喊停）。
/// 这时拿到的窗口列表是空或半截，而 `check_a` 的判据把「空」直接读成「这个表面不在」，
/// 于是「桌面/会话正在拆，没枚举成」被报成「产品少了一个窗口」。这条闸把两件事分开：
/// 枚举失败不下「缺哪个」的结论，先让人把会话状态对一遍。
pub fn enum_guard(what: &str, complete: bool, found: usize) -> Option<Verdict> {
    if complete {
        return None;
    }
    Some(Verdict::unverified(format!(
        "枚举 {what} 时 `EnumWindows` 返回 0：枚举本身没走完，已收到 {found} 个 —— 这不等于「这个表面不在」，先把会话 / 桌面状态对一遍"
    )))
}

/// 「等窗口等满了还没等到」能不能读成「这个窗口不存在」—— 盲等的那几轮不算数。
///
/// [`crate::evidence::wait_for_window`] 每 80 ms 扫一轮；每轮都可能失败在枚举本身
/// （会话切换 / 桌面正在拆），那时桌面上有什么根本没看清。每轮都瞎的 3 秒与看清了
/// 确实没有的 3 秒，交回的都是 `hwnd: None`，报出来却都是「3 s 内没等到 X：isled 没起来」。
/// 这条闸把「瞎等」拎出来：有一轮没看清，就不能下「窗口不存在」的结论。
pub fn wait_guard(what: &str, rounds: u32, blind: u32) -> Option<Verdict> {
    if blind == 0 || rounds == 0 {
        return None;
    }
    if blind == rounds {
        return Some(Verdict::unverified(format!(
            "等 {what} 的 {rounds} 轮里，`EnumWindows` 每一轮都没走完：这 {rounds} 轮根本没看清桌面上有什么 —— 这不等于它没出现，先把会话 / 桌面状态对一遍再重跑"
        )));
    }
    Some(Verdict::unverified(format!(
        "等 {what} 的 {rounds} 轮里有 {blind} 轮 `EnumWindows` 没走完：那几轮看不到的不能当「没有」，先把会话状态对一遍再重跑"
    )))
}

/// 进程枚举断在哪一步（[`crate::evidence::pids_named`] 填，判定留在这里）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidStop {
    /// `CreateToolhelp32Snapshot` 没给句柄。
    Snapshot,
    /// `Process32FirstW` 没走起来。
    First,
    /// 走到一半 `Process32NextW` 报错（`ERROR_NO_MORE_FILES` 之外）。
    Next,
}

impl PidStop {
    pub fn label(self) -> &'static str {
        match self {
            Self::Snapshot => "`CreateToolhelp32Snapshot` 没给句柄",
            Self::First => "`Process32FirstW` 没走起来",
            Self::Next => "走到一半 `Process32NextW` 报错",
        }
    }
}

/// 进程名单没数清时，那份空/半截的名单不能当「这个进程没在跑」。
///
/// `check_a` 的 `isled.exe` 证据行原来只写一份 PID 列表：快照没建起来、枚举走到一半断掉，
/// 交回来的都是空表，与「扫完了，确实没有」长得一样。这条闸只在枚举真的断了时才拦，
/// 走完了就放行（空表就是真的没有）。
pub fn pid_guard(what: &str, stop: Option<PidStop>, found: usize) -> Option<Verdict> {
    let stop = stop?;
    Some(Verdict::unverified(format!(
        "枚举 {what} 时，{}：只收到 {found} 个 —— 这不等于它没在跑，先把会话 / 桌面状态对一遍再重跑",
        stop.label()
    )))
}

/// 一次抓帧为什么会失败 —— **六种分开说**。
///
/// 原来 [`crate::evidence`] 六条路都 `return None`，到了 B 活性只剩一句「抓帧失败」，真机上
/// 分不清是**产品没画**（`Paint` / `Lines` / `Blank`）还是**抓的这一侧没通**（`Rect` / `Size` /
/// `Dc`）。前者要回去看窗口，后者要回去看会话与桌面 —— 两件事不能共用一个结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureFail {
    /// `GetWindowRect` 返 0：句柄失效或窗口已销毁。
    Rect,
    /// 窗口宽高非正：还没排版，或已最小化。
    Size,
    /// `GetDC(NULL)` 拿到空：会话断开，或根本没有桌面。
    Dc,
    /// `PrintWindow` 返 0：这一次绘制没被目标窗口接受。
    Paint,
    /// `GetDIBits` 回来 0 行。
    Lines,
    /// 画出来的整幅每个字节都是 0：窗口没画过，或被 DWM 判为不可见。
    Blank,
}

impl CaptureFail {
    /// 一句人话，直接进证据行与结论。
    pub fn why(self) -> &'static str {
        match self {
            Self::Rect => "`GetWindowRect` 返 0（句柄失效 / 窗口已销毁）",
            Self::Size => "窗口宽高非正（还没排版 / 已最小化）",
            Self::Dc => "取屏幕 DC 拿到空（会话断开 / 没有桌面）",
            Self::Paint => "`PrintWindow` 返 0（这次绘制没被目标接受）",
            Self::Lines => "`GetDIBits` 回来 0 行（位图没选上）",
            Self::Blank => "整幅每个字节都是 0（窗口还没画过 / DWM 判它不可见）",
        }
    }
}

/// 整幅字节全是 0 —— 这一帧不能当证据。
///
/// 只认「全 0」，不认「全同色」：玻璃面板本体可能是均色，但不会恰好每个字节都是 0。
/// `PrintWindow` 在 DComp / 分层窗口上说成功却画不出内容是真实存在的，那时 `GetDIBits`
/// 照样给满行数；不认这一条，两帧全黑会算出 `changed_px = 0`、`max_delta = 0`，
/// 被 [activity_verdict] 判成「画面上没活性」—— 抓不到被说成产品没动。
pub fn all_zero(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(|b| *b == 0)
}

/// 一次抓帧失败怎么念：试了几次 + 最后一次为什么没成。
pub fn capture_fail_line(fail: CaptureFail, tries: u32) -> String {
    format!("试了 {tries} 次都没抓到帧，最后一次：{}", fail.why())
}

/// 两帧能不能比 —— **四种情形分开说**，返回 `Some(未核实)` 就是不能比。
///
/// 原来两种情况共用一句「抓帧失败或两帧尺寸不一致」（[`activity_verdict`] 的兜底）：一次没
/// 抓到、只抓到一帧、两帧尺寸不同，报出来长得一样，人分不清是补抓帧还是去看窗口。
/// `tries` 是两次 `capture_stable` 各自的尝试次数，直接写进证据。
///
/// 这一版不带失败原因；带原因的走 [`pair_guard_why`]。
pub fn pair_guard(
    first: Option<(u32, u32)>,
    second: Option<(u32, u32)>,
    tries: (u32, u32),
) -> Option<Verdict> {
    pair_guard_why(first, second, tries, (None, None))
}

/// 与 [`pair_guard`] 同一条判法，只是把每侧**为什么没抓到**也带进结论。
///
/// `fails` 里那一侧成功就传 `None`。两侧都没抓到且都带了原因时，不再写「`PrintWindow` 或
/// `GetDIBits` 返回 0」这种两选一的含糊话 —— 直接写各自的原因。
pub fn pair_guard_why(
    first: Option<(u32, u32)>,
    second: Option<(u32, u32)>,
    tries: (u32, u32),
    fails: (Option<CaptureFail>, Option<CaptureFail>),
) -> Option<Verdict> {
    let (t1, t2) = tries;
    // 没带原因时退回原来那句两选一，措辞与旧结论一字不差。
    let tail = |f: Option<CaptureFail>| match f {
        Some(f) => f.why().to_string(),
        None => "`PrintWindow` 或 `GetDIBits` 返回 0".to_string(),
    };
    match (first, second) {
        (None, None) => Some(Verdict::unverified(format!(
            "两次各试了 {t1} / {t2} 次都没抓到帧（第一次：{}；第二次：{}）—— 这与「画面上没活性」不是一件事",
            tail(fails.0),
            tail(fails.1)
        ))),
        (Some((w, h)), None) => Some(Verdict::unverified(format!(
            "只抓到一帧（第一次 {t1} 次拿到 {w}×{h}；第二次试了 {t2} 次没拿到：{}）—— 一帧比不出差",
            tail(fails.1)
        ))),
        (None, Some((w, h))) => Some(Verdict::unverified(format!(
            "只抓到一帧（第一次试了 {t1} 次没拿到：{}；第二次 {t2} 次拿到 {w}×{h}）—— 一帧比不出差",
            tail(fails.0)
        ))),
        (Some((w1, h1)), Some((w2, h2))) if (w1, h1) != (w2, h2) => {
            Some(Verdict::unverified(format!(
                "两帧尺寸不同（{w1}×{h1} 对 {w2}×{h2}），窗口在两次抓帧之间改过大小 —— 逐字节比不了，这不是「画面上没活性」"
            )))
        }
        (Some(_), Some(_)) => None,
    }
}

/// 顶栏内存读数对账。两侧任何一侧缺失都是 `Unverified`。
pub fn mem_verdict(ours: Option<f64>, manager: Option<f64>) -> Verdict {
    match (ours, manager) {
        (None, _) => Verdict::unverified("屏上这一路读不到（`—`），没有可对的值"),
        (_, None) => Verdict::unverified("外部（任务管理器）那一时刻的值没给，无法对账"),
        (Some(a), Some(t)) => {
            let diff = (a - t).abs();
            if diff <= MEM_TOLERANCE_PP {
                Verdict::Pass
            } else {
                Verdict::Fail {
                    expected: format!("|差| <= {MEM_TOLERANCE_PP} pp（外部值 {t:.1}%）"),
                    actual: format!("屏上 {a:.1}%，差 {diff:.1} pp"),
                }
            }
        }
    }
}

/// 宽高时间序列里，第一次达到 `>= target` 的时刻（毫秒）。用 `>=` 是因为采样一定会跨过精确值。
pub fn first_at_least(series: &[(u32, u32)], target: u32) -> Option<u32> {
    series.iter().find(|(_, w)| *w >= target).map(|(ms, _)| *ms)
}

/// 宽高时间序列里，第一次达到 `<= target` 的时刻（毫秒）。
pub fn first_at_most(series: &[(u32, u32)], target: u32) -> Option<u32> {
    series.iter().find(|(_, w)| *w <= target).map(|(ms, _)| *ms)
}

/// 观测到的时刻落在哪一段。采样误差上限就是一拍，所以「超了规格」这件事要分三段说。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// 落在「规格 + 默认余量」以内：粗采样也不改变结论。
    WithinSpec,
    /// 超了默认余量、还在「规格 + 实际采样间隔」以内：分不清是产品慢还是拍得粗。
    Grey,
    /// 连「规格 + 实际采样间隔」都超了：误差上限兜不住，判红。
    BeyondResolution,
}

/// 给定观测时刻、规格与采样间隔，判它落在哪一段。
///
/// 观测时刻 = 真时刻 + 采样误差，而误差上限就是一拍（相邻两拍间隔的中位数）。固定余量
/// [`HOVER_SAMPLE_SLACK_MS`] 只够盖住 25 ms 那一档；`--period` 允许给到 1000 ms，那时
/// 「600 ms 才到宽」可能只是网格粗 —— 直接判红等于拿采样分辨率当产品缺陷。
///
/// 返回 `(落在哪一段, 这一趟实际采用的余量)`。余量取 `max(默认余量, 采样间隔)`：采得比默认
/// 还细时不多放宽，比默认粗时按实际间隔放宽；间隔取不到（少于两拍）就只按默认余量算。
pub fn reach_outcome(observed: u32, spec_ms: u32, cadence_ms: Option<u32>) -> (Reach, u32) {
    let slack = cadence_ms.unwrap_or(0).max(HOVER_SAMPLE_SLACK_MS);
    let reach = if observed <= spec_ms + HOVER_SAMPLE_SLACK_MS {
        Reach::WithinSpec
    } else if observed > spec_ms.saturating_add(slack) {
        Reach::BeyondResolution
    } else {
        Reach::Grey
    };
    (reach, slack)
}

/// 展开判定：在预算内第一次到满宽即 Pass；超预算 Fail；序列为空 `Unverified`。
pub fn expand_verdict(series: &[(u32, u32)], full_width: u32, budget_ms: u32) -> Verdict {
    match first_at_least(series, full_width) {
        Some(ms) if ms <= budget_ms => Verdict::Pass,
        Some(ms) => Verdict::Fail {
            expected: format!("<= {budget_ms} ms 到宽 {full_width}"),
            actual: format!("{ms} ms 才到"),
        },
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次到宽 {full_width}（窗口没展开 / 采样停了）",
            series.len()
        )),
    }
}

/// 收回判定：在预算内第一次回到静息宽即 Pass；超预算 Fail；序列为空 `Unverified`。
pub fn collapse_verdict(series: &[(u32, u32)], rest_width: u32, budget_ms: u32) -> Verdict {
    match first_at_most(series, rest_width) {
        Some(ms) if ms <= budget_ms => Verdict::Pass,
        Some(ms) => Verdict::Fail {
            expected: format!("<= {budget_ms} ms 收回宽 {rest_width}"),
            actual: format!("{ms} ms 才收"),
        },
        None => Verdict::unverified(format!(
            "{} 次采样里没有一次收到宽 {rest_width}",
            series.len()
        )),
    }
}

// ---------------------------------------------------------------------------
// 帧裁切与灰度：纯字节运算，所以放这里而不是 `evidence`（那里 Linux 编不过、测不了）
// ---------------------------------------------------------------------------

/// 从一帧 BGRA（`w × h`，每像素 4 字节）里裁一块，返回新缓冲。
///
/// 越界、宽高非正、源缓冲长度不是 `w * h * 4` 都返回 `None`。
/// **不补边、不拉伸**：补出来的边会把「这块区域根本没画东西」变成「画了一片黑」，
/// 判定就被骗过去了。
pub fn crop_bgra(bgra: &[u8], w: i32, h: i32, x: i32, y: i32, cw: i32, ch: i32) -> Option<Vec<u8>> {
    if w <= 0 || h <= 0 || cw <= 0 || ch <= 0 || x < 0 || y < 0 {
        return None;
    }
    if bgra.len() != (w as usize).checked_mul(h as usize)?.checked_mul(4)? {
        return None;
    }
    let x1 = x.checked_add(cw)?;
    let y1 = y.checked_add(ch)?;
    if x1 > w || y1 > h {
        return None;
    }
    let stride = (w as usize) * 4;
    let row_bytes = (cw as usize) * 4;
    let mut out = Vec::with_capacity(row_bytes * ch as usize);
    for row in y..y1 {
        let start = row as usize * stride + x as usize * 4;
        out.extend_from_slice(&bgra[start..start + row_bytes]);
    }
    Some(out)
}

/// BGRA → 单通道灰度，BT.601 整数式 `(77R + 150G + 29B) >> 8`。
///
/// 取整会带零点几级的差，[`THUMB_CELL_MIN_DELTA`] 与 [`ICON_MIN_R`] 的余量就是为它留的。
/// 尾巴不足 4 字节的残块直接丢（`chunks_exact`）：帧长本来就是 `w * h * 4`，
/// 出现残块说明上游拼错了，不该在这里「勉强凑一个像素」。
pub fn bgra_to_gray(bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len() / 4);
    for px in bgra.chunks_exact(4) {
        let b = u32::from(px[0]);
        let g = u32::from(px[1]);
        let r = u32::from(px[2]);
        out.push(((77 * r + 150 * g + 29 * b) >> 8) as u8);
    }
    out
}

// ---------------------------------------------------------------------------
// M3：图标像素相关 + 缩略图格差
// ---------------------------------------------------------------------------

/// 图标「跟真图标是同一张」的相关系数下限。
///
/// 来源：M3 实测三枚图标对真图标位图 `r = 0.9741 / 0.9989 / 0.9973`（`docs/进度.md` M3 节）。
/// 取最低值 0.9741 再往下留余量到 0.95：DComp 取整、缩放重采样会让同一张图标掉零点几，
/// 但「画了个占位方块」要蒙到 0.95 以上做不到。低于 0.95 就是没对上，不许为了变绿往下调。
pub const ICON_MIN_R: f64 = 0.95;

/// 缩略图对账用的网格列数。
///
/// 来源：M3 实测「真窗口缩略图 60/64 格不同」——格数是 8×8，必须两边一样，
/// 否则「60 格不同」连分母都没有。
pub const THUMB_COLS: usize = 8;

/// 缩略图对账用的网格行数（8 × 8 = 64 格）。
pub const THUMB_ROWS: usize = 8;

/// 单格算「不同」的平均亮度差下限（0–255 的灰度级）。
///
/// **经验值，待真机校准**：同一张缩略图连抓两帧（窗口内容没变）每格平均差在 1–2 级以内，
/// 取 8 级足够跨过压缩噪声；而两个不同窗口的缩略图，图标与标题那一块平均差是几十级。
/// 这不是从实测数据反推的定标值，写在这里是承认它得拿真机数据校一次。
pub const THUMB_CELL_MIN_DELTA: f64 = 8.0;

/// 判「这些格子确实不是同一张图」的最少不同格数：64 的 62.5%。
///
/// 来源：M3 实测 60/64 不同，往下留余量取 40。**这条只证明「格子不是同一张图」**，
/// 不证明缩略图内容就是那个窗口 —— 后者要看图，文档里也这么写。
pub const THUMB_MIN_DIFFERING: usize = 40;

/// 皮尔逊相关系数。两序列长度不等、样本少于 2、任一侧方差为 0 都返回 `None`。
///
/// 方差为 0（整片同色）时相关性**数学上无定义**，不是「相关为 0」：这里必须给 `None`
/// 让上层判「未核实」。不然一张纯色占位图会被判成「不相关 → 失败」，其实是没测到。
pub fn pearson(a: &[f64], b: &[f64]) -> Option<f64> {
    if a.len() != b.len() || a.len() < 2 {
        return None;
    }
    let n = a.len() as f64;
    let mean_a = a.iter().sum::<f64>() / n;
    let mean_b = b.iter().sum::<f64>() / n;
    let mut cov = 0.0;
    let mut var_a = 0.0;
    let mut var_b = 0.0;
    for (x, y) in a.iter().zip(b.iter()) {
        let dx = x - mean_a;
        let dy = y - mean_b;
        cov += dx * dy;
        var_a += dx * dx;
        var_b += dy * dy;
    }
    if var_a <= 0.0 || var_b <= 0.0 {
        return None;
    }
    // 浮点累计会让完全相关的两列算出 1.0000000000000002，钳回量程，免得下游出 NaN 级怪数。
    Some((cov / (var_a.sqrt() * var_b.sqrt())).clamp(-1.0, 1.0))
}

/// 图标判定：`r` 拿不到（尺寸不一致 / 纯色 / 样本不足）一律 `Unverified`。
pub fn icon_verdict(r: Option<f64>) -> Verdict {
    match r {
        Some(r) if r >= ICON_MIN_R => Verdict::Pass,
        Some(r) => Verdict::Fail {
            expected: format!("图标像素相关系数 r >= {ICON_MIN_R}"),
            actual: format!("r = {r:.4}"),
        },
        None => Verdict::unverified("位图尺寸不一致 / 样本不足 / 有一侧整片同色，相关系数无定义"),
    }
}

/// 两条同尺寸 u8 位图直接算相关系数再判。尺寸不一致是 `Unverified`，不是 `Fail`。
pub fn icon_verdict_from_pixels(ours: &[u8], real: &[u8]) -> Verdict {
    if ours.len() != real.len() || ours.is_empty() {
        return Verdict::unverified(format!(
            "位图尺寸不一致（{} B vs {} B），没得比",
            ours.len(),
            real.len()
        ));
    }
    let a: Vec<f64> = ours.iter().map(|v| f64::from(*v)).collect();
    let b: Vec<f64> = real.iter().map(|v| f64::from(*v)).collect();
    icon_verdict(pearson(&a, &b))
}

/// 把一张 `w × h` 的单通道位图切成 `cols × rows` 格，返回每格平均亮度。
///
/// 尺寸对不上、任一维为 0、网格比像素还密都返回 `None`（切不出非空格子就没法取均值）。
pub fn grid_means(px: &[u8], w: usize, h: usize, cols: usize, rows: usize) -> Option<Vec<f64>> {
    if w == 0 || h == 0 || cols == 0 || rows == 0 || cols > w || rows > h {
        return None;
    }
    if px.len() != w.checked_mul(h)? {
        return None;
    }
    let mut out = Vec::with_capacity(cols * rows);
    for cy in 0..rows {
        let y0 = cy * h / rows;
        let y1 = (cy + 1) * h / rows;
        for cx in 0..cols {
            let x0 = cx * w / cols;
            let x1 = (cx + 1) * w / cols;
            let mut sum: u64 = 0;
            let mut n: u64 = 0;
            for y in y0..y1 {
                let row = &px[y * w + x0..y * w + x1];
                for v in row {
                    sum += u64::from(*v);
                    n += 1;
                }
            }
            // `cols > w` / `rows > h` 已在前面挡掉，这里 n >= 1。
            out.push(sum as f64 / n as f64);
        }
    }
    Some(out)
}

/// 两组格均值里差到 `>= tol` 的格数。两组格数不等返回 `None`。
pub fn grid_changed_cells(a: &[f64], b: &[f64], tol: f64) -> Option<usize> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    Some(
        a.iter()
            .zip(b.iter())
            .filter(|(x, y)| (*x - *y).abs() >= tol)
            .count(),
    )
}

/// 缩略图「是不是同一张图」判定：两张 `w × h` 位图按 8×8 切格比平均亮度。
pub fn thumbnail_verdict(
    ours: &[u8],
    other: &[u8],
    w: usize,
    h: usize,
    cols: usize,
    rows: usize,
) -> Verdict {
    let (Some(ma), Some(mb)) = (
        grid_means(ours, w, h, cols, rows),
        grid_means(other, w, h, cols, rows),
    ) else {
        return Verdict::unverified(format!(
            "缩略图取不到格均值（{w}×{h} 位图 / {cols}×{rows} 网格）"
        ));
    };
    let cells = cols * rows;
    match grid_changed_cells(&ma, &mb, THUMB_CELL_MIN_DELTA) {
        Some(n) if n >= THUMB_MIN_DIFFERING => Verdict::Pass,
        Some(n) => Verdict::Fail {
            expected: format!(
                "至少 {THUMB_MIN_DIFFERING}/{cells} 格平均亮度差 >= {THUMB_CELL_MIN_DELTA}"
            ),
            actual: format!("只有 {n}/{cells} 格不同"),
        },
        None => Verdict::unverified("两侧格数不一致（网格参数不是同一套）"),
    }
}

// ---------------------------------------------------------------------------
// A–D ④：顶栏三枚读数对账（电量 / 音量 / Wi-Fi）
// ---------------------------------------------------------------------------

/// 电量读数允许的偏差（百分点）。
///
/// **经验值，待真机校准**：`GetSystemPowerStatus` 的 `BatteryLifePercent` 是整数、我们每秒采
/// 一次，两边采样差一两秒电量就可能动；取 1 pp。这一条从未对过真值。
pub const BATTERY_TOLERANCE_PP: u8 = 1;

/// 音量读数允许的偏差（百分点）。系统滑块整格拖动 + 我们每秒采，取 2 pp。同样**待真机校准**。
pub const VOLUME_TOLERANCE_PP: u8 = 2;

/// `GetSystemPowerStatus` 那一侧的情形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemBattery {
    /// `BatteryFlag = 128`：本机没有电池（台式机、部分虚拟机）
    NoBattery,
    /// 有电池，`BatteryLifePercent`
    Percent(u8),
}

/// 屏上 Wi-Fi 那一枚画的东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenWifi {
    /// `—`（无无线网卡）
    Dash,
    /// 「断」
    Off,
    /// 「连」
    On,
}

impl ScreenWifi {
    /// 打印用的字面。
    pub fn word(self) -> &'static str {
        match self {
            Self::Dash => "—",
            Self::Off => "断",
            Self::On => "连",
        }
    }
}

/// 无线侧实际状态，来自 `GetAdaptersAddresses` 里 `IF_TYPE_IEEE80211` 的适配器与 `OperStatus`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiLink {
    /// 一个 `IF_TYPE_IEEE80211` 适配器都没有（台式机 / 只有有线）
    NoWirelessAdapter,
    /// 有无线适配器，但没有一条 `OperStatus = IfOperStatusUp`
    Down,
    /// 至少一条无线适配器 up
    Up,
}

/// 电量对账。屏上 `None` 表示画的是 `—`。
///
/// 关键一条：「没有电池」与「电量 0%」是两回事。台式机应画 `—`，画成 `0%` 或干脆空着不算过，
/// 这与 Wi-Fi 那条「台式机写 — 不是断」是同一个坑。
pub fn battery_verdict(screen: Option<u8>, system: Option<SystemBattery>) -> Verdict {
    let Some(system) = system else {
        return Verdict::unverified("GetSystemPowerStatus 没取到");
    };
    match (screen, system) {
        (None, SystemBattery::NoBattery) => Verdict::Pass,
        (None, SystemBattery::Percent(t)) => Verdict::Fail {
            expected: format!("屏上是 {t}%"),
            actual: "屏上画的是 —".to_string(),
        },
        (Some(a), SystemBattery::NoBattery) => Verdict::Fail {
            expected: "无电池（BatteryFlag = 128）时屏上应画 —".to_string(),
            actual: format!("屏上画了 {a}%"),
        },
        (Some(a), SystemBattery::Percent(t)) => {
            let diff = a.abs_diff(t);
            if diff <= BATTERY_TOLERANCE_PP {
                Verdict::Pass
            } else {
                Verdict::Fail {
                    expected: format!("|差| <= {BATTERY_TOLERANCE_PP} pp（系统值 {t}%）"),
                    actual: format!("屏上 {a}%，差 {diff} pp"),
                }
            }
        }
    }
}

/// 音量对账。两侧任何一侧拿不到都是 `Unverified`。
pub fn volume_verdict(screen: Option<u8>, system: Option<u8>) -> Verdict {
    match (screen, system) {
        (None, _) => Verdict::unverified("屏上音量这一路读不到（—），没有可对的值"),
        (_, None) => Verdict::unverified("系统音量没给（滑块那一侧读不到）"),
        (Some(a), Some(t)) => {
            let diff = a.abs_diff(t);
            if diff <= VOLUME_TOLERANCE_PP {
                Verdict::Pass
            } else {
                Verdict::Fail {
                    expected: format!("|差| <= {VOLUME_TOLERANCE_PP} pp（系统值 {t}%）"),
                    actual: format!("屏上 {a}%，差 {diff} pp"),
                }
            }
        }
    }
}

/// Wi-Fi 三态对账。
///
/// 判据按**适配器在不在**分，不按「有线通不通」分：一个无线适配器都没有就该画 `—`，
/// 有适配器但全 down 才画「断」。这条是 A–D ④ 里「有线 + 无线」「只有有线」各看一次的落点 ——
/// 「只有有线」时无线适配器通常仍在且 down，于是画「断」是对的；台式机连适配器都没有，
/// 画「断」就是错。
pub fn wifi_verdict(screen: Option<ScreenWifi>, link: Option<WifiLink>) -> Verdict {
    let Some(link) = link else {
        return Verdict::unverified("GetAdaptersAddresses 没取到");
    };
    let Some(screen) = screen else {
        return Verdict::unverified("屏上 Wi-Fi 这一枚没读到");
    };
    let (want, why) = match link {
        WifiLink::NoWirelessAdapter => (
            ScreenWifi::Dash,
            "一个 IF_TYPE_IEEE80211 适配器都没有：应画 —，不是「断」",
        ),
        WifiLink::Down => (
            ScreenWifi::Off,
            "有无线适配器但没有一条 OperStatus up：应画「断」",
        ),
        WifiLink::Up => (ScreenWifi::On, "有无线适配器 up：应画「连」"),
    };
    if screen == want {
        Verdict::Pass
    } else {
        Verdict::Fail {
            expected: why.to_string(),
            actual: format!("屏上画的是「{}」", screen.word()),
        }
    }
}

/// 快照里的电量三态 → 判定用的系统电量。
///
/// `Unknown`（这一路读不到）给 `None`：这时既不能判「屏上应画 —」，也不能判「屏上应画 61%」——
/// 两种结论都会把一次读失败说成产品的错。`NoBattery` 则相反：那是有结论的读数，屏上必须画 `—`。
pub fn battery_of(power: isle_core::system_readout::Power) -> Option<SystemBattery> {
    match power {
        isle_core::system_readout::Power::NoBattery => Some(SystemBattery::NoBattery),
        isle_core::system_readout::Power::Percent(p) => Some(SystemBattery::Percent(p)),
        isle_core::system_readout::Power::Unknown => None,
    }
}

/// 快照里的无线四态 → 判定用的链路三态。
///
/// `NoAdapter` 与 `Down` 到这一层还是分开的 —— 「一块无线网卡都没有」应画 `—`，「有网卡但没
/// 一块 up」应画「断」，这正是 ④ 要求台式机别喊断网的那条。`Unknown`（枚举失败，连有没有网卡
/// 都不知道）给 `None`，不判。
pub fn wifi_link_of(wifi: isle_core::system_readout::Wifi) -> Option<WifiLink> {
    match wifi {
        isle_core::system_readout::Wifi::NoAdapter => Some(WifiLink::NoWirelessAdapter),
        isle_core::system_readout::Wifi::Down => Some(WifiLink::Down),
        isle_core::system_readout::Wifi::Up => Some(WifiLink::Up),
        isle_core::system_readout::Wifi::Unknown => None,
    }
}

/// 一条判定拆出来的几项：**任意一项 FAIL 就整体 FAIL**；否则任意一项未核实就整体未核实；
/// 全过才是 PASS。空表不算过（没有可对账的项 = 什么都没验）。
///
/// 为什么要有它：D 项现在是「内存 + 顶栏三读数」两条判据合在一格里，只取第一条会把另一条
/// 的不合格吞掉（判「多条」时不许只取第一条，见模块文档第 3 条）。
pub fn all_of(items: &[(&str, Verdict)]) -> Verdict {
    if items.is_empty() {
        return Verdict::unverified("没有可对账的项");
    }
    let mut fails: Vec<(String, String)> = Vec::new();
    let mut whys: Vec<String> = Vec::new();
    for (name, v) in items {
        match v {
            Verdict::Pass => {}
            Verdict::Fail { expected, actual } => {
                fails.push((format!("{name}：{expected}"), format!("{name}：{actual}")))
            }
            Verdict::Unverified { why } => whys.push(format!("{name}：{why}")),
        }
    }
    if !fails.is_empty() {
        let join = |v: &[(String, String)], second: bool| {
            v.iter()
                .map(|(e, a)| if second { a.as_str() } else { e.as_str() })
                .collect::<Vec<_>>()
                .join("；")
        };
        return Verdict::Fail {
            expected: join(&fails, false),
            actual: join(&fails, true),
        };
    }
    if !whys.is_empty() {
        return Verdict::unverified(whys.join("；"));
    }
    Verdict::Pass
}

// ---------------------------------------------------------------------------
// A–D ④ 的另一半：屏上那一侧从哪来
// ---------------------------------------------------------------------------

/// 读数行允许的最大年龄（毫秒）。顶栏 1 s 一轮，取两个轮询周期。
///
/// 超过这个年龄就别拿它和「此刻的系统值」对：电量在充电时 5 s 就能动 1 pp，而容差正是
/// 1 pp —— 把旧行当新行比，等于自己给自己制造误判。
pub const READOUT_MAX_AGE_MS: u64 = 2_000;

/// 屏上数字：`61` / `61%` → 61；`—` / 空 / 非数字 / 超 255 → `None`（**不猜**）。
///
/// 只认纯数字：`+61`、`-1`、`6 1`、`6.1` 全部判无 —— 这几个都不是我们画得出来的文本，
/// 出现就说明文件被别的东西写过，宁可未核实。
pub fn screen_percent(text: &str) -> Option<u8> {
    let t = text.trim();
    let t = t.strip_suffix('%').unwrap_or(t);
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// 屏上 Wi-Fi 那一枚：`连` / `断` / `—`；其余（含空串）→ `None`。
pub fn screen_wifi(text: &str) -> Option<ScreenWifi> {
    let t = text.trim();
    if t == BLANK {
        return Some(ScreenWifi::Dash);
    }
    match t {
        "连" => Some(ScreenWifi::On),
        "断" => Some(ScreenWifi::Off),
        _ => None,
    }
}

/// 屏上那一侧：一条读数行解出来的三个值，外加这一行的时间戳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSide {
    /// 顶栏写这一行时的单调毫秒（`GetTickCount64`）
    pub at_ms: u64,
    /// `None` = 屏上画的是 `—`
    pub power: Option<u8>,
    /// `None` = 屏上画的是 `—`
    pub volume: Option<u8>,
    /// `None` = 屏上那枚不是三个合法字之一（文件被别的东西写过）
    pub wifi: Option<ScreenWifi>,
}

impl ScreenSide {
    /// 从读数行解出来的 [`Readout`] 直接转 —— 不另算一遍，屏上画什么这里就是什么。
    pub fn of(at_ms: u64, r: &Readout) -> Self {
        Self {
            at_ms,
            power: screen_percent(&r.power),
            volume: screen_percent(&r.volume),
            wifi: screen_wifi(&r.wifi),
        }
    }
}

/// 系统那一侧：三个真实读数，各自可能取不到。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemSide {
    /// `GetSystemPowerStatus`
    pub power: Option<SystemBattery>,
    /// Core Audio 主音量
    pub volume: Option<u8>,
    /// `GetAdaptersAddresses`
    pub wifi: Option<WifiLink>,
}

/// A–D ④ 合成：屏上三枚对系统三侧，一次出三项、逐项报。
///
/// 三条前置判定各自独立（[`battery_verdict`] / [`volume_verdict`] / [`wifi_verdict`]），
/// 这里只负责两件事：**年龄**和**合并**。年龄必须是前置 —— 一行两分钟前的 `power=61`
/// 与此刻系统的 61% 同时成立，不能算「对上了」。
pub fn readout_verdict(screen: Option<&ScreenSide>, system: &SystemSide, now_ms: u64) -> Verdict {
    let Some(screen) = screen else {
        return Verdict::unverified(format!(
            "没读到读数行：顶栏启动时是否设了 {LOG_ENV}？文件里至少要有一条完整行"
        ));
    };
    let age = match now_ms.checked_sub(screen.at_ms) {
        Some(a) => a,
        // 时间戳比现在还大：要么是时间戳被写坏，要么是上一次开机的残留（`GetTickCount64` 归零）
        None => {
            return Verdict::unverified(format!(
                "读数行时间戳 {} 大于当前 {now_ms}：可能是上一次开机留下的文件",
                screen.at_ms
            ))
        }
    };
    if age > READOUT_MAX_AGE_MS {
        return Verdict::unverified(format!(
            "读数行是 {age} ms 前的（上限 {READOUT_MAX_AGE_MS} ms），屏上此刻是什么不知道"
        ));
    }
    all_of(&[
        ("电量", battery_verdict(screen.power, system.power)),
        ("音量", volume_verdict(screen.volume, system.volume)),
        ("Wi-Fi", wifi_verdict(screen.wifi, system.wifi)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 进程差集为空是_none() {
        assert_eq!(pid_diff(&[10, 20], &[20, 10]), NewPids::None);
        assert_eq!(pid_diff(&[], &[]), NewPids::None);
        assert_eq!(pid_diff(&[10, 20], &[20, 10]).count(), 0);
    }

    #[test]
    fn 进程差集单条是_one() {
        let got = pid_diff(&[10, 20], &[10, 20, 33]);
        assert_eq!(got, NewPids::One(33));
        assert_eq!(got.ids(), vec![33]);
    }

    #[test]
    fn 进程差集多条要全报且升序去重() {
        let got = pid_diff(&[10], &[44, 10, 31, 44]);
        assert_eq!(got, NewPids::Many(vec![31, 44]));
        assert_eq!(got.count(), 2);
        assert_eq!(got.ids(), vec![31, 44]);
    }

    #[test]
    fn 进程全换掉也算多条() {
        let got = pid_diff(&[1, 2], &[3, 4]);
        assert_eq!(got.ids(), vec![3, 4]);
    }

    #[test]
    fn 两帧像素差算得对() {
        let a = [0u8, 10, 255, 7];
        let b = [0u8, 10, 200, 9];
        assert_eq!(frame_delta(&a, &b), Some((2, 55)));
    }

    #[test]
    fn 完全相同两帧是零差() {
        assert_eq!(frame_delta(&[1u8, 2, 3], &[1u8, 2, 3]), Some((0, 0)));
    }

    #[test]
    fn 长度不一致拿不到差() {
        assert_eq!(frame_delta(&[1u8, 2], &[1u8]), None);
        assert_eq!(frame_delta(&[], &[]), None);
    }

    #[test]
    fn 活性要两个下限同时满足() {
        assert!(frame_active(ACTIVE_CHANGED_PX, ACTIVE_MAX_DELTA));
        assert!(!frame_active(ACTIVE_CHANGED_PX - 1, 255));
        assert!(!frame_active(1_000_000, ACTIVE_MAX_DELTA - 1));
        assert!(!frame_active(0, 0));
    }

    #[test]
    fn m1_实测值必须判为有活性() {
        // M1 记的是 changed_px = 11358、max_delta = 657（超 u8 量程，口径待核）：
        // 这里只取能进 u8 的那一半语义 —— 像素数达标 + 单通道差取满量程。
        assert!(frame_active(11_358, 255));
        assert_eq!(activity_verdict(Some(11_358), Some(255)), Verdict::Pass);
    }

    #[test]
    fn 抓不到帧是未核实而不是失败() {
        assert_eq!(
            activity_verdict(None, None),
            Verdict::unverified("抓帧失败或两帧尺寸不一致，拿不到像素差")
        );
        assert!(!activity_verdict(None, Some(9)).is_pass());
    }

    #[test]
    fn 活性不达标是失败并给出两侧数() {
        let v = activity_verdict(Some(10), Some(2));
        assert!(!v.is_pass());
        match v {
            Verdict::Fail { actual, .. } => assert!(actual.contains("changed_px = 10")),
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 内存对账在容差内是_pass() {
        assert_eq!(mem_verdict(Some(61.0), Some(61.0)), Verdict::Pass);
        assert_eq!(mem_verdict(Some(61.0), Some(63.5)), Verdict::Pass);
        assert_eq!(mem_verdict(Some(64.0), Some(61.0)), Verdict::Pass);
    }

    #[test]
    fn 内存对账超容差是_fail() {
        let v = mem_verdict(Some(70.0), Some(61.0));
        assert!(!v.is_pass());
        match v {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("61.0"));
                assert!(actual.contains("70.0"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 内存任一侧缺失都是未核实() {
        assert!(matches!(
            mem_verdict(None, Some(61.0)),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            mem_verdict(Some(61.0), None),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            mem_verdict(None, None),
            Verdict::Unverified { .. }
        ));
    }

    #[test]
    fn 展开时序按首次到宽判() {
        let series = [(0u32, 192u32), (25, 300), (200, 480), (225, 480)];
        assert_eq!(
            expand_verdict(&series, 480, HOVER_EXPAND_BUDGET_MS),
            Verdict::Pass
        );
        // 344 ms 才到也算过（实测就这个数）
        let real = [(0u32, 192u32), (300, 400), (344, 480)];
        assert!(expand_verdict(&real, 480, HOVER_EXPAND_BUDGET_MS).is_pass());
    }

    #[test]
    fn 展开超预算是失败() {
        // 预算 = 悬停门槛 200 + 展开 340 + 余量 60 = 600 ms
        let series = [(0u32, 192u32), (620, 480)];
        match expand_verdict(&series, 480, HOVER_EXPAND_BUDGET_MS) {
            Verdict::Fail { expected, actual } => {
                assert!(
                    expected.contains(&HOVER_EXPAND_BUDGET_MS.to_string()),
                    "{expected}"
                );
                assert!(actual.contains("620"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 预算把门槛算进去了() {
        // 健康产品的物理下限：进入后 200 ms 起手 + 340 ms 行程
        assert_eq!(
            HOVER_EXPAND_BUDGET_MS,
            HOVER_SAMPLE_SLACK_MS + 200 + 340,
            "展开预算漏了悬停门槛就会比物理下限还紧"
        );
        assert_eq!(
            HOVER_COLLAPSE_BUDGET_MS,
            HOVER_SAMPLE_SLACK_MS + 120 + 340,
            "收回预算漏了离开门槛同理"
        );
        // 物理下限：展开 200 + 340 = 540，收回 120 + 340 = 460（常量断言，编译期就成立）
        const { assert!(HOVER_EXPAND_BUDGET_MS > 540) };
        const { assert!(HOVER_COLLAPSE_BUDGET_MS > 460) };
    }

    #[test]
    fn 收回时序按首次回窄判() {
        let series = [(0u32, 480u32), (50, 300), (192, 192), (217, 192)];
        assert_eq!(
            collapse_verdict(&series, 192, HOVER_COLLAPSE_BUDGET_MS),
            Verdict::Pass
        );
    }

    #[test]
    fn 空序列是未核实而不是失败() {
        assert!(matches!(
            expand_verdict(&[], 480, HOVER_EXPAND_BUDGET_MS),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            collapse_verdict(&[], 192, HOVER_COLLAPSE_BUDGET_MS),
            Verdict::Unverified { .. }
        ));
        assert_eq!(first_at_least(&[], 480), None);
        assert_eq!(first_at_most(&[], 192), None);
    }

    #[test]
    fn 分辨率的余量取默认与拍距里大的那个() {
        let spec = HOVER_EXPAND_SPEC_MS; // 540
                                         // 默认 25 ms 采样：余量就是默认 60，与旧口径完全一致
        assert_eq!(
            reach_outcome(spec + 60, spec, Some(25)),
            (Reach::WithinSpec, 60)
        );
        assert_eq!(
            reach_outcome(spec + 61, spec, Some(25)),
            (Reach::BeyondResolution, 60)
        );
        // 200 ms 采样：余量按拍距放宽到 200，600…740 这一格是灰区
        assert_eq!(
            reach_outcome(spec + 60, spec, Some(200)),
            (Reach::WithinSpec, 200)
        );
        assert_eq!(
            reach_outcome(spec + 120, spec, Some(200)),
            (Reach::Grey, 200)
        );
        assert_eq!(
            reach_outcome(spec + 200, spec, Some(200)),
            (Reach::Grey, 200)
        );
        assert_eq!(
            reach_outcome(spec + 201, spec, Some(200)),
            (Reach::BeyondResolution, 200)
        );
        // 量不出拍距（少于两拍）就只按默认余量，不凭空放宽
        assert_eq!(
            reach_outcome(spec + 120, spec, None),
            (Reach::BeyondResolution, 60)
        );
        // 采得比默认还细：不多放宽
        assert_eq!(
            reach_outcome(spec + 61, spec, Some(5)),
            (Reach::BeyondResolution, 60)
        );
    }

    #[test]
    fn 三态标签不许含糊() {
        assert_eq!(Verdict::Pass.label(), "PASS");
        assert_eq!(Verdict::unverified("x").label(), "UNVERIFIED");
        assert_eq!(
            Verdict::Fail {
                expected: "a".into(),
                actual: "b".into()
            }
            .label(),
            "FAIL"
        );
        assert!(!Verdict::unverified("x").is_pass());
    }

    // ---- 帧裁切与灰度 ----

    /// 造一帧 4×4 BGRA：灰度值 = 行 * 4 + 列，B = G = R = 该值。
    fn frame4() -> Vec<u8> {
        let mut v = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                let g = y * 4 + x;
                v.extend_from_slice(&[g, g, g, 255]);
            }
        }
        v
    }

    #[test]
    fn 裁块按行取且不串行() {
        let f = frame4();
        let c = crop_bgra(&f, 4, 4, 1, 1, 2, 2).unwrap();
        // 取的是 (1,1)-(2,2)：灰度 5、6 / 9、10
        let gray = bgra_to_gray(&c);
        assert_eq!(gray, vec![5, 6, 9, 10]);
    }

    #[test]
    fn 裁块越界与非正尺寸都不补边() {
        let f = frame4();
        assert_eq!(crop_bgra(&f, 4, 4, 3, 0, 2, 1), None);
        assert_eq!(crop_bgra(&f, 4, 4, 0, 3, 1, 2), None);
        assert_eq!(crop_bgra(&f, 4, 4, 0, 0, 0, 1), None);
        assert_eq!(crop_bgra(&f, 4, 4, -1, 0, 1, 1), None);
        // 源缓冲长度不是 w*h*4
        assert_eq!(crop_bgra(&f[..10], 4, 4, 0, 0, 1, 1), None);
    }

    #[test]
    fn 灰度权重按_bt601_且端点不偏() {
        // 纯黑 → 0、纯白 → 255（77+150+29 = 256，移位刚好等于原值）
        assert_eq!(bgra_to_gray(&[0, 0, 0, 255]), vec![0]);
        assert_eq!(bgra_to_gray(&[255, 255, 255, 255]), vec![255]);
        // 单通道纯色：B=255 → 28、G=255 → 149、R=255 → 76
        assert_eq!(bgra_to_gray(&[255, 0, 0, 255]), vec![28]);
        assert_eq!(bgra_to_gray(&[0, 255, 0, 255]), vec![149]);
        assert_eq!(bgra_to_gray(&[0, 0, 255, 255]), vec![76]);
    }

    #[test]
    fn 灰度丢残块且长度等于像素数() {
        assert_eq!(bgra_to_gray(&[1, 2, 3, 4, 5, 6, 7]), vec![2]); // 1 + 1 字节尾巴
        assert!(bgra_to_gray(&[]).is_empty());
        assert_eq!(bgra_to_gray(&frame4()).len(), 16);
    }

    // ---- 相关系数 ----

    #[test]
    fn 相关系数完全正相关是_1() {
        let r = pearson(&[1.0, 2.0, 3.0, 4.0], &[2.0, 4.0, 6.0, 8.0]).unwrap();
        assert!((r - 1.0).abs() < 1e-12, "r = {r}");
    }

    #[test]
    fn 相关系数反向是负一() {
        let r = pearson(&[1.0, 2.0, 3.0], &[9.0, 5.0, 1.0]).unwrap();
        assert!((r + 1.0).abs() < 1e-12, "r = {r}");
    }

    #[test]
    fn 相关系数样本不足或整片同色返回_none() {
        assert_eq!(pearson(&[1.0], &[2.0]), None);
        assert_eq!(pearson(&[1.0, 2.0], &[1.0]), None);
        assert_eq!(pearson(&[], &[]), None);
        // 一侧方差为 0：数学上无定义，必须给 None 让上层判未核实
        assert_eq!(pearson(&[5.0, 5.0, 5.0], &[1.0, 2.0, 3.0]), None);
    }

    #[test]
    fn 图标实测三枚的_r_都判过() {
        assert_eq!(icon_verdict(Some(0.9741)), Verdict::Pass);
        assert_eq!(icon_verdict(Some(0.9989)), Verdict::Pass);
        assert_eq!(icon_verdict(Some(0.9973)), Verdict::Pass);
        assert_eq!(icon_verdict(Some(ICON_MIN_R)), Verdict::Pass);
    }

    #[test]
    fn 图标_r_不达标是失败并给出_r() {
        match icon_verdict(Some(0.42)) {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("0.95"));
                assert!(actual.contains("0.4200"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 图标位图尺寸不一致是未核实不是失败() {
        let v = icon_verdict_from_pixels(&[0u8, 1, 2], &[0u8, 1]);
        assert!(matches!(v, Verdict::Unverified { .. }), "实得 {v:?}");
        assert!(!v.is_pass());
    }

    #[test]
    fn 图标同图重采样仍判过_占位方块判不过() {
        // 一条灰阶渐变当「真图标」，我们这边加一点点取整噪声
        let real: Vec<u8> = (0..=255u8).collect();
        let ours: Vec<u8> = real.iter().map(|v| v.saturating_add(1)).collect();
        assert_eq!(icon_verdict_from_pixels(&ours, &real), Verdict::Pass);
        // 纯色占位方块：方差为 0 → 未核实（不是「失败」，因为相关没定义）
        let flat = vec![200u8; 256];
        assert!(matches!(
            icon_verdict_from_pixels(&flat, &real),
            Verdict::Unverified { .. }
        ));
    }

    // ---- 缩略图格差 ----

    /// 造一张 8 格棋盘图：每格由 (cx+cy) 奇偶决定 220 或 30。
    fn checker(w: usize, h: usize, cols: usize, rows: usize, flip: bool) -> Vec<u8> {
        let mut px = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let cx = x * cols / w;
                let cy = y * rows / h;
                let odd = (cx + cy) % 2 == 1;
                let on = odd != flip;
                px[y * w + x] = if on { 220 } else { 30 };
            }
        }
        px
    }

    #[test]
    fn 网格均值按块取且尺寸不对返回_none() {
        // 4×4 位图切 2×2 网格：左上 10、右上 20、左下 30、右下 40
        let mut px = vec![0u8; 16];
        for y in 0..4 {
            for x in 0..4 {
                px[y * 4 + x] = match (x < 2, y < 2) {
                    (true, true) => 10,
                    (false, true) => 20,
                    (true, false) => 30,
                    (false, false) => 40,
                };
            }
        }
        let m = grid_means(&px, 4, 4, 2, 2).unwrap();
        assert_eq!(m, vec![10.0, 20.0, 30.0, 40.0]);
        // 位数对不上、维为 0、网格比像素密，全返回 None
        assert_eq!(grid_means(&px, 4, 4, 0, 2), None);
        assert_eq!(grid_means(&px, 3, 4, 2, 2), None);
        assert_eq!(grid_means(&px, 0, 0, 1, 1), None);
        assert_eq!(grid_means(&px, 1, 1, 2, 1), None);
        assert_eq!(grid_changed_cells(&[1.0], &[1.0, 2.0], 8.0), None);
    }

    #[test]
    fn 一张棋盘反过来_64_格全不同判过() {
        let a = checker(64, 64, THUMB_COLS, THUMB_ROWS, false);
        let b = checker(64, 64, THUMB_COLS, THUMB_ROWS, true);
        let v = thumbnail_verdict(&a, &b, 64, 64, THUMB_COLS, THUMB_ROWS);
        assert_eq!(v, Verdict::Pass, "实得 {v:?}");
    }

    #[test]
    fn 同一张缩略图两次抓帧判不过() {
        let a = checker(64, 64, THUMB_COLS, THUMB_ROWS, false);
        let v = thumbnail_verdict(&a, &a, 64, 64, THUMB_COLS, THUMB_ROWS);
        match v {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("40/64"));
                assert!(actual.contains("只有 0/64"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 缩略图取不到格均值是未核实() {
        let a = checker(64, 64, 8, 8, false);
        let v = thumbnail_verdict(&a, &a[..10], 64, 64, 8, 8);
        assert!(matches!(v, Verdict::Unverified { .. }), "实得 {v:?}");
    }

    // ---- 顶栏三枚读数 ----

    #[test]
    fn 电量四象限都对得上() {
        assert_eq!(
            battery_verdict(Some(61), Some(SystemBattery::Percent(61))),
            Verdict::Pass
        );
        // 采样差 1 pp 算过
        assert_eq!(
            battery_verdict(Some(61), Some(SystemBattery::Percent(62))),
            Verdict::Pass
        );
        // 无电池时画 — 才对
        assert_eq!(
            battery_verdict(None, Some(SystemBattery::NoBattery)),
            Verdict::Pass
        );
        // 无电池却画了 0%：这是「台式机画成没电」的坑
        let v = battery_verdict(Some(0), Some(SystemBattery::NoBattery));
        assert!(matches!(v, Verdict::Fail { .. }), "实得 {v:?}");
        // 有电池却画 —：读数没接上
        let v = battery_verdict(None, Some(SystemBattery::Percent(66)));
        assert!(matches!(v, Verdict::Fail { .. }), "实得 {v:?}");
        // 差 2 pp 超容差
        assert!(!battery_verdict(Some(61), Some(SystemBattery::Percent(63))).is_pass());
        // 系统侧没取到：未核实
        assert!(matches!(
            battery_verdict(Some(61), None),
            Verdict::Unverified { .. }
        ));
    }

    #[test]
    fn 音量两档容差与缺失() {
        assert_eq!(volume_verdict(Some(10), Some(10)), Verdict::Pass);
        assert_eq!(volume_verdict(Some(10), Some(12)), Verdict::Pass);
        let v = volume_verdict(Some(10), Some(30));
        match v {
            Verdict::Fail { actual, .. } => assert!(actual.contains("差 20")),
            other => panic!("应为 Fail，实得 {other:?}"),
        }
        assert!(matches!(
            volume_verdict(None, Some(10)),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            volume_verdict(Some(10), None),
            Verdict::Unverified { .. }
        ));
    }

    #[test]
    fn 无线三态与台式机写断的错() {
        // 无适配器 → —
        assert_eq!(
            wifi_verdict(Some(ScreenWifi::Dash), Some(WifiLink::NoWirelessAdapter)),
            Verdict::Pass
        );
        // 台式机上画「断」是错的（这正是 A–D ④ 要抓的）
        let v = wifi_verdict(Some(ScreenWifi::Off), Some(WifiLink::NoWirelessAdapter));
        match v {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("不是「断」"));
                assert!(actual.contains("断"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
        // 只有有线（适配器在、全 down）→ 断，画「—」反而不对
        assert_eq!(
            wifi_verdict(Some(ScreenWifi::Off), Some(WifiLink::Down)),
            Verdict::Pass
        );
        assert!(!wifi_verdict(Some(ScreenWifi::Dash), Some(WifiLink::Down)).is_pass());
        // 有线 + 无线都通、无线 up → 连
        assert_eq!(
            wifi_verdict(Some(ScreenWifi::On), Some(WifiLink::Up)),
            Verdict::Pass
        );
        assert!(!wifi_verdict(Some(ScreenWifi::On), Some(WifiLink::Down)).is_pass());
        // 两侧缺失都是未核实
        assert!(matches!(
            wifi_verdict(None, Some(WifiLink::Up)),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            wifi_verdict(Some(ScreenWifi::On), None),
            Verdict::Unverified { .. }
        ));
        assert_eq!(ScreenWifi::Dash.word(), "—");
    }

    // ---------------- 读数行 → 屏上那一侧 ----------------

    fn line_readout(power: &str, volume: &str, wifi: &str) -> Readout {
        Readout {
            power: power.into(),
            volume: volume.into(),
            wifi: wifi.into(),
        }
    }

    #[test]
    fn 屏上数字带不带百分号都认() {
        assert_eq!(screen_percent("61"), Some(61));
        assert_eq!(screen_percent("61%"), Some(61));
        assert_eq!(screen_percent(" 0 "), Some(0));
        assert_eq!(screen_percent("100"), Some(100));
    }

    #[test]
    fn 屏上数字的垃圾一律判无() {
        for t in [
            "—", "", "   ", "abc", "-1", "+61", "6 1", "6.1", "61%%", "256",
        ] {
            assert_eq!(screen_percent(t), None, "`{t}` 不该给出数字");
        }
    }

    #[test]
    fn 屏上wifi三态与垃圾() {
        assert_eq!(screen_wifi("连"), Some(ScreenWifi::On));
        assert_eq!(screen_wifi("断"), Some(ScreenWifi::Off));
        assert_eq!(screen_wifi("—"), Some(ScreenWifi::Dash));
        assert_eq!(screen_wifi(" 连 "), Some(ScreenWifi::On));
        for t in ["", "开", "yes", "Connect"] {
            assert_eq!(screen_wifi(t), None, "`{t}` 不该给出三态");
        }
    }

    #[test]
    fn 屏侧转换_横线是_none_而不是零() {
        let s = ScreenSide::of(1_000, &line_readout("—", "—", "—"));
        assert_eq!(
            (s.power, s.volume, s.wifi),
            (None, None, Some(ScreenWifi::Dash))
        );
        let s = ScreenSide::of(1_000, &line_readout("0", "0", "断"));
        assert_eq!((s.power, s.volume), (Some(0), Some(0)));
    }

    // ---------------- 三项合并 ----------------

    #[test]
    fn 三项全对上才算过() {
        let screen = ScreenSide::of(1_000, &line_readout("61", "10", "连"));
        let system = SystemSide {
            power: Some(SystemBattery::Percent(61)),
            volume: Some(10),
            wifi: Some(WifiLink::Up),
        };
        assert_eq!(
            readout_verdict(Some(&screen), &system, 1_500),
            Verdict::Pass
        );
    }

    #[test]
    fn 一项对不上就整体失败且点名是哪项() {
        let screen = ScreenSide::of(1_000, &line_readout("61", "70", "连"));
        let system = SystemSide {
            power: Some(SystemBattery::Percent(61)),
            volume: Some(10),
            wifi: Some(WifiLink::Up),
        };
        match readout_verdict(Some(&screen), &system, 1_500) {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("音量"), "expected={expected}");
                assert!(actual.contains("音量"), "actual={actual}");
                assert!(
                    !expected.contains("电量"),
                    "电量对上了不该被点名：{expected}"
                );
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 多项失败全部报出来() {
        let screen = ScreenSide::of(1_000, &line_readout("61", "70", "断"));
        let system = SystemSide {
            power: Some(SystemBattery::Percent(61)),
            volume: Some(10),
            wifi: Some(WifiLink::Up),
        };
        match readout_verdict(Some(&screen), &system, 1_500) {
            Verdict::Fail { actual, .. } => {
                assert!(actual.contains("音量"));
                assert!(actual.contains("Wi-Fi"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
    }

    #[test]
    fn 对上的项与未核实的项混在一起时整体未核实() {
        let screen = ScreenSide::of(1_000, &line_readout("61", "10", "连"));
        let system = SystemSide {
            power: Some(SystemBattery::Percent(61)),
            volume: None,
            wifi: Some(WifiLink::Up),
        };
        match readout_verdict(Some(&screen), &system, 1_500) {
            Verdict::Unverified { why } => assert!(why.contains("音量"), "why={why}"),
            other => panic!("应为 Unverified，实得 {other:?}"),
        }
    }

    #[test]
    fn 台式机无电池_屏上横线算对上() {
        let screen = ScreenSide::of(1_000, &line_readout("—", "0", "—"));
        let system = SystemSide {
            power: Some(SystemBattery::NoBattery),
            volume: Some(0),
            wifi: Some(WifiLink::NoWirelessAdapter),
        };
        assert_eq!(
            readout_verdict(Some(&screen), &system, 1_500),
            Verdict::Pass
        );
    }

    #[test]
    fn 读数行太旧或来自上一次开机都判未核实() {
        let screen = ScreenSide::of(1_000, &line_readout("61", "10", "连"));
        let system = SystemSide {
            power: Some(SystemBattery::Percent(61)),
            volume: Some(10),
            wifi: Some(WifiLink::Up),
        };
        // 刚好到上限算还能用，超过上限就不知道屏上此刻是什么
        assert_eq!(
            readout_verdict(Some(&screen), &system, 1_000 + READOUT_MAX_AGE_MS),
            Verdict::Pass
        );
        match readout_verdict(Some(&screen), &system, 1_000 + READOUT_MAX_AGE_MS + 1) {
            Verdict::Unverified { why } => assert!(why.contains("前的"), "why={why}"),
            other => panic!("应为 Unverified，实得 {other:?}"),
        }
        // 时间戳比现在还大：上一次开机留下的文件
        assert!(matches!(
            readout_verdict(Some(&screen), &system, 500),
            Verdict::Unverified { .. }
        ));
    }

    #[test]
    fn 没读数行判未核实并说明要设什么() {
        match readout_verdict(None, &SystemSide::default(), 1_000) {
            Verdict::Unverified { why } => assert!(why.contains(LOG_ENV), "why={why}"),
            other => panic!("应为 Unverified，实得 {other:?}"),
        }
    }

    #[test]
    fn 空表不当过() {
        assert!(matches!(all_of(&[]), Verdict::Unverified { .. }));
        assert_eq!(all_of(&[("a", Verdict::Pass)]), Verdict::Pass);
        assert!(matches!(
            all_of(&[("a", Verdict::Pass), ("b", Verdict::unverified("x"))]),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            all_of(&[
                ("a", Verdict::unverified("x")),
                (
                    "b",
                    Verdict::Fail {
                        expected: "e".into(),
                        actual: "z".into()
                    }
                )
            ]),
            Verdict::Fail { .. }
        ));
    }

    #[test]
    fn 快照三态与判定态一一对上() {
        use isle_core::system_readout::{Power, Wifi};
        assert_eq!(battery_of(Power::NoBattery), Some(SystemBattery::NoBattery));
        assert_eq!(
            battery_of(Power::Percent(61)),
            Some(SystemBattery::Percent(61))
        );
        assert_eq!(battery_of(Power::Unknown), None);
        assert_eq!(
            wifi_link_of(Wifi::NoAdapter),
            Some(WifiLink::NoWirelessAdapter)
        );
        assert_eq!(wifi_link_of(Wifi::Down), Some(WifiLink::Down));
        assert_eq!(wifi_link_of(Wifi::Up), Some(WifiLink::Up));
        assert_eq!(wifi_link_of(Wifi::Unknown), None);
    }

    #[test]
    fn 系统侧读不到时判未核实而不是判产品错() {
        use isle_core::system_readout::{Power, Wifi};
        // 「读不到」不能变成「屏上该画 —」：那会把一次读失败算成产品的错
        assert!(matches!(
            battery_verdict(None, battery_of(Power::Unknown)),
            Verdict::Unverified { .. }
        ));
        assert!(matches!(
            wifi_verdict(None, wifi_link_of(Wifi::Unknown)),
            Verdict::Unverified { .. }
        ));
    }

    #[test]
    fn 两帧尺寸不同不叫抓帧失败() {
        // 窗口在两次抓帧之间改过大小：这是「没法逐字节比」，不是「一次都没抓到」。
        let v = pair_guard(Some((2524, 54)), Some((2560, 54)), (1, 1)).expect("尺寸不同要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("尺寸不同"), "{why}");
                assert!(why.contains("2524×54"), "{why}");
                assert!(!why.contains("抓帧失败"), "{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 两次都没抓到才说没抓到() {
        let v = pair_guard(None, None, (5, 5)).expect("没帧要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("都没抓到帧"), "{why}");
                assert!(why.contains("5 / 5"), "{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 只抓到一帧分左右说() {
        let a = pair_guard(Some((1020, 136)), None, (1, 5)).expect("一帧要拦");
        let b = pair_guard(None, Some((1020, 136)), (5, 1)).expect("一帧要拦");
        for (v, want) in [(a, "第一次 1 次拿到"), (b, "第二次 1 次拿到")] {
            match v {
                Verdict::Unverified { why } => {
                    assert!(why.contains("只抓到一帧"), "{why}");
                    assert!(why.contains(want), "{why}");
                }
                other => panic!("不该判 {other:?}"),
            }
        }
    }

    #[test]
    fn 两帧同尺寸就放行去比() {
        assert!(pair_guard(Some((2524, 54)), Some((2524, 54)), (1, 1)).is_none());
    }

    #[test]
    fn 空白帧只有全零才算() {
        assert!(all_zero(&[0u8; 16]), "全 0 要判空白");
        // 一个字节非 0 就不是空白：玻璃面板可能均色，但不会恰好每个字节都是 0。
        let mut one = [0u8; 16];
        one[7] = 1;
        assert!(!all_zero(&one), "只有一个字节非 0 不算空白");
        assert!(!all_zero(&[3u8; 16]), "全同色但非 0 不算空白");
        assert!(!all_zero(&[]), "空切片没有可判的内容，不算空白帧");
    }

    #[test]
    fn 六种抓帧失败各有各的说法() {
        let all = [
            CaptureFail::Rect,
            CaptureFail::Size,
            CaptureFail::Dc,
            CaptureFail::Paint,
            CaptureFail::Lines,
            CaptureFail::Blank,
        ];
        let texts: Vec<&str> = all.iter().map(|f| f.why()).collect();
        for (i, a) in texts.iter().enumerate() {
            assert!(!a.is_empty(), "第 {i} 种没有说法");
            for (j, b) in texts.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "第 {i} 与第 {j} 种说法一样");
                }
            }
        }
        // 空白帧的说法必须点到「0」，别让人以为是没打印
        assert!(CaptureFail::Blank.why().contains("0"));
    }

    #[test]
    fn 抓帧失败行带次数与原因() {
        let line = capture_fail_line(CaptureFail::Blank, 5);
        assert!(line.contains("5 次"), "{line}");
        assert!(line.contains(CaptureFail::Blank.why()), "{line}");
    }

    #[test]
    fn 两次都没抓到要写出各自原因() {
        let v = pair_guard_why(
            None,
            None,
            (5, 5),
            (Some(CaptureFail::Blank), Some(CaptureFail::Paint)),
        )
        .expect("没帧要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("都没抓到帧"), "{why}");
                assert!(why.contains("5 / 5"), "{why}");
                assert!(why.contains(CaptureFail::Blank.why()), "{why}");
                assert!(why.contains(CaptureFail::Paint.why()), "{why}");
                // 两侧原因都带了，就不许再写那句两选一的含糊话
                assert!(!why.contains("或 `GetDIBits`"), "别退回含糊话：{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 只抓到一帧也要说没拿到那侧的原因() {
        let v = pair_guard_why(
            Some((2524, 54)),
            None,
            (1, 5),
            (None, Some(CaptureFail::Blank)),
        )
        .expect("一帧要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("只抓到一帧"), "{why}");
                assert!(why.contains(CaptureFail::Blank.why()), "{why}");
                assert!(why.contains("2524×54"), "{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 枚举走完且没找到就交给缺哪个去说() {
        // `complete == true` 时这一关必须放行，否则「四表面真不在」永远判不出来。
        assert!(enum_guard("IsleDeskDockSurface", true, 0).is_none());
        assert!(enum_guard("IsleDeskDockSurface", true, 2).is_none());
    }

    #[test]
    fn 枚举没走完不说成表面不在() {
        let v = enum_guard("IsleDeskDockSurface", false, 0).expect("枚举失败要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("EnumWindows"), "{why}");
                assert!(why.contains("IsleDeskDockSurface"), "{why}");
                assert!(!why.contains("缺 "), "不许说成缺哪个：{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 枚举没走完时报出已收到几个() {
        let v = enum_guard("IsleDeskBarSurface", false, 3).expect("枚举失败要拦");
        match v {
            Verdict::Unverified { why } => assert!(why.contains("已收到 3 个"), "{why}"),
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 枚举失败不许判死() {
        // 这一条钉的是口径：枚举失败只能是未核实，绝不落 Fail —— 我们没测到，不是东西坏了。
        for (complete, found) in [(false, 0usize), (false, 1), (false, 4)] {
            let v = enum_guard("IsleDeskStageSurface", complete, found).expect("枚举失败要拦");
            assert!(!matches!(v, Verdict::Fail { .. }), "落成 Fail 了：{v:?}");
            assert_eq!(v.label(), "UNVERIFIED");
        }
    }

    #[test]
    fn 每轮都看清了才许说没等到() {
        // 一轮都没瞎等：这时 `None` 是真的「3 s 内没出现」，交给原来的话说。
        assert!(wait_guard("IsleDeskBarSurface", 37, 0).is_none());
        // 一轮都没扫（超时 0 之类）：什么都还没测过，也不能下结论。
        assert!(wait_guard("IsleDeskBarSurface", 0, 0).is_none());
    }

    #[test]
    fn 每轮都瞎等不说成窗口不存在() {
        let v = wait_guard("IsleDeskBarSurface", 37, 37).expect("全盲要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("每一轮都没走完"), "{why}");
                assert!(why.contains("IsleDeskBarSurface"), "{why}");
                assert!(why.contains("37"), "要报出等了几轮：{why}");
                assert!(!why.contains("没起来"), "不许说成产品没起来：{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 部分轮瞎等要报出几轮() {
        let v = wait_guard("IsleDeskIslandSurface", 37, 4).expect("部分盲也要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("4 轮"), "{why}");
                assert!(why.contains("37 轮"), "{why}");
                assert!(why.contains("IsleDeskIslandSurface"), "{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 瞎等也不许判死() {
        for (rounds, blind) in [(37u32, 37u32), (37, 1), (1, 1)] {
            let v = wait_guard("IsleDeskDockSurface", rounds, blind).expect("有盲等要拦");
            assert!(!matches!(v, Verdict::Fail { .. }), "落成 Fail 了：{v:?}");
            assert_eq!(v.label(), "UNVERIFIED");
        }
    }

    #[test]
    fn 一行话要把三种结论说全() {
        assert_eq!(Verdict::Pass.why(), "PASS");
        let f = Verdict::Fail {
            expected: "480".to_string(),
            actual: "192".to_string(),
        };
        assert!(f.why().contains("应为 480"), "{}", f.why());
        assert!(f.why().contains("实际 192"), "{}", f.why());
        let u = Verdict::unverified("读不到");
        assert!(u.why().starts_with("UNVERIFIED："), "{}", u.why());
        assert!(u.why().contains("读不到"), "{}", u.why());
    }

    #[test]
    fn 进程枚举走完才许说没在跑() {
        // 扫到底了：空表就是真的没有，不拦。
        assert!(pid_guard("isled.exe", None, 0).is_none());
        assert!(pid_guard("isled.exe", None, 3).is_none());
    }

    #[test]
    fn 快照没建起来不说成没在跑() {
        let v = pid_guard("isled.exe", Some(PidStop::Snapshot), 0).expect("快照失败要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("CreateToolhelp32Snapshot"), "{why}");
                assert!(why.contains("只收到 0 个"), "{why}");
                assert!(why.contains("不等于它没在跑"), "{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 走到一半断了要报已收到几个() {
        let v = pid_guard("isled.exe", Some(PidStop::Next), 3).expect("走到一半断也要拦");
        match v {
            Verdict::Unverified { why } => {
                assert!(why.contains("Process32NextW"), "{why}");
                assert!(why.contains("只收到 3 个"), "要报出已收到几条：{why}");
            }
            other => panic!("不该判 {other:?}"),
        }
    }

    #[test]
    fn 三种断法各有各的话() {
        let labels = [
            PidStop::Snapshot.label(),
            PidStop::First.label(),
            PidStop::Next.label(),
        ];
        let uniq: std::collections::BTreeSet<&str> = labels.iter().copied().collect();
        assert_eq!(uniq.len(), 3, "三种断法文案重了：{labels:?}");
    }

    #[test]
    fn 进程没数清也不许判死() {
        for stop in [PidStop::Snapshot, PidStop::First, PidStop::Next] {
            let v = pid_guard("isled.exe", Some(stop), 0).expect("断裂要拦");
            assert!(!matches!(v, Verdict::Fail { .. }), "落成 Fail 了：{v:?}");
            assert_eq!(v.label(), "UNVERIFIED");
        }
    }
}
