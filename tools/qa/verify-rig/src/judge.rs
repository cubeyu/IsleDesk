//! 判定：**只吃数、不碰系统**。全部能在 Linux 上单测 —— 这是本 crate 唯一能自证的部分。
//!
//! 设计口径三条：
//! 1. **拿不到证据就说「未核实」**（[`Verdict::Unverified`]），不许降级成 Pass 或 Fail；
//! 2. 阈值**集中在上半部分成常量**，每个常量旁边写清数从哪来；
//! 3. 判「多条」时**全部报出来**，不许只取第一条。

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

/// 岛展开到满宽的时间预算（毫秒）。来源：实机实测 344 ms（`docs/进度.md` §1 快照），
/// 留出 45% 余量取 500。
pub const HOVER_EXPAND_BUDGET_MS: u32 = 500;

/// 岛收回到静息宽的时间预算（毫秒）。实机实测 192 ms，同样留余量取 400。
pub const HOVER_COLLAPSE_BUDGET_MS: u32 = 400;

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
        let series = [(0u32, 192u32), (620, 480)];
        match expand_verdict(&series, 480, HOVER_EXPAND_BUDGET_MS) {
            Verdict::Fail { expected, actual } => {
                assert!(expected.contains("500"));
                assert!(actual.contains("620"));
            }
            other => panic!("应为 Fail，实得 {other:?}"),
        }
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
}
